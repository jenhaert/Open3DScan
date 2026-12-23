//! Project Persistence (`.raptor-proj`) and 3D/CAD Export inspector.

use std::path::PathBuf;

use egui::RichText;
use scan_api::{ExportFormat, ProjectCmd, SceneNodeId, SceneNodeKind, UiCommand};

use super::PanelCtx;
use super::file_dialog::{AsyncFileDialog, format_meta, sanitize_filename};
use crate::theme::TEXT_MUTED;
use crate::ui_kit::{card, primary_button, secondary_button, section_title, target_badge};

enum ExportDialogAction {
    ExportNow {
        target: SceneNodeId,
        format: ExportFormat,
    },
    PickExportPath,
    SaveProject,
    OpenProject,
    ExportPortable,
    ImportPortable,
}

fn can_save_project(snapshot: &scan_api::AppStateSnapshot) -> bool {
    !snapshot.scene.is_empty() || snapshot.capture_integrity_report.is_some()
}

pub struct ExportPanel {
    project_path: String,
    export_path: String,
    format: ExportFormat,
    dialog: AsyncFileDialog<ExportDialogAction>,
}

impl Default for ExportPanel {
    fn default() -> Self {
        let dialog = AsyncFileDialog::default();
        let dir = dialog.last_dir().to_path_buf();
        Self {
            project_path: dir.join("scan_session.raptor-proj").display().to_string(),
            export_path: dir.join("raptor_export.ply").display().to_string(),
            format: ExportFormat::Ply,
            dialog,
        }
    }
}

impl ExportPanel {
    /// Both real native-dialog completion and headless routing tests use this path.
    fn apply_dialog_result(
        &mut self,
        result: super::file_dialog::DialogResult<ExportDialogAction>,
        commands: &mut Vec<UiCommand>,
    ) {
        let Some(path) = result.path else {
            return;
        };
        let command = match result.payload {
            ExportDialogAction::ExportNow { target, format } => {
                self.export_path = path.display().to_string();
                ProjectCmd::ExportNode {
                    target,
                    format,
                    path,
                }
            }
            ExportDialogAction::PickExportPath => {
                self.export_path = path.display().to_string();
                return;
            }
            ExportDialogAction::SaveProject => {
                self.project_path = path.display().to_string();
                ProjectCmd::SaveProject(path)
            }
            ExportDialogAction::OpenProject => {
                self.project_path = path.display().to_string();
                ProjectCmd::OpenProject(path)
            }
            ExportDialogAction::ExportPortable => ProjectCmd::ExportPortable {
                out: path,
                extras: Vec::new(),
            },
            ExportDialogAction::ImportPortable => ProjectCmd::OpenProject(path),
        };
        commands.push(UiCommand::Project(command));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        if let Some(res) = self.dialog.poll(ui.ctx()) {
            self.apply_dialog_result(res, ctx.commands);
        }

        let active_node = ctx
            .snap
            .active_node
            .and_then(|id| ctx.snap.scene.iter().find(|n| n.id == id));

        target_badge(ui, "Export Target", active_node.map(|n| n.name.as_str()));
        ui.add_space(8.0);

        let dialog_busy = self.dialog.is_open();

        // Card 1: Export Active Node
        card(ui, |ui| {
            section_title(ui, "Export 3D / CAD File");
            ui.add_space(3.0);

            let is_mesh = active_node.is_some_and(|n| n.kind == SceneNodeKind::Mesh);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (fmt, label, ext, enabled) in [
                    (ExportFormat::Ply, "PLY", "ply", active_node.is_some()),
                    (ExportFormat::Stl, "STL", "stl", is_mesh),
                    (ExportFormat::Obj, "OBJ", "obj", is_mesh),
                    (ExportFormat::Glb, "GLB", "glb", is_mesh),
                    (
                        ExportFormat::DxfCrossSection,
                        "DXF",
                        "dxf",
                        active_node.is_some(),
                    ),
                ] {
                    let resp = ui.add_enabled(
                        enabled,
                        egui::Button::selectable(
                            self.format == fmt,
                            RichText::new(label).monospace().size(11.5),
                        ),
                    );
                    if resp.clicked() {
                        self.format = fmt;
                        let mut p = PathBuf::from(&self.export_path);
                        p.set_extension(ext);
                        self.export_path = p.display().to_string();
                    } else if !enabled {
                        resp.on_hover_text("Requires a Mesh node");
                    }
                }
            });

            if !is_mesh && active_node.is_some() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("STL / OBJ / GLB require a generated Mesh.")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
            }

            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let browse_w = 72.0;
                let edit_w =
                    (ui.available_width() - browse_w - ui.spacing().item_spacing.x).max(60.0);
                ui.add(egui::TextEdit::singleline(&mut self.export_path).desired_width(edit_w));
                if ui
                    .add_enabled(
                        !dialog_busy,
                        egui::Button::new("Browse…").min_size(egui::vec2(browse_w, 0.0)),
                    )
                    .clicked()
                {
                    let (ext, filter_label) = format_meta(self.format);
                    let suggested = active_node.map_or_else(
                        || self.export_path.clone(),
                        |n| format!("{}.{ext}", sanitize_filename(&n.name)),
                    );
                    self.dialog.pick_save(
                        format!("Choose {filter_label} Export Path"),
                        &suggested,
                        ext,
                        filter_label,
                        ExportDialogAction::PickExportPath,
                    );
                }
            });

            let can_export = !dialog_busy
                && match self.format {
                    ExportFormat::Stl | ExportFormat::Obj | ExportFormat::Glb => is_mesh,
                    _ => active_node.is_some(),
                };
            ui.add_space(6.0);
            if primary_button(ui, "Export File…", can_export).clicked()
                && let Some(node) = active_node
            {
                let (ext, filter_label) = format_meta(self.format);
                let suggested = format!("{}.{ext}", sanitize_filename(&node.name));
                self.dialog.pick_save(
                    format!("Export {} ({filter_label})", node.name),
                    &suggested,
                    ext,
                    filter_label,
                    ExportDialogAction::ExportNow {
                        target: node.id,
                        format: self.format,
                    },
                );
            }
        });

        ui.add_space(8.0);

        card(ui, |ui| {
            section_title(ui, "Portable Capture Project");
            ui.label("Current scene + original raw + derived sidecars + calibration/history + integrity report. No files are overwritten.");
            let can_export = !dialog_busy && !ctx.snap.recording_raw;
            if primary_button(ui, "Export Portable…", can_export).clicked() {
                self.dialog.pick_save(
                    "Export Portable Capture Project",
                    "capture.raptor-archive",
                    "raptor-archive",
                    "Open3DScan Portable Archive",
                    ExportDialogAction::ExportPortable,
                );
            }
            if secondary_button(
                ui,
                "Import Portable…",
                !dialog_busy && !ctx.snap.recording_raw,
            )
            .clicked()
            {
                self.dialog.pick_open(
                    "Import Portable Capture Project",
                    "capture.raptor-archive",
                    "raptor-archive",
                    "Open3DScan Portable Archive",
                    ExportDialogAction::ImportPortable,
                );
            }
            ui.small("Import verifies every entry and opens a new sibling .imported folder. Existing destinations and duplicate basenames are rejected.");
            if ctx.snap.recording_raw {
                ui.label("Stop recording before exporting or importing.");
            }
            if let Some(report) = &ctx.snap.capture_integrity_report {
                egui::CollapsingHeader::new("Capture Integrity Report")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(240.0)
                            .show(ui, |ui| {
                                ui.label(RichText::new(report).monospace());
                            });
                    });
            } else {
                ui.small("No capture integrity report available yet.");
            }
        });
        ui.add_space(8.0);

        // Card 2: Project Persistence
        card(ui, |ui| {
            section_title(ui, "Project (.raptor-proj)");
            ui.add_space(3.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.project_path)
                    .desired_width(ui.available_width()),
            );
            ui.add_space(5.0);
            ui.columns(3, |cols| {
                if secondary_button(
                    &mut cols[0],
                    "Save…",
                    !dialog_busy && can_save_project(ctx.snap),
                )
                .clicked()
                {
                    self.dialog.pick_save(
                        "Save Project",
                        &self.project_path,
                        "raptor-proj",
                        "Open3DScan Project",
                        ExportDialogAction::SaveProject,
                    );
                }
                if secondary_button(&mut cols[1], "Open…", !dialog_busy).clicked() {
                    self.dialog.pick_open(
                        "Open Project",
                        &self.project_path,
                        "raptor-proj",
                        "Open3DScan Project",
                        ExportDialogAction::OpenProject,
                    );
                }
                if secondary_button(&mut cols[2], "New", true).clicked() {
                    ctx.commands
                        .push(UiCommand::Project(ProjectCmd::NewProject));
                }
            });
        });
    }
}
#[cfg(test)]
mod portable_ui_tests {
    use super::super::file_dialog::DialogResult;
    use super::*;

    #[test]
    fn completed_capture_without_scene_can_be_saved_from_export_panel() {
        let mut snapshot = scan_api::AppStateSnapshot::default();
        assert!(!can_save_project(&snapshot));
        snapshot.capture_integrity_report =
            Some("Capture integrity: FAIL / INCOMPLETE\nRGB: MISSING".into());
        assert!(snapshot.scene.is_empty());
        assert!(
            can_save_project(&snapshot),
            "archived captures are project content even without geometry"
        );
    }

    #[test]
    fn headless_export_panel_polls_dialog_and_renders_integrity_report() {
        let mut panel = ExportPanel::default();
        let ctx = egui::Context::default();
        let snapshot = scan_api::AppStateSnapshot {
            capture_integrity_report: Some("RawRecordReplay: PASS; RGB: MISSING".into()),
            ..Default::default()
        };
        panel
            .dialog
            .complete_for_test(super::super::file_dialog::DialogResult {
                path: Some(PathBuf::from("offline.raptor-archive")),
                payload: ExportDialogAction::ExportPortable,
            });
        let mut commands = Vec::new();
        let mut fit_node = None;
        let mut interaction = crate::interaction::ViewportInteraction::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 1800.0),
                )),
                ..Default::default()
            },
            |ui| {
                panel.ui(
                    ui,
                    &mut PanelCtx {
                        snap: &snapshot,
                        commands: &mut commands,
                        fit_node: &mut fit_node,
                        selected_points: 0,
                        interaction: &mut interaction,
                    },
                );
            },
        );
        output.textures_delta.clear(); // Headless test intentionally has no renderer.
        assert!(
            matches!(&commands[0],UiCommand::Project(ProjectCmd::ExportPortable {out,..}) if out==&PathBuf::from("offline.raptor-archive"))
        );
        let rendered: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::epaint::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        assert!(
            rendered.iter().any(|t| t.contains("Export Portable")),
            "{rendered:?}"
        );
        assert!(rendered.iter().any(|t| t.contains("Import Portable")));
        assert!(
            rendered
                .iter()
                .any(|t| t.contains("RawRecordReplay: PASS; RGB: MISSING"))
        );
    }

    #[test]
    fn portable_ui_save_export_relocate_import_open_replays_original_artifacts() {
        use scan_api::ScannerBackend;
        use scan_io::{derived::*, project::*, raw_recording::*};
        use std::{fs::File, io::BufReader};
        let root = std::env::temp_dir().join(format!("portable-ui-e2e-{}", std::process::id()));
        // All generated data is synthetic and isolated from user captures.
        std::fs::create_dir(&root).unwrap();
        let original = root.join("original");
        let relocated = root.join("unrelated-relocation");
        std::fs::create_dir(&original).unwrap();
        std::fs::create_dir(&relocated).unwrap();
        let raw = original.join("synthetic.raptor-raw");
        let raw_record = RawRecord {
            kind: StreamKind::Ir1,
            width: 2,
            height: 1,
            fourcc: u32::from_le_bytes(*b"GREY"),
            sequence: 7,
            timestamp_us: 100,
            payload: vec![17, 29],
        };
        let mut writer = RawWriter::create(File::create(&raw).unwrap()).unwrap();
        writer.write_record(&raw_record).unwrap();
        writer.write_end_record(101).unwrap();
        drop(writer);
        let raw_before = std::fs::read(&raw).unwrap();
        let derived = raw.with_extension("raptor-derv");
        let frame = DerivedRecord::Frame(FrameDerived {
            frame_seq: 7,
            timestamp_us: 100,
            pose: [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.],
            tracking_quality: 0.8,
            points: vec![[1., 2., 3.]],
            normals: vec![[0., 0., 1.]],
            sigmas_mm: vec![],
        });
        let mut writer = DerivedWriter::create(
            File::create(&derived).unwrap(),
            &RawReference {
                name: "synthetic.raptor-raw".into(),
                size_bytes: raw_before.len() as u64,
                crc32: crc32(&raw_before),
            },
        )
        .unwrap();
        writer.write_record(&frame).unwrap();
        writer.finish().unwrap();
        let derived_before = std::fs::read(&derived).unwrap();
        let report = scan_io::capture_integrity::inspect_capture(&raw, Some(&derived))
            .unwrap()
            .to_text();
        assert!(report.contains("RGB: MISSING"));
        assert!(report.contains("UNKNOWN sigma=1"));
        std::fs::write(raw.with_extension("integrity.txt"), &report).unwrap();
        let mut backend = scan_backend::MockScannerBackend::new();
        let seed = original.join("seed.raptor-proj");
        backend
            .send(UiCommand::Project(ProjectCmd::SaveProject(seed.clone())))
            .unwrap();
        let (mut project, _) =
            RaptorProject::load_with_metadata(BufReader::new(File::open(&seed).unwrap())).unwrap();
        assert!(!project.nodes.is_empty());
        for id in [21, 22] {
            project.nodes[0].iterations.push(ProjectIteration {
                id,
                created_us: 100 + id as i64,
                algorithm: "capture-rc/1:synthetic-ui-routing-fixture".into(),
                calibration_ref: "synthetic-test-context-not-hardware".into(),
                source_raw: Some(raw.to_str().unwrap().into()),
                goals: [0.; 8],
                vertex_count: 1,
                face_count: 0,
                deviation_rms_mm: 0.,
                edge_dihedral_deg: 0.,
                detail: None,
            });
        }
        project
            .save_with_metadata(
                File::create(&seed).unwrap(),
                &ProjectCaptureMetadata {
                    // Capture RC projects record explicit artifact ownership.
                    // Do not rely on filename inference that would also attach
                    // unrelated preexisting sidecars after publication failure.
                    dependencies: vec![
                        scan_io::project::ProjectDependency {
                            path: raw.to_str().unwrap().into(),
                            kind: scan_io::archive::ArchiveEntryKind::RawRecording,
                        },
                        scan_io::project::ProjectDependency {
                            path: derived.to_str().unwrap().into(),
                            kind: scan_io::archive::ArchiveEntryKind::Derived,
                        },
                        scan_io::project::ProjectDependency {
                            path: raw.with_extension("integrity.txt").to_str().unwrap().into(),
                            kind: scan_io::archive::ArchiveEntryKind::Other,
                        },
                    ],
                    integrity_report: Some(report.clone()),
                    cylinders: Vec::new(),
                },
            )
            .unwrap();
        let mut panel = ExportPanel::default();
        let ctx = egui::Context::default();
        let mut route = |action, path: PathBuf, backend: &mut scan_backend::MockScannerBackend| {
            panel.dialog.complete_for_test(DialogResult {
                path: Some(path),
                payload: action,
            });
            let snapshot = backend.snapshot();
            let mut commands = Vec::new();
            let mut fit_node = None;
            let mut interaction = crate::interaction::ViewportInteraction::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                panel.ui(
                    ui,
                    &mut PanelCtx {
                        snap: &snapshot,
                        commands: &mut commands,
                        fit_node: &mut fit_node,
                        selected_points: 0,
                        interaction: &mut interaction,
                    },
                );
            });
            output.textures_delta.clear();
            assert_eq!(commands.len(), 1);
            for command in commands {
                backend.send(command).unwrap();
            }
        };
        route(ExportDialogAction::OpenProject, seed, &mut backend);
        let saved = original.join("saved.raptor-proj");
        route(ExportDialogAction::SaveProject, saved.clone(), &mut backend);
        let archive = original.join("portable.raptor-archive");
        route(
            ExportDialogAction::ExportPortable,
            archive.clone(),
            &mut backend,
        );
        assert_eq!(backend.snapshot().project_path.as_ref(), Some(&saved));
        assert_eq!(std::fs::read(&raw).unwrap(), raw_before);
        assert_eq!(std::fs::read(&derived).unwrap(), derived_before);
        let moved = relocated.join("moved.raptor-archive");
        std::fs::rename(archive, &moved).unwrap();
        std::fs::remove_dir_all(&original).unwrap();
        route(ExportDialogAction::ImportPortable, moved, &mut backend);
        let imported = backend.snapshot().project_path.unwrap();
        route(
            ExportDialogAction::OpenProject,
            imported.clone(),
            &mut backend,
        );
        let (project, metadata) =
            RaptorProject::load_with_metadata(File::open(&imported).unwrap()).unwrap();
        assert_eq!(metadata.integrity_report.as_deref(), Some(report.as_str()));
        assert_eq!(
            backend.snapshot().capture_integrity_report.as_deref(),
            Some(report.as_str())
        );
        assert_eq!(
            project.nodes[0]
                .iterations
                .iter()
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            vec![21, 22]
        );
        assert!(
            project.nodes[0]
                .iterations
                .iter()
                .all(|i| i.source_raw.as_deref() == Some("synthetic.raptor-raw")
                    && i.calibration_ref == "synthetic-test-context-not-hardware")
        );
        let imported_dir = imported.parent().unwrap();
        assert_eq!(metadata.dependencies.len(), 3);
        for dep in &metadata.dependencies {
            assert!(imported_dir.join(&dep.path).is_file());
        }
        assert_eq!(
            std::fs::read(imported_dir.join("synthetic.raptor-raw")).unwrap(),
            raw_before
        );
        assert_eq!(
            std::fs::read(imported_dir.join("synthetic.raptor-derv")).unwrap(),
            derived_before
        );
        let mut reader =
            RawReader::open(File::open(imported_dir.join("synthetic.raptor-raw")).unwrap())
                .unwrap();
        assert_eq!(reader.next_record().unwrap(), Some(raw_record));
        assert_eq!(
            reader.next_record().unwrap().unwrap().kind,
            StreamKind::RecordingEnd
        );
        assert!(reader.next_record().unwrap().is_none());
        let mut reader =
            DerivedReader::open(File::open(imported_dir.join("synthetic.raptor-derv")).unwrap())
                .unwrap();
        assert_eq!(reader.next_record().unwrap(), Some(frame));
        assert!(reader.next_record().unwrap().is_none());
        let replay = scan_io::capture_integrity::inspect_capture(
            &imported_dir.join("synthetic.raptor-raw"),
            Some(&imported_dir.join("synthetic.raptor-derv")),
        )
        .unwrap();
        assert!(
            replay.raw_record_replay_passed
                && replay.derived.replay_passed
                && replay.derived.raw_reference_matches
        );
        assert!(
            !replay.passed(),
            "missing streams/unknown sigma must remain visible after relocation"
        );
        println!(
            "headless egui dialog→UI command→mock backend save/export/relocate/import/open + raw/derived record replay: {}",
            root.display()
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn portable_native_dialog_result_routes_real_backend_commands_and_cancel_is_noop() {
        let mut panel = ExportPanel::default();
        let mut commands = Vec::new();
        let path = PathBuf::from("/chosen/session.raptor-archive");
        panel.apply_dialog_result(
            DialogResult {
                path: Some(path.clone()),
                payload: ExportDialogAction::ExportPortable,
            },
            &mut commands,
        );
        assert!(
            matches!(&commands[0], UiCommand::Project(ProjectCmd::ExportPortable {out,extras}) if out==&path && extras.is_empty())
        );
        panel.apply_dialog_result(
            DialogResult {
                path: Some(path.clone()),
                payload: ExportDialogAction::ImportPortable,
            },
            &mut commands,
        );
        assert!(matches!(&commands[1], UiCommand::Project(ProjectCmd::OpenProject(p)) if p==&path));
        panel.apply_dialog_result(
            DialogResult {
                path: None,
                payload: ExportDialogAction::ExportPortable,
            },
            &mut commands,
        );
        assert_eq!(commands.len(), 2);
    }
}
