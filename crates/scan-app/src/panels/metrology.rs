//! Metrology & Reverse-Engineering inspector.

use std::path::PathBuf;

use scan_api::{MetrologyCmd, PrimitiveKind, UiCommand};

use super::PanelCtx;
use crate::interaction::SinglePickMode;
use crate::ui_kit::{
    card, collapsible_card, labeled_slider, primary_button, secondary_button, section_title,
    segmented_pills, target_badge,
};

pub struct MetrologyPanel {
    primitive_kind: PrimitiveKind,
    slice_axis: usize,
    slice_offset_mm: f32,
    step_path: String,
}

impl Default for MetrologyPanel {
    fn default() -> Self {
        Self {
            primitive_kind: PrimitiveKind::Sphere,
            slice_axis: 1,
            slice_offset_mm: 20.0,
            step_path: "reference.step".into(),
        }
    }
}

fn held_radius(fixed: bool, diameter: f32) -> Option<f32> {
    fixed.then_some(diameter * 0.5)
}

#[test]
fn diameter_control_converts_once_and_can_be_disabled() {
    assert_eq!(held_radius(true, 10.0), Some(5.0));
    assert_eq!(held_radius(false, 10.0), None);
    assert_eq!(
        crate::interaction::MetrologyPickParams::default().sigma_factor,
        0.0
    );
}

impl MetrologyPanel {
    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        let active_node = ctx
            .snap
            .active_node
            .and_then(|id| ctx.snap.scene.iter().find(|n| n.id == id));
        let active = active_node.map(|n| n.id);

        target_badge(ui, "Active Target", active_node.map(|n| n.name.as_str()));
        ui.add_space(8.0);

        // Card 0: Gauß cylinder measurement from a click (AP 1b first slice).
        card(ui, |ui| {
            section_title(ui, "Zylindermessung (Gauß)");
            ui.add_space(3.0);
            let picking = ctx.interaction.single_pick_mode == SinglePickMode::MetrologyCyl;
            let label = if picking {
                "Wandpunkt anklicken…"
            } else {
                "Zylinder aus Klick messen"
            };
            if primary_button(ui, label, active.is_some()).clicked()
                && let Some(_target) = active
            {
                ctx.interaction.single_pick_mode = if picking {
                    SinglePickMode::None
                } else {
                    SinglePickMode::MetrologyCyl
                };
            }
            ui.add_space(4.0);
            // Fit parameters sent with the next seed click.
            let params = &mut ctx.interaction.metrology_pick_params;
            labeled_slider(
                ui,
                "Sigma-Faktor",
                &mut params.sigma_factor,
                0.0..=6.0,
                |v| {
                    if v <= 0.0 {
                        "alle Punkte".into()
                    } else {
                        format!("{v:.1} σ")
                    }
                },
            );
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let mut fixed = params.held_radius_mm.is_some();
                ui.checkbox(&mut fixed, "Fester Ø (Nennmaß)");
                let mut diameter = 2.0 * params.held_radius_mm.unwrap_or(5.0);
                if fixed {
                    ui.add(
                        egui::DragValue::new(&mut diameter)
                            .speed(0.01)
                            .range(0.1..=500.0)
                            .suffix(" mm Ø"),
                    );
                }
                params.held_radius_mm = held_radius(fixed, diameter);
            });
            ui.horizontal(|ui| {
                let mut windowed = params.window_inset_mm.is_some();
                ui.checkbox(&mut windowed, "Auswertefenster axial");
                if windowed {
                    let w = params.window_inset_mm.get_or_insert([0.5, 0.5]);
                    ui.add(
                        egui::DragValue::new(&mut w[0])
                            .speed(0.05)
                            .range(0.0..=50.0)
                            .suffix(" mm ↧"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut w[1])
                            .speed(0.05)
                            .range(0.0..=50.0)
                            .suffix(" mm ↥"),
                    );
                } else {
                    params.window_inset_mm = None;
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Klick auf die Bohrungswand: Regionserweiterung, freier Gauß-Fit, \
                     Residuenkarte. Kein Glätten; Fit auf unveränderter Messbasis. \
                     Nennmaß hält den Ø fest — freier Fit und Ist-Messwert bleiben getrennt.",
                )
                .weak()
                .size(10.0),
            );
        });

        ui.add_space(8.0);

        // Card 0b: latest cylinder measurement reports of the active node.
        let reports: Vec<_> = ctx
            .snap
            .cylinder_measurements
            .iter()
            .enumerate()
            .filter(|(_, r)| Some(r.node) == active)
            .collect();
        if !reports.is_empty() {
            card(ui, |ui| {
                section_title(ui, "Messberichte (Zylinder)");
                ui.add_space(3.0);
                for (report_index, r) in reports.into_iter().rev() {
                    ui.separator();
                    let p = &mut ctx.interaction.metrology_pick_params;
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Rezept laden").clicked() {
                            p.sigma_factor = r.sigma_factor;
                            p.window_inset_mm = r.window_inset_mm;
                            p.held_radius_mm = r.held_radius_mm.map(|v| v as f32);
                        }
                        if ui.button("Region mit obigen Werten neu messen").clicked() {
                            ctx.commands
                                .push(UiCommand::Metrology(MetrologyCmd::RefitCylinder {
                                    report_index,
                                    project_epoch: ctx.snap.project_epoch,
                                    sigma_factor: p.sigma_factor,
                                    held_radius_mm: p.held_radius_mm,
                                    window_inset_mm: p.window_inset_mm,
                                }));
                        }
                    });
                    ui.label(format!(
                        "{} · {}",
                        if r.held_radius_mm.is_some() {
                            "Konstruktion · Ø fest"
                        } else {
                            "Freier Ø"
                        },
                        if r.sigma_factor > 0.0 {
                            format!("Ausschluss {:.2} σ", r.sigma_factor)
                        } else {
                            "ohne σ-Ausschluss".into()
                        }
                    ));
                    let mono = |s: String| egui::RichText::new(s).monospace().size(10.2).weak();
                    ui.label(mono(format!(
                        "Ø{:.4} mm · Stützlänge {:.2} mm · RMS {:.4} mm · Spanne {:.3} mm",
                        2.0 * r.radius_mm,
                        r.support_mm,
                        r.sigma_mm,
                        r.span_mm
                    )));
                    ui.label(mono(format!(
                        "resid {:+.3} .. {:+.3} mm · Bogen {:.0}° · Punkte {}/{} ({} ausgeschlossen)",
                        r.residual_min_mm,
                        r.residual_max_mm,
                        r.coverage_deg,
                        r.used_points,
                        r.region_points,
                        r.excluded_points,
                    )));
                    let axis = r.axis;
                    ui.label(mono(format!(
                        "Achse ({:.4}, {:.4}, {:.4}) · Rev {}{}{}",
                        axis[0],
                        axis[1],
                        axis[2],
                        r.source_revision,
                        if r.window_applied {
                            " · Fenster aktiv"
                        } else {
                            ""
                        },
                        if r.refine_converged {
                            ""
                        } else {
                            " · Konvergenz unvollständig"
                        },
                    )));
                    let radial = if r.held_radius_mm.is_some() {
                        "Radius vorgegeben".to_owned()
                    } else {
                        format!("Radius {:.4} mm", r.radius_uncertainty_mm)
                    };
                    ui.label(mono(format!(
                        "Modell-1σ: Achse {:.3}° · {} · Kond {:.1e}{}",
                        r.axis_uncertainty_deg,
                        radial,
                        r.fit_condition,
                        if r.poorly_determined {
                            " · SCHLECHT BESTIMMT"
                        } else {
                            ""
                        },
                    )));
                    if let (Some(h), Some(free)) = (r.held_radius_mm, r.free_radius_mm) {
                        ui.label(mono(format!(
                            "gehalten Ø{:.3} mm · freier Fit Ø{:.3} mm ({:+.3} mm)",
                            2.0 * h,
                            2.0 * free,
                            2.0 * (h - free),
                        )));
                    }
                    ui.add_space(3.0);
                }
                ui.label(
                    egui::RichText::new(
                        "Spannweite ist kein Minimumzonen-Nachweis; σ ist keine \
                         Durchmesserunsicherheit; ein Gauß-Durchmesser ist kein \
                         Passdurchmesser.",
                    )
                    .weak()
                    .size(9.5),
                );
            });
            ui.add_space(8.0);
        }

        // Card 1: Primitive Fitting
        card(ui, |ui| {
            section_title(ui, "Primitive Fitting");
            ui.add_space(3.0);
            let kinds = [
                (PrimitiveKind::Plane, "Plane"),
                (PrimitiveKind::Sphere, "Sphere"),
                (PrimitiveKind::Cylinder, "Cyl"),
                (PrimitiveKind::Cone, "Cone"),
            ];
            if let Some(k) = segmented_pills(ui, self.primitive_kind, &kinds) {
                self.primitive_kind = k;
            }
            ui.add_space(6.0);
            if primary_button(ui, "Fit Primitive", active.is_some()).clicked()
                && let Some(target) = active
            {
                ctx.commands
                    .push(UiCommand::Metrology(MetrologyCmd::FitPrimitive {
                        target,
                        kind: self.primitive_kind,
                    }));
            }
        });

        ui.add_space(8.0);

        // Card 2: Datum & Deviation
        card(ui, |ui| {
            section_title(ui, "Datum & Deviation");
            ui.add_space(3.0);
            if secondary_button(ui, "3-2-1 Datum Align", active.is_some()).clicked()
                && let Some(target) = active
            {
                ctx.commands
                    .push(UiCommand::Metrology(MetrologyCmd::DatumAlign321 { target }));
            }
            ui.add_space(4.0);
            if secondary_button(ui, "Compute Deviation Heatmap", active.is_some()).clicked()
                && let Some(scan) = active
            {
                ctx.commands
                    .push(UiCommand::Metrology(MetrologyCmd::ComputeDeviationMap {
                        scan,
                        reference: scan,
                    }));
            }
        });

        ui.add_space(8.0);

        // Card 3: 2D Cross-Section Slice
        card(ui, |ui| {
            section_title(ui, "2D Cross-Section Slice");
            ui.add_space(3.0);
            let axes = [(0usize, "X Plane"), (1, "Y Plane"), (2, "Z Plane")];
            if let Some(a) = segmented_pills(ui, self.slice_axis, &axes) {
                self.slice_axis = a;
            }
            ui.add_space(4.0);
            labeled_slider(
                ui,
                "Plane Offset",
                &mut self.slice_offset_mm,
                -200.0..=200.0,
                |v| format!("{v:.1} mm"),
            );
            ui.add_space(4.0);
            if secondary_button(ui, "Slice Cross-Section", active.is_some()).clicked()
                && let Some(target) = active
            {
                let plane_normal = match self.slice_axis {
                    0 => [1.0, 0.0, 0.0],
                    1 => [0.0, 1.0, 0.0],
                    _ => [0.0, 0.0, 1.0],
                };
                ctx.commands
                    .push(UiCommand::Metrology(MetrologyCmd::SliceCrossSection {
                        target,
                        plane_normal,
                        offset_mm: self.slice_offset_mm,
                    }));
            }
        });

        ui.add_space(8.0);

        // Card 4: Collapsible CAD Reference Import
        collapsible_card(
            ui,
            "metrology_cad_step",
            "CAD Reference (STEP)",
            true,
            |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.step_path)
                            .desired_width(ui.available_width() - 68.0),
                    );
                    if ui.button("Import").clicked() {
                        ctx.commands
                            .push(UiCommand::Metrology(MetrologyCmd::ImportCadStep(
                                PathBuf::from(&self.step_path),
                            )));
                    }
                });
            },
        );
    }
}
