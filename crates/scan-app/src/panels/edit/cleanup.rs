//! One cleanup threshold at a time. Preview highlights use the cloud selection buffer.
use super::{EditCmd, PanelCtx, SceneNodeId, Tool, UiCommand, tr};
use crate::ui_kit::{fields, format_count};
use std::{
    ops::RangeInclusive,
    time::{Duration, Instant},
};

pub(super) const STD: RangeInclusive<f64> = 0.5..=5.0;
pub(super) const DENSITY: RangeInclusive<u8> = 3..=12;
pub(super) const ISLAND: RangeInclusive<f64> = 0.01..=0.50;
pub(super) const QUALITY: RangeInclusive<f64> = 0.05..=0.95;

struct Preview {
    epoch: u64,
    target: SceneNodeId,
    filter: Tool,
    threshold: f64,
    sent: Instant,
}

pub(super) struct CleanupTool {
    pub(super) density_cap: u8,
    pub(super) std_ratio: f64,
    pub(super) min_ratio: f64,
    pub(super) min_quality: f64,
    preview: Option<Preview>,
}
impl Default for CleanupTool {
    fn default() -> Self {
        Self {
            density_cap: 3,
            std_ratio: 2.,
            min_ratio: 0.05,
            min_quality: 0.20,
            preview: None,
        }
    }
}

fn percent(v: f64) -> String {
    format!("{:.0}%", v * 100.)
}

impl CleanupTool {
    pub(super) fn cancel(&mut self, ctx: &mut PanelCtx<'_>) {
        if let Some(p) = self.preview.take()
            && p.epoch == ctx.snap.project_epoch
            && ctx.snap.scene.iter().any(|n| n.id == p.target)
        {
            ctx.commands.push(UiCommand::Edit(EditCmd::ClearSelection {
                target: p.target,
            }));
        }
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut PanelCtx<'_>,
        target: SceneNodeId,
        tool: Tool,
        de: bool,
    ) {
        let threshold = match tool {
            Tool::Balance => {
                let Some(t) = super::balance_timeline(ctx.snap) else {
                    ui.weak(tr(de, "Keine Messzeitleiste verfügbar.", "No scan timeline available."));
                    return;
                };
                ui.small(format!("{} {} / {} · {:.3} mm", tr(de, "Messstand", "Scan step"),
                    t.cursor, t.frames, t.voxel_mm));
                fields::slider(ui, tr(de, "Max. Messschritte je Stelle", "Max. steps per location"),
                    &mut self.density_cap, DENSITY, |n| n.to_string());
                ui.small(tr(de,
                    "Niedrigere Werte begrenzen Wiederholungen stärker. Laser+ zählt jede Linie separat.",
                    "Lower values limit repeated measurements more strongly. Laser+ counts each line separately."));
                ui.label(tr(de,
                    "Erstellt eine Kopie mit Zuschnitt, Bereinigung und Ausrichtung. Quelle und Messverlauf bleiben erhalten.",
                    "Creates a copy with the current crop, cleanup and alignment. The source and timeline are preserved."));
                return; // Replay only on confirmation, never as a selection preview.
            }
            Tool::Outliers => {
                fields::slider(
                    ui,
                    tr(de, "Ausreißergrenze", "Outlier threshold"),
                    &mut self.std_ratio,
                    STD,
                    |v| format!("{v:.2} σ"),
                );
                self.std_ratio
            }
            Tool::Islands => {
                fields::slider(
                    ui,
                    tr(de, "Mindestanteil pro Insel", "Minimum island ratio"),
                    &mut self.min_ratio,
                    ISLAND,
                    percent,
                );
                self.min_ratio
            }
            Tool::Quality => {
                fields::slider(
                    ui,
                    tr(de, "Mindestqualität", "Minimum scan quality"),
                    &mut self.min_quality,
                    QUALITY,
                    percent,
                );
                self.min_quality
            }
            _ => return,
        };
        let epoch = ctx.snap.project_epoch;
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p.target != target || p.epoch != epoch || p.filter != tool)
        {
            self.cancel(ctx);
        }
        let mut live = self.preview.is_some();
        if !live && ctx.selected_points > 0 {
            ui.small(tr(
                de,
                "Für die Vorschau zuerst die Punktauswahl aufheben.",
                "Clear the point selection first to enable preview.",
            ));
            return;
        }
        fields::toggle(ui, &mut live, tr(de, "Vorschau im Modell", "Live preview"));
        if !live {
            self.cancel(ctx);
            return;
        }
        ui.small(format!(
            "{}: {}",
            tr(de, "Zu entfernende Punkte", "Points to remove"),
            format_count(ctx.selected_points)
        ));
        if let Some(p) = &self.preview {
            if p.threshold == threshold {
                return;
            }
            let wait = Duration::from_millis(120).saturating_sub(p.sent.elapsed());
            if !wait.is_zero() {
                ui.ctx().request_repaint_after(wait);
                return;
            }
        }
        ctx.commands.push(UiCommand::Edit(EditCmd::PreviewCleanup {
            target,
            std_ratio: (tool == Tool::Outliers).then_some(threshold as f32),
            min_island_ratio: (tool == Tool::Islands).then_some(threshold as f32),
            min_quality: (tool == Tool::Quality).then_some(threshold as f32),
        }));
        self.preview = Some(Preview {
            epoch,
            target,
            filter: tool,
            threshold,
            sent: Instant::now(),
        });
    }
}
