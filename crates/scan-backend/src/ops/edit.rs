//! Point cloud selection, marker deletion, floor removal (RANSAC & 3-point plane),
//! statistical outlier filtering, and isolated component cleanup.

use std::sync::Arc;

use scan_api::{AppStateSnapshot, BackendEvent, EditCmd, LogLevel};
use scan_slam::editing;

use super::{SceneStore, push_log, update_node_cloud_stats};

fn commit_filter<'a>(
    store: &'a mut SceneStore,
    state: &mut AppStateSnapshot,
    events: &mut Vec<BackendEvent>,
    target: scan_api::SceneNodeId,
    keep: &[usize],
    retain_selection: bool,
) -> &'a scan_api::PointCloudBuffer {
    let before = &store.clouds[&target];
    let mut result = super::cloud_subset(before, keep);
    if !retain_selection {
        result.selected = Vec::new();
    }
    if keep.len() != before.positions.len()
        && let Some(sources) = store.merged_sources.get_mut(&target)
    {
        *sources = Arc::new(super::sources::subset_bindings(
            sources,
            &before.positions,
            keep,
            &result.positions,
        ));
    }
    update_node_cloud_stats(state, target, &result);
    store.clouds.insert(target, Arc::new(result));
    events.push(BackendEvent::NodeUpdated(target));
    &store.clouds[&target]
}

pub(super) fn handle_point_edit_cmd(
    store: &mut SceneStore,
    state: &mut AppStateSnapshot,
    events: &mut Vec<BackendEvent>,
    cmd: EditCmd,
) -> Result<(), String> {
    match cmd {
        EditCmd::OnSelection {
            target, command, ..
        } => {
            let buf = store
                .clouds
                .get(&target)
                .ok_or("Target node is not a point cloud")?;
            let selected: Vec<usize> = (0..buf.positions.len())
                .filter(|&i| buf.selected.get(i).copied().unwrap_or(false))
                .collect();
            if selected.is_empty() {
                return Err("No points selected".into());
            }
            // Geometry kernels see only the ROI; quality needs no geometry copy.
            let pts = || {
                selected
                    .iter()
                    .map(|&i| buf.positions[i].map(f64::from))
                    .collect::<Vec<_>>()
            };
            let select_only = matches!(*command, EditCmd::PreviewCleanup { .. });
            let local_keep = match *command {
                EditCmd::RemoveOutliers { std_ratio, .. }
                | EditCmd::PreviewCleanup {
                    std_ratio: Some(std_ratio), min_island_ratio: None, min_quality: None, ..
                } => editing::remove_statistical_outliers(
                    &pts(),
                    16,
                    std_ratio.clamp(0.2, 10.0) as f64,
                ),
                EditCmd::RemoveIsolatedComponents { min_ratio, .. }
                | EditCmd::PreviewCleanup {
                    std_ratio: None, min_island_ratio: Some(min_ratio), min_quality: None, ..
                } => {
                    editing::remove_isolated_components(
                        &pts(),
                        4.0,
                        min_ratio.clamp(0.01, 0.9) as f64,
                    )
                }
                EditCmd::AutoRemoveFloor { distance_mm, .. } => {
                    let Some((_, keep)) =
                        editing::remove_dominant_plane(&pts(), distance_mm.max(0.2) as f64, 120)
                    else {
                        return Ok(());
                    };
                    keep
                }
                EditCmd::RemoveFloorPlane {
                    plane_normal,
                    plane_d,
                    distance_mm,
                    remove_below,
                    ..
                } => editing::remove_plane(
                    &pts(),
                    plane_normal.map(f64::from),
                    plane_d as f64,
                    distance_mm.max(0.1) as f64,
                    remove_below,
                ),
                EditCmd::RemoveLowQualityPoints { min_quality, .. }
                | EditCmd::PreviewCleanup {
                    std_ratio: None, min_island_ratio: None, min_quality: Some(min_quality), ..
                } => {
                    let quality = buf
                        .quality
                        .as_ref()
                        .filter(|q| q.len() == buf.positions.len())
                        .ok_or("Target cloud has no valid scan quality data")?;
                    selected
                        .iter()
                        .enumerate()
                        .filter_map(|(local, &i)| {
                            (quality[i] >= min_quality.clamp(0.0, 1.0)).then_some(local)
                        })
                        .collect()
                }
                _ => return Err("Unsupported selection filter".into()),
            };
            if select_only {
                // Narrow the existing selection to matches. Never touch geometry,
                // source bindings or undo history for a mask-only command.
                if !local_keep.is_empty() {
                    let buf = Arc::make_mut(store.clouds.get_mut(&target).unwrap());
                    for local in local_keep {
                        buf.selected[selected[local]] = false;
                    }
                    buf.revision += 1;
                    events.push(BackendEvent::NodeUpdated(target));
                }
                return Ok(());
            }
            if local_keep.len() == selected.len() {
                return Ok(());
            }
            let mut retain = vec![false; selected.len()];
            for i in local_keep {
                retain[i] = true;
            }
            let mut local = 0;
            let keep: Vec<usize> = (0..buf.positions.len())
                .filter(|&i| {
                    if local < selected.len() && selected[local] == i {
                        let keep = retain[local];
                        local += 1;
                        keep
                    } else {
                        true
                    }
                })
                .collect();
            commit_filter(store, state, events, target, &keep, true);
        }
        EditCmd::SelectPoints {
            target,
            indices,
            additive,
            deselect,
        } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let buf = Arc::make_mut(buf_arc);
            let n = buf.positions.len();
            if buf.selected.len() != n {
                buf.selected.resize(n, false);
            }
            if deselect {
                for idx in indices {
                    if let Some(slot) = buf.selected.get_mut(idx as usize) {
                        *slot = false;
                    }
                }
            } else {
                if !additive {
                    buf.selected.fill(false);
                }
                for idx in indices {
                    if let Some(slot) = buf.selected.get_mut(idx as usize) {
                        *slot = true;
                    }
                }
            }
            buf.revision += 1;
            events.push(BackendEvent::NodeUpdated(target));
        }
        EditCmd::InvertSelection { target } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let buf = Arc::make_mut(buf_arc);
            let n = buf.positions.len();
            if buf.selected.len() != n {
                buf.selected.resize(n, false);
            }
            for flag in &mut buf.selected {
                *flag = !*flag;
            }
            buf.revision += 1;
            let count = buf.selected.iter().filter(|&&b| b).count();
            events.push(BackendEvent::NodeUpdated(target));
            push_log(
                state,
                events,
                LogLevel::Info,
                format!("Inverted selection ({count} points selected)"),
            );
        }
        EditCmd::ClearSelection { target } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            if buf_arc.selected.iter().any(|&b| b) {
                let buf = Arc::make_mut(buf_arc);
                buf.selected.clear();
                buf.revision += 1;
                events.push(BackendEvent::NodeUpdated(target));
            }
        }
        EditCmd::DeleteSelectedPoints => {
            let Some(id) = state.active_node else {
                return Err("No active point cloud selected".into());
            };
            let Some(buf_arc) = store.clouds.get_mut(&id) else {
                return Err("Active node is not a point cloud".into());
            };
            let selected_count = buf_arc.selected.iter().filter(|&&b| b).count();
            if selected_count == 0 {
                return Err("No points selected — use Box, Lasso, or Brush first".into());
            }
            let keep: Vec<usize> = (0..buf_arc.positions.len())
                .filter(|&i| !buf_arc.selected.get(i).copied().unwrap_or(false))
                .collect();
            let buf = commit_filter(store, state, events, id, &keep, false);
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "Deleted {selected_count} selected points ({} remaining)",
                    buf.positions.len()
                ),
            );
        }
        EditCmd::AutoRemoveFloor {
            target,
            distance_mm,
        } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let pts64: Vec<[f64; 3]> = buf_arc
                .positions
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let before = pts64.len();
            if let Some((_plane, keep)) =
                editing::remove_dominant_plane(&pts64, distance_mm.max(0.2) as f64, 120)
            {
                if keep.len() == buf_arc.positions.len() && !buf_arc.selected.iter().any(|&s| s) {
                    return Ok(());
                }
                let buf = commit_filter(store, state, events, target, &keep, false);
                push_log(
                    state,
                    events,
                    LogLevel::Info,
                    format!(
                        "Floor cut ({distance_mm:.2} mm): removed {} pts ({} remaining)",
                        before.saturating_sub(buf.positions.len()),
                        buf.positions.len()
                    ),
                );
            } else {
                push_log(
                    state,
                    events,
                    LogLevel::Warn,
                    "No dominant floor plane found",
                );
            }
        }
        EditCmd::RemoveFloorPlane {
            target,
            plane_normal,
            plane_d,
            distance_mm,
            remove_below,
        } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let pts64: Vec<[f64; 3]> = buf_arc
                .positions
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let before = pts64.len();
            let n64 = [
                plane_normal[0] as f64,
                plane_normal[1] as f64,
                plane_normal[2] as f64,
            ];
            let keep = editing::remove_plane(
                &pts64,
                n64,
                plane_d as f64,
                distance_mm.max(0.1) as f64,
                remove_below,
            );
            if keep.len() == buf_arc.positions.len() && !buf_arc.selected.iter().any(|&s| s) {
                return Ok(());
            }
            let buf = commit_filter(store, state, events, target, &keep, false);
            let mode = if remove_below {
                "plane & below"
            } else {
                "plane band"
            };
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "3-point floor cut ({mode}, {distance_mm:.2} mm): removed {} pts ({} remaining)",
                    before.saturating_sub(buf.positions.len()),
                    buf.positions.len()
                ),
            );
        }
        EditCmd::DeleteMarkers { target, indices } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            if indices.is_empty() {
                return Ok(());
            }
            let buf = Arc::make_mut(buf_arc);
            let before = buf.markers.len();
            let mut idx_set = indices;
            idx_set.sort_unstable();
            idx_set.dedup();
            for &idx in idx_set.iter().rev() {
                if idx < buf.markers.len() {
                    buf.markers.remove(idx);
                }
            }
            let removed = before.saturating_sub(buf.markers.len());
            if removed > 0 {
                buf.revision += 1;
                if state.active_node == Some(target) {
                    state.markers = buf.markers.clone();
                    state.device.detected_markers = state.markers.len();
                }
                events.push(BackendEvent::NodeUpdated(target));
                push_log(
                    state,
                    events,
                    LogLevel::Info,
                    format!(
                        "Removed {removed} marker(s) ({} remaining)",
                        buf.markers.len()
                    ),
                );
            }
        }
        EditCmd::PreviewCleanup {
            target,
            std_ratio,
            min_island_ratio,
            min_quality,
        } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let n = buf_arc.positions.len();
            let mut to_remove = vec![false; n];
            if std_ratio.is_some() || min_island_ratio.is_some() {
                let pts64: Vec<[f64; 3]> = buf_arc
                    .positions
                    .iter()
                    .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                    .collect();
                if let Some(sr) = std_ratio {
                    let keep = editing::remove_statistical_outliers(
                        &pts64,
                        16,
                        sr.clamp(0.2, 10.0) as f64,
                    );
                    let mut kept = vec![false; n];
                    for idx in keep {
                        if let Some(slot) = kept.get_mut(idx) {
                            *slot = true;
                        }
                    }
                    for (r, &k) in to_remove.iter_mut().zip(&kept) {
                        if !k {
                            *r = true;
                        }
                    }
                }
                if let Some(mr) = min_island_ratio {
                    let keep = editing::remove_isolated_components(
                        &pts64,
                        4.0,
                        mr.clamp(0.01, 0.9) as f64,
                    );
                    let mut kept = vec![false; n];
                    for idx in keep {
                        if let Some(slot) = kept.get_mut(idx) {
                            *slot = true;
                        }
                    }
                    for (r, &k) in to_remove.iter_mut().zip(&kept) {
                        if !k {
                            *r = true;
                        }
                    }
                }
            }
            if let Some(mq) = min_quality
                && let Some(qual) = buf_arc.quality.as_ref()
                && qual.len() == n
            {
                let threshold = mq.clamp(0.0, 1.0);
                for (r, &q) in to_remove.iter_mut().zip(qual) {
                    if q < threshold {
                        *r = true;
                    }
                }
            }
            let buf = Arc::make_mut(buf_arc);
            buf.selected = to_remove;
            buf.revision += 1;
            events.push(BackendEvent::NodeUpdated(target));
        }
        EditCmd::RemoveOutliers { target, std_ratio } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let pts64: Vec<[f64; 3]> = buf_arc
                .positions
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let before = pts64.len();
            let keep =
                editing::remove_statistical_outliers(&pts64, 16, std_ratio.clamp(0.2, 10.0) as f64);
            if keep.len() == buf_arc.positions.len() && !buf_arc.selected.iter().any(|&s| s) {
                return Ok(());
            }
            let buf = commit_filter(store, state, events, target, &keep, false);
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "Removed {} statistical outliers ({} remaining)",
                    before.saturating_sub(buf.positions.len()),
                    buf.positions.len()
                ),
            );
        }
        EditCmd::RemoveIsolatedComponents { target, min_ratio } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let pts64: Vec<[f64; 3]> = buf_arc
                .positions
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let before = pts64.len();
            let keep =
                editing::remove_isolated_components(&pts64, 4.0, min_ratio.clamp(0.01, 0.9) as f64);
            if keep.len() == buf_arc.positions.len() && !buf_arc.selected.iter().any(|&s| s) {
                return Ok(());
            }
            let buf = commit_filter(store, state, events, target, &keep, false);
            push_log(
                state,
                events,
                LogLevel::Info,
                format!(
                    "Removed {} isolated points ({} remaining)",
                    before.saturating_sub(buf.positions.len()),
                    buf.positions.len()
                ),
            );
        }
        EditCmd::RemoveLowQualityPoints {
            target,
            min_quality,
        } => {
            let Some(buf_arc) = store.clouds.get_mut(&target) else {
                return Err("Target node is not a point cloud".into());
            };
            let Some(qual) = buf_arc.quality.as_ref() else {
                return Err("Target cloud has no scan quality data".into());
            };
            if qual.len() != buf_arc.positions.len() {
                return Err("Target cloud has mismatched scan quality data".into());
            }
            let threshold = min_quality.clamp(0.0, 1.0);
            let before = buf_arc.positions.len();
            let keep: Vec<usize> = qual
                .iter()
                .enumerate()
                .filter_map(|(i, &q)| (q >= threshold).then_some(i))
                .collect();
            let removed = before.saturating_sub(keep.len());
            if removed == 0 && !buf_arc.selected.iter().any(|&s| s) {
                push_log(
                    state,
                    events,
                    LogLevel::Info,
                    format!(
                        "No points below {:.0}% quality ({before} remaining)",
                        threshold * 100.0
                    ),
                );
            } else {
                let buf = commit_filter(store, state, events, target, &keep, false);
                push_log(
                    state,
                    events,
                    LogLevel::Info,
                    format!(
                        "Removed {removed} low-quality points (< {:.0}%, {} remaining)",
                        threshold * 100.0,
                        buf.positions.len()
                    ),
                );
            }
        }
        EditCmd::AlignToCoordSystem { .. }
        | EditCmd::AlignScans { .. }
        | EditCmd::AlignPairByPoints { .. }
        | EditCmd::MergeScans { .. } => unreachable!("routed to align module"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use scan_api::{PointCloudBuffer, SceneNode, SceneNodeId, SceneNodeKind};

    #[test]
    fn roi_quality_preserves_unselected_and_noop_identity() {
        let id = SceneNodeId(1);
        let mut store = SceneStore::default();
        let mut state = AppStateSnapshot::default();
        let mut events = Vec::new();
        let original = Arc::new(PointCloudBuffer {
            positions: vec![[0.; 3], [1.; 3], [2.; 3]],
            normals: vec![[0., 0., 1.]; 3],
            colors_rgba: vec![[1, 2, 3, 4], [5, 6, 7, 8], [9, 10, 11, 12]],
            quality: Some(vec![0.1, 0.1, 0.9]),
            selected: vec![false, true, true],
            revision: 7,
            ..Default::default()
        });
        store.clouds.insert(id, original.clone());
        let command = |threshold| EditCmd::OnSelection {
            target: id,
            epoch: 0,
            revision: 7,
            command: Box::new(EditCmd::RemoveLowQualityPoints {
                target: id,
                min_quality: threshold,
            }),
        };
        handle_point_edit_cmd(&mut store, &mut state, &mut events, command(0.0)).unwrap();
        assert!(Arc::ptr_eq(&original, &store.clouds[&id]));
        assert!(events.is_empty());
        handle_point_edit_cmd(&mut store, &mut state, &mut events, command(0.5)).unwrap();
        let result = &store.clouds[&id];
        assert_eq!(result.positions, vec![[0.; 3], [2.; 3]]);
        assert_eq!(result.colors_rgba, vec![[1, 2, 3, 4], [9, 10, 11, 12]]);
        assert_eq!(result.quality, Some(vec![0.1, 0.9]));
        assert_eq!(result.selected, vec![false, true]);
        assert_eq!(result.revision, 8);
        assert_eq!(original.positions.len(), 3);
    }

    #[test]
    fn roi_geometry_filters_match_subset_kernels_and_preserve_exterior_bits() {
        let id = SceneNodeId(1);
        let points: Vec<[f64; 3]> = (0..100)
            .map(|i| [(i % 10) as f64, (i / 10) as f64, 0.])
            .chain([[300., 200., 100.]])
            .collect();
        let commands = [
            EditCmd::RemoveOutliers {
                target: id,
                std_ratio: 1.0,
            },
            EditCmd::RemoveIsolatedComponents {
                target: id,
                min_ratio: 0.1,
            },
            EditCmd::AutoRemoveFloor {
                target: id,
                distance_mm: 0.2,
            },
            EditCmd::RemoveFloorPlane {
                target: id,
                plane_normal: [0., 0., 1.],
                plane_d: 0.,
                distance_mm: 0.2,
                remove_below: false,
            },
        ];
        for command in commands {
            let expected = match command {
                EditCmd::RemoveOutliers { .. } => {
                    editing::remove_statistical_outliers(&points, 16, 1.)
                }
                EditCmd::RemoveIsolatedComponents { .. } => {
                    editing::remove_isolated_components(&points, 4., 0.1f32 as f64)
                }
                EditCmd::AutoRemoveFloor { .. } => {
                    editing::remove_dominant_plane(&points, 0.2f32 as f64, 120)
                        .unwrap()
                        .1
                }
                _ => editing::remove_plane(&points, [0., 0., 1.], 0., 0.2f32 as f64, false),
            };
            assert!(expected.len() < points.len());
            let exterior = [-0.0, f32::from_bits(0x7fc00123), 0.];
            let mut positions = vec![exterior];
            positions.extend(points.iter().map(|p| p.map(|x| x as f32)));
            let n = positions.len();
            let mut selected = vec![true; n];
            selected[0] = false;
            let original = Arc::new(PointCloudBuffer {
                positions,
                selected,
                colors_rgba: vec![[11, 22, 33, 44]; n],
                normals: vec![[0., 0., 1.]; n],
                quality: Some(vec![0.31; n]),
                deviation_mm: Some(vec![-0.0; n]),
                revision: 3,
                ..Default::default()
            });
            let mut store = SceneStore::default();
            store.clouds.insert(id, original.clone());
            let mut state = AppStateSnapshot::default();
            let mut events = Vec::new();
            if matches!(command, EditCmd::RemoveOutliers { .. } | EditCmd::RemoveIsolatedComponents { .. }) {
                let outliers = matches!(command, EditCmd::RemoveOutliers { .. });
                let preview = EditCmd::PreviewCleanup {
                    target: id,
                    std_ratio: outliers.then_some(1.),
                    min_island_ratio: (!outliers).then_some(0.1),
                    min_quality: None,
                };
                handle_point_edit_cmd(&mut store, &mut state, &mut events, EditCmd::OnSelection {
                    target: id, epoch: 0, revision: 3, command: Box::new(preview),
                }).unwrap();
                let matches = &store.clouds[&id];
                assert_eq!(matches.positions.len(), n);
                assert!(!matches.selected[0]);
                for i in 0..points.len() {
                    assert_eq!(matches.selected[i + 1], !expected.contains(&i));
                }
                store.clouds.insert(id, original.clone());
                events.clear();
            }
            handle_point_edit_cmd(
                &mut store,
                &mut state,
                &mut events,
                EditCmd::OnSelection {
                    target: id,
                    epoch: 0,
                    revision: 3,
                    command: Box::new(command),
                },
            )
            .unwrap();
            let result = &store.clouds[&id];
            assert_eq!(
                result.positions[0].map(f32::to_bits),
                exterior.map(f32::to_bits)
            );
            assert_eq!(result.colors_rgba[0], original.colors_rgba[0]);
            assert_eq!(
                result.deviation_mm.as_ref().unwrap()[0].to_bits(),
                (-0.0f32).to_bits()
            );
            assert!(!result.selected[0]);
            assert_eq!(result.positions.len(), expected.len() + 1);
            for (p, i) in result.positions[1..].iter().zip(expected) {
                assert_eq!(*p, original.positions[i + 1]);
            }
        }
    }

    #[test]
    fn roi_small_selection_noops_do_not_publish_or_clone() {
        let id = SceneNodeId(1);
        for command in [
            EditCmd::RemoveOutliers {
                target: id,
                std_ratio: 1.0,
            },
            EditCmd::RemoveIsolatedComponents {
                target: id,
                min_ratio: 0.1,
            },
            EditCmd::AutoRemoveFloor {
                target: id,
                distance_mm: 0.2,
            },
            EditCmd::RemoveFloorPlane {
                target: id,
                plane_normal: [0., 0., 1.],
                plane_d: -100.,
                distance_mm: 0.2,
                remove_below: false,
            },
        ] {
            let original = Arc::new(PointCloudBuffer {
                positions: vec![[0.; 3], [1.; 3]],
                selected: vec![true, false],
                revision: 5,
                ..Default::default()
            });
            let mut store = SceneStore::default();
            store.clouds.insert(id, original.clone());
            let mut state = AppStateSnapshot::default();
            let mut events = Vec::new();
            handle_point_edit_cmd(
                &mut store,
                &mut state,
                &mut events,
                EditCmd::OnSelection {
                    target: id,
                    epoch: 0,
                    revision: 5,
                    command: Box::new(command),
                },
            )
            .unwrap();
            assert!(Arc::ptr_eq(&original, &store.clouds[&id]));
            assert!(events.is_empty());
        }
    }

    #[test]
    fn roi_global_apply_clears_stale_preview_in_same_job() {
        let id = SceneNodeId(1);
        let mut store = SceneStore::default();
        store.clouds.insert(
            id,
            Arc::new(PointCloudBuffer {
                positions: vec![[0.; 3]; 3],
                quality: Some(vec![0.9; 3]),
                selected: vec![true, false, false],
                revision: 1,
                ..Default::default()
            }),
        );
        let mut state = AppStateSnapshot::default();
        let mut events = Vec::new();
        handle_point_edit_cmd(
            &mut store,
            &mut state,
            &mut events,
            EditCmd::RemoveLowQualityPoints {
                target: id,
                min_quality: 0.1,
            },
        )
        .unwrap();
        assert!(!store.clouds[&id].selected.iter().any(|&s| s));
        assert_eq!(store.clouds[&id].positions.len(), 3);
    }

    #[test]
    fn remove_low_quality_points_filters_cloud_and_preserves_quality() {
        let mut store = SceneStore::default();
        let mut state = AppStateSnapshot::default();
        let mut events = Vec::new();
        let id = SceneNodeId(1);
        state.scene.push(SceneNode {
            id,
            name: "Scan 1".into(),
            kind: SceneNodeKind::PointCloud,
            visible: true,
            locked: false,
            vertex_count: 3,
            triangle_count: 0,
            bounds_mm: [[0.0; 3], [2.0, 0.0, 0.0]],
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        });
        state.active_node = Some(id);
        store.clouds.insert(
            id,
            Arc::new(PointCloudBuffer {
                positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3],
                colors_rgba: vec![[255, 255, 255, 255]; 3],
                quality: Some(vec![0.09, 0.35, 0.85]),
                ..Default::default()
            }),
        );

        handle_point_edit_cmd(
            &mut store,
            &mut state,
            &mut events,
            EditCmd::RemoveLowQualityPoints {
                target: id,
                min_quality: 0.20,
            },
        )
        .expect("remove low quality points");

        let buf = store.clouds.get(&id).unwrap();
        assert_eq!(buf.positions.len(), 2);
        assert_eq!(buf.positions[0], [1.0, 0.0, 0.0]);
        assert_eq!(buf.positions[1], [2.0, 0.0, 0.0]);
        assert_eq!(buf.quality.as_deref(), Some(&[0.35, 0.85][..]));
        assert_eq!(state.scene[0].vertex_count, 2);
    }
}
