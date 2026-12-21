//! Meshing & Surface Repair inspector: TSDF/Poisson reconstruction with fixed/adaptive
//! resolution modes and presets, hole filling, Taubin smoothing, and QEM decimation.

use egui::RichText;
use scan_api::resolution::{
    MAX_VOXEL_MM, MIN_VOXEL_MM, ResolutionMode, ResolutionPreset, normalize_voxel_mm,
};
use scan_api::{DecimateParams, HoleFillParams, MeshCmd, MeshParams, SceneNodeKind, UiCommand};

use super::PanelCtx;
use crate::theme::TEXT_MUTED;
use crate::ui_kit::{
    card, format_count, labeled_slider, secondary_button, section_title, segmented_pills,
    target_badge,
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
enum ResolutionModeTag {
    Fixed,
    Adaptive,
}

pub struct MeshPanel {
    /// Shared TSDF resolution mode (mirrors `AppStateSnapshot::mesh_resolution`).
    resolution_mode: ResolutionMode,
    /// Last `mesh_resolution` seen in a snapshot; lets externally applied changes
    /// (e.g. scan-preset apply) sync into this panel without fighting local edits.
    last_seen_snap_resolution: Option<ResolutionMode>,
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

impl MeshPanel {
    fn set_resolution_mode(
        &mut self,
        ctx: &mut PanelCtx<'_>,
        mode: ResolutionMode,
    ) {
        self.resolution_mode = mode;
        ctx.commands
            .push(UiCommand::Mesh(MeshCmd::SetResolution { mode }));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        // Adopt externally applied resolution changes (scan-preset apply, project load)
        // once per snapshot change; local edits flow through commands and match anyway.
        if self.last_seen_snap_resolution != Some(ctx.snap.mesh_resolution) {
            if self.last_seen_snap_resolution.is_some()
                && ctx.snap.mesh_resolution != self.resolution_mode
            {
                self.resolution_mode = ctx.snap.mesh_resolution;
            }
            self.last_seen_snap_resolution = Some(ctx.snap.mesh_resolution);
        }
        let active_cloud = ctx
            .snap
            .active_node
            .and_then(|id| {
                ctx.snap
                    .scene
                    .iter()
                    .find(|n| n.id == id && n.kind == SceneNodeKind::PointCloud)
            })
            .or_else(|| {
                ctx.snap
                    .scene
                    .iter()
                    .find(|n| n.kind == SceneNodeKind::PointCloud)
            });

        let active_mesh = ctx
            .snap
            .active_node
            .and_then(|id| {
                ctx.snap
                    .scene
                    .iter()
                    .find(|n| n.id == id && n.kind == SceneNodeKind::Mesh)
            })
            .or_else(|| {
                ctx.snap
                    .scene
                    .iter()
                    .find(|n| n.kind == SceneNodeKind::Mesh)
            });

        target_badge(ui, "Source Cloud", active_cloud.map(|n| n.name.as_str()));
        ui.add_space(8.0);

        // Card 1: Surface Reconstruction
        card(ui, |ui| {
            section_title(ui, "Surface Reconstruction");
            ui.add_space(3.0);

            // Resolution mode: Fixed vs Adaptive (adaptive fusion not yet implemented).
            let mut mode_tag = match self.resolution_mode {
                ResolutionMode::Fixed { .. } => ResolutionModeTag::Fixed,
                ResolutionMode::Adaptive { .. } => ResolutionModeTag::Adaptive,
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("Mode").size(10.5).color(TEXT_MUTED));
                if let Some(tag) = segmented_pills(
                    ui,
                    mode_tag,
                    &[
                        (ResolutionModeTag::Fixed, "Fixed"),
                        (ResolutionModeTag::Adaptive, "Adaptive"),
                    ],
                ) {
                    mode_tag = tag;
                    let new_mode = match tag {
                        ResolutionModeTag::Fixed => {
                            let voxel_mm = match self.resolution_mode {
                                ResolutionMode::Fixed { voxel_mm } => voxel_mm,
                                ResolutionMode::Adaptive { min_mm, .. } => min_mm,
                            };
                            ResolutionMode::Fixed { voxel_mm }
                        }
                        ResolutionModeTag::Adaptive => match self.resolution_mode {
                            ResolutionMode::Adaptive { min_mm, max_mm } => {
                                ResolutionMode::Adaptive { min_mm, max_mm }
                            }
                            ResolutionMode::Fixed { voxel_mm } => ResolutionMode::Adaptive {
                                min_mm: voxel_mm.min(scan_api::resolution::ADAPTIVE_DEFAULT_MIN_MM),
                                max_mm: voxel_mm.max(scan_api::resolution::ADAPTIVE_DEFAULT_MAX_MM),
                            },
                        },
                    };
                    self.set_resolution_mode(ctx, new_mode);
                }
            });
            ui.add_space(2.0);

            let mut mode = self.resolution_mode;
            match mode {
                ResolutionMode::Fixed { mut voxel_mm } => {
                    if labeled_slider(
                        ui,
                        "Voxel Resolution",
                        &mut voxel_mm,
                        MIN_VOXEL_MM..=MAX_VOXEL_MM,
                        |v| format!("{v:.2} mm"),
                    ) {
                        mode = ResolutionMode::Fixed { voxel_mm };
                        self.set_resolution_mode(ctx, mode);
                    }
                    let n = normalize_voxel_mm(voxel_mm);
                    if n.experimental {
                        ui.label(
                            RichText::new(format!(
                                "⚠ {:.2} mm is experimental: benefit/performance not yet validated",
                                n.effective_mm
                            ))
                            .size(10.2)
                            .color(TEXT_MUTED),
                        );
                    }
                }
                ResolutionMode::Adaptive {
                    mut min_mm,
                    mut max_mm,
                } => {
                    ui.add_space(2.0);
                    let changed = labeled_slider(
                        ui,
                        "Adaptive Min Voxel",
                        &mut min_mm,
                        MIN_VOXEL_MM..=MAX_VOXEL_MM,
                        |v| format!("{v:.2} mm"),
                    ) || labeled_slider(
                        ui,
                        "Adaptive Max Voxel",
                        &mut max_mm,
                        MIN_VOXEL_MM..=MAX_VOXEL_MM,
                        |v| format!("{v:.2} mm"),
                    );
                    if changed {
                        mode = ResolutionMode::Adaptive { min_mm, max_mm };
                        self.set_resolution_mode(ctx, mode);
                    }
                    let range = scan_api::resolution::AdaptiveRange { min_mm, max_mm };
                    match range.validate() {
                        Ok(()) => ui.label(
                            RichText::new("adaptive fusion: not implemented yet — bounds stored only")
                                .size(10.2)
                                .color(TEXT_MUTED),
                        ),
                        Err(msg) => ui.label(
                            RichText::new(format!("⚠ {msg}"))
                                .size(10.2)
                                .color(egui::Color32::from_rgb(230, 120, 80)),
                        ),
                    };
                }
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Presets").size(10.5).color(TEXT_MUTED));
                for (preset, label) in ResolutionPreset::ALL {
                    let short = match preset {
                        ResolutionPreset::MaximumPrecision => "Max Prec",
                        ResolutionPreset::HighDetail => "High Detail",
                        ResolutionPreset::Standard => "Std",
                        ResolutionPreset::Fast => "Fast",
                        ResolutionPreset::LargeObjects => "Large",
                    };
                    let r = preset.range();
                    if ui
                        .small_button(RichText::new(short).monospace().size(10.5))
                        .on_hover_text(format!(
                            "{label}: {min:.2}–{max:.2} mm",
                            min = r.min_mm,
                            max = r.max_mm
                        ))
                        .clicked()
                    {
                        let new_mode = match self.resolution_mode {
                            // Fixed uses the precise end of the preset band.
                            ResolutionMode::Fixed { .. } => {
                                ResolutionMode::Fixed { voxel_mm: r.min_mm }
                            }
                            ResolutionMode::Adaptive { .. } => {
                                ResolutionMode::Adaptive {
                                    min_mm: r.min_mm,
                                    max_mm: r.max_mm,
                                }
                            }
                        };
                        self.set_resolution_mode(ctx, new_mode);
                    }
                }
            });
            ui.add_space(4.0);
            let octree_range = 6..=11;
            labeled_slider(ui, "Octree Depth", &mut self.poisson_depth, octree_range, |v| {
                format!("{v}")
            });
            ui.checkbox(&mut self.watertight, "Watertight Surface");
            ui.add_space(5.0);
            let adaptive_selected =
                matches!(self.resolution_mode, ResolutionMode::Adaptive { .. });
            let fuse = ui
                .add_enabled(
                    active_cloud.is_some() && !adaptive_selected,
                    egui::Button::new(RichText::new("Fuse & Generate Mesh").strong()),
                )
                .on_disabled_hover_text(
                    "Adaptive resolution fusion is not implemented yet — switch to Fixed mode",
                );
            if fuse.clicked()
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

        // Card 2: Hole Filling & Smoothing
        card(ui, |ui| {
            section_title(ui, "Repair & Smooth");
            ui.add_space(3.0);
            labeled_slider(
                ui,
                "Max Hole Perimeter",
                &mut self.max_hole_perimeter_mm,
                2.0..=200.0,
                |v| format!("{v:.0} mm"),
            );
            ui.checkbox(&mut self.curvature_continuous, "Curvature-Continuous Fill");
            ui.add_space(3.0);
            if secondary_button(ui, "Fill Holes", active_mesh.is_some()).clicked()
                && let Some(m) = active_mesh
            {
                ctx.commands.push(UiCommand::Mesh(MeshCmd::FillHoles {
                    target: m.id,
                    params: HoleFillParams {
                        max_perimeter_mm: self.max_hole_perimeter_mm,
                        curvature_continuous: self.curvature_continuous,
                    },
                }));
            }

            ui.add_space(8.0);
            section_title(ui, "Taubin Smoothing");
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
                labeled_slider(ui, "Iterations", &mut self.smooth_iterations, 1..=30, |v| {
                    format!("{v}")
                });
                labeled_slider(ui, "Lambda", &mut self.smooth_lambda, 0.1..=0.8, |v| {
                    format!("{v:.2}")
                });
            }
            ui.add_space(4.0);
            if secondary_button(
                ui,
                "Apply Taubin Smooth",
                active_mesh.is_some() && self.smooth_iterations > 0,
            )
            .clicked()
                && let Some(m) = active_mesh
            {
                ctx.commands.push(UiCommand::Mesh(MeshCmd::SmoothMesh {
                    target: m.id,
                    iterations: self.smooth_iterations,
                    lambda: self.smooth_lambda,
                }));
            }
        });

        ui.add_space(8.0);

        // Card 3: QEM Decimation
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
                let est = ((m.triangle_count as f32) * self.decimate_keep_ratio).round() as usize;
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
    }
}
