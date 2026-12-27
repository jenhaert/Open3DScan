use super::*;
use scan_api::{AppStateSnapshot, FusionAction, FusionRecipe, SceneNodeId};

#[derive(Default)]
pub(super) struct Editor {
    target: Option<(u64, SceneNodeId)>,
    recipe: FusionRecipe,
    original: bool,
}

impl Editor {
    fn current<'a>(&self, snap: &'a AppStateSnapshot) -> Option<&'a scan_api::FusionPreview> {
        let node = source_cloud(snap)?;
        snap.fusion_preview.as_ref().filter(|p| {
            p.source == node.id
                && node.visible
                && !node.locked
                && p.project_epoch == snap.project_epoch
                && p.recipe == self.recipe
                && self.target == Some((p.project_epoch, p.source))
                && !matches!(
                    snap.device.session_state,
                    scan_api::ScanSessionState::Scanning | scan_api::ScanSessionState::Paused
                )
        })
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut PanelCtx<'_>,
        node: &scan_api::SceneNode,
    ) {
        let source = node.id;
        let project_epoch = ctx.snap.project_epoch;
        if self.target != Some((project_epoch, source)) {
            *self = Self {
                target: Some((project_epoch, source)),
                ..Default::default()
            };
        }
        let ready = node.visible
            && !node.locked
            && ctx.selected_points == 0
            && !matches!(
                ctx.snap.device.session_state,
                scan_api::ScanSessionState::Scanning | scan_api::ScanSessionState::Paused
            );
        card(ui, |ui| {
            section_title(ui, "Fusionsmodell glätten");
            ui.small("Für gespeicherte Original-Fusionsvolumen. Wirkt vor der Vernetzung. Das Original bleibt erhalten.");
            for (label, value) in [
                ("Flächenglättung", &mut self.recipe.flat),
                ("Rundungsglättung", &mut self.recipe.round),
                ("Kantenschutz", &mut self.recipe.edge),
                ("Detailerhalt", &mut self.recipe.detail),
                ("Messpunktbindung", &mut self.recipe.anchor),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().slider_width = 86.;
                    ui.add(egui::Slider::new(value, 0.0..=1.).fixed_decimals(2));
                    ui.label(label);
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::DragValue::new(&mut self.recipe.limit_mm)
                        .speed(0.001)
                        .range(0.001..=1.)
                        .fixed_decimals(3),
                );
                ui.label("Max. Verschiebung (mm)");
            });
            ui.small("Bindung nutzt Gewicht, Beobachtungen und Streuung der Fusion. Die Grenze gilt für diesen Glättungsschritt, nicht für das spätere Netz.");
            if !ready {
                ui.colored_label(
                    STATUS_YELLOW,
                    "Scan beenden, Wolke einblenden und Punktauswahl aufheben.",
                );
            }
            let recipe = self.recipe;
            let command = |action| {
                UiCommand::Mesh(MeshCmd::SmoothFusion {
                    source,
                    project_epoch,
                    recipe,
                    action,
                })
            };
            if primary_button(ui, "Glättung vorschauen", ready).clicked() {
                self.original = false;
                ctx.commands.push(command(FusionAction::Preview));
            }
            let preview = self.current(ctx.snap);
            if let Some(p) = preview {
                ui.label(format!(
                    "{} von {} Punkten gestützt · {} Voxel geändert",
                    format_count(p.supported),
                    format_count(p.cloud.positions.len()),
                    format_count(p.changed_voxels)
                ));
                ui.label(format!("Verschiebung · RMS {:.5} mm", p.rms_mm));
                ui.small(format!(
                    "Blau: 0 · Rot: {:.5} mm (Maximum) · Grau: ohne Stütze",
                    p.peak_mm
                ));
                ui.checkbox(&mut self.original, "Original zum Vergleich zeigen");
            } else if ctx
                .snap
                .fusion_preview
                .as_ref()
                .is_some_and(|p| p.source == source)
            {
                ui.colored_label(
                    STATUS_YELLOW,
                    "Vorschau nicht aktuell. Bitte neu berechnen.",
                );
            }
            if secondary_button(
                ui,
                "Als Fusionskopie übernehmen",
                ready && preview.is_some(),
            )
            .clicked()
                && let Some(p) = preview
            {
                ctx.commands
                    .push(command(FusionAction::Apply(p.cloud.revision)));
            }
            if ctx
                .snap
                .fusion_preview
                .as_ref()
                .is_some_and(|p| p.source == source)
                && ui.button("Vorschau verwerfen").clicked()
            {
                ctx.commands.push(command(FusionAction::Discard));
            }
        });
    }
}

impl MeshPanel {
    pub(crate) fn show_fusion(&self, snap: &mut AppStateSnapshot) -> bool {
        if self.fusion.original {
            return false;
        }
        let Some(p) = self.fusion.current(snap) else {
            return false;
        };
        // Reuse the display-only point buffer. Never substitute the edit/save source.
        snap.timeline_preview = Some((p.source, p.cloud.clone()));
        true
    }
}
