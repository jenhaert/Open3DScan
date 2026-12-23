//! Real application Egui frames with the installed eframe kittest constructors.
//! Synthetic snapshots/command sink only; never constructs a live device backend.
use super::*;
use crate::panels::mesh::variants::tests::{click, configured_panel, fixture, local_state};
use scan_api::*;
use std::sync::{Arc, Mutex};

#[path = "edit_actions_tests.rs"]
mod edit_actions_tests;

#[derive(Default)]
struct Control {
    fail_enqueue: bool,
    edits: Vec<UiCommand>,
    events: Vec<BackendEvent>,
    hole_fills: Vec<(SceneNodeId, HoleFillParams)>,
}
struct SnapshotBackend(Arc<Mutex<AppStateSnapshot>>, Arc<Mutex<Control>>);
impl ScannerBackend for SnapshotBackend {
    fn tick(&mut self, _: f32) {}
    fn snapshot(&self) -> AppStateSnapshot {
        self.0.lock().unwrap().clone()
    }
    fn send(&mut self, command: UiCommand) -> Result<(), String> {
        if matches!(command, UiCommand::Mesh(MeshCmd::SmoothMesh { .. }) | UiCommand::Edit(EditCmd::RemoveOutliers { .. })) {
            self.1.lock().unwrap().edits.push(command);
            return Ok(());
        }
        if let UiCommand::Mesh(MeshCmd::FillHoles { target, params }) = &command {
            self.1.lock().unwrap().hole_fills.push((*target, params.clone()));
        }
        if matches!(command, UiCommand::Scene(SceneCmd::ShowArchivedVariant(_)))
            && self.1.lock().unwrap().fail_enqueue
        {
            return Err("Synthetic enqueue error".into());
        }
        Ok(())
    }
    fn poll_events(&mut self) -> Vec<BackendEvent> {
        std::mem::take(&mut self.1.lock().unwrap().events)
    }
    fn camera_preview(&self, _: PreviewCamera) -> Option<&CameraPreviewFrame> {
        None
    }
    fn point_cloud_buffer(&self, _: SceneNodeId) -> Option<&PointCloudBuffer> {
        None
    }
    fn mesh_buffer(&self, _: SceneNodeId) -> Option<&MeshBuffer> {
        None
    }
}

#[test]
fn mesh_stage_is_accessible_for_surviving_results_without_cloud() {
    assert!(RaptorStudioApp::stage_enabled(
        WorkflowStage::Mesh,
        false,
        true,
        true
    ));
    assert!(RaptorStudioApp::stage_enabled(
        WorkflowStage::Edit,
        false,
        true,
        true
    ));
    assert!(!RaptorStudioApp::stage_enabled(
        WorkflowStage::Mesh,
        false,
        false,
        false
    ));
}

#[test]
fn markerless_tracking_loss_renders_utf8_status() {
    let ctx=egui::Context::default();
    let mut snap=AppStateSnapshot::default();
    snap.device.session_state=ScanSessionState::Scanning;
    snap.device.tracking_mode=TrackingMode::Geometry;
    snap.device.tracking_health=TrackingHealth::Lost;
    let message="Tracking: Registrierung verloren (400 Punkte). Zur letzten erfassten Fläche zurückkehren.";
    snap.logs.push(LogEntry{level:LogLevel::Warn,message:message.into()});
    let creation=eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app=RaptorStudioApp::new(&creation,Box::new(SnapshotBackend(Arc::new(Mutex::new(snap)),Default::default())),WindowState::default(),None);
    let text=app_frame(&mut app,&ctx);
    assert!(text.contains(&format!("{}…",message.chars().take(72).collect::<String>())),"{text}");
}

fn app_frame(app: &mut RaptorStudioApp, ctx: &egui::Context) -> String {
    app_frame_events(app, ctx, vec![])
        .into_iter()
        .map(|(t, _)| t)
        .collect::<Vec<_>>()
        .join("\n")
}

fn app_frame_events(
    app: &mut RaptorStudioApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, Pos2)> {
    let mut native_frame = eframe::Frame::_new_kittest();
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1440.0, 1800.0))),
            events,
            ..Default::default()
        },
        |ui| {
            eframe::App::ui(app, ui, &mut native_frame);
        },
    );
    out.textures_delta.clear();
    out.shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) => Some((
                t.galley.text().to_string(),
                t.visual_bounding_rect().center(),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn actual_app_dispatch_and_disconnect_clear_pending_show() {
    let ctx = egui::Context::default();
    let state = Arc::new(Mutex::new(fixture()));
    let control = Arc::new(Mutex::new(Control {
        fail_enqueue: true,
        events: vec![],
        ..Default::default()
    }));
    let creation = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = RaptorStudioApp::new(
        &creation,
        Box::new(SnapshotBackend(state.clone(), control.clone())),
        WindowState::default(),
        None,
    );
    app.mesh_panel = configured_panel(&state.lock().unwrap());
    app.stage = WorkflowStage::Metrology;
    for fail in [true, false] {
        control.lock().unwrap().fail_enqueue = fail;
        let text = app_frame_events(&mut app, &ctx, vec![]);
        let pos = text.iter().find(|(t, _)| t == "A anzeigen").unwrap().1;
        app_frame_events(
            &mut app,
            &ctx,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        assert_eq!(local_state(&app.mesh_panel).1, !fail);
        if fail {
            assert!(app_frame(&mut app, &ctx).contains("Synthetic enqueue error"));
        }
    }
    control
        .lock()
        .unwrap()
        .events
        .push(BackendEvent::ToastError(
            "backend worker disconnected".into(),
        ));
    let text = app_frame(&mut app, &ctx);
    assert!(!local_state(&app.mesh_panel).1);
    assert!(text.contains("backend worker disconnected"));
}

#[test]
fn actual_hidden_mesh_panel_frames_invalidate_epoch_deletion_and_not_source_or_undo() {
    let ctx = egui::Context::default();
    let state = Arc::new(Mutex::new(fixture()));
    let creation = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = RaptorStudioApp::new(
        &creation,
        Box::new(SnapshotBackend(
            state.clone(),
            Arc::new(Mutex::new(Control::default())),
        )),
        WindowState::default(),
        None,
    );
    let snapshot = state.lock().unwrap().clone();
    app.mesh_panel = configured_panel(&snapshot);
    click(
        &mut app.mesh_panel,
        &snapshot,
        &egui::Context::default(),
        "A anzeigen",
    );
    app.stage = WorkflowStage::Export; // MeshPanel is NOT rendered by the actual shell.
    let text = app_frame(&mut app, &ctx);
    assert!(!text.contains("Gespeicherte Varianten"));
    assert!(local_state(&app.mesh_panel).1);
    // Same path/IDs, New+Open completed before the next snapshot.
    state.lock().unwrap().project_epoch += 2;
    app_frame(&mut app, &ctx);
    assert_eq!(local_state(&app.mesh_panel), ([None; 2], false));
    app.mesh_panel = configured_panel(&state.lock().unwrap());
    let original = state.lock().unwrap().scene.clone();
    state
        .lock()
        .unwrap()
        .scene
        .retain(|n| n.id != SceneNodeId(11));
    app_frame(&mut app, &ctx);
    assert!(local_state(&app.mesh_panel).0[0].is_none());
    assert!(local_state(&app.mesh_panel).0[1].is_some());
    state.lock().unwrap().scene = original; // Undo republishes geometry.
    app_frame(&mut app, &ctx);
    assert!(local_state(&app.mesh_panel).0[0].is_none());
    let mut source = state.lock().unwrap().scene[0].clone();
    source.id = SceneNodeId(1);
    source.kind = SceneNodeKind::PointCloud;
    state.lock().unwrap().scene.push(source);
    app_frame(&mut app, &ctx);
    state
        .lock()
        .unwrap()
        .scene
        .retain(|n| n.id != SceneNodeId(1));
    app_frame(&mut app, &ctx);
    assert!(local_state(&app.mesh_panel).0[1].is_some());
    app.stage = WorkflowStage::Mesh;
    let text = app_frame(&mut app, &ctx);
    assert!(!text.contains("Gespeicherte Varianten"));
    assert!(!text.contains("Abweichungsanalyse"));
    assert!(text.contains("Löcher schließen"));
    app.stage = WorkflowStage::Metrology;
    let text = app_frame(&mut app, &ctx);
    assert!(text.contains("Gespeicherte Varianten"));
    assert!(text.contains("A wählen"));
    assert!(text.contains("Abweichungsanalyse"));
}

#[test]
fn mesh_ribbon_is_contextual_and_only_auto_fill_edits_the_selected_mesh() {
    let ctx = egui::Context::default();
    let mut snap = fixture();
    let mut editable = snap.scene[0].clone();
    editable.id = SceneNodeId(99);
    snap.scene.push(editable);
    snap.active_node = Some(SceneNodeId(11)); // archived
    let state = Arc::new(Mutex::new(snap));
    let control = Arc::new(Mutex::new(Control::default()));
    let creation = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = RaptorStudioApp::new(
        &creation,
        Box::new(SnapshotBackend(state.clone(), control.clone())),
        WindowState::default(),
        None,
    );
    const AUTO: &str = "Löcher automatisch schließen";
    let press = |app: &mut RaptorStudioApp, label| {
        let (_, pos) = app_frame_events(app, &ctx, vec![])
            .into_iter()
            .find(|(t, _)| t == label)
            .unwrap_or_else(|| panic!("missing {label}"));
        let mut events = vec![egui::Event::PointerMoved(pos)];
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        app_frame_events(app, &ctx, events);
    };
    app.stage = WorkflowStage::Metrology;
    assert!(!app_frame(&mut app, &ctx).contains("Pinsel glätten"));
    app.stage = WorkflowStage::Mesh;
    press(&mut app, AUTO);
    state.lock().unwrap().active_node = Some(SceneNodeId(99));
    press(&mut app, "Pinsel glätten");
    press(&mut app, "Löcher füllen");
    assert!(control.lock().unwrap().hole_fills.is_empty());
    press(&mut app, AUTO);
    let control = control.lock().unwrap();
    assert_eq!(control.hole_fills.len(), 1);
    assert_eq!(control.hole_fills[0].0, SceneNodeId(99));
    assert_eq!(control.hole_fills[0].1.max_perimeter_mm, 40.0);
}
