use super::*;
use scan_io::project::{ProjectNode, ProjectNodeKind, RaptorProject};

const CLOUD: &str = "Ausreißer (defekt)";
const MESH: &str = "Ganzes Netz glätten";

#[test]
fn density_balance_requires_timeline_and_explicit_confirmation() {
    use ribbon::catalog::Tool;
    use serde_json::json;
    let mut snap = fixture();
    snap.archived_variants.clear();
    let node = snap.scene[0].id;
    snap.active_node = Some(node);
    snap.scene[0].kind = SceneNodeKind::PointCloud;
    let ctx = egui::Context::default();
    let state = Arc::new(Mutex::new(snap.clone()));
    let control = Arc::new(Mutex::new(Control::default()));
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(SnapshotBackend(state.clone(), control.clone())),
        WindowState::default(), None,
    );
    app.stage = WorkflowStage::Edit;
    let label = "Messdichte ausgleichen";
    press(&mut app, &ctx, label);
    assert!(app.inspected_tool().is_none());
    state.lock().unwrap().timelines.push(ScanTimeline {
        node, cursor: 9, frames: 10, voxel_mm: 0.5, noise: NoiseFilter::Classic,
        steps: Arc::new(vec![ScanStep { parent: 0, timestamp_us: 0, sample: vec![], laser: None }; 10]),
    });
    press(&mut app, &ctx, label);
    assert_eq!(app.inspected_tool(), Some(Tool::Balance));
    assert!(app_frame(&mut app, &ctx).contains("Neue Vorlage"));
    assert_eq!(app.edit_panel.parameters(Tool::Balance), json!({"cap":3}));
    assert!(app.edit_panel.restore(Tool::Balance, &json!({"cap":8})));
    press(&mut app, &ctx, "Abbrechen");
    assert_eq!(app.edit_panel.parameters(Tool::Balance), json!({"cap":3}));
    app.settings.saved.language = crate::preferences::Language::English;
    app.settings.saved.floating_tools = true;
    press(&mut app, &ctx, "Balance density");
    app_frame(&mut app, &ctx);
    assert!(app_frame(&mut app, &ctx).contains("New preset"));
    assert!(app.edit_panel.restore(Tool::Balance, &json!({"cap":6})));
    for bad in [json!({"cap":2}), json!({"cap":13}), json!({"cap":6.5}), json!({"cap":3,"cursor":1})] {
        assert!(!app.edit_panel.restore(Tool::Balance, &bad));
    }
    assert!(control.lock().unwrap().edits.is_empty());
    let pos = app_frame_events(&mut app, &ctx, vec![])
        .into_iter().find(|(t, _)| t == "Apply").unwrap().1;
    for pressed in [true, false] {
        if !pressed {
            state.lock().unwrap().timelines[0].cursor = 10;
        }
        app_frame_events(&mut app, &ctx, vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
            },
        ]);
    }
    assert!(control.lock().unwrap().edits.is_empty(), "scan step changed during click");
    state.lock().unwrap().timelines[0].cursor = 9;
    press(&mut app, &ctx, "Apply");
    assert!(matches!(control.lock().unwrap().edits.as_slice(),
        [UiCommand::Capture(CaptureCmd::BalanceScan { node: id, epoch, cursor: 9, cap: 6 })]
            if *id == node && *epoch == snap.project_epoch));
    state.lock().unwrap().active_node = Some(snap.scene[1].id);
    app_frame(&mut app, &ctx);
    assert!(app.inspected_tool().is_none());
    assert_eq!(app.missing(Tool::Balance, &state.lock().unwrap()).as_deref(), Some("Select a point cloud."));
}

#[test]
fn edit_reasons_and_exact_commands() {
    let mut snap = fixture();
    for id in [21, 22] {
        let mut n = snap.scene[0].clone();
        n.id = SceneNodeId(id);
        n.name = format!("Objekt {id}");
        if id == 21 {
            n.kind = SceneNodeKind::PointCloud;
            n.triangle_count = 0;
        }
        snap.scene.push(n);
    }
    let ctx = egui::Context::default();
    let state = Arc::new(Mutex::new(snap.clone()));
    let control = Arc::new(Mutex::new(Control::default()));
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(SnapshotBackend(state.clone(), control.clone())),
        WindowState::default(),
        None,
    );
    app.stage = WorkflowStage::Edit;
    for (id, reason) in [
        (0, "Kein Objekt ausgewählt"),
        (99, "nicht mehr vorhanden"),
        (11, "archiviert"),
        (12, "archiviert"),
        (21, "gesperrt"),
        (22, "ausgeblendet"),
        (21, "Mindestens drei Punkte"),
        (22, "keine Dreiecke"),
        (21, "Testauftrag"),
        (22, "Scan läuft"),
        (21, "Scan pausiert"),
    ] {
        let mut s = snap.clone();
        s.active_node = (id != 0).then_some(SceneNodeId(id));
        match reason {
            "gesperrt" => s.scene[2].locked = true,
            "ausgeblendet" => s.scene[3].visible = false,
            "Mindestens drei Punkte" => s.scene[2].vertex_count = 2,
            "keine Dreiecke" => s.scene[3].triangle_count = 0,
            "Testauftrag" => {
                s.active_job = Some(JobProgress {
                    label: reason.into(),
                    fraction: None,
                })
            }
            "Scan pausiert" => s.device.session_state = ScanSessionState::Paused,
            "Scan läuft" => s.device.session_state = ScanSessionState::Scanning,
            _ => {}
        }
        let recording = capture_active(&s);
        if recording {
            assert!(crate::panels::edit::action_target(&s, SceneNodeKind::PointCloud)
                .unwrap_err().contains(reason));
        }
        *state.lock().unwrap() = s;
        let frame = app_frame_events(&mut app, &ctx, vec![]);
        if recording {
            assert_eq!(app.stage, WorkflowStage::Scan);
            assert!(!frame.iter().any(|(t, _)| t == CLOUD || t == MESH));
            assert!(control.lock().unwrap().edits.is_empty());
            continue;
        }
        assert!(
            frame.iter().any(|(t, p)| t.contains(reason) && p.y < 180.),
            "missing {reason}: {:?}",
            &frame[..frame.len().min(28)]
        );
        for label in [CLOUD, MESH] {
            press(&mut app, &ctx, label);
            assert!(control.lock().unwrap().edits.is_empty());
        }
    }
    app.set_stage(WorkflowStage::Edit, &snap, &mut Vec::new());
    for (id, label, why) in [
        (21, CLOUD, "Netz auswählen"),
        (22, MESH, "Punktwolke auswählen"),
    ] {
        let mut s = snap.clone();
        s.active_node = Some(SceneNodeId(id));
        *state.lock().unwrap() = s;
        assert!(app_frame(&mut app, &ctx).contains(why));
        let count = control.lock().unwrap().edits.len();
        press(&mut app, &ctx, label);
        assert_eq!(control.lock().unwrap().edits.len(), count);
        press(
            &mut app,
            &ctx,
            if label == CLOUD {
                "Treffer löschen"
            } else {
                "OK"
            },
        );
        assert!(app.inspected_tool().is_none());
    }
    assert!(matches!(
        control.lock().unwrap().edits.as_slice(),
        [
            UiCommand::Edit(EditCmd::RemoveOutliers {
                target: SceneNodeId(21),
                std_ratio: 2.0
            }),
            UiCommand::Mesh(MeshCmd::SmoothMesh {
                target: SceneNodeId(22),
                iterations: 5,
                lambda: 0.5
            })
        ]
    ));
}

#[test]
fn edit_mesh_only_respects_presets_and_does_not_retarget_a_held_click() {
    let mut snap = fixture();
    snap.archived_variants.clear();
    snap.active_node = Some(SceneNodeId(11));
    let ctx = egui::Context::default();
    let state = Arc::new(Mutex::new(snap.clone()));
    let control = Arc::new(Mutex::new(Control::default()));
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(SnapshotBackend(state.clone(), control.clone())),
        WindowState::default(),
        None,
    );
    app.stage = WorkflowStage::Mesh;
    assert!(!app_frame(&mut app, &ctx).contains(CLOUD));
    let tab = app.settings.stage(WorkflowStage::Edit, false);
    press(&mut app, &ctx, tab);
    assert_eq!(app.stage, WorkflowStage::Edit);
    let panel_ctx = egui::Context::default();
    click(&mut app.mesh_panel, &snap, &panel_ctx, "Glättung aus");
    assert!(app_frame(&mut app, &ctx).contains("Glättung aus"));
    press(&mut app, &ctx, MESH);
    assert!(control.lock().unwrap().edits.is_empty());
    press(&mut app, &ctx, "Abbrechen");
    click(&mut app.mesh_panel, &snap, &panel_ctx, "Leicht");
    let pos = app_frame_events(&mut app, &ctx, vec![])
        .into_iter()
        .find(|(t, _)| t == MESH)
        .unwrap()
        .1;
    for pressed in [true, false] {
        if !pressed {
            state.lock().unwrap().active_node = Some(SceneNodeId(12));
        }
        app_frame_events(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(
        control.lock().unwrap().edits.is_empty(),
        "selection changed during click"
    );
    press(&mut app, &ctx, MESH);
    assert!(control.lock().unwrap().edits.is_empty());
    press(&mut app, &ctx, "Anwenden");
    assert!(app.inspected_tool().is_some());
    press(&mut app, &ctx, "Abbrechen");
    assert!(app.inspected_tool().is_none());
    assert!(matches!(
        control.lock().unwrap().edits.as_slice(),
        [UiCommand::Mesh(MeshCmd::SmoothMesh {
            target: SceneNodeId(12),
            iterations: 2,
            lambda: 0.35
        })]
    ));
}

fn press(app: &mut RaptorStudioApp, ctx: &egui::Context, label: &str) {
    let shapes = app_frame_events(app, ctx, vec![]);
    let pos = shapes
        .iter()
        .find(|(t, _)| t == label)
        .unwrap_or_else(|| panic!("missing {label} in Bearbeiten"))
        .1;
    if matches!(label, CLOUD | MESH) {
        assert!(pos.y < 180., "{label} below quick actions: {pos:?}");
    }
    for pressed in [true, false] {
        app_frame_events(
            app,
            ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}
fn node(id: u64, cloud: bool) -> ProjectNode {
    let positions = if cloud {
        (0..36)
            .map(|i| [(i % 6) as f32, (i / 6) as f32, 0.])
            .chain([[60., 0., 0.]])
            .collect()
    } else {
        vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 2.]]
    };
    ProjectNode {
        id,
        name: format!("Probe {id}"),
        kind: if cloud {
            ProjectNodeKind::PointCloud
        } else {
            ProjectNodeKind::Mesh
        },
        visible: true,
        locked: false,
        transform: std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1. } else { 0. })),
        normals: vec![[0., 0., 1.]; positions.len()],
        colors: vec![[255; 3]; positions.len()],
        positions,
        indices: if cloud {
            vec![]
        } else {
            vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]]
        },
        uvs: vec![],
        point_spacing_mm: 1.,
        markers: vec![],
        deviation_mm: None,
        cross_section: vec![],
        reconstruction: vec![],
        quality: None,
        quads: vec![],
        iterations: vec![],
    }
}

#[test]
fn quality_view_follows_visible_cloud_across_workspaces() {
    let mut cloud = node(1, true);
    cloud.quality = Some(vec![0.; cloud.positions.len()]);
    let path = std::env::temp_dir().join(format!("quality-view-{}.raptor-proj", std::process::id()));
    RaptorProject {
        active_node_id: Some(2),
        nodes: vec![cloud, node(2, false), node(3, true)],
    }
    .save(std::fs::File::create_new(&path).unwrap())
    .unwrap();
    let mut backend = scan_backend::MockScannerBackend::new();
    backend
        .send(UiCommand::Project(ProjectCmd::OpenProject(path.clone())))
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let ctx = egui::Context::default();
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(backend),
        WindowState::default(),
        None,
    );
    app.settings.saved.language = crate::preferences::Language::Deutsch;
    for stage in WorkflowStage::ALL {
        let mut commands = vec![];
        app.set_stage(stage, &app.backend.snapshot(), &mut commands);
        assert_eq!(app.stage, stage);
        assert!(!commands.iter().any(|cmd| matches!(
            cmd, UiCommand::Scene(SceneCmd::SetShadingMode(_))
        )));
        app.backend
            .send(UiCommand::Scene(SceneCmd::SetShadingMode(ShadingMode::Solid)))
            .unwrap();
        app_frame(&mut app, &ctx);
        press(&mut app, &ctx, "Qualität");
        assert_eq!(app.stage, stage);
        assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::ScanQuality);
        assert_eq!(app.backend.snapshot().active_node, Some(SceneNodeId(2)));
    }
    app.settings.saved.language = crate::preferences::Language::English;
    app_frame(&mut app, &ctx);
    press(&mut app, &ctx, "Solid");
    press(&mut app, &ctx, "Quality");
    assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::ScanQuality);

    // The remaining visible cloud has no quality. Do not colour it as 50%.
    app.backend
        .send(UiCommand::Scene(SceneCmd::SetNodeVisible(SceneNodeId(1), false)))
        .unwrap();
    press(&mut app, &ctx, "Solid");
    press(&mut app, &ctx, "Quality");
    assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::Solid);

    // Split alignment renders its own pair, independent of scene visibility.
    app.set_stage(WorkflowStage::Align, &app.backend.snapshot(), &mut vec![]);
    app.interaction.split_align.active = true;
    app.interaction.split_align.left_node = Some(SceneNodeId(3));
    app.interaction.split_align.right_node = Some(SceneNodeId(1));
    app_frame(&mut app, &ctx);
    press(&mut app, &ctx, "Quality");
    assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::ScanQuality);
    press(&mut app, &ctx, "Solid");
    assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::Solid);
    assert!(app.interaction.split_align.active);
    assert!(app.interaction.split_align.pending_left.is_none());
    assert!(app.interaction.split_align.pending_right.is_none());
    assert!(app.interaction.split_align.pairs.is_empty());

    // A visible third cloud outside the pair must not enable quality either.
    app.backend
        .send(UiCommand::Scene(SceneCmd::SetNodeVisible(SceneNodeId(1), true)))
        .unwrap();
    app.interaction.split_align.right_node = None;
    press(&mut app, &ctx, "Quality");
    assert_eq!(app.backend.snapshot().shading_mode, ShadingMode::Solid);
}

// Synthetic retained input in the SCNSRC01 project format. The backend itself
// constructs and owns the archive via GoalMesh (not a fabricated archive flag).
fn retained_plane() -> ProjectNode {
    let mut source = node(5, true);
    let points: Vec<_> = (-12..=12)
        .flat_map(|x| (-12..=12).map(move |y| [x as f64, y as f64, 0.25]))
        .collect();
    let mut volume = scan_slam::TsdfVolume::new(1.0);
    for _ in 0..5 {
        volume
            .integrate_points_world(&points, &vec![[0., 0., 1.]; points.len()], None, None, 2.5)
            .unwrap();
    }
    let mesh = volume.extract_mesh(1.0);
    source.positions = mesh.vertices;
    source.normals = mesh.normals;
    source.colors = vec![[255; 3]; source.positions.len()];
    let data = &mut source.reconstruction;
    data.extend(b"SCNSRC01");
    data.extend(1u32.to_le_bytes());
    data.extend(source.id.to_le_bytes());
    data.push(1);
    let pose = scan_slam::Pose3::identity();
    for f in pose.r.iter().flatten().chain(&pose.t) {
        data.extend(f.to_le_bytes());
    }
    data.extend((source.positions.len() as u64).to_le_bytes());
    for p in &source.positions {
        for f in p.iter().chain(p) {
            data.extend(f.to_le_bytes());
        }
    }
    volume.write_snapshot(data).unwrap();
    source
}

#[test]
fn roi_filter_buttons_only_select_or_delete_matches_inside_manual_selection() {
    use ribbon::catalog::Tool;
    let path = std::env::temp_dir().join(format!("roi-buttons-{}.raptor-proj", std::process::id()));
    let mut cloud = node(1, true);
    let original = cloud.positions.clone();
    let mut quality = vec![1.; original.len()];
    quality[..4].fill(0.1); // Index 0 matches, but lies outside the selection.
    cloud.quality = Some(quality);
    RaptorProject { active_node_id: Some(1), nodes: vec![cloud] }
        .save(std::fs::File::create_new(&path).unwrap()).unwrap();
    let mut backend = scan_backend::MockScannerBackend::new();
    backend.send(UiCommand::Project(ProjectCmd::OpenProject(path.clone()))).unwrap();
    std::fs::remove_file(path).unwrap();
    let ctx = egui::Context::default();
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()), Box::new(backend),
        WindowState::default(), None,
    );
    app.stage = WorkflowStage::Edit;
    let id = SceneNodeId(1);
    for action in ["Abbrechen", "Treffer auswählen", "Treffer löschen"] {
        app.backend.send(UiCommand::Edit(EditCmd::SelectPoints {
            target: id, indices: vec![1, 2, 3, 4], additive: false, deselect: false,
        })).unwrap();
        app.execute_tool(Tool::Quality, &app.backend.snapshot(), &mut vec![], &mut None);
        app_frame(&mut app, &ctx);
        press(&mut app, &ctx, action);
        assert!(app.inspected_tool().is_none());
        let result = app.backend.point_cloud_buffer(id).unwrap();
        if action == "Treffer löschen" {
            assert_eq!(result.positions, [&original[..1], &original[4..]].concat());
        } else {
            assert_eq!(result.positions, original);
            let selected: Vec<_> = result.selected.iter().enumerate()
                .filter_map(|(i, &v)| v.then_some(i)).collect();
            assert_eq!(selected, if action == "Abbrechen" { vec![1, 2, 3, 4] } else { vec![1, 2, 3] });
        }
    }
}

#[test]
fn quality_preview_can_be_kept_deleted_in_viewport_or_cancelled() {
    use ribbon::catalog::Tool;
    let path = std::env::temp_dir().join(format!(
        "quality-preview-{}.raptor-proj",
        std::process::id()
    ));
    let mut cloud = node(1, true);
    let mut quality = vec![1.; cloud.positions.len()];
    quality[0] = 0.1;
    quality[1] = 0.2;
    cloud.quality = Some(quality);
    let original = cloud.positions.clone();
    RaptorProject {
        active_node_id: Some(1),
        nodes: vec![cloud],
    }
    .save(std::fs::File::create_new(&path).unwrap())
    .unwrap();
    let mut backend = scan_backend::MockScannerBackend::new();
    backend
        .send(UiCommand::Project(ProjectCmd::OpenProject(path.clone())))
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let ctx = egui::Context::default();
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(backend),
        WindowState::default(),
        None,
    );
    app.stage = WorkflowStage::Edit;
    let selected = |app: &RaptorStudioApp| {
        app.backend
            .point_cloud_buffer(SceneNodeId(1))
            .unwrap()
            .selected
            .iter()
            .filter(|&&v| v)
            .count()
    };
    let open = |app: &mut RaptorStudioApp| {
        app.execute_tool(
            Tool::Quality,
            &app.backend.snapshot(),
            &mut vec![],
            &mut None,
        );
        app_frame(app, &ctx);
        app_frame(app, &ctx);
        assert_eq!(selected(app), 1);
        assert_eq!(
            app.backend
                .point_cloud_buffer(SceneNodeId(1))
                .unwrap()
                .positions,
            original
        );
    };
    open(&mut app);
    press(&mut app, &ctx, "Abbrechen");
    assert_eq!(selected(&app), 0);
    open(&mut app);
    press(&mut app, &ctx, "Treffer auswählen");
    assert_eq!(selected(&app), 1);
    assert!(app.inspected_tool().is_none());
    app.backend
        .send(UiCommand::Edit(EditCmd::ClearSelection {
            target: SceneNodeId(1),
        }))
        .unwrap();
    open(&mut app);
    press(&mut app, &ctx, "Löschen (1)…");
    assert_eq!(app.inspected_tool(), Some(Tool::DeletePoints));
    assert_eq!(selected(&app), 1);
    assert_eq!(
        app.backend
            .point_cloud_buffer(SceneNodeId(1))
            .unwrap()
            .positions,
        original
    );
    press(&mut app, &ctx, "Auswahl löschen");
    assert_eq!(
        app.backend
            .point_cloud_buffer(SceneNodeId(1))
            .unwrap()
            .positions,
        original[1..]
    );
    app.backend.send(UiCommand::Scene(SceneCmd::Undo)).unwrap();
    assert_eq!(
        app.backend
            .point_cloud_buffer(SceneNodeId(1))
            .unwrap()
            .positions,
        original
    );
    app.backend
        .send(UiCommand::Edit(EditCmd::ClearSelection {
            target: SceneNodeId(1),
        }))
        .unwrap();
    open(&mut app);
    press(&mut app, &ctx, "Treffer löschen");
    assert_eq!(
        app.backend
            .point_cloud_buffer(SceneNodeId(1))
            .unwrap()
            .positions,
        original[1..]
    );
}

#[test]
fn edit_click_changes_only_selected_geometry() {
    let path =
        std::env::temp_dir().join(format!("edit-actions-{}.raptor-proj", std::process::id()));
    RaptorProject {
        active_node_id: Some(2),
        nodes: vec![
            node(1, true),
            node(2, true),
            node(3, false),
            node(4, false),
            retained_plane(),
        ],
    }
    .save(std::fs::File::create_new(&path).unwrap())
    .unwrap();
    let mut backend = scan_backend::MockScannerBackend::new();
    backend
        .send(UiCommand::Project(ProjectCmd::OpenProject(path.clone())))
        .unwrap();
    std::fs::remove_file(path).unwrap();
    backend
        .send(UiCommand::Mesh(MeshCmd::GoalMesh {
            source: SceneNodeId(5),
            goals: MeshGoals::BALANCED,
            topology: None,
            method: None,
        }))
        .unwrap();
    let archived = backend.snapshot().archived_variants[0].result_node;
    assert_eq!(backend.snapshot().active_node, Some(archived));
    let ctx = egui::Context::default();
    let mut app = RaptorStudioApp::new(
        &eframe::CreationContext::_new_kittest(ctx.clone()),
        Box::new(backend),
        WindowState::default(),
        None,
    );
    app.stage = WorkflowStage::Edit;
    let archive_state = |app: &RaptorStudioApp| {
        let mesh = app.backend.mesh_buffer(archived).unwrap();
        let hash = scan_io::variant_result::ResultMesh {
            positions: &mesh.positions,
            normals: &mesh.normals,
            triangles: &mesh.indices,
            quads: mesh.quad_indices.as_deref().unwrap_or_default(),
            deviation: mesh.deviation_mm.as_deref(),
        }
        .digest()
        .unwrap();
        (
            mesh.revision,
            hash,
            app.backend.snapshot().archived_variants,
        )
    };
    let frozen = archive_state(&app);
    eprintln!(
        "GoalMesh archive {archived:?}: revision {}, digest {:02x?}",
        frozen.0, frozen.1
    );
    assert!(
        app.backend
            .send(UiCommand::Mesh(MeshCmd::SmoothMesh {
                target: archived,
                iterations: 5,
                lambda: 0.5
            }))
            .unwrap_err()
            .contains("Archived")
    );
    assert_eq!(archive_state(&app), frozen);
    let geometry = |app: &RaptorStudioApp| {
        (1..=4)
            .map(|id| {
                let key = SceneNodeId(id);
                if id < 3 {
                    let p = app.backend.point_cloud_buffer(key).unwrap();
                    (p.revision, p.positions.clone())
                } else {
                    let m = app.backend.mesh_buffer(key).unwrap();
                    (m.revision, m.positions.clone())
                }
            })
            .collect::<Vec<_>>()
    };
    for label in [CLOUD, MESH] {
        let before = geometry(&app);
        press(&mut app, &ctx, label);
        assert_eq!(geometry(&app), before);
        assert_eq!(archive_state(&app), frozen);
    }
    for (id, label, wrong) in [
        (2, CLOUD, MESH),
        (4, MESH, CLOUD),
        (1, CLOUD, MESH),
        (3, MESH, CLOUD),
    ] {
        app.backend
            .send(UiCommand::Scene(SceneCmd::SelectNode(Some(SceneNodeId(
                id,
            )))))
            .unwrap();
        let before = geometry(&app);
        press(&mut app, &ctx, wrong);
        assert_eq!(archive_state(&app), frozen);
        assert_eq!(geometry(&app), before);
        press(&mut app, &ctx, label);
        // Preview updates the mask revision, never the positions.
        let preview = geometry(&app);
        for (i, (a, b)) in before.iter().zip(&preview).enumerate() {
            assert_eq!(a.1, b.1);
            assert_eq!(b.0, a.0 + u64::from(label == CLOUD && i + 1 == id as usize));
        }
        let before = preview;
        press(
            &mut app,
            &ctx,
            if label == CLOUD {
                "Treffer löschen"
            } else {
                "OK"
            },
        );
        let after = geometry(&app);
        assert_eq!(archive_state(&app), frozen);
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            if i + 1 == id as usize {
                assert_eq!(b.0, a.0 + 1);
                assert_ne!(a.1, b.1);
                if id < 3 {
                    assert!(!b.1.contains(&[60., 0., 0.]));
                }
                eprintln!(
                    "{label}: ID {id}, revision {} -> {}, vertices {} -> {}",
                    a.0,
                    b.0,
                    a.1.len(),
                    b.1.len()
                );
            } else {
                assert_eq!(a, b)
            }
        }
    }
}
