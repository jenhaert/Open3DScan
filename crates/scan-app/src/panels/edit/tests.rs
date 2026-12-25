use super::*;
use crate::app::ribbon::catalog::Tool;
use serde_json::json;

#[test]
fn presets_are_scoped_and_invalid_values_leave_state_unchanged() {
    let mut panel = EditPanel::default();
    let before = panel.parameters(Tool::Outliers);
    assert!(panel.restore(Tool::Outliers, &json!({"std_ratio": 3.5})));
    assert_ne!(before, panel.parameters(Tool::Outliers));
    assert!(!panel.restore(Tool::Outliers, &json!({"std_ratio": 5.1})));
    assert_eq!(panel.parameters(Tool::Outliers), json!({"std_ratio": 3.5}));
    assert!(panel.restore(Tool::Outliers, &before));
    assert_eq!(before, panel.parameters(Tool::Outliers));
}
#[test]
fn floor_preset_is_atomic_and_excludes_picks() {
    let mut panel = EditPanel::default();
    let floor = json!({"distance_mm": 4.0, "remove_below": false, "manual": true});
    assert!(panel.restore(Tool::Floor, &floor));
    for invalid in [
        json!({"distance_mm": 7.0,"manual": false,"remove_below": "true"}),
        json!({"distance_mm": 30.0,"manual": false,"remove_below": true}),
        json!({"target": 1}),
    ] {
        assert!(!panel.restore(Tool::Floor, &invalid));
        assert_eq!(floor, panel.parameters(Tool::Floor));
    }
    for tool in [Tool::Selection, Tool::DeletePoints, Tool::DeleteMarkers] {
        assert_eq!(panel.parameters(tool), json!({}));
        assert!(!panel.restore(tool, &json!({"indices":[2]})));
    }
}

fn with_cloud(f: impl FnOnce(&mut PanelCtx<'_>)) {
    let mut snap = scan_api::AppStateSnapshot::default();
    let id = scan_api::SceneNodeId(5);
    snap.scene.push(scan_api::SceneNode {
        id,
        name: "Cloud".into(),
        kind: SceneNodeKind::PointCloud,
        visible: true,
        locked: false,
        vertex_count: 100,
        triangle_count: 0,
        bounds_mm: Default::default(),
        transform: Default::default(),
    });
    snap.active_node = Some(id);
    f(&mut PanelCtx {
        snap: &snap,
        commands: &mut Vec::new(),
        fit_node: &mut None,
        selected_points: 0,
        interaction: &mut Default::default(),
    });
}

#[test]
fn selection_survives_close_until_confirmed_deletion() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        assert!(!panel.apply_operation(ctx, Tool::DeletePoints));
        assert!(!panel.apply_operation(ctx, Tool::DeleteMarkers));
        ctx.interaction.single_pick_mode = SinglePickMode::SelectMarkers;
        ctx.interaction.selected_markers.push(2);
        panel.cancel_operation(Tool::Selection, ctx);
        assert_eq!(ctx.interaction.single_pick_mode, SinglePickMode::None);
        assert!(ctx.commands.is_empty());
        assert!(panel.apply_operation(ctx, Tool::DeleteMarkers));
        assert!(
            matches!(ctx.commands.as_slice(), [UiCommand::Edit(EditCmd::DeleteMarkers { target: scan_api::SceneNodeId(5),indices })] if indices==&[2])
        );
        assert!(ctx.interaction.selected_markers.is_empty());
    });
}

#[test]
fn rendering_is_non_destructive_and_apply_uses_only_current_filter() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        let egui = egui::Context::default();
        for de in [true, false] {
            for tool in [
                Tool::Outliers,
                Tool::Quality,
                Tool::Islands,
                Tool::Selection,
                Tool::DeleteMarkers,
                Tool::DeletePoints,
                Tool::Floor,
            ] {
                let mut output = egui.run_ui(Default::default(), |ui| {
                    panel.operation_ui(ui, ctx, tool, de)
                });
                output.textures_delta.clear();
                if tool == Tool::Outliers {
                    let warning = if de { "Endpunkte" } else { "endpoints" };
                    assert!(output.shapes.iter().any(|s| matches!(
                        &s.shape, egui::epaint::Shape::Text(t) if t.galley.text().contains(warning)
                    )));
                    let label = if de {
                        "Ausreißergrenze"
                    } else {
                        "Outlier threshold"
                    };
                    assert!(output.shapes.iter().any(|s| matches!(&s.shape,egui::epaint::Shape::Text(t) if t.galley.text()==label)));
                }
                panel.cancel_operation(tool, ctx);
                if matches!(tool, Tool::Quality | Tool::Islands | Tool::Outliers) {
                    assert!(matches!(
                        ctx.commands.as_slice(),
                        [UiCommand::Edit(EditCmd::ClearSelection { .. })]
                    ));
                    ctx.commands.clear();
                }
            }
        }
        assert!(ctx.commands.is_empty());
        assert!(panel.restore(Tool::Islands, &json!({"min_ratio":0.25})));
        assert!(panel.restore(Tool::Quality, &json!({"min_quality":0.5})));
        assert!(panel.apply_operation(ctx, Tool::Islands));
        assert!(panel.apply_operation(ctx, Tool::Quality));
        assert!(matches!(
            ctx.commands.as_slice(),
            [
                UiCommand::Edit(EditCmd::RemoveIsolatedComponents {
                    min_ratio: 0.25,
                    ..
                }),
                UiCommand::Edit(EditCmd::RemoveLowQualityPoints {
                    min_quality: 0.5,
                    ..
                })
            ]
        ));
    });
}

#[test]
fn manual_floor_never_falls_back_to_auto() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        assert!(panel.restore(
            Tool::Floor,
            &json!({"distance_mm":1.0,"manual":true,"remove_below":false})
        ));
        assert!(!panel.apply_operation(ctx, Tool::Floor));
        ctx.interaction.floor_pick_points = [[0., 0., 0.], [1., 0., 0.], [2., 0., 0.]]
            .map(|pos_mm| crate::interaction::PickedPoint {
                pos_mm,
                marker_index: None,
            })
            .to_vec();
        assert!(!panel.apply_operation(ctx, Tool::Floor));
        assert!(ctx.commands.is_empty());
        ctx.interaction.floor_pick_points[2].pos_mm = [0., 1., 0.];
        assert!(panel.apply_operation(ctx, Tool::Floor));
        assert!(matches!(
            ctx.commands.as_slice(),
            [UiCommand::Edit(EditCmd::RemoveFloorPlane {
                distance_mm: 1.0,
                remove_below: false,
                ..
            })]
        ));
        assert!(ctx.interaction.floor_pick_points.is_empty());
    });
}
#[test]
fn changing_filter_waits_for_previous_mask_to_clear() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        let gui = egui::Context::default();
        let show = |panel: &mut EditPanel, ctx: &mut PanelCtx<'_>, tool| {
            let mut out = gui.run_ui(Default::default(), |ui| {
                panel.operation_ui(ui, ctx, tool, false)
            });
            out.textures_delta.clear();
        };
        show(&mut panel, ctx, Tool::Outliers);
        ctx.commands.clear();
        panel.cancel_operation(Tool::Outliers, ctx);
        show(&mut panel, ctx, Tool::Quality);
        assert!(matches!(
            ctx.commands.as_slice(),
            [UiCommand::Edit(EditCmd::ClearSelection { .. })]
        ));
        ctx.commands.clear();
        show(&mut panel, ctx, Tool::Quality);
        assert!(matches!(
            ctx.commands.as_slice(),
            [UiCommand::Edit(EditCmd::PreviewCleanup {
                min_quality: Some(_),
                ..
            })]
        ));
    });
}

#[test]
fn confirmed_filter_sends_one_edit_without_clearing_first() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        let gui = egui::Context::default();
        for tool in [Tool::Outliers, Tool::Quality, Tool::Islands] {
            let mut out = gui.run_ui(Default::default(), |ui| {
                panel.operation_ui(ui, ctx, tool, false)
            });
            out.textures_delta.clear();
            assert!(matches!(
                ctx.commands.as_slice(),
                [UiCommand::Edit(EditCmd::PreviewCleanup { .. })]
            ));
            ctx.commands.clear();
            assert!(panel.apply_operation(ctx, tool));
            panel.cancel_operation(tool, ctx);
            assert!(matches!(
                ctx.commands.as_slice(),
                [UiCommand::Edit(
                    EditCmd::RemoveOutliers { .. }
                        | EditCmd::RemoveLowQualityPoints { .. }
                        | EditCmd::RemoveIsolatedComponents { .. }
                )]
            ));
            ctx.commands.clear();
        }
    });
}

#[test]
fn cleanup_preview_is_transient_and_scoped_to_its_target() {
    with_cloud(|ctx| {
        let mut panel = EditPanel::default();
        let gui = egui::Context::default();
        let mut frame = |events, ctx: &mut PanelCtx<'_>| {
            let mut out = gui.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| panel.operation_ui(ui, ctx, Tool::Quality, false),
            );
            out.textures_delta.clear();
            out.shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) if t.galley.text() == "Live preview" => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let pos = frame(vec![], ctx);
        assert!(matches!(
            ctx.commands.as_slice(),
            [UiCommand::Edit(EditCmd::PreviewCleanup {
                target: scan_api::SceneNodeId(5),
                std_ratio: None,
                min_island_ratio: None,
                min_quality: Some(0.2)
            })]
        ));
        ctx.commands.clear(); // The first frame has been dispatched.
        for pressed in [true, false] {
            frame(
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
                ctx,
            );
        }
        panel.cancel_operation(Tool::Quality, ctx);
        panel.cancel_operation(Tool::Quality, ctx);
        assert!(matches!(
            ctx.commands.as_slice(),
            [UiCommand::Edit(EditCmd::ClearSelection {
                target: scan_api::SceneNodeId(5)
            })]
        ));
    });
}

#[test]
fn out_of_range_inputs_are_not_rounded_into_range() {
    let mut panel = EditPanel::default();
    assert!(!panel.restore(Tool::Outliers, &json!({"std_ratio":5.00000001})));
    for (tool, v) in [
        (Tool::Quality, json!({"min_quality":0.95})),
        (Tool::Islands, json!({"min_ratio":0.01})),
        (
            Tool::Floor,
            json!({"distance_mm":0.2,"manual":false,"remove_below":false}),
        ),
    ] {
        assert!(panel.restore(tool, &v));
        assert!(panel.restore(tool, &panel.parameters(tool)));
    }
}
