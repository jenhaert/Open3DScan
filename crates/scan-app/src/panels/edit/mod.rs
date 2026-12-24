//! Point-cloud cleanup inspector composing dedicated editing tool cards:
//! - [`selection`]: Interactive point selection + clickable 3D marker selection
//! - [`floor_removal`]: Auto RANSAC + 3-Point Plane floor removal via cursor or markers
//! - [`cleanup`]: Statistical Outlier & Isolated Island filters

mod cleanup;
mod floor_removal;
mod selection;
#[cfg(test)]
mod tests;

use scan_api::{EditCmd, SceneNodeId, SceneNodeKind, UiCommand};

use super::PanelCtx;
use crate::app::ribbon::catalog::Tool;
use crate::interaction::SinglePickMode;
use cleanup::CleanupTool;
use floor_removal::FloorRemovalTool;
use serde_json::{Value, json};

#[derive(Default)]
pub struct EditPanel {
    floor_removal: FloorRemovalTool,
    cleanup: CleanupTool,
    pick_target: Option<(u64, SceneNodeId)>,
}

// Both entry points resolve only the explicit selection, never the first matching node.
pub(crate) fn action_target(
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

fn tr(de: bool, german: &'static str, english: &'static str) -> &'static str {
    if de { german } else { english }
}

fn number(value: &Value, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    let n = value.as_f64()?;
    range.contains(&n).then_some(n)
}

impl EditPanel {
    pub(crate) fn parameters(&self, tool: Tool) -> Value {
        match tool {
            Tool::Outliers => json!({"std_ratio": self.cleanup.std_ratio}),
            Tool::Islands => json!({"min_ratio": self.cleanup.min_ratio}),
            Tool::Quality => json!({"min_quality": self.cleanup.min_quality}),
            Tool::Floor => self.floor_removal.parameters(),
            _ => json!({}),
        }
    }

    pub(crate) fn restore(&mut self, tool: Tool, v: &Value) -> bool {
        let Some(obj) = v.as_object() else {
            return false;
        };
        let (key, range, field) = match tool {
            Tool::Outliers => ("std_ratio", cleanup::STD, &mut self.cleanup.std_ratio),
            Tool::Islands => ("min_ratio", cleanup::ISLAND, &mut self.cleanup.min_ratio),
            Tool::Quality => (
                "min_quality",
                cleanup::QUALITY,
                &mut self.cleanup.min_quality,
            ),
            Tool::Floor => return self.floor_removal.restore(v),
            Tool::Selection | Tool::DeletePoints | Tool::DeleteMarkers => return obj.is_empty(),
            _ => return false,
        };
        let Some(value) = number(&v[key], range) else {
            return false;
        };
        if obj.len() != 1 {
            return false;
        }
        *field = value;
        true
    }

    // Marker indices and plane coordinates belong to exactly one cloud, never a preset.
    fn sync_picks(&mut self, ctx: &mut PanelCtx<'_>, target: SceneNodeId) {
        let key = (ctx.snap.project_epoch, target);
        if self.pick_target.replace(key).is_some_and(|old| old != key) {
            ctx.interaction.selected_markers.clear();
            self.cancel_operation(Tool::Selection, ctx);
            self.cancel_operation(Tool::Floor, ctx);
        }
    }

    pub(crate) fn operation_ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut PanelCtx<'_>,
        tool: Tool,
        de: bool,
    ) {
        let Ok(node) = action_target(ctx.snap, SceneNodeKind::PointCloud) else {
            ui.label(tr(
                de,
                "Eine sichtbare, entsperrte Punktwolke wählen. Während eines Scans oder Auftrags bitte warten.",
                "Select a visible, unlocked point cloud. Wait for any scan or job to finish.",
            ));
            return;
        };
        let target = node.id;
        self.sync_picks(ctx, target);
        ui.add(egui::Label::new(egui::RichText::new(&node.name).strong()).truncate());
        ui.add_space(6.);
        match tool {
            Tool::Outliers | Tool::Islands | Tool::Quality => {
                self.cleanup.ui(ui, ctx, target, tool, de)
            }
            Tool::Floor => self.floor_removal.ui(ui, ctx, de),
            Tool::Selection => selection::ui_selection_card(ui, ctx, target, de),
            Tool::DeleteMarkers | Tool::DeletePoints => {
                selection::deletion_summary(ui, ctx, tool, de)
            }
            _ => {}
        }
    }

    pub(crate) fn apply_operation(&mut self, ctx: &mut PanelCtx<'_>, tool: Tool) -> bool {
        let Ok(node) = action_target(ctx.snap, SceneNodeKind::PointCloud) else {
            return false;
        };
        let target = node.id;
        self.sync_picks(ctx, target);
        let command = match tool {
            Tool::Outliers => EditCmd::RemoveOutliers {
                target,
                std_ratio: self.cleanup.std_ratio as f32,
            },
            Tool::Islands => EditCmd::RemoveIsolatedComponents {
                target,
                min_ratio: self.cleanup.min_ratio as f32,
            },
            Tool::Quality => EditCmd::RemoveLowQualityPoints {
                target,
                min_quality: self.cleanup.min_quality as f32,
            },
            Tool::Floor => {
                let Some(cmd) = self.floor_removal.command(ctx, target) else {
                    return false;
                };
                cmd
            }
            Tool::DeletePoints if ctx.selected_points > 0 => EditCmd::DeleteSelectedPoints,
            Tool::DeleteMarkers if !ctx.interaction.selected_markers.is_empty() => {
                EditCmd::DeleteMarkers {
                    target,
                    indices: std::mem::take(&mut ctx.interaction.selected_markers),
                }
            }
            _ => return false,
        };
        self.cancel_operation(tool, ctx);
        ctx.commands.push(UiCommand::Edit(command));
        true
    }

    pub(crate) fn cancel_operation(&mut self, tool: Tool, ctx: &mut PanelCtx<'_>) {
        match tool {
            Tool::Outliers | Tool::Islands | Tool::Quality => self.cleanup.cancel(ctx),
            Tool::Floor => floor_removal::clear(ctx),
            Tool::Selection | Tool::DeleteMarkers
                if ctx.interaction.single_pick_mode == SinglePickMode::SelectMarkers =>
            {
                ctx.interaction.single_pick_mode = SinglePickMode::None
            }
            _ => {}
        }
    }
}
