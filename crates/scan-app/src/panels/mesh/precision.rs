use super::{PanelCtx, primary_button, source_cloud};
use crate::interaction::SinglePickMode;
use scan_api::{MeshCmd, PrecisionAction, PrecisionRecipe, SceneCmd, UiCommand};

#[derive(Default)]
pub(super) struct Editor {
    auto: super::features::AutoEditor,
    pub open: bool,
    epoch: Option<u64>,
    seen: usize,
    draft: Option<PrecisionRecipe>,
    requested: Option<PrecisionRecipe>,
    original: bool,
    changed_at: f64,
}

impl Editor {
    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>, limit: Option<f32>) {
        let snap = ctx.snap;
        let epoch = snap.project_epoch;
        let reports = &snap.cylinder_measurements;
        ctx.interaction.precision_overlay = None;
        ctx.interaction.feature_overlay = None;
        if self.epoch != Some(epoch) {
            *self = Self { epoch: Some(epoch), ..Default::default() };
            if ctx.interaction.single_pick_mode == SinglePickMode::PrecisionWall {
                ctx.interaction.cancel_single_pick();
            }
        }
        ui.checkbox(&mut self.open, "Präzisionsmodus");
        let picking = ctx.interaction.single_pick_mode == SinglePickMode::PrecisionWall;
        let cloud = source_cloud(snap).filter(|n| n.visible);
        if picking && (!self.open || cloud.is_none()) {
            ctx.interaction.cancel_single_pick();
        }
        if !self.open { return; }
        if self.auto.ui(ui,ctx,limit) { return; }
        ui.small("Einzelwand · unabhängiges Profil Metrologie · Original bleibt erhalten");
        for (i, h) in snap.precision_history.iter().enumerate().rev() {
            let Some(report) = reports.get(h.recipe.report) else { continue };
            let label = match h.result {
                Some(id) => snap.scene.iter().find(|n| n.id == id).map(|n| n.name.clone())
                    .unwrap_or_else(|| format!("Netz {}", id.0)),
                None => format!("Entwurf {}", i+1),
            };
            let response = ui.push_id(i, |ui| ui.button(format!("{label} · weiterbearbeiten"))).inner;
            response.context_menu(|ui| {
                ui.label("Netz behalten, gespeichertes Rezept entfernen?");
                if ui.button("Rezept lösen").clicked() {
                    ctx.commands.push(UiCommand::Mesh(MeshCmd::DetachPrecision { project_epoch: epoch, index: i, expected: *h }));
                    ui.close();
                }
            });
            if response.clicked() {
                self.draft = Some(h.recipe);
                self.auto.manual = true;
                self.seen = reports.len();
                self.requested = None;
                if let Some(node) = snap.scene.iter().find(|n| n.id == report.node) {
                    if !node.visible {
                        ctx.commands.push(UiCommand::Scene(SceneCmd::SetNodeVisible(node.id, true)));
                    }
                    ctx.commands.push(UiCommand::Scene(SceneCmd::SelectNode(Some(node.id))));
                }
                return;
            }
        }
        let Some(node) = cloud else {
            ui.label("Eine sichtbare Quellwolke wählen oder ein Rezept öffnen.");
            return;
        };
        if ui.button(if picking { "Auswahl abbrechen" } else { "Wand anklicken" }).clicked() {
            ctx.interaction.hole_tool.close();
            ctx.interaction.single_pick_mode = if picking { SinglePickMode::None } else { SinglePickMode::PrecisionWall };
        }
        let valid = |r: &PrecisionRecipe| reports.get(r.report).is_some_and(|m| m.node == node.id);
        if self.seen != reports.len() || !self.draft.as_ref().is_some_and(valid) {
            self.seen = reports.len();
            self.draft = reports.iter().rposition(|m| m.node == node.id).map(|report| PrecisionRecipe { report, ..Default::default() });
            self.requested = None;
        }
        let Some(r) = &mut self.draft else { return };
        let before = *r;
        egui::ComboBox::from_id_salt("precision-wall").selected_text(format!("Wand {}", r.report+1)).show_ui(ui, |ui| {
            for (i,m) in reports.iter().enumerate().filter(|(_,m)| m.node == node.id) {
                if ui.selectable_label(i == r.report, format!("Wand {} · {} Punkte", i+1, m.region.len())).clicked() {
                    *r = PrecisionRecipe { report: i, ..Default::default() };
                }
            }
        });
        let report = &reports[r.report];
        if report.needs_recompute { ui.label("Quelle geändert – Wand neu auswählen."); return; }
        ui.add(egui::Slider::new(&mut r.strength, 0.0..=1.0).text("Glättung"));
        ui.add(egui::Slider::new(&mut r.import_mm, 0.2..=2.0).text("Voxel mm · nur Import"));
        ui.add(egui::Slider::new(&mut r.limit_mm, 0.001..=0.5).fixed_decimals(3).text("Limit mm"));
        ui.add(egui::Slider::new(&mut r.sigma, 0.0..=6.0).text("σ · 0 = Auto"));
        for (value, label) in r.inset.iter_mut().zip(["Anfang mm", "Ende mm"]) {
            ui.add(egui::Slider::new(value, 0.0..=report.length_mm as f32).text(label));
        }
        ui.checkbox(&mut self.original, "Originalpositionen zeigen");
        let now = ui.input(|i| i.time);
        if before != *r { self.changed_at = now; }
        let recipe = *r;
        let cmd = |action| UiCommand::Mesh(MeshCmd::Precision { project_epoch: epoch, recipe, action });
        if self.requested != Some(recipe) {
            if now - self.changed_at >= 0.12 {
                ctx.commands.push(cmd(PrecisionAction::Preview));
                self.requested = Some(recipe);
            } else { ui.ctx().request_repaint_after(std::time::Duration::from_millis(125)); }
        }
        let Some(p) = snap.precision_preview.as_ref().filter(|p| p.recipe == recipe) else {
            if ui.button("Vorschau aktualisieren").clicked() { self.requested = None; }
            return;
        };
        ctx.interaction.precision_overlay = Some((recipe, self.original));
        ui.strong(format!("IST Ø {:.4} mm · RMS {:.4} mm", p.diameter, p.rms_mm));
        ui.label(format!("{} Punkte im Fit · {} angezeigt", p.used, p.samples.len()));
        ui.small("Punktvorschau (durchscheinend), kein fertiges Netz. Radialfehler: blau innen, rot außen, grün nahe null, grau ausgeschlossen.");
        if p.robust { ui.small("Robuster Fit aktiv"); }
        if p.wall_axis { ui.small("Achse durch längere Wand gestützt"); }
        if ui.button("Rezept speichern").clicked() { ctx.commands.push(cmd(PrecisionAction::Save)); }
        if primary_button(ui, "Neues Netz erstellen", !picking).clicked() {
            ctx.commands.push(super::reconstruction(MeshCmd::Precision { project_epoch: epoch, recipe, action: PrecisionAction::Mesh },limit));
        }
    }
}
