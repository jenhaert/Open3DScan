//! Surface reconstruction, hole filling, Taubin smoothing, QEM decimation, and UV generation.

use sha2::{Digest, Sha256};
use std::sync::Arc;
#[path = "variant_codec.rs"]
pub(super) mod archive_codec;
#[path = "mesh_safety.rs"]
mod safety;
#[cfg(feature = "experimental-t14")]
mod measured;

use scan_api::resolution::{
    AdaptiveRange, MAX_VOXEL_MM, MIN_VOXEL_MM, NormalizedVoxel, normalize_voxel_mm,
};
use scan_api::{
    AppStateSnapshot, BackendEvent, LogLevel, MeshBuffer, MeshCmd, ResolutionMode, SceneNode,
    SceneNodeKind, ShadingMode,
};
use scan_slam::{Pose3, TsdfVolume, multiscan};

use super::{SceneStore, compute_bounds, compute_planar_uvs, identity_mat4, push_log};

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Resolve a fixed-resolution request into the actually used voxel size, reporting
/// clamp/experimental deviations instead of silently changing the resolution.
fn resolve_fixed_voxel(
    state: &mut AppStateSnapshot,
    events: &mut Vec<BackendEvent>,
    voxel_mm: f32,
) -> NormalizedVoxel {
    let res = normalize_voxel_mm(voxel_mm);
    if res.clamped {
        push_log(
            state,
            events,
            LogLevel::Warn,
            format!(
                "Requested voxel resolution {:.2} mm outside supported {MIN_VOXEL_MM:.2}–{MAX_VOXEL_MM:.2} mm — using {:.2} mm",
                res.requested_mm, res.effective_mm
            ),
        );
    }
    if res.experimental {
        push_log(
            state,
            events,
            LogLevel::Warn,
            format!(
                "Voxel resolution {:.2} mm is experimental (< 0.10 mm): accuracy benefit and performance are not yet validated",
                res.effective_mm
            ),
        );
    }
    res
}

pub fn handle_mesh_cmd(
    store: &mut SceneStore,
    state: &mut AppStateSnapshot,
    events: &mut Vec<BackendEvent>,
    cmd: MeshCmd,
) -> Result<(), String> {
    match cmd {
        #[cfg(feature = "experimental-t14")]
        MeshCmd::ReconstructMeasured { raw, derived, mode, project_epoch } => {
            measured::reconstruct(store, state, events, &raw, &derived, mode, project_epoch)?;
        }
        #[cfg(not(feature = "experimental-t14"))]
        MeshCmd::ReconstructMeasured { .. } => return Err("Measured reconstruction unavailable in this build".into()),
        MeshCmd::SetResolution { mode } => {
            if let ResolutionMode::Adaptive { min_mm, max_mm } = mode {
                AdaptiveRange { min_mm, max_mm }.validate()?;
            }
            let description = mode.effective_description();
            #[cfg(feature = "experimental-t14")]
            let description = match mode {
                ResolutionMode::Adaptive { min_mm, max_mm } => match (AdaptiveRange { min_mm, max_mm }).two_level_mm() {
                    Ok((fine, coarse)) => format!("measured offline replay: {fine:.3}/{coarse:.3} mm (fine/coarse)"),
                    Err(err) => format!("measured offline replay not yet runnable: {err}"),
                },
                _ => description,
            };
            store.mesh_resolution = mode;
            state.mesh_resolution = mode;
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Mesh resolution mode set: {description}"),
            );
        }
        MeshCmd::FuseAndMesh { source, params } => {
            let Some(cloud) = store.clouds.get(&source) else {
                return Err("Source node is not a point cloud".into());
            };
            if cloud.positions.is_empty() {
                return Err("Cannot mesh an empty point cloud".into());
            }

            // Adaptive reconstruction is not implemented yet: refuse explicitly instead
            // of silently degrading to a fixed resolution (research Stage 3 pending).
            let ResolutionMode::Fixed {
                voxel_mm: requested,
            } = params.resolution
            else {
                return Err(
                    "Adaptive resolution fusion is not implemented yet (research branch precision-adaptive-tsdf, Stage 3). Use fixed resolution.".into(),
                );
            };
            let res = resolve_fixed_voxel(state, events, requested);
            let voxel_mm = res.effective_mm;

            let pts64: Vec<[f64; 3]> = cloud
                .positions
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let nrms64: Vec<[f64; 3]> = if cloud.normals.len() == cloud.positions.len() {
                cloud
                    .normals
                    .iter()
                    .map(|n| [n[0] as f64, n[1] as f64, n[2] as f64])
                    .collect()
            } else {
                multiscan::estimate_normals(&pts64, (voxel_mm * 3.0).max(2.0) as f64)
            };
            let cols: Vec<[u8; 3]> = cloud
                .colors_rgba
                .iter()
                .map(|c| [c[0], c[1], c[2]])
                .collect();

            let mut tsdf = TsdfVolume::new(voxel_mm);
            tsdf.integrate_points(
                &pts64,
                &nrms64,
                if cols.len() == pts64.len() {
                    Some(&cols)
                } else {
                    None
                },
                &Pose3::identity(),
            );
            let extracted = tsdf.extract_mesh(0.5);
            if extracted.indices.is_empty() {
                return Err(format!(
                    "TSDF Surface Nets produced 0 triangles at {voxel_mm:.2} mm voxel size — try coarser resolution"
                ));
            }
            let normals = scan_geom::recompute_normals(&extracted.vertices, &extracted.indices);
            let colors_rgba: Vec<[u8; 4]> = extracted
                .colors
                .into_iter()
                .map(|c| [c[0], c[1], c[2], 255])
                .collect();
            let uvs = compute_planar_uvs(&extracted.vertices);
            let bounds = compute_bounds(&extracted.vertices);
            let vcount = extracted.vertices.len();
            let tcount = extracted.indices.len();

            let mesh_id = store.alloc_id();
            store.meshes.insert(
                mesh_id,
                Arc::new(MeshBuffer {
                    positions: extracted.vertices,
                    normals,
                    colors_rgba,
                    uvs,
                    indices: extracted.indices,
                    quad_indices: None,
                    deviation_mm: None,
                    revision: 1,
                }),
            );
            state.scene.push(SceneNode {
                id: mesh_id,
                name: format!(
                    "Mesh_{} ({:.2}mm{})",
                    mesh_id.0,
                    voxel_mm,
                    if res.experimental { " exp" } else { "" }
                ),
                kind: SceneNodeKind::Mesh,
                visible: true,
                locked: false,
                vertex_count: vcount,
                triangle_count: tcount,
                bounds_mm: bounds,
                transform: identity_mat4(),
            });
            state.active_node = Some(mesh_id);
            events.push(BackendEvent::NodeCreated(mesh_id));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Fused TSDF mesh: {vcount} verts, {tcount} tris ({voxel_mm:.2} mm)"),
            );
        }
        MeshCmd::GoalMesh {
            source,
            goals,
            topology,
            method,
        } => {
            let cloud_positions: Option<Vec<[f32; 3]>> =
                // This copy belongs to the synchronous offline command.
                store.clouds.get(&source).map(|c| c.positions.clone());
            let started = std::time::Instant::now();
            if (0..scan_api::MeshGoals::AXIS_COUNT).any(|axis| !goals.get(axis).is_finite()) {
                return Err("Mesh goals must be finite".into());
            }
            let source_name = state
                .scene
                .iter()
                .find(|n| n.id == source)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| format!("Node #{}", source.0));

            // 1. Extraction: retained scan-time TSDF volume (with edit mask) — or the
            //    documented point-cloud fallback for imported nodes without a volume.
            enum Source {
                Retained(scan_slam::TsdfMesh, f32),
                Fallback(scan_slam::TsdfMesh, f32),
            }
            let slam_topology = |t: scan_api::MeshOutputTopology| match t {
                scan_api::MeshOutputTopology::Triangles => scan_slam::MeshTopology::Triangles,
                scan_api::MeshOutputTopology::Quads => scan_slam::MeshTopology::Quads,
            };
            let slam_method = |m: scan_api::ReconstructionMethod| match m {
                scan_api::ReconstructionMethod::SurfaceNets => {
                    scan_slam::SurfaceMethod::SurfaceNets
                }
                scan_api::ReconstructionMethod::DualContouring => {
                    scan_slam::SurfaceMethod::DualContouring
                }
            };
            let topology_api = topology.unwrap_or(scan_api::MeshOutputTopology::Triangles);

            let sources = store.sources_for(source);
            // Freeze the exact retained source bytes before extraction.  This is
            // intentionally not a later save-time view of mutable scene state.
            let frozen_sources = if sources.is_empty() {
                None
            } else {
                Some(
                    super::sources::encode_sources(&sources)
                        .map_err(|e| format!("Freeze retained sources failed: {e}"))?,
                )
            };
            // Extraction and deviation must consume the decoded frozen snapshot,
            // never the mutable Arc<Mutex<TsdfVolume>> handles captured above.
            let frozen_decoded = frozen_sources
                .as_deref()
                .map(super::sources::decode_sources)
                .transpose()
                .map_err(|e| format!("Decode frozen retained sources failed: {e}"))?;
            let retained_sources = frozen_decoded.as_deref().unwrap_or(&[]);
            let rich_retained = !retained_sources.is_empty()
                && retained_sources.iter().all(|source| source.original);
            let src = if !retained_sources.is_empty() {
                let (mesh, voxel) = super::sources::extract_sources(
                    retained_sources,
                    &goals,
                    slam_topology(topology_api),
                    method,
                );
                Source::Retained(mesh, voxel)
            } else if let Some(pts) = cloud_positions.as_ref() {
                if pts.is_empty() {
                    return Err("Source node is empty".into());
                }
                // Imported-cloud fallback uses the shared resolution domain selector.
                let voxel = match store.mesh_resolution {
                    scan_api::ResolutionMode::Fixed { voxel_mm } => voxel_mm,
                    scan_api::ResolutionMode::Adaptive { max_mm, .. } => max_mm,
                }
                .max(0.2);
                let recipe = scan_api::derive_mesh_recipe(&goals, voxel);
                let method_api = method.unwrap_or(recipe.method);
                let pts64: Vec<[f64; 3]> = pts
                    .iter()
                    .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                    .collect();
                let nrms64 = multiscan::estimate_normals(&pts64, (voxel * 3.0).max(2.0) as f64);
                let mut vol = scan_slam::TsdfVolume::new(voxel);
                vol.integrate_points_world(&pts64, &nrms64, None, None, 2.5)
                    .map_err(|error| format!("imported-cloud TSDF fusion rejected: {error}"))?;
                let opts = scan_slam::ExtractOptions {
                    min_weight: recipe.min_weight,
                    min_obs_frames: recipe.min_obs_frames,
                    min_component_faces: 24,
                    topology: slam_topology(topology_api),
                    method: slam_method(method_api),
                    edit_mask: None,
                };
                let mesh = vol.extract_mesh_opts(&opts);
                Source::Fallback(mesh, voxel)
            } else {
                return Err(
                    "Source node has neither a retained TSDF volume nor a point cloud".into(),
                );
            };
            let (extracted, voxel_mm, used_retained) = match src {
                Source::Retained(m, v) => (m, v, true),
                Source::Fallback(m, v) => (m, v, false),
            };
            if extracted.vertices.is_empty() {
                return Err("Extraction produced 0 vertices — scan may be too sparse".into());
            }
            let mut recipe = scan_api::derive_mesh_recipe(&goals, voxel_mm);
            let extracted_at = started.elapsed();
            let method_api = method.unwrap_or(recipe.method);
            recipe.method = method_api;

            // 2. Quality-adaptive repair on the extracted mesh (region classification,
            //    burr suppression, edge-preserving smoothing, edge sharpening).
            let quality: Vec<scan_geom::VertexQuality> = extracted
                .quality
                .iter()
                .zip(extracted.stats.iter())
                .map(|(q, s)| scan_geom::VertexQuality {
                    quality: *q,
                    residual: s.residual_ema,
                    view_diversity: s.view_diversity,
                })
                .collect();
            let mut rmesh = scan_geom::RepairMesh {
                positions: extracted.vertices,
                tri_faces: extracted.indices,
                quad_faces: extracted.quads,
                quality,
            };
            let repair_params = scan_geom::RepairParams {
                smooth_iterations_flat: recipe.smooth_iterations_flat,
                smooth_iterations_round: recipe.smooth_iterations_round,
                smooth_lambda: recipe.smooth_lambda,
                round_strength: recipe.round_strength,
                edge_angle_deg: recipe.edge_angle_deg,
                sharpen_iterations: recipe.sharpen_iterations,
                sharpen_max_snap_mm: recipe.sharpen_max_snap_mm,
                sharpen_snap_range_mm: (voxel_mm * 4.0).max(1.0),
                spike_sigma: recipe.spike_sigma,
                spike_abs_mm: recipe.spike_abs_mm,
                spike_max_pull_mm: recipe.spike_max_pull_mm,
                artifact_residual: recipe.artifact_residual,
                ..Default::default()
            };
            let budget_mm =
                voxel_mm * (0.25 + 1.75 * (1.0 - goals.dimensional_accuracy.clamp(0.0, 1.0)));
            let safe = safety::run(&mut rmesh, recipe, repair_params, budget_mm)?;
            let repaired_at = started.elapsed();
            let repair = safe.repair;
            let holes_filled = safe.holes;
            let decimated_to = safe.ratio;

            // 5. Normals + deviation against the original scan surface.
            let normals = scan_geom::recompute_normals_mixed(
                &rmesh.positions,
                &rmesh.tri_faces,
                &rmesh.quad_faces,
            );
            let deviation: Vec<f32> = if used_retained {
                rmesh
                    .positions
                    .iter()
                    .map(|p| {
                        super::sources::sample_sources(retained_sources, *p).unwrap_or(f32::NAN)
                    })
                    .collect()
            } else if let Some(pts) = cloud_positions.as_ref() {
                scan_geom::deviation_to_cloud(&rmesh.positions, &normals, pts)
            } else {
                vec![0.0; rmesh.positions.len()]
            };
            let mut dev_sorted: Vec<f32> = deviation
                .iter()
                .filter(|d| d.is_finite())
                .map(|d| d.abs())
                .collect();
            if std::env::var_os("SCAN_MESH_TIMING").is_some() {
                eprintln!(
                    "GoalMesh timings: extraction={:.3}s safety+repair={:.3}s normals+deviation={:.3}s total={:.3}s",
                    extracted_at.as_secs_f64(),
                    (repaired_at - extracted_at).as_secs_f64(),
                    (started.elapsed() - repaired_at).as_secs_f64(),
                    started.elapsed().as_secs_f64()
                );
            }
            dev_sorted.sort_unstable_by(f32::total_cmp);
            let dev_mean = dev_sorted.iter().sum::<f32>() / dev_sorted.len().max(1) as f32;
            let dev_rms = (dev_sorted.iter().map(|d| d * d).sum::<f32>()
                / dev_sorted.len().max(1) as f32)
                .sqrt();
            let dev_p95 = dev_sorted
                .get((dev_sorted.len() as f32 * 0.95) as usize)
                .copied()
                .unwrap_or(0.0);
            let dev_max = dev_sorted.last().copied().unwrap_or(0.0);

            // 6. Scene node + report.
            let colors_rgba: Vec<[u8; 4]> = extracted
                .colors
                .into_iter()
                .map(|c| [c[0], c[1], c[2], 255])
                .collect();
            let colors_rgba = if safe.effective.decimate_keep_ratio >= 0.999
                && colors_rgba.len() == rmesh.positions.len()
            {
                colors_rgba
            } else {
                vec![[204, 218, 234, 255]; rmesh.positions.len()]
            };
            let uvs = compute_planar_uvs(&rmesh.positions);
            let bounds = compute_bounds(&rmesh.positions);
            let vcount = rmesh.positions.len();
            let tcount = rmesh.tri_faces.len();
            let qcount = rmesh.quad_faces.len();

            // Validate an unpublished candidate before consuming IDs or state.
            let next_node = store.next_id.checked_add(1).ok_or("Node ID capacity exhausted")?;
            let next_iteration = store.iteration_seq.checked_add(1).ok_or("Iteration ID capacity exhausted")?;
            let mesh_id = scan_api::SceneNodeId(store.next_id);
            let result = Arc::new(MeshBuffer {
                positions: rmesh.positions,
                normals,
                colors_rgba,
                uvs,
                indices: rmesh.tri_faces,
                quad_indices: if qcount > 0 {
                    Some(rmesh.quad_faces)
                } else {
                    None
                },
                deviation_mm: Some(deviation),
                revision: 1,
            });
            let result_node = SceneNode {
                id: mesh_id,
                name: format!(
                    "Mesh_Ziel_{:02} ({}/{}, {:.2}mm)",
                    mesh_id.0,
                    match method_api {
                        scan_api::ReconstructionMethod::SurfaceNets => "SN",
                        scan_api::ReconstructionMethod::DualContouring => "DC",
                    },
                    match topology_api {
                        scan_api::MeshOutputTopology::Triangles => "Tri",
                        scan_api::MeshOutputTopology::Quads => "Quad",
                    },
                    voxel_mm
                ),
                kind: SceneNodeKind::Mesh,
                visible: true,
                locked: false,
                vertex_count: vcount,
                triangle_count: tcount + qcount,
                bounds_mm: bounds,
                transform: identity_mat4(),
            };
            let report = scan_api::MeshQualityReport {
                requested_goals: goals,
                requested_recipe: Some(recipe),
                effective_recipe: Some(safe.effective),
                safety_attempts: safe.attempts,
                deviation_observed_count: dev_sorted.len(),
                deviation_unknown_count: vcount - dev_sorted.len(),
                source_name,
                used_retained_volume: used_retained && rich_retained,
                method: method_api,
                topology: topology_api,
                voxel_mm,
                vertex_count: vcount,
                triangle_count: tcount,
                quad_count: qcount,
                flat_count: repair.flat_count,
                round_count: repair.round_count,
                edge_count: repair.edge_count,
                artifact_count: repair.artifact_count,
                spikes_suppressed: repair.spikes_suppressed,
                holes_filled,
                edge_dihedral_deg: repair.edge_dihedral_deg,
                deviation_mean_mm: dev_mean,
                deviation_rms_mm: dev_rms,
                deviation_p95_mm: dev_p95,
                deviation_max_mm: dev_max,
                decimated_to_ratio: decimated_to,
            };

            // Rich retained-source variants are owned by their result mesh so
            // deleting the source cannot discard a surviving archive. Point
            // fallback remains honestly legacy/unarchived.
            let detail = if rich_retained {
                let frozen_sources: Arc<[u8]> =
                    Arc::from(frozen_sources.ok_or("Archive candidate has no retained snapshot")?);
                let parameters = archive_codec::parameters(
                    &report,
                    &repair_params,
                    safe.applied_repair.as_ref(),
                    &safe.repair_attempts,
                    budget_mm,
                )
                .encode();
                let report_bytes = archive_codec::report(&report).encode();
                let detail = scan_io::project::ProjectIterationDetail {
                    version: 2,
                    result_node_id: mesh_id.0,
                    source_node_id: source.0,
                    source_revision: None,
                    algorithm_version: "goal-mesh-retained/1".into(),
                    input_sha256: digest(&frozen_sources),
                    parameter_sha256: digest(&parameters),
                    result_sha256: scan_io::variant_result::ResultMesh {
                        positions: &result.positions,
                        normals: &result.normals,
                        triangles: &result.indices,
                        quads: result.quad_indices.as_deref().unwrap_or(&[]),
                        deviation: result.deviation_mm.as_deref(),
                    }
                    .digest()
                    .map_err(|e| format!("Archive candidate result invalid: {e}"))?,
                    frozen_sources,
                    parameters,
                    report: report_bytes,
                };
                detail.validate().map_err(|e| format!("Archive candidate is not representable: {e}; shorten the source name or adjust the request before retrying"))?;
                u32::try_from(vcount)
                    .map_err(|_| "Archive candidate vertex count exceeds project format")?;
                u32::try_from(tcount + qcount)
                    .map_err(|_| "Archive candidate face count exceeds project format")?;
                Some(detail)
            } else {
                None
            };
            // All fallible archive checks have succeeded; publish atomically.
            let iteration = scan_io::project::ProjectIteration {
                id: next_iteration,
                created_us: scan_driver::monotonic_us(),
                algorithm: format!("goal-mesh/1:{method_api:?}:{topology_api:?}"),
                calibration_ref: "unknown (not bound to retained TSDF)".into(),
                source_raw: None,
                goals: [goals.edge_sharpness, goals.surface_smoothness, goals.burr_suppression,
                    goals.detail_preservation, goals.dimensional_accuracy, goals.roundness,
                    goals.contour_closing, goals.simplification],
                vertex_count: vcount as u32, face_count: (tcount + qcount) as u32,
                deviation_rms_mm: dev_rms, edge_dihedral_deg: repair.edge_dihedral_deg, detail,
            };
            let selected_detail = archive_codec::selected_detail(&iteration)?;
            let before = store.capture_snapshot(state, "Goal Mesh");
            store.next_id = next_node;
            store.meshes.insert(mesh_id, result);
            state.scene.push(result_node);
            state.active_node = Some(mesh_id);
            state.shading_mode = ShadingMode::DeviationHeatmap;
            state.mesh_report = Some(report.clone());
            state.mesh_report_node = Some(mesh_id);
            state.selected_archived_variant = iteration.detail.as_ref().map(|_| scan_api::ArchivedVariantSelection {
                project_epoch: state.project_epoch, result_node: mesh_id, iteration_id: next_iteration,
            });
            state.selected_archive_detail = selected_detail;
            events.push(BackendEvent::NodeCreated(mesh_id));
            store.iteration_seq = next_iteration;
            for attempt in report.safety_attempts.iter().filter(|a| !a.accepted) {
                push_log(
                    state,
                    events,
                    LogLevel::Warn,
                    format!(
                        "Automatischer Abstrich: {} Versuch {} verworfen: {}",
                        attempt.stage,
                        attempt.attempt + 1,
                        attempt.reason
                    ),
                );
            }
            store
                .iterations
                .entry(if iteration.detail.is_some() { mesh_id } else { source })
                .or_default()
                .push(iteration);
            if let Some(detail) = store
                .iterations
                .get(&mesh_id)
                .and_then(|v| v.last())
                .and_then(|r| r.detail.as_ref())
            {
                state
                    .archived_variants
                    .push(scan_api::ArchivedVariantSummary {
                        iteration_id: store.iteration_seq,
                        result_node: mesh_id,
                        source_node: source,
                        input_sha256: detail.input_sha256,
                        voxel_mm,
                        observed_count: report.deviation_observed_count,
                        unknown_count: report.deviation_unknown_count,
                        deviation_rms_mm: report.deviation_rms_mm,
                    });
            }
            store.push_undo(before, state);
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "Zielgerichtet rekonstruiert ({}): {} V, {} Gesichter | Ecken {}° | Abw. RMS {:.3} mm",
                    if used_retained && sources.iter().all(|s| s.original) {
                        "TSDF-Volume"
                    } else if used_retained {
                        "TSDF + importierte Punktwolke (ohne Scan-Historie)"
                    } else {
                        "Punktwolke"
                    },
                    vcount,
                    tcount + qcount,
                    repair.edge_dihedral_deg,
                    dev_rms
                ),
            );
        }
        MeshCmd::AnalyzeDeviation {
            mesh: mesh_id,
            reference,
        } => {
            store.require_editable_result(mesh_id)?;
            let sources = store.sources_for(reference);
            let Some(mesh_arc) = store.meshes.get_mut(&mesh_id) else {
                return Err("Target node is not a mesh".into());
            };
            let mesh = Arc::make_mut(mesh_arc);
            let normals = if mesh.normals.len() == mesh.positions.len() {
                mesh.normals.clone()
            } else {
                scan_geom::recompute_normals_mixed(
                    &mesh.positions,
                    &mesh.indices,
                    mesh.quad_indices.as_deref().unwrap_or(&[]),
                )
            };
            let deviation: Vec<f32> = if !sources.is_empty() {
                mesh.positions
                    .iter()
                    .map(|p| super::sources::sample_sources(&sources, *p).unwrap_or(f32::NAN))
                    .collect()
            } else if let Some(cloud) = store.clouds.get(&reference) {
                scan_geom::deviation_to_cloud(&mesh.positions, &normals, &cloud.positions)
            } else {
                return Err("Reference node has neither a TSDF volume nor a point cloud".into());
            };
            let dev_rms = (deviation.iter().map(|d| d * d).sum::<f32>()
                / deviation.len().max(1) as f32)
                .sqrt();
            mesh.deviation_mm = Some(deviation);
            mesh.revision += 1;
            state.shading_mode = ShadingMode::DeviationHeatmap;
            if state.mesh_report_node == Some(mesh_id)
                && let Some(rep) = state.mesh_report.as_mut() {
                let mut sorted = mesh.deviation_mm.clone().unwrap_or_default();
                sorted
                    .sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                rep.deviation_rms_mm = dev_rms;
                rep.deviation_max_mm = sorted.last().copied().unwrap_or(0.0);
            }
            events.push(BackendEvent::NodeUpdated(mesh_id));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Abweichungsanalyse aktualisiert (RMS {dev_rms:.3} mm)"),
            );
        }
        MeshCmd::FillHoles { target, params } => {
            store.require_editable_result(target)?;
            let Some(mesh_arc) = store.meshes.get_mut(&target) else {
                return Err("Target node is not a mesh".into());
            };
            let mesh = Arc::make_mut(mesh_arc);
            let added = scan_geom::fill_holes(
                &mut mesh.positions,
                &mut mesh.indices,
                params.max_perimeter_mm,
            );
            mesh.normals = scan_geom::recompute_normals(&mesh.positions, &mesh.indices);
            if !mesh.colors_rgba.is_empty() && mesh.colors_rgba.len() < mesh.positions.len() {
                mesh.colors_rgba
                    .resize(mesh.positions.len(), [204, 218, 234, 255]);
            }
            mesh.uvs = compute_planar_uvs(&mesh.positions);
            mesh.revision += 1;
            if let Some(n) = state.scene.iter_mut().find(|n| n.id == target) {
                n.vertex_count = mesh.positions.len();
                n.triangle_count = mesh.indices.len();
            }
            events.push(BackendEvent::NodeUpdated(target));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Filled boundary holes (+{added} triangles)"),
            );
        }
        MeshCmd::SmoothMesh {
            target,
            iterations,
            lambda,
        } => {
            store.require_editable_result(target)?;
            let Some(mesh_arc) = store.meshes.get_mut(&target) else {
                return Err("Target node is not a mesh".into());
            };
            let mesh = Arc::make_mut(mesh_arc);
            let mu = -(lambda + 0.03);
            scan_geom::taubin_smooth(&mut mesh.positions, &mesh.indices, iterations, lambda, mu);
            mesh.normals = scan_geom::recompute_normals(&mesh.positions, &mesh.indices);
            mesh.revision += 1;
            events.push(BackendEvent::NodeUpdated(target));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Taubin smoothed mesh ({iterations} iters, λ={lambda:.2})"),
            );
        }
        MeshCmd::DecimateMesh { target, params } => {
            store.require_editable_result(target)?;
            let Some(mesh_arc) = store.meshes.get_mut(&target) else {
                return Err("Target node is not a mesh".into());
            };
            let mesh = Arc::make_mut(mesh_arc);
            let before = mesh.indices.len();
            let (new_v, new_i) =
                scan_geom::decimate_qem(&mesh.positions, &mesh.indices, params.keep_ratio);
            mesh.normals = scan_geom::recompute_normals(&new_v, &new_i);
            mesh.uvs = compute_planar_uvs(&new_v);
            mesh.positions = new_v;
            mesh.indices = new_i;
            mesh.colors_rgba.clear();
            mesh.deviation_mm = None;
            mesh.revision += 1;
            if let Some(n) = state.scene.iter_mut().find(|n| n.id == target) {
                n.vertex_count = mesh.positions.len();
                n.triangle_count = mesh.indices.len();
            }
            events.push(BackendEvent::NodeUpdated(target));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "QEM decimated mesh: {before} -> {} tris",
                    mesh.indices.len()
                ),
            );
        }
        MeshCmd::ComputeTexture { target } => {
            let Some(mesh_arc) = store.meshes.get_mut(&target) else {
                return Err("Target node is not a mesh".into());
            };
            let mesh = Arc::make_mut(mesh_arc);
            mesh.uvs = compute_planar_uvs(&mesh.positions);
            mesh.revision += 1;
            state.shading_mode = ShadingMode::Textured;
            events.push(BackendEvent::NodeUpdated(target));
            push_log(
                state,
                events,
                LogLevel::Info,
                "Computed UV coordinates on mesh",
            );
        }
    }
    Ok(())
}
