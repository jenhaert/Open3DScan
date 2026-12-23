use egui::{CollapsingHeader, Ui};
use scan_api::{AppStateSnapshot, ArchivedVariantSelection, SceneCmd, SceneNode, SceneNodeId, SceneNodeKind, UiCommand};

fn source_button(ui: &mut Ui, snap: &AppStateSnapshot, id: SceneNodeId, commands: &mut Vec<UiCommand>) {
    let Some(node) = snap.scene.iter().find(|n| n.id == id) else {
        ui.small("Quelle nicht verfügbar");
        return;
    };
    if ui.small_button("Quelle anzeigen").clicked() {
        if !node.visible {
            commands.push(UiCommand::Scene(SceneCmd::SetNodeVisible(id, true)));
        }
        commands.push(UiCommand::Scene(SceneCmd::SelectNode(Some(id))));
    }
}

/// The right tree contains geometry features only, never scene or processing history.
pub(crate) fn feature_tree(ui: &mut Ui, snap: &AppStateSnapshot, commands: &mut Vec<UiCommand>) {
    ui.push_id(("features", snap.project_epoch), |ui| {
        CollapsingHeader::new("Projektbaum · Features").default_open(true).show(ui, |ui| {
            let count = |plane| snap.feature_maps.iter().flat_map(|m| &m.regions)
                .filter(|r| matches!(r.shape,scan_api::FeatureShape::Plane {..}) == plane).count();
            let planes = snap.datums.len()+count(true);
            let cylinders = snap.cylinder_measurements.len()+count(false);
            CollapsingHeader::new(format!("Ebenen ({planes})"))
                .id_salt("planes").default_open(true).show(ui, |ui| {
                if planes == 0 { ui.small("Keine Bezugsebenen"); }
                detected(ui,snap,commands,true);
                for d in &snap.datums {
                    CollapsingHeader::new(&d.name).id_salt(d.id.0).show(ui, |ui| {
                        let [x,y,z] = d.point;
                        ui.label(format!("Punkt · {x:.3} / {y:.3} / {z:.3} mm"));
                        let [x,y,z] = d.normal;
                        ui.label(format!("Normale · {x:.3} / {y:.3} / {z:.3}"));
                        source_button(ui, snap, d.node, commands);
                    });
                }
            });
            CollapsingHeader::new(format!("Bohrungen / Zylinder ({cylinders})"))
                .id_salt("walls").default_open(true).show(ui, |ui| {
                if cylinders == 0 { ui.small("Keine Zylindermessungen"); }
                detected(ui,snap,commands,false);
                for (i,m) in snap.cylinder_measurements.iter().enumerate() {
                    let diameter = 2. * m.free_radius_mm.unwrap_or(m.radius_mm);
                    let label = if m.needs_recompute { format!("Zylinder {} · neu messen", i+1) }
                        else { format!("Zylinder {} · Ø {diameter:.4} mm", i+1) };
                    CollapsingHeader::new(label).id_salt(i).show(ui, |ui| {
                        if m.poorly_determined || !m.refine_converged { ui.label("Unsicherer Fit"); }
                        if let Some(radius) = m.held_radius_mm { ui.label(format!("Vorgabe Ø {:.4} mm", 2.*radius)); }
                        ui.label(format!("Messbereich {:.3} mm · {:.1}°", m.support_mm, m.coverage_deg));
                        ui.label(format!("{} Messpunkte · σ {:.4} mm", m.used_points, m.sigma_mm));
                        let [x,y,z] = m.axis;
                        ui.label(format!("Achse · {x:.3} / {y:.3} / {z:.3}"));
                        source_button(ui, snap, m.node, commands);
                    });
                }
            });
            if snap.scene.iter().any(|n| n.kind == SceneNodeKind::FittedPrimitive) {
                CollapsingHeader::new("Weitere Formelemente").default_open(true).show(ui, |ui| {
                    for n in snap.scene.iter().filter(|n| n.kind == SceneNodeKind::FittedPrimitive) {
                        CollapsingHeader::new(&n.name).id_salt(n.id.0).show(ui, |ui| source_button(ui, snap, n.id, commands));
                    }
                });
            }
        });
    });
}

fn detected(ui: &mut Ui, snap: &AppStateSnapshot, commands: &mut Vec<UiCommand>, planes: bool) {
    use scan_api::FeatureShape;
    for map in &snap.feature_maps {
        for (i,f) in map.regions.iter().enumerate() {
            let (name,axis) = match f.shape {
                FeatureShape::Plane {normal,..} if planes => ("Ebene".to_string(),normal),
                FeatureShape::Cylinder {axis,radius,..} if !planes => (format!("Zylinder Ø {:.3} mm",2.*radius),axis),
                _ => continue,
            };
            CollapsingHeader::new(format!("Auto {}:{} · {name}",map.source.0,i+1))
                .id_salt(("auto",map.source.0,i)).show(ui,|ui| {
                    ui.label(format!("{} Punkte · RMS {:.4} mm",f.count,f.rms_mm));
                    ui.label(format!("Richtung {:.3} / {:.3} / {:.3}",axis[0],axis[1],axis[2]));
                    source_button(ui,snap,map.source,commands);
                });
        }
    }
}

/// Only show settings bound to this exact mesh; never substitute current slider values.
pub(super) fn node_details(ui: &mut Ui, snap: &AppStateSnapshot, n: &SceneNode, commands: &mut Vec<UiCommand>) {
    if n.kind == SceneNodeKind::Mesh {
        if let Some(binding) = snap.feature_meshes.iter().find(|h| h.result == n.id) {
            let r = binding.recipe;
            ui.collapsing("Feature-Filter", |ui| {
                ui.label(format!("Ebenen {:.0} % · Zylinder {:.0} %", r.plane_strength*100.,r.cylinder_strength*100.));
                ui.label(format!("Limit {:.3} mm · {} deaktiviert",r.limit_mm,r.disabled.count_ones()));
            });
        }
        if let Some(h) = snap.precision_history.iter().find(|h| h.result == Some(n.id)) {
            let r = h.recipe;
            ui.collapsing("Präzisionsfilter", |ui| {
                ui.label(format!("Glättung {:.0} % · Limit {:.3} mm", 100.*r.strength, r.limit_mm));
                ui.label(format!("Randabstand {:.3} / {:.3} mm", r.inset[0], r.inset[1]));
                ui.label(if r.sigma == 0. { "Ausreißer · Auto".into() } else { format!("Ausreißer · {:.2} σ", r.sigma) });
            });
        }
        if let Some(report) = snap.mesh_report.as_ref().filter(|_| snap.mesh_report_node == Some(n.id)) {
            ui.collapsing("Vernetzungsfilter", |ui| {
                ui.label(format!("{:?} · {:.3} mm", report.method, report.voxel_mm));
                if let Some(r) = &report.effective_recipe {
                    ui.collapsing("Glättung", |ui| {
                        ui.label(format!("Eben: {} · Rund: {} Durchgänge", r.smooth_iterations_flat, r.smooth_iterations_round));
                        ui.label(format!("λ {:.3} · Rundung {:.3}", r.smooth_lambda, r.round_strength));
                    });
                    ui.collapsing("Kantenschutz", |ui| {
                        ui.label(format!("{:.1}° · {} Schärfungen", r.edge_angle_deg, r.sharpen_iterations));
                        ui.label(format!("Max. Korrektur {:.3} mm", r.sharpen_max_snap_mm));
                    });
                    ui.collapsing("Bereinigung und Reduktion", |ui| {
                        ui.label(format!("{} Spitzen entfernt · {} Löcher geschlossen", report.spikes_suppressed, report.holes_filled));
                        ui.label(format!("Beibehaltungsziel {:.1} %", r.decimate_keep_ratio*100.));
                    });
                } else { ui.small("Keine Filterparameter gespeichert"); }
            });
        } else if let Some(v) = snap.archived_variants.iter().find(|v| v.result_node == n.id) {
            if ui.small_button("Vernetzungsfilter laden").clicked() {
                commands.push(UiCommand::Scene(SceneCmd::SelectArchivedVariant(ArchivedVariantSelection {
                    project_epoch: snap.project_epoch, result_node: n.id, iteration_id: v.iteration_id,
                })));
            }
        } else if !snap.precision_history.iter().any(|h| h.result == Some(n.id)) && !snap.feature_meshes.iter().any(|h| h.result == n.id) {
            ui.small("Kein Filterbericht verfügbar");
        }
    }
    ui.collapsing("Geometrie", |ui| {
        let [a,b] = n.bounds_mm;
        ui.label(format!("{:.2} × {:.2} × {:.2} mm", b[0]-a[0], b[1]-a[1], b[2]-a[2]));
        ui.label(format!("{} Punkte · {} Dreiecke", n.vertex_count, n.triangle_count));
    });
}
