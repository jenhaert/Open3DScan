//! Meshing & Surface Repair inspector — TSDF-first, goal-directed.
//!
//! Primary control is an interactive radar diagram over eight target axes
//! (Kantenschärfe, Flächenglättung, Gratunterdrückung, Detailerhalt,
//! Maß-/Formtreue, Rundungen, Konturschließung, Vereinfachung). The goals derive
//! the concrete algorithm recipe (extraction method, quality-adaptive smoothing,
//! burr suppression, edge sharpening, hole filling, decimation). Reconstruction
//! runs directly on the retained scan-time TSDF volume, including an edit mask
//! for deleted point cloud regions, and produces a colored deviation analysis
//! against the original scan surface. The previous technical controls live on
//! unchanged in the collapsible expert mode.

use egui::{Color32, Pos2, RichText, Sense, Stroke, Vec2};

use scan_api::resolution::{normalize_voxel_mm, ResolutionMode, MAX_VOXEL_MM, MIN_VOXEL_MM};
use scan_api::{
    DecimateParams, HoleFillParams, MeshCmd, MeshGoals, MeshOutputTopology, MeshParams,
    ReconstructionMethod, SceneNodeKind, UiCommand,
};

use super::PanelCtx;
pub(crate) mod variants;
mod precision;
mod features;
use crate::theme::{
    ACCENT_CYAN, BORDER_SUBTLE, STATUS_GREEN, STATUS_RED, STATUS_YELLOW, TEXT_MUTED, TEXT_SECONDARY,
};
use crate::ui_kit::{
    card, collapsible_card, format_count, labeled_slider, metric_tile_colored, primary_button,
    secondary_button, section_title, segmented_pills, target_badge,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmoothPreset {
    None,
    Low,
    Medium,
    High,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoalPreset {
    Metrology,
    Balanced,
    Organic,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolutionModeTag {
    Fixed,
    Adaptive,
}

#[derive(Clone, Copy, PartialEq)]
enum GapMode { Profile, Off, Small }

fn reconstruction(command: MeshCmd, limit: Option<f32>) -> UiCommand {
    UiCommand::Mesh(match limit {
        Some(max_perimeter_mm) => MeshCmd::WithHoleLimit { max_perimeter_mm, command: Box::new(command) },
        None => command,
    })
}

pub struct MeshPanel {
    gap_mode: GapMode,
    gap_mm: f32,
    precision: precision::Editor,
    #[cfg(feature = "experimental-t14")]
    measured_dialog: super::file_dialog::AsyncFileDialog<(u64, ResolutionMode)>,
    variants: variants::SavedVariants,
    analysis_reference: Option<scan_api::SceneNodeId>,
    reference_epoch: Option<u64>,
    goals: MeshGoals,
    preset: GoalPreset,
    topology: MeshOutputTopology,
    method: ReconstructionMethod,
    /// Shared TSDF resolution mode (mirrors `AppStateSnapshot::mesh_resolution`,
    /// routed through `scan_api::resolution`).
    resolution_mode: ResolutionMode,
    /// Last `mesh_resolution` seen in a snapshot; lets externally applied changes
    /// (project load) override the local selector.
    last_seen_snap_resolution: Option<ResolutionMode>,
    // --- Expert mode (previous technical controls) ---
    watertight: bool,
    poisson_depth: u32,
    max_hole_perimeter_mm: f32,
    curvature_continuous: bool,
    smooth_preset: SmoothPreset,
    smooth_iterations: u32,
    smooth_lambda: f32,
    decimate_keep_ratio: f32,
    preserve_sharp_edges: bool,
}

impl Default for MeshPanel {
    fn default() -> Self {
        Self {
            #[cfg(feature = "experimental-t14")]
            measured_dialog: Default::default(),
            variants: variants::SavedVariants::default(),
            precision: Default::default(),
            gap_mode: GapMode::Profile,
            gap_mm: 6.,
            analysis_reference: None,
            reference_epoch: None,
            goals: MeshGoals::default(),
            preset: GoalPreset::Balanced,
            topology: MeshOutputTopology::Triangles,
            method: ReconstructionMethod::SurfaceNets,
            resolution_mode: ResolutionMode::Fixed { voxel_mm: 0.5 },
            last_seen_snap_resolution: None,
            watertight: true,
            poisson_depth: 9,
            max_hole_perimeter_mm: 40.0,
            curvature_continuous: true,
            smooth_preset: SmoothPreset::Medium,
            smooth_iterations: 5,
            smooth_lambda: 0.50,
            decimate_keep_ratio: 0.5,
            preserve_sharp_edges: true,
        }
    }
}

/// Keep the numeric field editable for exact sub-millimetre sizes.
fn voxel_size_input(ui: &mut egui::Ui, label: &str, value: &mut f32) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.spacing_mut().slider_width = 100.0;
        ui.add(egui::Slider::new(value, MIN_VOXEL_MM..=MAX_VOXEL_MM)
            .custom_parser(super::scan::parse_mm).suffix(" mm").fixed_decimals(3)).changed()
    }).inner
}

/// Interactive eight-axis goal radar with draggable handles.
fn goal_radar(ui: &mut egui::Ui, goals: &mut MeshGoals) {
    let size = Vec2::new(ui.available_width(), 224.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let center = Pos2::new(rect.center().x, rect.center().y + 4.0);
    let radius = (rect.height() * 0.5 - 30.0).max(40.0);
    let accent_dim =
        Color32::from_rgba_unmultiplied(ACCENT_CYAN.r(), ACCENT_CYAN.g(), ACCENT_CYAN.b(), 36);

    let axis_dir = |k: usize| -> Vec2 {
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * (std::f32::consts::TAU / 8.0);
        Vec2::new(a.cos(), a.sin())
    };
    let point_at =
        |k: usize, v: f32| -> Pos2 { center + axis_dir(k) * (radius * (0.10 + 0.90 * v)) };

    // Guide rings at 25/50/75/100 %.
    for &f in &[0.25_f32, 0.5, 0.75, 1.0] {
        let pts: Vec<Pos2> = (0..8)
            .map(|k| center + axis_dir(k) * (radius * f))
            .collect();
        painter.add(egui::Shape::convex_polygon(
            pts,
            Color32::TRANSPARENT,
            Stroke::new(1.0, BORDER_SUBTLE),
        ));
    }
    // Spokes + axis labels.
    for k in 0..8 {
        painter.line_segment(
            [center, center + axis_dir(k) * radius],
            Stroke::new(1.0, BORDER_SUBTLE),
        );
        let lp = center + axis_dir(k) * (radius + 15.0);
        painter.text(
            lp,
            egui::Align2::CENTER_CENTER,
            MeshGoals::axis_short(k),
            egui::FontId::proportional(10.5),
            TEXT_SECONDARY,
        );
    }

    // Value polygon + draggable handles.
    let pts: Vec<Pos2> = (0..8).map(|k| point_at(k, goals.get(k))).collect();
    painter.add(egui::Shape::convex_polygon(
        pts.clone(),
        accent_dim,
        Stroke::new(1.6, ACCENT_CYAN),
    ));
    for hp in &pts {
        painter.circle_filled(*hp, 3.6, Color32::WHITE);
        painter.circle_stroke(*hp, 3.6, Stroke::new(1.2, ACCENT_CYAN));
    }

    // Drag: assign the pointer's radial value to the nearest axis.
    if let Some(p) = resp.interact_pointer_pos()
        && resp.dragged()
    {
        let d = p - center;
        let ang = d.angle();
        let mut best_k = 0usize;
        let mut best_diff = f32::MAX;
        for k in 0..8 {
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 * (std::f32::consts::TAU / 8.0);
            let mut diff = (ang - a).abs();
            if diff > std::f32::consts::PI {
                diff = std::f32::consts::TAU - diff;
            }
            if diff < best_diff {
                best_diff = diff;
                best_k = k;
            }
        }
        let v = ((d.length() / radius) - 0.10) / 0.90;
        goals.set(best_k, v);
    }
    resp.on_hover_cursor(egui::CursorIcon::Crosshair)
        .on_hover_text("Zielprofil ziehen: Regler zur gewünschten Achse ziehen");
}

fn dev_color(mm: f32) -> Color32 {
    let a = mm.abs();
    if a < 0.05 {
        STATUS_GREEN
    } else if a < 0.15 {
        STATUS_YELLOW
    } else {
        STATUS_RED
    }
}

fn source_cloud(snap: &scan_api::AppStateSnapshot) -> Option<&scan_api::SceneNode> {
    snap.active_node.and_then(|id| {
        snap.scene
            .iter()
            .find(|n| n.id == id && n.kind == SceneNodeKind::PointCloud)
    })
}

fn editable_mesh(snap: &scan_api::AppStateSnapshot) -> Option<&scan_api::SceneNode> {
    snap.active_node
        .and_then(|id| snap.scene.iter().find(|n| n.id == id && n.kind == SceneNodeKind::Mesh))
        .filter(|mesh| !snap.archived_variants.iter().any(|v| v.result_node == mesh.id))
        .filter(|mesh| !snap.precision_history.iter().any(|v| v.result == Some(mesh.id)))
        .filter(|mesh| !snap.feature_meshes.iter().any(|v| v.result == mesh.id))
}

impl MeshPanel {
    pub(super) fn smooth_action(
        &self,
        ui: &mut egui::Ui,
        snap: &scan_api::AppStateSnapshot,
        commands: &mut Vec<UiCommand>,
        label: &str,
    ) {
        let target = super::edit::action_target(snap, SceneNodeKind::Mesh).and_then(|node| {
            if self.smooth_iterations == 0 {
                Err("Glättung aus – unter Netz eine Stärke wählen.".into())
            } else {
                Ok(node)
            }
        });
        let settings = format!("Taubin · {} Durchläufe · λ {:.2}", self.smooth_iterations, self.smooth_lambda);
        if let Some(target) = super::edit::action_button(ui, label, target, settings) {
            commands.push(UiCommand::Mesh(MeshCmd::SmoothMesh {
                target,
                iterations: self.smooth_iterations,
                lambda: self.smooth_lambda,
            }));
        }
    }

    fn gap_limit(&self) -> Option<f32> {
        match self.gap_mode {
            GapMode::Profile => None,
            GapMode::Off => Some(0.),
            GapMode::Small => Some(self.gap_mm),
        }
    }

    fn goal_mesh_command(&self, source: scan_api::SceneNodeId) -> UiCommand {
        reconstruction(MeshCmd::GoalMesh {
            source,
            goals: self.goals,
            topology: Some(self.topology),
            method: Some(self.method),
        },self.gap_limit())
    }

    fn fill_holes_command(&self, target: scan_api::SceneNodeId) -> UiCommand {
        UiCommand::Mesh(MeshCmd::FillHoles {
            target,
            params: HoleFillParams {
                max_perimeter_mm: self.max_hole_perimeter_mm,
                curvature_continuous: self.curvature_continuous,
            },
        })
    }

    pub(crate) fn ui_ribbon(
        &self,
        ui: &mut egui::Ui,
        snap: &scan_api::AppStateSnapshot,
        mesh: Option<&scan_api::MeshBuffer>,
        hole_tool: &mut crate::hole_tool::HoleTool,
        commands: &mut Vec<UiCommand>,
    ) {
        let ready = snap.active_job.is_none()
            && snap.device.session_state != scan_api::ScanSessionState::Scanning;
        let source = source_cloud(snap);
        let target = crate::hole_tool::HoleTool::target(snap);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("NETZWERKZEUGE").strong().color(ACCENT_CYAN));
            ui.separator();
            if ui
                .add_enabled(
                    ready && source.is_some() && !self.precision.open,
                    egui::Button::new(RichText::new("Vernetzen").strong()),
                )
                .on_disabled_hover_text("Eine Quell-Punktwolke wählen und laufende Verarbeitung abwarten.")
                .clicked()
                && let Some(source) = source
            {
                commands.push(self.goal_mesh_command(source.id));
            }
            if ui
                .add_enabled(
                    ready && target.is_some(),
                    egui::Button::new("Löcher automatisch schließen"),
                )
                .on_hover_text("Verwendet Lochumfang und Füllmethode aus „Netz reparieren“.")
                .on_disabled_hover_text("Ein bearbeitbares, ungesperrtes Netz wählen und laufende Verarbeitung abwarten.")
                .clicked()
                && let Some(target) = target
            {
                commands.push(self.fill_holes_command(target.id));
            }
            if ui.add_enabled(mesh.is_some() || hole_tool.active,
                egui::Button::new("Löcher füllen").selected(hole_tool.active))
                .on_hover_text("Lochrand im 3D-View auswählen, Vorschau prüfen und einzeln füllen.")
                .on_disabled_hover_text("Ein sichtbares, bearbeitbares Netz auswählen.")
                .clicked()
            {
                if hole_tool.active { hole_tool.close(); } else { hole_tool.active = true; }
                ui.ctx().request_repaint();
            }
            ui.separator();
            ui.label(RichText::new("Geplant").small().color(TEXT_MUTED));
            ui.add_enabled(false, egui::Button::new("Pinsel glätten"))
                .on_disabled_hover_text("Punktuell über die Oberfläche malen; noch nicht verfügbar.");
        });
        hole_tool.controls(ui, mesh, commands);
    }

    /// Called after every application snapshot, including while this panel is hidden.
    pub fn sync_snapshot(&mut self, snap: &scan_api::AppStateSnapshot) {
        self.variants.sync_snapshot(snap);
        if self.reference_epoch != Some(snap.project_epoch)
            || self.last_seen_snap_resolution != Some(snap.mesh_resolution)
        {
            self.resolution_mode = snap.mesh_resolution;
            self.last_seen_snap_resolution = Some(snap.mesh_resolution);
        }
        if self.reference_epoch.is_some_and(|epoch| epoch != snap.project_epoch)
            || self.analysis_reference.is_some_and(|id| !snap.scene.iter().any(|n| n.id == id && n.kind == SceneNodeKind::PointCloud)) {
            self.analysis_reference = None;
        }
        self.reference_epoch = Some(snap.project_epoch);
    }

    pub fn backend_error(&mut self, message: &str) {
        self.variants.fail_pending(message);
    }

    pub fn show_send_result(&mut self, request: Option<scan_api::ArchivedVariantShow>, result: &Result<(), String>) {
        self.variants.send_result(request, result);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        self.sync_snapshot(ctx.snap);
        #[cfg(feature = "experimental-t14")]
        if let Some(result) = self.measured_dialog.poll(ui.ctx())
            && let Some(raw) = result.path
            && result.payload.0 == ctx.snap.project_epoch
        {
            ctx.commands.push(UiCommand::Mesh(MeshCmd::ReconstructMeasured {
                derived: raw.with_extension("raptor-derv"), raw,
                project_epoch: result.payload.0, mode: result.payload.1,
            }));
        }
        if let Some(job) = &ctx.snap.active_job {
            ui.label(&job.label);
            ui.disable();
        }
        card(ui, |ui| {
            section_title(ui, "Voxelauflösung · Mesh");
            ui.small("Raster für die Neufusion im Expertenmodus. Kein maximaler Punktabstand. Das Zielprofil nutzt bei vorhandener TSDF-Quelle deren Raster.");
            let dev = &ctx.snap.device;
            ui.small(match dev.live_resolution {
                ResolutionMode::Fixed { voxel_mm } => format!("Live Fusion: Fix {voxel_mm:.3} mm"),
                ResolutionMode::Adaptive { min_mm, max_mm } => format!("Live Fusion: {min_mm:.3}–{max_mm:.3} mm"),
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Auflösung").size(10.5).color(TEXT_MUTED));
                let mode_tag = match self.resolution_mode {
                    ResolutionMode::Fixed { .. } => ResolutionModeTag::Fixed,
                    ResolutionMode::Adaptive { .. } => ResolutionModeTag::Adaptive,
                };
                if let Some(tag) = segmented_pills(
                    ui,
                    mode_tag,
                    &[
                        (ResolutionModeTag::Fixed, "Fix"),
                        (ResolutionModeTag::Adaptive, "Adaptiv"),
                    ],
                ) {
                    let new_mode = match tag {
                        ResolutionModeTag::Fixed => {
                            let voxel_mm = match self.resolution_mode {
                                ResolutionMode::Fixed { voxel_mm } => voxel_mm,
                                ResolutionMode::Adaptive { min_mm, .. } => min_mm,
                            };
                            ResolutionMode::Fixed { voxel_mm }
                        }
                        ResolutionModeTag::Adaptive => match self.resolution_mode {
                            ResolutionMode::Fixed { voxel_mm } => {
                                let max_mm = voxel_mm.max(2.0 * MIN_VOXEL_MM);
                                ResolutionMode::Adaptive {
                                    min_mm: (max_mm * 0.5).min(scan_api::resolution::ADAPTIVE_DEFAULT_MIN_MM), max_mm,
                                }
                            },
                            ResolutionMode::Adaptive { min_mm, max_mm } => {
                                ResolutionMode::Adaptive { min_mm, max_mm }
                            }
                        },
                    };
                    self.resolution_mode = new_mode;
                    ctx.commands.push(UiCommand::Mesh(MeshCmd::SetResolution { mode: new_mode }));
                }
            });
            match self.resolution_mode {
                ResolutionMode::Fixed { voxel_mm } => {
                    let mut requested = voxel_mm;
                    if voxel_size_input(ui, "Voxelgröße", &mut requested) {
                        let norm = normalize_voxel_mm(requested);
                        self.resolution_mode = ResolutionMode::Fixed {
                            voxel_mm: norm.effective_mm,
                        };
                        ctx.commands.push(UiCommand::Mesh(MeshCmd::SetResolution {
                                mode: self.resolution_mode,
                            }));
                    }
                    let unlocked = matches!(dev.session_state, scan_api::ScanSessionState::Ready | scan_api::ScanSessionState::Disconnected);
                    if ui.add_enabled(unlocked && dev.live_resolution != self.resolution_mode,
                        egui::Button::new("Für nächsten Live-Scan übernehmen")).clicked() {
                        super::scan::set_fixed_live(requested, ctx.commands);
                    }
                    let norm = normalize_voxel_mm(requested);
                    if norm.clamped {
                        ui.label(
                            RichText::new(format!(
                                "→ effektiv {:.2} mm (angefordert {:.2} mm außerhalb der Domain)",
                                norm.effective_mm, norm.requested_mm
                            ))
                            .size(9.5)
                            .color(STATUS_YELLOW),
                        );
                    } else if norm.experimental {
                        ui.label(
                            RichText::new("experimentelle Feinauflösung (<0.10 mm) — auf Raptor-Daten noch nicht validiert")
                                .size(9.5)
                                .color(STATUS_YELLOW),
                        );
                    }
                }
                ResolutionMode::Adaptive { min_mm, max_mm } => {
                    #[cfg(feature = "experimental-t14")]
                    {
                        let (mut lo, mut hi) = (min_mm, max_mm);
                        let changed_lo = voxel_size_input(ui, "Minimum", &mut lo);
                        let changed_hi = voxel_size_input(ui, "Maximum", &mut hi);
                        if changed_lo || changed_hi {
                            if changed_lo { hi = hi.max(lo); } else { lo = lo.min(hi); }
                            self.resolution_mode = ResolutionMode::Adaptive { min_mm: lo, max_mm: hi };
                            ctx.commands.push(UiCommand::Mesh(MeshCmd::SetResolution { mode: self.resolution_mode }));
                        }
                        if let ResolutionMode::Adaptive { min_mm, max_mm } = self.resolution_mode
                            && let Ok((fine, coarse)) = (scan_api::AdaptiveRange { min_mm, max_mm }).two_level_mm()
                        {
                            ui.label(format!("Zellstufen: fein {fine:.3} mm · grob {coarse:.3} mm"));
                        }
                        ui.label("Adaptiv gilt nur für die qualitätsgewichtete Wiederrekonstruktion unten.");
                    }
                    #[cfg(not(feature = "experimental-t14"))]
                    ui.label(
                        RichText::new(format!(
                            "Adaptiv {:.2}–{:.2} mm — Schnittstelle bereit, adaptive Fusion folgt (Stage 3)",
                            min_mm, max_mm
                        ))
                        .size(9.5)
                        .color(TEXT_MUTED),
                    );
                }
            }

        });
        #[cfg(feature = "experimental-t14")]
        card(ui, |ui| {
            section_title(ui, "Qualitätsgewichtete Wiederrekonstruktion (experimentell)");
            use crate::interaction::VoxelDisplay;
            ui.label("Voxel im 3D-View");
            if let Some(display) = segmented_pills(ui, ctx.interaction.voxel_display, &[
                (VoxelDisplay::Off, "Aus"),
                (VoxelDisplay::Reference, "Größenvorschau"),
                (VoxelDisplay::Reconstructed, "Ergebniszellen"),
            ]) {
                ctx.interaction.voxel_display = display;
            }
            match ctx.interaction.voxel_display {
                VoxelDisplay::Off => {},
                VoxelDisplay::Live => { ui.label("Live-Diagnose aktiv · Scan → Live Fusion"); },
                VoxelDisplay::Reference => { ui.label("Maßstäbliche Vergleichswürfel aus den Einstellungen, keine rekonstruierten Zellen."); },
                VoxelDisplay::Reconstructed => { ui.label("Stichprobe der tatsächlichen Zellen des zuletzt berechneten, ausgewählten Netzes. Grob: Gold, fein: Türkis."); },
            }
            if secondary_button(ui, "Voxel-Detailzoom", ctx.interaction.voxel_display != VoxelDisplay::Off).clicked() {
                ctx.interaction.focus_voxels = true;
            }
            ui.label("Wähle die Raw-Datei. Der gleichnamige Derived-Sidecar muss gültige Posen, Normalen und Messunsicherheiten enthalten.");
            let mode = self.resolution_mode;
            let valid = match mode {
                ResolutionMode::Fixed { voxel_mm } => (MIN_VOXEL_MM..=MAX_VOXEL_MM).contains(&voxel_mm),
                ResolutionMode::Adaptive { min_mm, max_mm } => {
                    if (scan_api::AdaptiveRange { min_mm, max_mm }).two_level_mm().is_err() {
                        ui.label("Für zwei Auflösungsstufen muss das Maximum mindestens doppelt so groß sein wie das Minimum.");
                        false
                    } else { true }
                }
            };
            if primary_button(ui, "Raw/Derived rekonstruieren", valid && !self.measured_dialog.is_open()).clicked() {
                self.measured_dialog.pick_open("Raw-Aufnahme öffnen", "", "raptor-raw", "Raptor Raw", (ctx.snap.project_epoch, mode));
            }
        });

        ui.add_space(8.0);
        super::cloud_selector(ui, ctx, "mesh_source_cloud");
        let active_cloud = source_cloud(ctx.snap);
        let retained_pitch = active_cloud.and_then(|c| ctx.snap.timelines.iter()
            .find(|t| t.node == c.id).map(|t| t.voxel_mm));
        if active_cloud.is_none() {
            ui.label("Bitte die Quell-Punktwolke ausdrücklich wählen. Die Quelle eines ausgewählten Meshes wird nicht geraten.");
        }

        let active_mesh = editable_mesh(ctx.snap);
        if let Some(node) = ctx.snap.scene.iter().find(|n| Some(n.id) == ctx.snap.active_node && n.kind == SceneNodeKind::Mesh) {
            card(ui, |ui| {
                section_title(ui, "Löcher schließen");
                if active_mesh.is_none() {
                    ui.label("Geschütztes Netz: zuerst eine Reparaturkopie erstellen. Das Original bleibt erhalten.");
                } else {
                    ui.small("Manuell: oben „Löcher füllen“ wählen, blauen Rand anklicken und gelbe Vorschau übernehmen. Automatisch: Umfang unter „Netz reparieren“ einstellen.");
                }
                let ready = node.visible && !node.locked && ctx.snap.active_job.is_none()
                    && !matches!(ctx.snap.device.session_state, scan_api::ScanSessionState::Scanning | scan_api::ScanSessionState::Paused);
                if secondary_button(ui,"Reparaturkopie erstellen",ready).clicked() {
                    ctx.interaction.hole_tool.close();
                    ctx.commands.push(UiCommand::Mesh(MeshCmd::RepairCopy { target: node.id, project_epoch: ctx.snap.project_epoch }));
                }
            });
        }

        target_badge(ui, "Source Scan", active_cloud.map(|n| n.name.as_str()));
        if active_cloud.is_some() {
            card(ui, |ui| {
                section_title(ui,"Lochfüllung beim Vernetzen");
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.gap_mode, GapMode::Profile,"Profil");
                    ui.selectable_value(&mut self.gap_mode, GapMode::Off,"Aus");
                    ui.selectable_value(&mut self.gap_mode, GapMode::Small,"Kleine Löcher");
                });
                match self.gap_mode {
                    GapMode::Small => {
                        ui.add(egui::Slider::new(&mut self.gap_mm,0.5..=50.).logarithmic(true).suffix(" mm").text("Max. Umfang"));
                        ui.small("Nur geschlossene Ränder. Ergänzte Flächen sind geschätzt. Kleine echte Öffnungen prüfen!");
                    }
                    GapMode::Profile => { ui.small("Zielprofil bzw. Einzelwandprofil verwenden. Bei Feature-Netzen bleibt die Lochfüllung aus."); }
                    GapMode::Off => { ui.small("Keine zusätzlichen Füllflächen erzeugen."); }
                }
            });
        }
        let limit = self.gap_limit();
        card(ui, |ui| self.precision.ui(ui, ctx, limit));
        ui.add_space(8.0);

        // ---------------------------------------------------------------
        // Card 1: Goal profile (primary control).
        // ---------------------------------------------------------------
        card(ui, |ui| {
            section_title(ui, "Zielprofil (interaktiv)");
            ui.add_space(4.0);
            let presets = [
                (GoalPreset::Metrology, "Metrologie"),
                (GoalPreset::Balanced, "Ausgewogen"),
                (GoalPreset::Organic, "Organisch"),
                (GoalPreset::Preview, "Vorschau"),
            ];
            if let Some(p) = segmented_pills(ui, self.preset, &presets) {
                self.preset = p;
                self.goals = match p {
                    GoalPreset::Metrology => MeshGoals::METROLOGY,
                    GoalPreset::Balanced => MeshGoals::BALANCED,
                    GoalPreset::Organic => MeshGoals::ORGANIC,
                    GoalPreset::Preview => MeshGoals::PREVIEW,
                };
            }
            ui.add_space(2.0);
            goal_radar(ui, &mut self.goals);

            // Method / topology override pills (recipe proposes, user decides).
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Verfahren").size(10.5).color(TEXT_MUTED));
                let methods = [
                    (ReconstructionMethod::SurfaceNets, "Surface Nets"),
                    (ReconstructionMethod::DualContouring, "Dual Contouring"),
                ];
                if let Some(m) = segmented_pills(ui, self.method, &methods) {
                    self.method = m;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Netz").size(10.5).color(TEXT_MUTED));
                let topos = [
                    (MeshOutputTopology::Triangles, "Dreiecke"),
                    (MeshOutputTopology::Quads, "Vierecke"),
                ];
                if let Some(t) = segmented_pills(ui, self.topology, &topos) {
                    self.topology = t;
                }
            });

            // Derived recipe readout.
            ui.add_space(4.0);
            if let Some(mm) = retained_pitch {
                ui.small(format!("Zielprofil · gespeichertes Scanraster: {mm:.3} mm"));
            }
            let voxel_hint = retained_pitch.unwrap_or(match self.resolution_mode {
                ResolutionMode::Fixed {voxel_mm} => voxel_mm,
                ResolutionMode::Adaptive {min_mm, ..} => min_mm,
            });
            let recipe = scan_api::derive_mesh_recipe(&self.goals, voxel_hint);
            let mono = |s: String| RichText::new(s).monospace().size(10.2).color(TEXT_MUTED);
            ui.label(mono(format!(
                "Rezept: {:?} · minW {:.1} · Beob ≥ {} · Snap-Iter {}",
                recipe.method, recipe.min_weight, recipe.min_obs_frames, recipe.sharpen_iterations
            )));
            ui.label(mono(format!(
                "Glättung: Flach {} / Rund {} Iter · λ {:.2} · Kante ≥ {:.0}°",
                recipe.smooth_iterations_flat,
                recipe.smooth_iterations_round,
                recipe.smooth_lambda,
                recipe.edge_angle_deg
            )));
            ui.label(mono(format!(
                "Grat σ {:.1} · Pull ≤ {:.2} mm · Loch ≤ {:.0} mm · Vereinf. {:.0}%",
                recipe.spike_sigma,
                recipe.spike_max_pull_mm,
                limit.unwrap_or(recipe.hole_fill_max_perimeter_mm),
                (1.0 - recipe.decimate_keep_ratio) * 100.0
            )));

            ui.add_space(5.0);
            if primary_button(ui, "Rekonstruieren (zielgerichtet)", active_cloud.is_some() && !self.precision.open)
                .clicked()
                && let Some(source) = active_cloud
            {
                ctx.commands.push(self.goal_mesh_command(source.id));
            }
        });


        ui.add_space(8.0);

        // Card: Repair & Smooth
        card(ui, |ui| {
            section_title(ui, "Netz reparieren");
            ui.add_space(3.0);
            labeled_slider(
                ui,
                "Max. Lochumfang",
                &mut self.max_hole_perimeter_mm,
                2.0..=200.0,
                |v| format!("{v:.0} mm"),
            );
            ui.checkbox(&mut self.curvature_continuous, "Krümmungsstetig schließen");
            ui.add_space(3.0);
            let repair_target = crate::hole_tool::HoleTool::target(ctx.snap);
            if secondary_button(ui, "Löcher schließen", repair_target.is_some()).clicked()
                && let Some(m) = repair_target
            {
                ctx.commands.push(self.fill_holes_command(m.id));
            }

            ui.add_space(8.0);
            section_title(ui, "Ganzes Netz glätten (Taubin)");
            ui.add_space(2.0);
            let presets = [
                (SmoothPreset::None, "Off"),
                (SmoothPreset::Low, "Low"),
                (SmoothPreset::Medium, "Med"),
                (SmoothPreset::High, "High"),
                (SmoothPreset::Custom, "Custom"),
            ];
            if let Some(p) = segmented_pills(ui, self.smooth_preset, &presets) {
                self.smooth_preset = p;
                match p {
                    SmoothPreset::None => self.smooth_iterations = 0,
                    SmoothPreset::Low => {
                        self.smooth_iterations = 2;
                        self.smooth_lambda = 0.35;
                    }
                    SmoothPreset::Medium => {
                        self.smooth_iterations = 5;
                        self.smooth_lambda = 0.50;
                    }
                    SmoothPreset::High => {
                        self.smooth_iterations = 12;
                        self.smooth_lambda = 0.60;
                    }
                    SmoothPreset::Custom => {}
                }
            }
            if self.smooth_preset == SmoothPreset::Custom {
                labeled_slider(
                    ui,
                    "Iterations",
                    &mut self.smooth_iterations,
                    1..=30,
                    |v| format!("{v}"),
                );
                labeled_slider(ui, "Lambda", &mut self.smooth_lambda, 0.1..=0.8, |v| {
                    format!("{v:.2}")
                });
            }
            ui.add_space(4.0);
            self.smooth_action(ui, ctx.snap, ctx.commands, "Netz glätten");
        });

        ui.add_space(8.0);

        // ---------------------------------------------------------------
        // Expert mode: previous technical controls, unchanged.
        // ---------------------------------------------------------------
        collapsible_card(
            ui,
            "mesh_expert",
            "Expertenmodus — technische Einstellungen",
            false,
            |ui| {
                // Card: Surface Reconstruction
                card(ui, |ui| {
                    section_title(ui, "Surface Reconstruction (Wolke → TSDF)");
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(
                            "Neue Fusion der Punktwolke mit der oben gewählten festen Voxelgröße. Das ursprüngliche Scanraster bleibt erhalten.",
                        )
                        .size(10.0)
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(4.0);
                    labeled_slider(ui, "Octree Depth", &mut self.poisson_depth, 6..=11, |v| {
                        format!("{v}")
                    });
                    ui.checkbox(&mut self.watertight, "Watertight Surface");
                    ui.add_space(5.0);
                    if primary_button(ui, "Fuse & Generate Mesh", active_cloud.is_some() && !self.precision.open).clicked()
                        && let Some(source) = active_cloud
                    {
                        ctx.commands.push(UiCommand::Mesh(MeshCmd::FuseAndMesh {
                            source: source.id,
                            params: MeshParams {
                                resolution: self.resolution_mode,
                                watertight: self.watertight,
                                poisson_depth: self.poisson_depth,
                            },
                        }));
                    }
                });

                ui.add_space(8.0);

                // Card: QEM Decimation
                card(ui, |ui| {
                    section_title(ui, "Decimation (QEM)");
                    ui.add_space(3.0);
                    labeled_slider(
                        ui,
                        "Keep Ratio",
                        &mut self.decimate_keep_ratio,
                        0.01..=1.0,
                        |v| format!("{:.0}%", v * 100.0),
                    );
                    if let Some(m) = active_mesh {
                        let est =
                            ((m.triangle_count as f32) * self.decimate_keep_ratio).round() as usize;
                        ui.label(
                            RichText::new(format!(
                                "Target ~{} tris (current {})",
                                format_count(est),
                                format_count(m.triangle_count)
                            ))
                            .monospace()
                            .size(10.8)
                            .color(TEXT_MUTED),
                        );
                    }
                    ui.checkbox(&mut self.preserve_sharp_edges, "Preserve Sharp Edges");
                    ui.add_space(3.0);
                    if secondary_button(ui, "Decimate Mesh", active_mesh.is_some()).clicked()
                        && let Some(m) = active_mesh
                    {
                        ctx.commands.push(UiCommand::Mesh(MeshCmd::DecimateMesh {
                            target: m.id,
                            params: DecimateParams {
                                keep_ratio: self.decimate_keep_ratio,
                                preserve_sharp_edges: self.preserve_sharp_edges,
                            },
                        }));
                    }
                });
            },
        );
    }

    pub fn ui_measurement(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        self.sync_snapshot(ctx.snap);
        self.variants.ui(ui, ctx.snap, ctx.commands);
        ui.add_space(8.0);
        let active_mesh = editable_mesh(ctx.snap);
        // ---------------------------------------------------------------
        // Card 2: Deviation analysis (colored, vs. original TSDF surface).
        // ---------------------------------------------------------------
        card(ui, |ui| {
            section_title(ui, "Abweichungsanalyse");
            ui.add_space(3.0);
            if let Some(rep) = ctx.snap.mesh_report.clone().filter(|_| ctx.snap.selected_archived_variant.is_none() && ctx.snap.mesh_report_node == active_mesh.map(|m| m.id)) {
                ui.label(
                    RichText::new("Radar = Wunschprioritäten · Ergebnis = sicherer Kompromiss")
                        .size(10.0)
                        .color(TEXT_MUTED),
                );
                if let (Some(wanted), Some(actual)) = (rep.requested_recipe, rep.effective_recipe) {
                    ui.collapsing("Wunsch → tatsächlich angewendet", |ui| {
                        ui.label(format!("Glättung Ebene/Rund: {}/{} → {}/{} Iterationen", wanted.smooth_iterations_flat, wanted.smooth_iterations_round, actual.smooth_iterations_flat, actual.smooth_iterations_round));
                        ui.label(format!("Schärfen: {} → {} Iterationen; Spitzenzug {:.3} → {:.3} mm", wanted.sharpen_iterations, actual.sharpen_iterations, wanted.spike_max_pull_mm, actual.spike_max_pull_mm));
                        ui.label(format!("Lochumfang: {:.1} → {:.1} mm (ergänzte Flächen sind geschätzt)", wanted.hole_fill_max_perimeter_mm, actual.hole_fill_max_perimeter_mm));
                        ui.label(format!("QEM-Behalteanteil: {:.1}% → {:.1}%", wanted.decimate_keep_ratio * 100.0, actual.decimate_keep_ratio * 100.0));
                        for a in &rep.safety_attempts {
                            ui.label(RichText::new(format!("{} #{}: {} · {} · längste Kante {:.2} mm", a.stage, a.attempt+1, if a.accepted {"akzeptiert"} else {"verworfen / reduziert"}, a.reason, a.max_edge_mm)).size(10.0).color(if a.accepted {TEXT_MUTED} else {STATUS_YELLOW}));
                        }
                        ui.label("Geometrieprüfung: endliche Flächenstichproben; keine Garantie gegen alle Selbstüberschneidungen.");
                    });
                }
                ui.label(
                    RichText::new(format!(
                        "Abweichung: {} beobachtet / {} unbekannt",
                        rep.deviation_observed_count, rep.deviation_unknown_count
                    ))
                    .size(10.0)
                    .color(TEXT_MUTED),
                );
                ui.label(
                    RichText::new(format!(
                        "Quelle: {} ({})",
                        rep.source_name,
                        if rep.used_retained_volume {
                            "TSDF-Volume"
                        } else {
                            "Punktwolke (Fallback)"
                        }
                    ))
                    .size(10.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(3.0);
                if rep.deviation_observed_count == 0 {
                    ui.label("Abweichung nicht verfügbar: keine beobachteten Stichproben.");
                } else { ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    metric_tile_colored(
                        ui,
                        "Abw. RMS",
                        &format!("{:.3} mm", rep.deviation_rms_mm),
                        dev_color(rep.deviation_rms_mm),
                    );
                    metric_tile_colored(
                        ui,
                        "Abw. P95",
                        &format!("{:.3} mm", rep.deviation_p95_mm),
                        dev_color(rep.deviation_p95_mm),
                    );
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    metric_tile_colored(
                        ui,
                        "Abw. Max",
                        &format!("{:.3} mm", rep.deviation_max_mm),
                        dev_color(rep.deviation_max_mm),
                    );
                    metric_tile_colored(
                        ui,
                        "Kanten-Winkel",
                        &format!("{:.1}°", rep.edge_dihedral_deg),
                        if rep.edge_count > 0 {
                            STATUS_GREEN
                        } else {
                            TEXT_MUTED
                        },
                    );
                });
                } ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    metric_tile_colored(
                        ui,
                        "Regionen E/R/K/A",
                        &format!(
                            "{} / {} / {} / {}",
                            format_count(rep.flat_count),
                            format_count(rep.round_count),
                            format_count(rep.edge_count),
                            format_count(rep.artifact_count)
                        ),
                        TEXT_MUTED,
                    );
                    metric_tile_colored(
                        ui,
                        "Grate entfernt",
                        &format!("{}", rep.spikes_suppressed),
                        if rep.spikes_suppressed > 0 {
                            STATUS_YELLOW
                        } else {
                            TEXT_MUTED
                        },
                    );
                });
                // Heatmap legend.
                let (lrect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 8.0), Sense::hover());
                let p = ui.painter_at(lrect);
                let steps = 48;
                for i in 0..steps {
                    let t = i as f32 / steps as f32;
                    let col = Color32::from_rgb(
                        (t * 255.0) as u8,
                        ((1.0 - (t - 0.5).abs() * 2.0) * 220.0) as u8,
                        ((1.0 - t) * 255.0) as u8,
                    );
                    let x0 = egui::lerp(lrect.left()..=lrect.right(), i as f32 / steps as f32);
                    let x1 =
                        egui::lerp(lrect.left()..=lrect.right(), (i + 1) as f32 / steps as f32);
                    p.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x0, lrect.top()),
                            egui::pos2(x1, lrect.bottom()),
                        ),
                        0.0,
                        col,
                    );
                }
                ui.label(
                    RichText::new(
                        if rep.used_retained_volume { "Referenz: originale TSDF-Oberfläche · unbekannte Beobachtungen separat" } else { "Referenz: Punktwolke / abgeleitete Quelle, keine vollständige Scan-Historie" },
                    )
                    .size(9.5)
                    .color(TEXT_MUTED),
                );
            } else {
                ui.label(
                    RichText::new(
                        "Noch keine Analyse — die Rekonstruktion startet die farbliche Abweichungsanalyse automatisch",
                    )
                    .italics()
                    .size(11.0)
                    .color(TEXT_MUTED),
                );
            }
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt("mesh_analysis_reference")
                .selected_text(self.analysis_reference.and_then(|id|ctx.snap.scene.iter().find(|n|n.id == id)).map(|n|n.name.as_str()).unwrap_or("Analyse-Referenz wählen …"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.analysis_reference, None, "Keine Referenz");
                    for cloud in ctx.snap.scene.iter().filter(|n|n.kind == SceneNodeKind::PointCloud) {
                        ui.selectable_value(&mut self.analysis_reference, Some(cloud.id), &cloud.name);
                    }
                });
            if secondary_button(
                ui,
                "Abweichung neu berechnen",
                active_mesh.is_some() && self.analysis_reference.is_some(),
            )
            .clicked()
                && let (Some(m), Some(reference)) = (active_mesh, self.analysis_reference)
            {
                ctx.commands
                    .push(UiCommand::Mesh(MeshCmd::AnalyzeDeviation {
                        mesh: m.id,
                        reference,
                    }));
            }
        });

        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod target_tests {
    use super::*;

    #[test]
    fn native_empty_variants_card_is_available_without_cloud() {
        let mut panel = MeshPanel::default();
        let snap = scan_api::AppStateSnapshot::default();
        let mut commands = Vec::new();
        let mut fit = None;
        let mut interaction = crate::interaction::ViewportInteraction::default();
        let mut output = egui::Context::default().run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 2500.0))),
            ..Default::default()
        }, |ui| panel.ui_measurement(ui, &mut PanelCtx {snap: &snap, commands: &mut commands, fit_node: &mut fit, selected_points: 0, interaction: &mut interaction}));
        output.textures_delta.clear();
        let text = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::epaint::Shape::Text(t) => Some(t.galley.text().to_string()), _ => None,
        }).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Gespeicherte Varianten"), "{text}");
        assert!(text.contains("noch keine Netzvarianten"));
        assert!(!text.contains("A wählen"));
        assert!(commands.is_empty());
        assert!(fit.is_none());
    }

    #[test]
    fn mesh_selection_does_not_silently_target_hidden_first_cloud() {
        let mut snap = scan_api::AppStateSnapshot::default();
        for (id, kind, visible) in [
            (1, SceneNodeKind::PointCloud, false),
            (2, SceneNodeKind::PointCloud, true),
            (3, SceneNodeKind::Mesh, true),
        ] {
            snap.scene.push(scan_api::SceneNode {
                id: scan_api::SceneNodeId(id),
                name: format!("node {id}"),
                kind,
                visible,
                locked: false,
                vertex_count: 10,
                triangle_count: 0,
                bounds_mm: [[0.0; 3]; 2],
                transform: [[0.0; 4]; 4],
            });
        }
        snap.active_node = Some(scan_api::SceneNodeId(3));
        assert!(
            source_cloud(&snap).is_none(),
            "mesh provenance is unknown: require an explicit cloud choice"
        );
        snap.active_node = Some(scan_api::SceneNodeId(2));
        assert_eq!(source_cloud(&snap).unwrap().id, scan_api::SceneNodeId(2));
        snap.active_node = None;
        assert!(source_cloud(&snap).is_none());
        // A hidden cloud may still be chosen explicitly for meshing.
        snap.active_node = Some(scan_api::SceneNodeId(1));
        assert_eq!(source_cloud(&snap).unwrap().id, scan_api::SceneNodeId(1));
    }
}