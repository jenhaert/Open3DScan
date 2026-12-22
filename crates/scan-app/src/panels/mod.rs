//! Modular workflow and dock panels for `raptor-app`.

pub mod align;
pub mod calibration;
pub mod camera_pip;
pub mod edit;
pub mod export;
pub mod file_dialog;
pub mod mesh;
pub mod metrology;
pub mod presets;
pub mod scan;
pub mod scene_tree;
pub mod status_console;
pub mod texture;

use scan_api::{AppStateSnapshot, SceneNodeId, UiCommand};

use crate::icons::Icon;
use crate::interaction::ViewportInteraction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowStage {
    Scan,
    Edit,
    Align,
    Mesh,
    Texture,
    Metrology,
    Export,
}

impl WorkflowStage {
    pub const ALL: [Self; 7] = [
        Self::Scan,
        Self::Edit,
        Self::Align,
        Self::Mesh,
        Self::Texture,
        Self::Metrology,
        Self::Export,
    ];

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Scan => "Scan",
            Self::Edit => "Edit",
            Self::Align => "Align",
            Self::Mesh => "Mesh",
            Self::Texture => "Texture",
            Self::Metrology => "Metrology",
            Self::Export => "Export",
        }
    }

    pub fn full_title(self) -> &'static str {
        match self {
            Self::Scan => "Live Capture",
            Self::Edit => "Point Cloud Cleanup",
            Self::Align => "Multi-Scan Alignment",
            Self::Mesh => "Meshing & Repair",
            Self::Texture => "UV & Texturing",
            Self::Metrology => "Metrology & CAD",
            Self::Export => "Project & Export",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Scan => Icon::Scan,
            Self::Edit => Icon::Edit,
            Self::Align => Icon::Align,
            Self::Mesh => Icon::Mesh,
            Self::Texture => Icon::Texture,
            Self::Metrology => Icon::Metrology,
            Self::Export => Icon::Export,
        }
    }

    pub fn step_number(self) -> usize {
        match self {
            Self::Scan => 1,
            Self::Edit => 2,
            Self::Align => 3,
            Self::Mesh => 4,
            Self::Texture => 5,
            Self::Metrology => 6,
            Self::Export => 7,
        }
    }
}

/// Shared read-only snapshot + command sink passed to workflow inspector panels.
pub struct PanelCtx<'a> {
    pub snap: &'a AppStateSnapshot,
    pub commands: &'a mut Vec<UiCommand>,
    pub fit_node: &'a mut Option<SceneNodeId>,
    pub selected_points: usize,
    pub interaction: &'a mut ViewportInteraction,
}

/// No provenance is inferred: choosing a cloud is an explicit scene selection.
fn cloud_selector(ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>, label: &str) {
    let active = ctx.snap.active_node.and_then(|id| {
        ctx.snap
            .scene
            .iter()
            .find(|n| n.id == id && n.kind == scan_api::SceneNodeKind::PointCloud)
    });
    egui::ComboBox::from_id_salt(label)
        .selected_text(
            active
                .map(|n| n.name.as_str())
                .unwrap_or("Punktwolke wählen …"),
        )
        .show_ui(ui, |ui| {
            for cloud in ctx
                .snap
                .scene
                .iter()
                .filter(|n| n.kind == scan_api::SceneNodeKind::PointCloud)
            {
                let name = format!(
                    "{}{}",
                    cloud.name,
                    if cloud.visible { "" } else { " (ausgeblendet)" }
                );
                if ui
                    .selectable_label(Some(cloud.id) == ctx.snap.active_node, name)
                    .clicked()
                {
                    ctx.commands
                        .push(UiCommand::Scene(scan_api::SceneCmd::SelectNode(Some(
                            cloud.id,
                        ))));
                }
            }
        });
}
