//! Point-cloud cleanup inspector composing dedicated editing tool cards:
//! - [`selection`]: Interactive point selection + clickable 3D marker selection
//! - [`floor_removal`]: Auto RANSAC + 3-Point Plane floor removal via cursor or markers
//! - [`cleanup`]: Statistical Outlier & Isolated Island filters

mod cleanup;
mod floor_removal;
mod selection;

use scan_api::{SceneCmd, SceneNodeKind, UiCommand};

use super::PanelCtx;
use crate::ui_kit::{secondary_button, target_badge};
use cleanup::CleanupTool;
use floor_removal::FloorRemovalTool;

#[derive(Default)]
pub struct EditPanel {
    floor_removal: FloorRemovalTool,
    cleanup: CleanupTool,
}

// Both entry points resolve only the explicit selection, never the first matching node.
pub(super) fn action_target(
    snap: &scan_api::AppStateSnapshot,
    kind: SceneNodeKind,
) -> Result<&scan_api::SceneNode, String> {
    if let Some(job) = &snap.active_job {
        return Err(format!("Bitte warten: {}", job.label));
    }
    match snap.device.session_state {
        scan_api::ScanSessionState::Scanning => return Err("Scan läuft – zuerst beenden.".into()),
        scan_api::ScanSessionState::Paused => return Err("Scan pausiert – zuerst beenden.".into()),
        _ => {}
    }
    let id = snap.active_node.ok_or("Kein Objekt ausgewählt.")?;
    let node = snap
        .scene
        .iter()
        .find(|n| n.id == id)
        .ok_or("Auswahl nicht mehr vorhanden.")?;
    if node.kind != kind {
        return Err(if kind == SceneNodeKind::Mesh {
            "Netz auswählen."
        } else {
            "Punktwolke auswählen."
        }
        .into());
    }
    if snap.archived_variants.iter().any(|v| v.result_node == id) {
        return Err("Netz archiviert – bearbeitbares Netz auswählen.".into());
    }
    if node.locked {
        return Err("Objekt gesperrt – zuerst entsperren.".into());
    }
    if !node.visible {
        return Err("Objekt ausgeblendet – zuerst einblenden.".into());
    }
    if kind == SceneNodeKind::PointCloud && node.vertex_count < 3 {
        return Err("Mindestens drei Punkte erforderlich.".into());
    }
    if kind == SceneNodeKind::Mesh && (node.triangle_count == 0 || node.vertex_count < 3) {
        return Err("Netz enthält keine Dreiecke.".into());
    }
    Ok(node)
}

pub(super) fn action_button(
    ui: &mut egui::Ui,
    label: &str,
    target: Result<&scan_api::SceneNode, String>,
    settings: String,
) -> Option<scan_api::SceneNodeId> {
    let button = secondary_button(ui, label, target.is_ok());
    match target {
        Ok(node) => {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("{} · {settings}", node.name)).small(),
                )
                .truncate(),
            );
            button.clicked().then_some(node.id)
        }
        Err(reason) => {
            button.on_disabled_hover_text(&reason);
            ui.small(reason);
            None
        }
    }
}

impl EditPanel {
    pub(crate) fn ui_ribbon(
        &mut self,
        ui: &mut egui::Ui,
        snap: &scan_api::AppStateSnapshot,
        mesh: &super::mesh::MeshPanel,
        commands: &mut Vec<UiCommand>,
    ) {
        ui.columns(2, |cols| {
            self.cleanup.outlier_action(&mut cols[0], snap, commands);
            mesh.smooth_action(&mut cols[1], snap, commands, "Ganzes Netz glätten");
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        if let Some(job) = &ctx.snap.active_job {
            ui.label(&job.label);
            ui.disable();
        }
        super::cloud_selector(ui, ctx, "edit_target_cloud");
        let active_cloud = ctx.snap.active_node.and_then(|id| {
            ctx.snap
                .scene
                .iter()
                .find(|n| n.id == id && n.kind == SceneNodeKind::PointCloud)
        });
        let target_id = active_cloud.map(|n| n.id);

        target_badge(ui, "Target Cloud", active_cloud.map(|n| n.name.as_str()));
        if active_cloud.is_none() {
            ui.label("Für die Punktwerkzeuge unten eine Punktwolke wählen.");
        } else if let Some(cloud) = active_cloud.filter(|n| !n.visible) {
            ui.label("Die gewählte Punktwolke ist ausgeblendet.");
            if ui.button("Punktwolke einblenden").clicked() {
                ctx.commands
                    .push(UiCommand::Scene(SceneCmd::SetNodeVisible(cloud.id, true)));
            }
        }
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            if secondary_button(&mut cols[0], "Undo", ctx.snap.can_undo)
                .on_hover_text("Undo last edit (Ctrl+Z)")
                .clicked()
            {
                ctx.commands.push(UiCommand::Scene(SceneCmd::Undo));
            }
            if secondary_button(&mut cols[1], "Redo", ctx.snap.can_redo)
                .on_hover_text("Redo last edit (Ctrl+Shift+Z / Ctrl+Y)")
                .clicked()
            {
                ctx.commands.push(UiCommand::Scene(SceneCmd::Redo));
            }
        });
        ui.add_space(8.0);

        selection::ui_selection_card(ui, ctx, target_id);
        ui.add_space(8.0);

        self.floor_removal.ui(ui, ctx, target_id);
        ui.add_space(8.0);

        self.cleanup.ui(ui, ctx, target_id);
    }
}
