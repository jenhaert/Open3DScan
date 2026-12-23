use super::{PanelCtx, primary_button, source_cloud};
use scan_api::{FeatureRecipe, FeatureShape, MeshCmd, SceneCmd, UiCommand};

#[derive(Default)]
pub(super) struct AutoEditor {
    draft: Option<FeatureRecipe>,
    pub(super) manual: bool,
    original: bool,
}

impl AutoEditor {
    /// Return true while this editor owns the preview (no simultaneous single-wall fit).
    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>, limit: Option<f32>) -> bool {
        let snap = ctx.snap;
        let project_epoch = snap.project_epoch;
        let cloud = source_cloud(snap);
        if !snap.feature_meshes.is_empty() {
            let mut selected = None;
            egui::CollapsingHeader::new("Feature-Netze weiterbearbeiten").default_open(cloud.is_none()).show(ui, |ui| {
                for binding in &snap.feature_meshes {
                    if let Some(node) = snap.scene.iter().find(|n| n.id == binding.result)
                        && ui.push_id(node.id.0, |ui| ui.button(&node.name)).inner.clicked() {
                        selected = Some(*binding);
                    }
                }
            });
            if let Some(binding) = selected {
                let source = binding.recipe.source;
                self.draft = Some(binding.recipe);
                self.manual = false;
                ctx.commands.push(UiCommand::Scene(SceneCmd::SetNodeVisible(source,true)));
                ctx.commands.push(UiCommand::Scene(SceneCmd::SelectNode(Some(source))));
                return true;
            }
        }
        let Some(node) = cloud.filter(|n| n.visible) else { return false; };
        let source = node.id;
        let Some(map) = snap.feature_maps.iter().find(|m| m.source == source) else {
            if primary_button(ui, "Features automatisch erkennen", snap.active_job.is_none()).clicked() {
                self.manual = false;
                self.draft = None;
                ctx.interaction.cancel_single_pick();
                ctx.interaction.hole_tool.close();
                ctx.commands.push(UiCommand::Mesh(MeshCmd::DetectFeatures {source, project_epoch}));
                return true;
            }
            ui.small("Ebenen und Zylinder suchen. Erst nach der Vorschau wird vernetzt.");
            return false;
        };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.manual, false, "Automatik");
            ui.selectable_value(&mut self.manual, true, "Einzelwand");
        });
        if self.manual { return false; }
        ctx.interaction.cancel_single_pick();
        let recipe = self.draft.get_or_insert_with(|| FeatureRecipe::new(map));
        if recipe.source != source || recipe.hash != map.hash { *recipe = FeatureRecipe::new(map); }
        let total: usize = map.regions.iter().map(|r| r.count).sum();
        ui.strong(format!("{} Features · {} Punkte", map.regions.len(),total));
        ui.small(format!("{} Rand- oder unsichere Punkte bleiben geschützt.", map.labels.len()-total));
        if map.regions.len() == 64 { ui.small("Anzeigelimit: 64 Bereiche. Weitere bleiben geschützt."); }
        ui.small("Blau: Ebene · Türkis: Zylinder · Grau: geschützt. Durchscheinende Punktvorschau, max. 15.000 Punkte.");
        ui.checkbox(&mut self.original,"Originalpositionen zeigen");
        ui.add(egui::Slider::new(&mut recipe.plane_strength,0.0..=1.0).text("Ebenen"));
        ui.add(egui::Slider::new(&mut recipe.cylinder_strength,0.0..=1.0).text("Zylinder"));
        ui.add(egui::Slider::new(&mut recipe.limit_mm,0.001..=0.1).fixed_decimals(3).text("Limit mm"));
        ui.add(egui::Slider::new(&mut recipe.import_mm,0.2..=2.0).text("Import mm"));
        let mut focus = None;
        egui::CollapsingHeader::new("Bereiche glätten").default_open(true).show(ui, |ui| {
            ui.small("Haken entfernen zum Schützen · Maus darüber zum Hervorheben");
            for (i,f) in map.regions.iter().enumerate() {
                let bit = 1u64 << i;
                let mut active = recipe.disabled & bit == 0;
                let title = match f.shape {
                    FeatureShape::Plane {..} => "Ebene".into(),
                    FeatureShape::Cylinder {radius,..} => format!("Zylinder Ø {:.3} mm",2.*radius),
                };
                let response = ui.checkbox(&mut active,format!("{} · {title}",i+1));
                if response.changed() { recipe.disabled ^= bit; }
                if response.hovered() { focus = Some(i); }
            }
        });
        ctx.interaction.feature_overlay = Some((*recipe,self.original,focus));
        let active = map.regions.iter().enumerate().any(|(i,f)| recipe.disabled & (1u64<<i) == 0 && match f.shape {
            FeatureShape::Plane {..} => recipe.plane_strength > 0.,
            FeatureShape::Cylinder {..} => recipe.cylinder_strength > 0.,
        });
        if primary_button(ui,"Feature-Netz erstellen",active && !ctx.interaction.hole_tool.active).clicked() {
            ctx.commands.push(super::reconstruction(MeshCmd::FeatureMesh {recipe: *recipe, project_epoch},limit));
        }
        ui.small("Keine globale Glättung oder Reduktion. Original bleibt erhalten.");
        ui.collapsing("Zuordnung lösen", |ui| {
            ui.label("Entfernt die Erkennung und alle Feature-Rezepte dieser Quelle. Netze bleiben bestehen.");
            if ui.button("Zuordnung jetzt lösen").clicked() {
                ctx.commands.push(UiCommand::Mesh(MeshCmd::RemoveFeatures {source,project_epoch}));
            }
        });
        true
    }
}
