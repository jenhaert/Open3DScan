use super::*;

pub(super) struct Editor {
    grid: f32,
    base: f32,
    trim: f32,
    keep: f32,
    gap: f32,
    floor: bool,
    preserve: bool,
    pca: bool,
    end_arc: bool,
    target: Option<(u64, scan_api::SceneNodeId)>,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            grid: 0.4,
            base: 2.,
            trim: 0.,
            keep: 1.,
            gap: 9.,
            floor: true,
            preserve: true,
            pca: false,
            end_arc: false,
            target: None,
        }
    }
}
impl Editor {
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut PanelCtx<'_>,
        target: scan_api::SceneNodeId,
        ready: bool,
    ) {
        let project_epoch = ctx.snap.project_epoch;
        if self.target != Some((project_epoch, target)) {
            *self = Self {
                target: Some((project_epoch, target)),
                ..Default::default()
            };
        }
        ui.separator();
        section_title(ui, "Wasserdichter Körper");
        ui.small("Erzeugt eine geprüfte Kopie. Auch absichtliche Ausschnitte können überbrückt werden. Geschlossene Netze werden nur vereinfacht.");
        ui.checkbox(&mut self.floor, "Boden erzeugen");
        ui.checkbox(&mut self.pca, "Hauptachsen statt lokaler Z-Achse");
        ui.checkbox(&mut self.preserve, "Senkrechte Durchgänge schützen");
        if !self.preserve {
            ui.colored_label(STATUS_YELLOW, "Echte Öffnungen können geschlossen werden.");
            ui.checkbox(&mut self.end_arc, "Versuch 14: Bogen am +X-Ende ergänzen")
                .on_hover_text(
                    "Nur für Werkstücke mit rundem Längsende. Lokale Anpassung aus Netzflächen.",
                );
        }
        for (value, label, min, max, enabled) in [
            (&mut self.grid, "Raster (mm)", 0.2, 1.5, true),
            (&mut self.base, "Boden (mm)", 0., 10., self.floor),
            (&mut self.trim, "Beschnitt unten (mm)", 0., 20., true),
            (&mut self.gap, "Lokale Lücken (mm)", 0., 15., true),
            (&mut self.keep, "Dreiecksanteil", 0.2, 1., true),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled(
                    enabled,
                    egui::DragValue::new(value)
                        .speed(0.01)
                        .range(min..=max)
                        .max_decimals(3),
                );
                ui.label(label);
            });
        }
        let base_mm = if self.floor { self.base } else { 0. };
        let valid = !self.floor || base_mm >= 2. * self.grid;
        if !valid {
            ui.colored_label(
                STATUS_RED,
                "Boden mindestens zwei Rasterzellen stark wählen.",
            );
        }
        ui.small("Ebene: tiefster Punkt + Beschnitt. Ohne Boden und Beschnitt zuerst lokal reparieren, sonst Volumen neu aufbauen. Öffnungen vor Export prüfen.");
        if secondary_button(ui, "Körper als Kopie erstellen", ready && valid).clicked() {
            ctx.interaction.hole_tool.close();
            ctx.commands.push(UiCommand::Mesh(MeshCmd::SolidCopy {
                target,
                project_epoch,
                grid_mm: self.grid,
                base_mm,
                trim_mm: self.trim,
                keep: self.keep,
                gap_mm: self.gap,
                preserve: self.preserve,
                pca: self.pca,
                end_arc: !self.preserve && self.end_arc,
            }));
        }
    }
}
