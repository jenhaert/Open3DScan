use super::*;
use Tool::*;

impl RaptorStudioApp {
    pub(crate) fn missing(&self, t: Tool, s: &AppStateSnapshot) -> Option<String> {
        // Raw reconstruction reads a recording, not the selected scene node.
        #[cfg(feature = "experimental-t14")]
        if t == Reconstruct
            && s.active_job.is_none()
            && !matches!(
                s.device.session_state,
                ScanSessionState::Scanning | ScanSessionState::Paused
            )
        {
            return None;
        }
        self.missing_for_apply(t, s)
    }

    pub(crate) fn missing_for_apply(&self, t: Tool, s: &AppStateSnapshot) -> Option<String> {
        let tr = |de, en| self.settings.tr(de, en).to_owned();
        let target = |kind| crate::panels::edit::action_target(s, kind);
        let selected = s.scene.iter().any(|n| Some(n.id) == s.active_node);
        let mesh = || crate::hole_tool::HoleTool::target(s);
        match t {
            Grid | ResetView | Coordinates | Multi | Register | Merge | ImportCad | Reports
            | Variants | Deviation | Features | Precision => None,
            Decimate => target(SceneNodeKind::Mesh).err(),
            Fit => (!selected).then(|| tr("Objekt wählen", "Select an object")),
            Paint => Some(self.text(t.item().tip).into()),
            Undo | Redo => (!(if t == Undo { s.can_undo } else { s.can_redo }))
                .then(|| tr("Kein Eintrag", "No history entry")),
            Smooth => target(SceneNodeKind::Mesh).err(),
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
            Generate if self.mesh_panel.precision_open() => {
                Some(tr("Präzisionsdialog schließen", "Close precision dialog"))
            }
            BoxPick | Lasso | Brush | Clear | Invert | Generate | Outliers | Reconstruct
            | Selection | DeletePoints | DeleteMarkers | Islands | Quality | Floor => {
                target(SceneNodeKind::PointCloud).err()
            }
            Base | Transform | Cylinder | Plane | Sphere | FitCylinder | Cone | Section | Datum
            | Heatmap => (!selected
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
    pub(crate) fn execute_tool(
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
        if !matches!(t, Fit | Grid | ResetView | UV | Color | Matcap | Solid) {
            self.finish_operation(s, commands, false);
        }
        match t {
            Fit => *fit = s.active_node,
            Grid => self.viewport.show_grid = !self.viewport.show_grid,
            ResetView => self.viewport.reset_camera(s),
            Undo | Redo => commands.push(UiCommand::Scene(if t == Undo {
                SceneCmd::Undo
            } else {
                SceneCmd::Redo
            })),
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
                    _ => SelectionTool::Brush {
                        radius_px: self.viewport.brush_radius_px,
                    },
                };
                commands.push(UiCommand::Scene(SceneCmd::SetSelectionTool(
                    if std::mem::discriminant(&s.selection_tool) == std::mem::discriminant(&tool) {
                        SelectionTool::None
                    } else {
                        tool
                    },
                )));
            }
            Clear | Invert => {
                let Some(target) = s.active_node else { return };
                commands.push(UiCommand::Edit(if t == Clear {
                    EditCmd::ClearSelection { target }
                } else {
                    EditCmd::InvertSelection { target }
                }));
            }
            _ => self.begin_operation(t, s, commands),
        }
    }
}
