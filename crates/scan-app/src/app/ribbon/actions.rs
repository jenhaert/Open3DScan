use super::*;
use Tool::*;
use scan_api::{MeshCmd, MetrologyCmd, PrimitiveKind};

impl RaptorStudioApp {
    pub(super) fn missing(&self, t: Tool, s: &AppStateSnapshot) -> Option<String> {
        let tr = |de, en| self.settings.tr(de, en).to_owned();
        let target = |kind| crate::panels::edit::action_target(s, kind);
        let selected = s.scene.iter().any(|n| Some(n.id) == s.active_node);
        let mesh = || crate::hole_tool::HoleTool::target(s);
        match t {
            Grid | ResetView | Coordinates | Multi => None,
            Fit => (!selected).then(|| tr("Objekt wählen", "Select an object")),
            Paint => Some(self.text(t.item().tip).into()),
            Undo | Redo => (!(if t == Undo { s.can_undo } else { s.can_redo }))
                .then(|| tr("Kein Eintrag", "No history entry")),
            Smooth => self.mesh_panel.smooth_target(s).err(),
            Manual if self.interaction.hole_tool.active => None,
            Fill | Manual
                if mesh().is_none()
                    || (t == Manual
                        && mesh()
                            .and_then(|n| self.backend.mesh_buffer(n.id))
                            .is_none()) =>
            {
                Some(tr("Bearbeitbares Netz wählen", "Select an editable mesh"))
            }
            Fill | Manual | Bake => target(SceneNodeKind::Mesh).err(),
            UV | Color | Matcap | Solid => (!s
                .scene
                .iter()
                .any(|n| n.kind == SceneNodeKind::Mesh && n.triangle_count > 0))
            .then(|| tr("Netz erforderlich", "Requires a mesh")),
            Generate if s.fusion_preview.as_ref().is_some_and(|p| Some(p.source) == s.active_node) => {
                Some(tr("Fusionsvorschau übernehmen oder verwerfen", "Apply or discard the fusion preview"))
            }
            Generate if self.mesh_panel.precision_open() => {
                Some(tr("Präzisionsdialog schließen", "Close precision dialog"))
            }
            BoxPick | Lasso | Brush | Clear | Invert | Generate | Outliers | Balance => {
                target(SceneNodeKind::PointCloud).err().or_else(|| {
                    (t == Balance && !s.timelines.iter().any(|v| Some(v.node) == s.active_node))
                        .then(|| {
                            tr(
                                "Punktwolke mit Zeitleiste wählen",
                                "Select a cloud with history",
                            )
                        })
                })
            }
            Base | Cylinder | Plane | Sphere | Cone | Section => (!selected
                || s.active_job.is_some()
                || !s.scene.iter().any(|n| {
                    Some(n.id) == s.active_node
                        && matches!(n.kind, SceneNodeKind::PointCloud | SceneNodeKind::Mesh)
                }))
            .then(|| {
                tr(
                    "Punktwolke oder Netz wählen und Verarbeitung abwarten",
                    "Select a cloud or mesh and wait for processing",
                )
            }),
        }
    }
    pub(super) fn execute_tool(
        &mut self,
        t: Tool,
        s: &AppStateSnapshot,
        commands: &mut Vec<UiCommand>,
        fit: &mut Option<SceneNodeId>,
    ) {
        if self.missing(t, s).is_some() {
            return;
        }
        if let Some(stage) = t.stage()
            && !(t == Smooth && self.stage == WorkflowStage::Mesh)
        {
            self.set_stage(stage, s, commands);
        }
        let pick = |mode| {
            if self.interaction.single_pick_mode == mode {
                SinglePickMode::None
            } else {
                mode
            }
        };
        match t {
            Fit => *fit = s.active_node,
            Grid => self.viewport.show_grid = !self.viewport.show_grid,
            ResetView => self.viewport.reset_camera(s),
            Undo | Redo => commands.push(UiCommand::Scene(if t == Undo {
                SceneCmd::Undo
            } else {
                SceneCmd::Redo
            })),
            Coordinates | Multi => self.align_panel.select(t == Multi, &mut self.interaction),
            Base => {
                let mode = pick(SinglePickMode::CoordThreePoint);
                self.align_panel.select(false, &mut self.interaction);
                self.interaction.single_pick_mode = mode;
            }
            Cylinder => self.interaction.single_pick_mode = pick(SinglePickMode::MetrologyCyl),
            Manual => {
                let h = &mut self.interaction.hole_tool;
                if h.active { h.close() } else { h.active = true }
            }
            UV | Color | Matcap | Solid => {
                commands.push(UiCommand::Scene(SceneCmd::SetShadingMode(match t {
                    UV => ShadingMode::Textured,
                    Color => ShadingMode::VertexColor,
                    Matcap => ShadingMode::Matcap,
                    _ => ShadingMode::Solid,
                })))
            }
            BoxPick | Lasso | Brush => {
                let tool = match t {
                    BoxPick => SelectionTool::Box,
                    Lasso => SelectionTool::Lasso,
                    _ => SelectionTool::Brush { radius_px: 24. },
                };
                commands.push(UiCommand::Scene(SceneCmd::SetSelectionTool(
                    if std::mem::discriminant(&s.selection_tool) == std::mem::discriminant(&tool) {
                        SelectionTool::None
                    } else {
                        tool
                    },
                )));
            }
            _ => {
                let Some(target) = s.active_node else { return };
                commands.push(match t {
                    Clear => UiCommand::Edit(EditCmd::ClearSelection { target }),
                    Invert => UiCommand::Edit(EditCmd::InvertSelection { target }),
                    Outliers => self.edit_panel.outliers(target),
                    Balance => {
                        let Some(v) = s.timelines.iter().find(|v| v.node == target) else {
                            return;
                        };
                        self.edit_panel.balance(target, s.project_epoch, v.cursor)
                    }
                    Smooth => self.mesh_panel.smooth_command(target),
                    Generate => self.mesh_panel.goal_mesh_command(target),
                    Fill => self.mesh_panel.fill_holes_command(target),
                    Bake => UiCommand::Mesh(MeshCmd::ComputeTexture { target }),
                    Plane | Sphere | Cone => UiCommand::Metrology(MetrologyCmd::FitPrimitive {
                        target,
                        kind: match t {
                            Plane => PrimitiveKind::Plane,
                            Sphere => PrimitiveKind::Sphere,
                            _ => PrimitiveKind::Cone,
                        },
                    }),
                    Section => self.metrology_panel.slice(target),
                    _ => return,
                });
            }
        }
    }
}
