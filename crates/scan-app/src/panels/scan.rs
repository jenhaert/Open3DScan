//! Scan stage inspector: hardware session control, scan mode presets, exposure tuning
//! with quick presets, and collapsible Raw Recording & Global Marker Map cards.

use std::path::PathBuf;

use egui::RichText;
use scan_api::{
    CaptureCmd, MeshCmd, ScanMode, ScanSessionState,
    TrackingMode, UiCommand,
};

use super::PanelCtx;

use super::presets::{PresetRam, PresetStore, ScanPreset};
use crate::icons::Icon;
use crate::theme::{STATUS_GREEN, STATUS_RED, STATUS_YELLOW, TEXT_MUTED, TEXT_SECONDARY};
use crate::ui_kit::{
    card, collapsible_card, danger_button, icon_button, labeled_slider, labeled_slider_log,
    labeled_stepped_slider, primary_button, secondary_button, section_title, segmented_pills,
    status_pill,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryScanMode {
    BlueLight,
    Nir,
}

mod timeline;

pub struct ScanPanel {
    timeline_preview: timeline::Preview,
    primary_mode: PrimaryScanMode,
    use_markers: bool,
    color_mapping: bool,
    cross_lines: bool,
    nir_binned: bool,
    raw_path: String,
    markers_path: String,
    last_exposure_sent: Option<(u32, std::time::Instant)>,
    last_gain_sent: Option<(u32, std::time::Instant)>,
    presets: PresetStore,
    selected_preset: usize,
    new_preset_name: String,
    tuning_window_open: bool,
    pub(crate) request_settings: bool,
    last_profile_mode: Option<(Option<scan_api::ScannerId>,ScanMode, TrackingMode, bool)>,
    photo_units: bool,
    pub(crate) calibrations: crate::calibration_library::Library,
    live_resolution_draft: Option<(scan_api::ResolutionMode, bool)>,
    timeline_draft: Option<(u64, scan_api::SceneNodeId, usize, usize)>,
}

/// Standard 1/3-EV camera shutter speed denominators (1/10000 s .. 1/83 s).
const SHUTTER_STOPS_DENOM: &[u32] = &[
    10000, 8000, 6400, 5000, 4000, 3200, 2500, 2000, 1600, 1250, 1000, 800, 640, 500, 400, 320,
    250, 200, 160, 125, 100, 83,
];

/// Standard 1/3-EV camera ISO stops (ISO 100 .. 1500, base ISO 100 = 1.0×).
const ISO_STOPS: &[u32] = &[
    100, 125, 160, 200, 250, 320, 400, 500, 640, 800, 1000, 1250, 1500,
];

fn shutter_stops_for_range(exp_min: u32, exp_max: u32) -> Vec<(u32, u32)> {
    let mut stops: Vec<(u32, u32)> = SHUTTER_STOPS_DENOM
        .iter()
        .filter_map(|&denom| {
            let us = (1_000_000.0 / denom as f64).round() as u32;
            let clamped = us.clamp(exp_min, exp_max);
            if us >= exp_min.saturating_sub(15) && us <= exp_max.saturating_add(100) {
                Some((denom, clamped))
            } else {
                None
            }
        })
        .collect();
    stops.dedup_by_key(|s| s.1);
    stops
}

fn iso_stops_for_range(gain_min: u32, gain_max: u32) -> Vec<(u32, u32)> {
    let base = gain_min.max(1) as f64;
    let mut stops: Vec<(u32, u32)> = ISO_STOPS
        .iter()
        .filter_map(|&iso| {
            let g = ((iso as f64 / 100.0) * base).round() as u32;
            if g >= gain_min && g <= gain_max {
                Some((iso, g))
            } else {
                None
            }
        })
        .collect();
    if stops.last().is_none_or(|&(_, g)| g < gain_max) {
        let max_iso = ((gain_max as f64 / base) * 100.0).round() as u32;
        stops.push((max_iso, gain_max));
    }
    stops.dedup_by_key(|s| s.1);
    stops
}

fn nearest_log_index(val: u32, values: &[(u32, u32)]) -> usize {
    let lv = (val.max(1) as f64).ln();
    values
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let da = ((a.1.max(1) as f64).ln() - lv).abs();
            let db = ((b.1.max(1) as f64).ln() - lv).abs();
            da.total_cmp(&db)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn exposure_slider(
    ui: &mut egui::Ui,
    exposure: &mut u32,
    exp_min: u32,
    exp_max: u32,
    photo_units: bool,
) -> bool {
    if !photo_units {
        return labeled_slider_log(ui, "Exposure", exposure, exp_min..=exp_max, |v| {
            format_exposure(v, false)
        });
    }
    let stops = shutter_stops_for_range(exp_min, exp_max);
    if stops.len() < 2 {
        return labeled_slider_log(ui, "Exposure", exposure, exp_min..=exp_max, |v| {
            format_exposure(v, true)
        });
    }
    let mut idx = nearest_log_index(*exposure, &stops);
    let (denom, us) = stops[idx];
    let label = format!("1/{denom} s ({:.1} ms)", us as f64 / 1000.0);
    if labeled_stepped_slider(ui, "Exposure", &mut idx, stops.len() - 1, label) {
        *exposure = stops[idx].1;
        true
    } else {
        false
    }
}

fn gain_slider(
    ui: &mut egui::Ui,
    gain: &mut u32,
    gain_min: u32,
    gain_max: u32,
    photo_units: bool,
) -> bool {
    if !photo_units {
        return labeled_slider_log(ui, "Gain", gain, gain_min..=gain_max, |v| {
            format_gain(v, gain_min, false)
        });
    }
    let stops = iso_stops_for_range(gain_min, gain_max);
    if stops.len() < 2 {
        return labeled_slider_log(ui, "Gain", gain, gain_min..=gain_max, |v| {
            format_gain(v, gain_min, true)
        });
    }
    let mut idx = nearest_log_index(*gain, &stops);
    let (iso, g) = stops[idx];
    let factor = g as f32 / gain_min.max(1) as f32;
    let label = format!("ISO {iso} ({factor:.1}×)");
    if labeled_stepped_slider(ui, "Gain", &mut idx, stops.len() - 1, label) {
        *gain = stops[idx].1;
        true
    } else {
        false
    }
}

fn format_exposure(us: u32, photo_units: bool) -> String {
    if !photo_units {
        return format!("{us} µs");
    }
    if us >= 1_000_000 {
        format!("{:.2} s", us as f64 / 1_000_000.0)
    } else {
        let denom = (1_000_000.0 / us.max(1) as f64).round().max(1.0) as u32;
        format!("1/{denom} s ({:.1} ms)", us as f64 / 1000.0)
    }
}

fn format_gain(gain: u32, gain_min: u32, photo_units: bool) -> String {
    let factor = gain as f32 / gain_min.max(1) as f32;
    if !photo_units {
        return format!("{factor:.1}×");
    }
    let iso = (factor * 100.0).round() as u32;
    format!("ISO {iso} ({factor:.1}×)")
}

pub(super) fn parse_mm(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite())
}

fn live_voxel_slider(ui: &mut egui::Ui, mm: &mut f32, commands: &mut Vec<UiCommand>) -> egui::Response {
    use scan_api::resolution::{MIN_VOXEL_MM, MAX_VOXEL_MM};
    let response = ui.add(egui::Slider::new(mm, MIN_VOXEL_MM..=MAX_VOXEL_MM)
        .logarithmic(true).show_value(false).smart_aim(false).max_decimals(3));
    if ui.is_enabled() && response.changed() {
        set_fixed_live(*mm, commands);
    }
    response
}

pub(super) fn set_fixed_live(voxel_mm: f32, commands: &mut Vec<UiCommand>) {
    commands.push(UiCommand::Capture(CaptureCmd::SetLiveResolution(
        scan_api::ResolutionMode::Fixed { voxel_mm },
    )));
}

fn fixed_voxel_input(ui: &mut egui::Ui, voxel_mm: &mut f32, commands: &mut Vec<UiCommand>) -> egui::Response {
    let range = scan_api::resolution::MIN_VOXEL_MM..=scan_api::resolution::MAX_VOXEL_MM;
    let response = ui.add(egui::DragValue::new(voxel_mm).range(range).speed(0.01)
        .custom_parser(parse_mm).update_while_editing(false).suffix(" mm").max_decimals(3).prefix("Voxel: "));
    if ui.is_enabled() && response.changed() {
        set_fixed_live(*voxel_mm, commands);
    }
    response
}

#[cfg(test)]
mod profile_sync_tests {
    use super::*;

    #[test]
    fn live_slider_drag_changes_capture_not_mesh() {
        use scan_api::{ResolutionMode, ScannerBackend};
        let ctx = egui::Context::default();
        let mut mm = 0.5;
        let mut commands = vec![];
        let mut frame = |events| {
            let mut rect = egui::Rect::NOTHING;
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                rect = live_voxel_slider(ui, &mut mm, &mut commands).rect;
            }).textures_delta.clear();
            rect
        };
        let rect = frame(vec![]);
        let start = rect.center();
        let end = rect.left_center();
        let click = |pos, pressed| egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(start), click(start, true)]);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![click(end, false)]);
        let mut backend = scan_backend::MockScannerBackend::new();
        let mesh = backend.snapshot().mesh_resolution;
        for cmd in commands { backend.send(cmd).unwrap(); }
        assert_eq!(backend.snapshot().device.live_resolution, ResolutionMode::Fixed { voxel_mm: 0.02 });
        assert_eq!(backend.snapshot().mesh_resolution, mesh);
    }

    #[test]
    fn live_voxel_input_commits_decimal_comma_before_arm() {
        use scan_api::{ResolutionMode, ScannerBackend};
        for text in ["0,05", "0.05"] {
            let ctx = egui::Context::default();
            let mut mm = 0.5;
            let mut commands = Vec::new();
            let mut frame = |events| {
                let mut pos = egui::Pos2::ZERO;
                ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                    pos = fixed_voxel_input(ui, &mut mm, &mut commands).rect.center();
                }).textures_delta.clear();
                pos
            };
            let pos = frame(vec![]);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                    pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
                }]);
            }
            frame(vec![egui::Event::Text(text.into())]);
            frame(vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None,
                pressed: true, repeat: false, modifiers: Default::default() }]);
            let mut backend = scan_backend::MockScannerBackend::new();
            for cmd in commands { backend.send(cmd).unwrap(); }
            assert_eq!(backend.snapshot().device.live_resolution, ResolutionMode::Fixed { voxel_mm: 0.05 }, "{text}");
        }
    }

    #[test]
    fn binning_and_color_mapping_preserve_profile_tracking() {
        for tracking in [TrackingMode::Texture, TrackingMode::Geometry] {
            let mut panel = ScanPanel {
                primary_mode: PrimaryScanMode::Nir,
                last_profile_mode: Some((None, ScanMode::NirStructuredLight, tracking, false)),
                use_markers: false,
                ..Default::default()
            };
            panel.nir_binned = true;
            for color in [false, true] {
                panel.color_mapping = color;
                let mut commands = vec![];
                panel.emit_mode_commands(&mut commands);
                assert!(matches!(commands.as_slice(), [
                    UiCommand::Capture(CaptureCmd::SetScanMode(ScanMode::NirBinned)),
                    UiCommand::Capture(CaptureCmd::SetTrackingMode(mode)),
                    UiCommand::Capture(CaptureCmd::SetColorMapping(mapping)),
                ] if *mode == tracking && *mapping == color));
            }
        }
    }
}

impl Default for ScanPanel {
    fn default() -> Self {
        Self {
            primary_mode: PrimaryScanMode::BlueLight,
            use_markers: true,
            color_mapping: false,
            cross_lines: false,
            nir_binned: false,
            raw_path: "capture.raptor-raw".into(),
            markers_path: "captures/global_markers.raptor-markers".into(),
            last_exposure_sent: None,
            last_gain_sent: None,
            presets: PresetStore::default(),
            selected_preset: 0,
            new_preset_name: String::new(),
            tuning_window_open: false,
            request_settings: false,
            last_profile_mode: None,
            photo_units: true,
            calibrations: Default::default(),
            live_resolution_draft: None,
            timeline_draft: None,
            timeline_preview: Default::default(),
        }
    }
}

impl ScanPanel {
    pub(crate) fn preview_timeline(&mut self, snap: &mut scan_api::AppStateSnapshot) {
        self.timeline_preview.display(snap,self.timeline_draft);
    }

    fn apply_preset(preset: &ScanPreset, dev: &scan_api::DeviceStatus, commands: &mut Vec<UiCommand>) {
        commands.push(UiCommand::Capture(CaptureCmd::SetAutoExposure(
            preset.auto_exposure,
        )));
        if !preset.auto_exposure {
            commands.push(UiCommand::Capture(CaptureCmd::SetExposureUs(
                preset.exposure_us,
            )));
            commands.push(UiCommand::Capture(CaptureCmd::SetGain(preset.gain)));
        }
        commands.extend(preset.fusion_commands(dev).into_iter().map(UiCommand::Capture));
        commands.push(UiCommand::Capture(CaptureCmd::SetDetectionTuning(
            preset.tuning,
        )));
        commands.push(UiCommand::Mesh(MeshCmd::SetResolution {
            mode: preset.mesh_resolution,
        }));
    }



        fn show_tuning_window(&mut self, egui_ctx: &egui::Context, ctx: &mut PanelCtx<'_>) {
            if !self.tuning_window_open {
                return;
            }
            let dev = &ctx.snap.device;
            let mut open = self.tuning_window_open;
            egui::Window::new("Live Setup & Presets")
                .open(&mut open)
                .resizable(true)
                .default_width(360.0)
                .show(egui_ctx, |ui| {
                // 1. Presets
                section_title(ui, "Scan Presets");
                ui.add_space(3.0);
                if self.selected_preset >= self.presets.presets.len() {
                    self.selected_preset = 0;
                }
                let current_name = self
                    .presets
                    .presets
                    .get(self.selected_preset)
                    .map_or("Standard", |p| p.name.as_str())
                    .to_string();
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("scan_preset_combo")
                        .width(ui.available_width() - 64.0)
                        .selected_text(&current_name)
                        .show_ui(ui, |ui| {
                            for (idx, p) in self.presets.presets.iter().enumerate() {
                                let label = if p.builtin {
                                    p.name.clone()
                                } else {
                                    match p.ram {
                                        PresetRam::Keep => format!("★ {}", p.name),
                                        PresetRam::Auto => format!("★ {} · RAM: Auto", p.name),
                                        PresetRam::Manual(mb) => format!("★ {} · {mb} MiB", p.name),
                                    }
                                };
                                if ui
                                    .selectable_value(&mut self.selected_preset, idx, label)
                                    .clicked()
                                {
                                    if !p.needs_confirmation(dev) {
                                        Self::apply_preset(p, dev, ctx.commands);
                                    }
                                }
                            }
                        });
                    if ui.button("Apply").clicked()
                        && let Some(p) = self.presets.presets.get(self.selected_preset)
                    {
                        Self::apply_preset(p, dev, ctx.commands);
                    }
                });
                if matches!(dev.session_state, ScanSessionState::Paused | ScanSessionState::Scanning) {
                    ui.small("Speicher und Filter bleiben bis zum Entschärfen unverändert.");
                } else if self.presets.presets.get(self.selected_preset).is_some_and(|p| p.needs_confirmation(dev)) {
                    ui.small("Dieses Preset wechselt zu RAM-Auto. Mit Apply bestätigen.");
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let is_custom = self
                        .presets
                        .presets
                        .get(self.selected_preset)
                        .is_some_and(|p| !p.builtin);
                    let btn_space = if is_custom { 112.0 } else { 58.0 };
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_preset_name)
                            .hint_text("Preset name (e.g. 3D-Spray)…")
                            .desired_width((ui.available_width() - btn_space).max(80.0)),
                    );
                    if ui
                        .add_enabled(
                            !self.new_preset_name.trim().is_empty(),
                            egui::Button::new("Save"),
                        )
                        .clicked()
                    {
                        let preset = ScanPreset {
                            name: self.new_preset_name.trim().to_string(),
                            builtin: false,
                            auto_exposure: dev.auto_exposure,
                            exposure_us: dev.exposure_us,
                            gain: dev.gain,
                            noise_filter: dev.noise_filter,
                            ram: if dev.fusion_ram_auto {
                                PresetRam::Auto
                            } else {
                                PresetRam::Manual(dev.fusion_ram_mb)
                            },
                            reserve_pct: dev.reserve_pct,
                            tuning: dev.tuning,
                            mesh_resolution: ctx.snap.mesh_resolution,
                        };
                        let saved_name = preset.name.clone();
                        self.presets.save_custom(preset);
                        if let Some(pos) = self
                            .presets
                            .presets
                            .iter()
                            .position(|p| !p.builtin && p.name == saved_name)
                        {
                            self.selected_preset = pos;
                        }
                        self.new_preset_name.clear();
                    }
                    if is_custom
                        && ui
                            .button(RichText::new("Del").color(STATUS_RED))
                            .on_hover_text("Delete selected custom preset")
                            .clicked()
                    {
                        let del_name = current_name.clone();
                        self.presets.delete_custom(&del_name);
                        self.selected_preset = 0;
                    }
                });

                ui.separator();

                // 2. Optics
                ui.horizontal(|ui| {
                    section_title(ui, "Optics (Live)");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.checkbox(&mut self.photo_units, "1/s · ISO")
                            .on_hover_text(
                                "Display shutter speed as fraction (1/x s) and gain as ISO equivalent (base ISO 100)",
                            );
                    });
                });
                ui.horizontal(|ui| {
                    let mut auto_exp = dev.auto_exposure;
                    if ui.checkbox(&mut auto_exp, "Auto Exposure").changed() {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SetAutoExposure(auto_exp)));
                    }
                    let green_btn = egui::Button::new(
                        RichText::new("● Auto 1×")
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::from_rgb(12, 24, 16)),
                    )
                    .fill(STATUS_GREEN)
                    .corner_radius(egui::CornerRadius::same(10));
                    if ui
                        .add(green_btn)
                        .on_hover_text(
                            "One-shot Auto Exposure (Pentax Green Button): meter once and lock into manual mode",
                        )
                        .clicked()
                    {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::AutoExposeOnce));
                    }
                });
                let photo_units = self.photo_units;
                ui.add_enabled_ui(!dev.auto_exposure, |ui| {
                    let (exp_min, exp_max) = dev.capabilities.exposure_range_us;
                    let mut exposure = dev.exposure_us;
                    if exposure_slider(ui, &mut exposure, exp_min, exp_max, photo_units) {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SetExposureUs(exposure)));
                    }
                    let (gain_min, gain_max) = dev.capabilities.gain_range;
                    if gain_max > gain_min {
                        let mut gain = dev.gain;
                        if gain_slider(ui, &mut gain, gain_min, gain_max, photo_units) {
                            ctx.commands
                                .push(UiCommand::Capture(CaptureCmd::SetGain(gain)));
                        }
                    }
                });

                if self.primary_mode == PrimaryScanMode::Nir
                    || dev.color_mapping
                    || dev.tracking_mode == TrackingMode::Texture
                {
                    let mut led_idx = usize::from(dev.white_led_level.min(4));
                    let led_label = if led_idx == 0 {
                        "Off".to_string()
                    } else {
                        format!("Level {led_idx} / 4")
                    };
                    if labeled_stepped_slider(ui, "White LEDs", &mut led_idx, 4, led_label) {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SetWhiteLedLevel(
                                led_idx as u8,
                            )));
                    }
                }

                ui.separator();

                // 3. Marker Sensitivity
                section_title(ui, "Marker Sensitivity (Live)");
                ui.label(
                    RichText::new("Higher = stricter (suppresses false markers on shiny parts)")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
                let mut tuning = dev.tuning;
                let mut tuning_changed = false;
                let mut m_min = u32::from(tuning.marker_threshold_min);
                if labeled_slider(ui, "Marker Min Brightness", &mut m_min, 16..=220, |v| {
                    format!("{v} DN")
                }) {
                    tuning.marker_threshold_min = m_min as u8;
                    tuning_changed = true;
                }
                let mut m_off = u32::from(tuning.marker_threshold_offset);
                if labeled_slider(ui, "Marker Contrast Offset", &mut m_off, 4..=80, |v| {
                    format!("+{v} DN")
                }) {
                    tuning.marker_threshold_offset = m_off as u8;
                    tuning_changed = true;
                }

                ui.separator();

                // 4. Laser Sensitivity
                section_title(ui, "Laser Sensitivity (Live)");
                ui.label(
                    RichText::new("Lower = captures darker parts · Higher = less noise")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
                if labeled_slider(
                    ui,
                    "Laser Min Brightness",
                    &mut tuning.laser_threshold_min,
                    8..=120,
                    |v| format!("{v} DN"),
                ) {
                    tuning_changed = true;
                }
                if labeled_slider(
                    ui,
                    "Laser Contrast Offset",
                    &mut tuning.laser_threshold_offset,
                    4..=40,
                    |v| format!("+{v} DN"),
                ) {
                    tuning_changed = true;
                }

                ui.separator();

                if tuning_changed {
                    ctx.commands
                        .push(UiCommand::Capture(CaptureCmd::SetDetectionTuning(tuning)));
                }

                ui.add_space(6.0);
                if secondary_button(ui, "Reset to Defaults", true).clicked() {
                    let def = ScanPreset::builtins().into_iter().next().unwrap();
                    Self::apply_preset(&def, dev, ctx.commands);
                    self.selected_preset = 0;
                }
            });
        self.tuning_window_open = open;
    }
    fn emit_mode_commands(&self, commands: &mut Vec<UiCommand>) {
        let scan_mode = match self.primary_mode {
            PrimaryScanMode::BlueLight => {
                if self.cross_lines {
                    ScanMode::BlueLaserCrossLines
                } else {
                    ScanMode::BlueLaser7Line
                }
            }
            PrimaryScanMode::Nir => {
                if self.nir_binned {
                    ScanMode::NirBinned
                } else {
                    ScanMode::NirStructuredLight
                }
            }
        };
        let color_mapping = self.primary_mode == PrimaryScanMode::Nir && self.color_mapping;
        let tracking_mode = if self.use_markers {
            TrackingMode::Marker
        } else if matches!(self.last_profile_mode, Some((_, _, TrackingMode::Texture, _))) {
            TrackingMode::Texture
        } else {
            TrackingMode::Geometry
        };
        commands.push(UiCommand::Capture(CaptureCmd::SetScanMode(scan_mode)));
        commands.push(UiCommand::Capture(CaptureCmd::SetTrackingMode(
            tracking_mode,
        )));
        commands.push(UiCommand::Capture(CaptureCmd::SetColorMapping(
            color_mapping,
        )));
    }
    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &mut PanelCtx<'_>) {
        let dev = &ctx.snap.device;

        let current=(dev.active_scanner_id.clone(),dev.scan_mode,dev.tracking_mode,dev.color_mapping);
        if self.last_profile_mode.as_ref()!=Some(&current){
            self.primary_mode=if matches!(dev.scan_mode, ScanMode::NirStructuredLight|ScanMode::NirBinned){PrimaryScanMode::Nir}else{PrimaryScanMode::BlueLight};
            self.use_markers=dev.tracking_mode==TrackingMode::Marker;
            self.cross_lines=dev.scan_mode==ScanMode::BlueLaserCrossLines;
            self.nir_binned=dev.scan_mode==ScanMode::NirBinned;
            self.color_mapping=dev.color_mapping;
            self.last_exposure_sent=None;
            self.last_gain_sent=None;
            self.last_profile_mode=Some(current);
        }
        if dev.session_state == ScanSessionState::Scanning
            && let scan_api::ResolutionMode::Adaptive { max_mm, .. } = dev.live_resolution {
            let (label, size) = if dev.detail_active { ("DETAIL", max_mm * 0.5) }
                else if dev.manual_mode { ("Grundgröße", max_mm) } else { ("Adaptiv (WIP) · Basis", max_mm) };
            ui.label(RichText::new(format!("{label} · {size:.3} mm")).strong().color(if dev.detail_active { STATUS_GREEN } else { TEXT_SECONDARY }));
            if dev.live_adaptive_stats.is_some_and(|s| s.capacity_limited) {
                ui.colored_label(STATUS_YELLOW, "Speicherlimit: Verfeinerung unvollständig");
            }
        }
        if dev.memory_blocked {
            ui.colored_label(STATUS_RED, "Speicher knapp: Live-Fusion blockiert. RAM freigeben.");
        }
        // Card 1: Scanner & Session Control
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "Scanner");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(
                        ui,
                        Icon::Settings,
                        TEXT_MUTED,
                        if matches!(dev.session_state,ScanSessionState::Scanning|ScanSessionState::Paused){"Zum Konfigurieren Aufnahme beenden"}else{"Scanner: Grundeinstellungen und Tastenbelegung"},
                    )
                    .clicked()
                    {
                        self.request_settings = true;
                    }
                    if icon_button(ui, Icon::Refresh, TEXT_MUTED, "Scanner abfragen · Firmware und Werkskalibrierung lesen").clicked() {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::RefreshDevice));
                    }
                    ui.label(
                        RichText::new(format!(
                            "FW {} · {}M",
                            dev.firmware_version, dev.usb_speed_mbps
                        ))
                        .monospace()
                        .size(10.5)
                        .color(TEXT_MUTED),
                    );
                });
            });

            if matches!(dev.session_state, ScanSessionState::Scanning | ScanSessionState::Paused)
                || dev.ir1_missing_estimate > 0 || dev.dropped_packets + dev.rejected_frames + dev.unpaired_frames + dev.skipped_fusion > 0
            {
                ui.small(format!("IR1 missed ≈ {} · Rejected buffers {}",
                    dev.ir1_missing_estimate, dev.rejected_frames))
                    .on_hover_text("Estimated from gaps between decoded IR1 timestamps. Several rejected camera buffers can belong to one exposure. Startup and shutdown gaps are not estimated.");
                ui.small(format!("Queue {} · Unpaired {} · Fusion {}",
                    dev.dropped_packets, dev.unpaired_frames, dev.skipped_fusion))
                    .on_hover_text("Since arming: packets not queued, unmatched stereo frames and skipped fusion batches. Counts can overlap.");
            }
            if ctx.snap.available_scanners.len() > 1 {
                let selected_label = dev.product_name.clone();
                egui::ComboBox::from_id_salt("scanner_selector")
                    .selected_text(selected_label)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for sc in &ctx.snap.available_scanners {
                            let is_active = dev.active_scanner_id.as_ref() == Some(&sc.id);
                            let label = if sc.verified {
                                format!("{} ({})", sc.product_name, sc.driver_id)
                            } else {
                                format!("{} ({}, unverified)", sc.product_name, sc.driver_id)
                            };
                            if ui.selectable_label(is_active, label).clicked() && !is_active {
                                ctx.commands
                                    .push(UiCommand::Capture(CaptureCmd::SelectScanner(
                                        sc.id.clone(),
                                    )));
                            }
                        }
                    });
            } else {
                ui.label(
                    RichText::new(&dev.product_name)
                        .strong()
                        .size(13.0)
                        .color(TEXT_SECONDARY),
                );
            }
            ui.label(
                RichText::new(format!(
                    "FW {} — behavior profile: auto (FW-gated props)",
                    if dev.firmware_version.is_empty() {
                        "—"
                    } else {
                        &dev.firmware_version
                    }
                ))
                .size(10.5)
                .color(TEXT_MUTED),
            );

            ui.add_space(5.0);
            let scanning = dev.session_state == ScanSessionState::Scanning;
            let armed = dev.session_state == ScanSessionState::Paused;
            let ready = dev.session_state == ScanSessionState::Ready;
            let has_scans = !ctx.snap.scene.is_empty();
            if let scan_api::ResolutionMode::Fixed { voxel_mm } = dev.live_resolution {
                ui.small(format!("Live Fusion · Fix {voxel_mm:.3} mm · {:?}", dev.noise_filter));
            }

            if armed {
                status_pill(ui, if dev.waiting_for_stereo { "Warte auf IR1 / IR2 …" } else { "ARMED — Press Start on Scanner" }, STATUS_YELLOW);
                ui.add_space(5.0);
            } else if scanning {
                status_pill(ui, "SCANNING — Press Button to Pause", STATUS_GREEN);
                ui.add_space(5.0);
            }

            if scanning || armed {
                if ctx.snap.laser_plus {
                    if dev.scan_mode == ScanMode::BlueLaser7Line && dev.tracking_mode == TrackingMode::Marker
                        && matches!(dev.live_resolution, scan_api::ResolutionMode::Fixed { .. }) {
                        ui.small("Laser+ · Nach dem Scan Projekt speichern");
                    } else {
                        ui.colored_label(STATUS_YELLOW, "Laser+ inaktiv · 7 Linien, Marker und festes Raster nötig");
                    }
                }
                if ctx.snap.recording_raw {
                    ui.small("RAW · Aufnahme läuft");
                } else {
                    ui.colored_label(STATUS_YELLOW, "Live · Keine RAW-Aufnahme");
                }
            }
            if !scanning && !armed {
                let (label, hover) = if has_scans {
                    (
                        "Create New Scan",
                        "Creates a new scan, resets the fusion volume, and arms the scanner; press physical Start on scanner to begin",
                    )
                } else {
                    (
                        "Arm Scanner",
                        "Starts illuminated aiming preview; wait for IR1/IR2 before pressing Start",
                    )
                };
                let pending = self.live_resolution_draft.is_some_and(|v| v != (dev.live_resolution, dev.manual_mode));
                if pending { ui.colored_label(STATUS_YELLOW, "Live Fusion: Einstellung noch nicht übernommen"); }
                if let Some(t) = ctx.snap.timelines.iter().find(|t|Some(t.node)==ctx.snap.active_node) {
                    let epoch=ctx.snap.project_epoch;
                    let node=t.node;
                    let idle=ctx.snap.active_job.is_none();
                    let frame=match self.timeline_draft {
                        Some((e,id,c,f)) if e==epoch && id==node && c==t.cursor => f.min(t.frames),
                        _=>t.cursor,
                    };
                    let mut frame=frame;
                    ui.separator();
                    ui.strong("Zeitleiste · Messdaten");
                    ui.small(format!("Aktiv: {} / {} · {:.3} mm · {:?}",t.cursor,t.frames,t.voxel_mm,t.noise));
                    ui.add_enabled(idle,egui::Slider::new(&mut frame,1..=t.frames).text("Schritt"));
                    let step=&t.steps[frame-1];
                    if let Some(detail) = step.laser {
                        egui::CollapsingHeader::new(format!("Laser+ · {} Punkte", detail.counts.iter().sum::<u32>()))
                            .id_salt(("laser_step", epoch, node.0)).show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for (i, count) in detail.counts.iter().enumerate() {
                                    ui.small(format!("L{}: {count}", i + 1));
                                }
                            });
                            let [x,y,z] = detail.camera_mm;
                            ui.small(format!("Kamera: {x:.2} / {y:.2} / {z:.2} mm"));
                            if let Some(rms) = detail.marker_rms_mm {
                                ui.small(format!("Marker-RMS: {rms:.3} mm"));
                            } else {
                                ui.small("Marker-RMS nicht verfügbar");
                            }
                        });
                    }
                    if step.parent>0 {
                        let dt=step.timestamp_us.saturating_sub(t.steps[step.parent-1].timestamp_us);
                        ui.horizontal_wrapped(|ui| {
                            if ui.small_button("← Vorgänger").clicked(){frame=step.parent;}
                            if (0..=1_000_000).contains(&dt) {ui.small(format!("+{:.1} ms",dt as f64/1000.));}
                            else {ui.small("Aufnahmepause");}
                        });
                    }
                    if frame!=t.cursor {ui.colored_label(STATUS_YELLOW,"Reduzierte Vorschau · noch nicht übernommen");}
                    if t.steps[frame-1].parent != frame-1 { ui.small(format!("Fortsetzung ab Schritt {}",t.steps[frame-1].parent)); }
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(idle && frame!=t.cursor,egui::Button::new("Messstand laden")).clicked() {
                            ctx.commands.push(UiCommand::Capture(CaptureCmd::SeekScan{node,epoch,frame}));
                        }
                        if ui.small_button("Ende").clicked(){frame=t.frames;}
                        if ui.small_button("Aktuell").clicked(){frame=t.cursor;}
                    });
                    self.timeline_draft=Some((epoch,node,t.cursor,frame));
                    ui.small("Spätere Messungen bleiben abrufbar. Weiter scannen ergänzt den geladenen Stand.");
                    let compatible=matches!(dev.live_resolution,scan_api::ResolutionMode::Fixed{voxel_mm} if voxel_mm==t.voxel_mm)
                        && dev.noise_filter==t.noise && dev.scan_mode==ScanMode::BlueLaser7Line && dev.tracking_mode==TrackingMode::Marker;
                    if !compatible {ui.colored_label(STATUS_YELLOW,"Zum Fortsetzen: 7 Linien, Marker, Raster und Filter wie oben einstellen.");}
                    if primary_button(ui,"Weiter scannen · Laser",compatible && ready && dev.connected && idle && !pending && frame==t.cursor).clicked(){
                        ctx.commands.push(UiCommand::Capture(CaptureCmd::ContinueScan{node,epoch}));
                    }
                    ui.separator();
                }
                if primary_button(ui, label, ready && dev.connected && !pending)
                    .on_hover_text(hover)
                    .clicked()
                {
                    ctx.commands.push(UiCommand::Capture(CaptureCmd::StartScan));
                }
                if ready && let Some(id) = &dev.active_scanner_id {
                    if dev.idle_start_seconds > 0 {
                        if ui.small_button(format!("Starttaste deaktivieren · noch {} s", dev.idle_start_seconds)).clicked() {
                            ctx.commands.push(UiCommand::Capture(CaptureCmd::CancelStartListener));
                        }
                    } else if ui.add_enabled(!pending, egui::Button::new("Starttaste für 60 s aktivieren").small())
                        .on_hover_text("Optional: Die Taste am Scanner öffnet die beleuchtete Vorschau. Sonst bleibt der Scanner im Leerlauf frei.").clicked() {
                        ctx.commands.push(UiCommand::Capture(CaptureCmd::ListenForStart(id.clone())));
                    }
                }
            } else {
                ui.columns(2, |cols| {
                    if scanning {
                        if secondary_button(&mut cols[0], "Pause", true)
                            .on_hover_text("Pause hält die Kameras bereit. Mit Stop / Disarm den Scanner freigeben.").clicked() {
                            ctx.commands.push(UiCommand::Capture(CaptureCmd::PauseScan));
                        }
                        if danger_button(&mut cols[1], "Stop / Disarm", true).clicked() {
                            ctx.commands.push(UiCommand::Capture(CaptureCmd::StopScan));
                        }
                    } else {
                        if primary_button(&mut cols[0], "▶ Scan starten", armed && !dev.waiting_for_stereo).clicked() {
                            // Same semantics as the physical scanner Start button: begin
                            // scanning (armed) / resume (paused) without grabbing the scanner.
                            ctx.commands
                                .push(UiCommand::Capture(CaptureCmd::ToggleScan));
                        }
                        if danger_button(&mut cols[1], "Disarm Scanner", armed).clicked() {
                            ctx.commands.push(UiCommand::Capture(CaptureCmd::StopScan));
                        }
                    }
                });
            }

            self.calibrations.picker(ui,ctx.snap,ctx.commands);
        });

        ui.add_space(8.0);

        // Card 2: Scan Mode (Blue Light / NIR) + per-mode options below
        card(ui, |ui| {
            section_title(ui, "Scan Mode");
            ui.add_space(3.0);
            let caps = &dev.capabilities;
            let editable = matches!(
                dev.session_state,
                ScanSessionState::Ready | ScanSessionState::Disconnected
            );

            let mut mode_opts: Vec<(PrimaryScanMode, &str)> = Vec::new();
            let supports_blue = caps.supported_modes.contains(&ScanMode::BlueLaser7Line)
                || caps
                    .supported_modes
                    .contains(&ScanMode::BlueLaserCrossLines);
            let supports_nir = caps.supported_modes.contains(&ScanMode::NirStructuredLight)
                || caps.supported_modes.contains(&ScanMode::NirBinned);
            if supports_blue {
                mode_opts.push((PrimaryScanMode::BlueLight, "Blue Light"));
            }
            if supports_nir {
                mode_opts.push((PrimaryScanMode::Nir, "NIR"));
            }

            let mut changed = false;
            ui.add_enabled_ui(editable, |ui| {
                if let Some(m) = segmented_pills(ui, self.primary_mode, &mode_opts) {
                    self.primary_mode = m;
                    // Sensible default tracking when switching primary mode
                    self.use_markers = m == PrimaryScanMode::BlueLight;
                    changed = true;
                }

                ui.add_space(6.0);
                ui.label(RichText::new("Options").size(10.5).color(TEXT_MUTED));
                ui.add_space(2.0);

                match self.primary_mode {
                    PrimaryScanMode::BlueLight => {
                        if ui
                            .checkbox(&mut self.use_markers, "Use Markers")
                            .on_hover_text("Uncheck to scan without markers (geometry tracking)")
                            .changed()
                        {
                            changed = true;
                        }
                        if dev.scan_mode == ScanMode::BlueLaser7Line && dev.driver_id == "creality-raptor" {
                            let mut marker_light = dev.blue_marker_light;
                            let mut mask = dev.blue_line_mask;
                            ui.label("Blue marker light · experimental");
                            if let Some(value) = segmented_pills(ui, marker_light,
                                &[(None, "Auto"), (Some(true), "On"), (Some(false), "Off")]) {
                                marker_light = value;
                            }
                            if self.use_markers && marker_light == Some(false) {
                                ui.small("Off can prevent marker tracking. Auto follows Use Markers.");
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Scan lines");
                                if ui.selectable_label(mask == 127, "All").clicked() { mask = 127; }
                                if ui.selectable_label(mask == 8, "Center (4)").clicked() { mask = 8; }
                            });
                            ui.horizontal_wrapped(|ui| {
                                for i in 0..7 {
                                    let bit = 1u8 << i;
                                    if ui.selectable_label(mask & bit != 0, (i + 1).to_string()).clicked() {
                                        mask = if mask == 127 || mask == bit {
                                            bit
                                        } else { mask ^ bit };
                                    }
                                }
                            });
                            ui.small("Software filter: preview and fusion only. All 7 lines still project and support tracking.");
                            if (mask, marker_light) != (dev.blue_line_mask, dev.blue_marker_light) {
                                ctx.commands.push(UiCommand::Capture(CaptureCmd::SetBlueOptions { mask, marker_light }));
                            }
                        }
                        if caps
                            .supported_modes
                            .contains(&ScanMode::BlueLaserCrossLines)
                            && ui
                                .checkbox(&mut self.cross_lines, "Cross-Line Laser")
                                .changed()
                        {
                            changed = true;
                        }
                    }
                    PrimaryScanMode::Nir => {
                        if ui
                            .checkbox(&mut self.use_markers, "Use Markers")
                            .on_hover_text("Uncheck to scan without markers (geometry tracking)")
                            .changed()
                        {
                            changed = true;
                        }
                        if caps.supported_modes.contains(&ScanMode::NirBinned)
                            && ui
                                .checkbox(&mut self.nir_binned, "Binned Resolution (Faster)")
                                .on_hover_text("960×600 binned NIR mode for higher frame rate")
                                .changed()
                        {
                            changed = true;
                        }
                        if caps.has_rgb
                            && ui
                                .checkbox(&mut self.color_mapping, "Color Mapping")
                                .on_hover_text("Capture synchronized RGB texture color")
                                .changed()
                        {
                            changed = true;
                        }
                    }
                }
            });
            if changed {
                self.emit_mode_commands(ctx.commands);
            }
            if !editable {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Disarm scanner to change mode or options")
                        .size(10.0)
                        .italics()
                        .color(TEXT_MUTED),
                );
            }
        });

        ui.add_space(8.0);

        // Card 3: Sensor & Optics
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, "Sensor & Optics");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut auto_exp = dev.auto_exposure;
                    if ui
                        .checkbox(&mut auto_exp, "Auto")
                        .on_hover_text(
                            "Automatically adjust exposure and gain from live IR brightness; uncheck for manual control",
                        )
                        .changed()
                    {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SetAutoExposure(auto_exp)));
                    }
                    let green_btn = egui::Button::new(
                        RichText::new("● 1×")
                            .size(10.0)
                            .strong()
                            .color(egui::Color32::from_rgb(12, 24, 16)),
                    )
                    .fill(STATUS_GREEN)
                    .corner_radius(egui::CornerRadius::same(10));
                    if ui
                        .add(green_btn)
                        .on_hover_text(
                            "One-shot Auto Exposure (Pentax Green Button): meter once from live camera and lock in manual mode",
                        )
                        .clicked()
                    {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::AutoExposeOnce));
                    }
                    ui.checkbox(&mut self.photo_units, "1/s·ISO")
                        .on_hover_text(
                            "Toggle between photo units (1/x s, ISO) and raw sensor units (µs, ×)",
                        );
                });
            });
            ui.add_space(2.0);
            let photo_units = self.photo_units;
            ui.add_enabled_ui(!dev.auto_exposure, |ui| {
                let (exp_min, exp_max) = dev.capabilities.exposure_range_us;
                let mut exposure = dev.exposure_us;
                if exposure_slider(ui, &mut exposure, exp_min, exp_max, photo_units) {
                    let now = std::time::Instant::now();
                    let due = self.last_exposure_sent.is_none_or(|(prev, t)| {
                        prev != exposure && now.duration_since(t).as_millis() >= 60
                    });
                    if due {
                        self.last_exposure_sent = Some((exposure, now));
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SetExposureUs(exposure)));
                    }
                }
                let (gain_min, gain_max) = dev.capabilities.gain_range;
                if gain_max > gain_min {
                    ui.add_space(3.0);
                    let mut gain = dev.gain;
                    if gain_slider(ui, &mut gain, gain_min, gain_max, photo_units) {
                        let now = std::time::Instant::now();
                        let due = self.last_gain_sent.is_none_or(|(prev, t)| {
                            prev != gain && now.duration_since(t).as_millis() >= 60
                        });
                        if due {
                            self.last_gain_sent = Some((gain, now));
                            ctx.commands
                                .push(UiCommand::Capture(CaptureCmd::SetGain(gain)));
                        }
                    }
                }
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Quick").size(10.5).color(TEXT_MUTED));
                    let quick = if photo_units {
                        [
                            ("1/667 s", 1500u32, 1000u32),
                            ("1/333 s", 3000, 1000),
                            ("ISO 600", 6000, 6000),
                        ]
                    } else {
                        [
                            ("1.5 ms", 1500u32, 1000u32),
                            ("3.0 ms", 3000, 1000),
                            ("Dark", 6000, 6000),
                        ]
                    };
                    for (label, us, g) in quick {
                        if ui
                            .small_button(RichText::new(label).monospace().size(10.5))
                            .clicked()
                        {
                            ctx.commands
                                .push(UiCommand::Capture(CaptureCmd::SetExposureUs(us)));
                            ctx.commands
                                .push(UiCommand::Capture(CaptureCmd::SetGain(g)));
                        }
                    }
                });
            });
            if self.primary_mode == PrimaryScanMode::Nir
                || dev.color_mapping
                || dev.tracking_mode == TrackingMode::Texture
            {
                ui.add_space(4.0);
                let mut led_idx = usize::from(dev.white_led_level.min(4));
                let led_label = if led_idx == 0 {
                    "Off".to_string()
                } else {
                    format!("Level {led_idx} / 4")
                };
                if labeled_stepped_slider(ui, "White LEDs", &mut led_idx, 4, led_label) {
                    ctx.commands
                        .push(UiCommand::Capture(CaptureCmd::SetWhiteLedLevel(
                            led_idx as u8,
                        )));
                }
            }
            if dev.auto_exposure {
                ui.label(
                    RichText::new("Auto-exposure active — sliders mirror live exposure & gain")
                        .size(10.5)
                        .italics()
                        .color(TEXT_MUTED),
                );
            }
            ui.add_space(2.0);
            if !dev.auto_exposure && dev.connected {
                match dev.exposure_hint {
                    scan_api::ExposureHint::TooDark => {
                        ui.label(
                            RichText::new("Too dark — increase exposure or gain")
                                .size(10.5)
                                .color(STATUS_YELLOW),
                        );
                    }
                    scan_api::ExposureHint::TooBright => {
                        ui.label(
                            RichText::new("Overexposed — decrease exposure or gain")
                                .size(10.5)
                                .color(STATUS_RED),
                        );
                    }
                    scan_api::ExposureHint::Optimal => {}
                }
            }
            ui.add_space(6.0);
            if secondary_button(ui, "Live Setup & Presets…", true)
                .on_hover_text(
                    "Open floating window for Marker/Laser sensitivity, Exposure, Voxel size & custom Presets",
                )
                .clicked()
            {
                self.tuning_window_open = !self.tuning_window_open;
            }
        });


        self.show_tuning_window(ui.ctx(), ctx);

        ui.add_space(8.0);

        // Card 4: Fusion Volume Settings
        collapsible_card(ui, "scan_fusion_settings", "Live Fusion", true, |ui| {
            use scan_api::{AdaptiveRange, ResolutionMode, ScanSessionState};
            let locked = matches!(dev.session_state, ScanSessionState::Paused | ScanSessionState::Scanning);
            let current = dev.live_resolution;
            let applied = (current, dev.manual_mode);
            let (mut draft, mut manual) = self.live_resolution_draft.filter(|_| !locked).unwrap_or(applied);
            ui.add_enabled_ui(!locked, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(matches!(draft, ResolutionMode::Fixed { .. }), "Fix").clicked() && !matches!(draft, ResolutionMode::Fixed { .. }) {
                        manual = false;
                        draft = ResolutionMode::Fixed { voxel_mm: dev.tuning.live_voxel_mm };
                    }
                    if ui.selectable_label(manual, "Manuell").clicked() && !manual {
                        manual = true;
                        let max_mm = match draft {
                            ResolutionMode::Fixed { voxel_mm } => voxel_mm,
                            ResolutionMode::Adaptive { max_mm, .. } => max_mm,
                        }.max(2.0 * scan_api::resolution::MIN_VOXEL_MM);
                        draft = ResolutionMode::Adaptive { min_mm: max_mm * 0.5, max_mm };
                    }
                    let auto = !manual && matches!(draft, ResolutionMode::Adaptive { .. });
                    if ui.selectable_label(auto, "Adaptiv (WIP)").clicked() && !auto {
                        manual = false;
                        let AdaptiveRange { min_mm, max_mm } = AdaptiveRange::default();
                        draft = ResolutionMode::Adaptive { min_mm, max_mm };
                    }
                });
                let range = scan_api::resolution::MIN_VOXEL_MM..=scan_api::resolution::MAX_VOXEL_MM;
                let mut valid = true;
                match &mut draft {
                    ResolutionMode::Fixed { voxel_mm } => {
                        ui.small("Voxelgröße für die Live-Aufnahme");
                        ui.horizontal_wrapped(|ui| {
                            live_voxel_slider(ui, voxel_mm, ctx.commands);
                            fixed_voxel_input(ui, voxel_mm, ctx.commands);
                        });
                        ui.horizontal_wrapped(|ui| {
                            for mm in [0.02_f32, 0.05, 0.10, 0.20, 0.50] {
                                if ui.selectable_label(*voxel_mm == mm, format!("{mm:.2}")).clicked() {
                                    *voxel_mm = mm;
                                    set_fixed_live(mm, ctx.commands);
                                }
                            }
                            ui.small("mm");
                        });
                        if *voxel_mm < scan_api::resolution::EXPERIMENTAL_BELOW_MM {
                            ui.small("Unter 0,10 mm experimentell.");
                        }
                    }
                    ResolutionMode::Adaptive { min_mm, max_mm } if manual => {
                        let lo = scan_api::resolution::MIN_VOXEL_MM;
                        let hi = scan_api::resolution::MAX_VOXEL_MM;
                        if ui.add(egui::DragValue::new(max_mm).custom_parser(parse_mm).range(2.0*lo..=hi).speed(0.01).suffix(" mm").max_decimals(3).prefix("Grundgröße: ")).changed() {
                            *min_mm = *max_mm * 0.5;
                        }
                        if ui.add(egui::DragValue::new(min_mm).custom_parser(parse_mm).range(lo..=hi*0.5).speed(0.005).suffix(" mm").max_decimals(3).prefix("Detailgröße: ")).changed() {
                            *max_mm = *min_mm * 2.0;
                        }
                        ui.small("Gekoppelt 2:1 · Taste unter Scanner ⚙ → Voxel: Umschalten belegen.");
                    }
                    ResolutionMode::Adaptive { min_mm, max_mm } => {
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(min_mm).custom_parser(parse_mm).range(range.clone()).speed(0.01).suffix(" mm").max_decimals(3).prefix("Min: "));
                            ui.add(egui::DragValue::new(max_mm).custom_parser(parse_mm).range(range).speed(0.01).suffix(" mm").max_decimals(3).prefix("Max: "));
                        });
                        match (AdaptiveRange { min_mm: *min_mm, max_mm: *max_mm }).two_level_mm() {
                            Ok((fine, coarse)) => { ui.small(format!("Rasterstufen: {fine:.3} / {coarse:.3} mm")); }
                            Err(_) => { valid = false; ui.small("Max. muss mindestens doppelt so groß sein wie Min."); }
                        }
                    }
                }
                if (draft, manual) != applied && ui.add_enabled(valid, egui::Button::new("Übernehmen")).clicked() {
                    let cmd = match draft {
                        ResolutionMode::Adaptive { max_mm, .. } if manual => CaptureCmd::SetManualResolution(max_mm),
                        _ => CaptureCmd::SetLiveResolution(draft),
                    };
                    ctx.commands.push(UiCommand::Capture(cmd));
                }
            });
            self.live_resolution_draft = (!locked && (draft, manual) != applied).then_some((draft, manual));
            if locked { ui.small("Voxelgrößen, Speicher und Filter vor dem Scharfschalten einstellen."); }
            if let Some(stats) = dev.live_adaptive_stats {
                ui.small(format!("Aktiv: {} grobe Zellen ({:.3} mm), {} feine Zellen ({:.3} mm)", stats.coarse_cells, stats.coarse_mm, stats.fine_cells, stats.fine_mm));
                ui.small(format!("Letzter Fusionsframe: {} übernommen, {} redundant · Cache: {} Punkte", stats.retained_points, stats.reduced_points, stats.cached_points));
                if stats.shift_rejections > 0 {
                    ui.small(format!("Registrierung prüfen: {} Frames wegen gemeinsamem Flächenversatz nicht fusioniert.",stats.shift_rejections));
                }
                if stats.capacity_limited { ui.small("Adaptives Budget erreicht: Live-Fusion kann unvollständig sein. Raw-Aufzeichnung ist davon unabhängig."); }
            }
            if matches!(current, ResolutionMode::Adaptive { .. }) {
                #[cfg(feature = "experimental-t14")]
                {
                    use crate::interaction::VoxelDisplay;
                    let mut live = ctx.interaction.voxel_display == VoxelDisplay::Live;
                    if ui.checkbox(&mut live, "Live-Voxel im 3D-View").changed() {
                        ctx.interaction.voxel_display = if live { VoxelDisplay::Live } else { VoxelDisplay::Off };
                    }
                    if live {
                        ui.small("Stichprobe: Gold = grob, Türkis = fein. Maus über Zellmitte für Diagnose der Basisregion.");
                        if secondary_button(ui, "Voxel-Detailzoom", dev.live_voxels.is_some()).clicked() {
                            ctx.interaction.focus_voxels = true;
                        }
                    }
                }
            }
            ui.separator();
            ui.add_enabled_ui(!locked, |ui| {
                use scan_api::NoiseFilter;
                let mut automatic = dev.fusion_ram_auto;
                let mut manual_mb = dev.fusion_ram_mb;
                let mut reserve_pct = dev.reserve_pct;
                ui.horizontal(|ui| {
                    ui.label("Speicher");
                    ui.selectable_value(&mut automatic, true, "Auto");
                    ui.selectable_value(&mut automatic, false, "Manuell");
                });
                // Switching to manual seeds the limit with the flat auto value:
                // currently available RAM minus the 20% margin.
                if !automatic
                    && manual_mb == scan_api::DEFAULT_FUSION_RAM_MB
                    && dev.available_mb > 0
                {
                    manual_mb = (u64::from(dev.available_mb) * 80 / 100).min(u32::MAX as u64) as u32;
                }
                if !automatic {
                    ui.horizontal(|ui| {
                        ui.label("Volumenlimit");
                        ui.add(egui::DragValue::new(&mut manual_mb)
                            .range(scan_api::FUSION_RAM_MIN_MB..=scan_api::FUSION_RAM_MAX_MB)
                            .speed(64).suffix(" MiB"));
                    });
                }
                ui.add(egui::Slider::new(&mut reserve_pct, 10..=40).suffix(" %").text("Reserve"));
                if (automatic, manual_mb, reserve_pct) != (dev.fusion_ram_auto, dev.fusion_ram_mb, dev.reserve_pct) {
                    ctx.commands.push(UiCommand::Capture(CaptureCmd::SetMemoryPolicy {
                        automatic, manual_mb, reserve_pct,
                    }));
                }
                let mut filter = dev.noise_filter;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Rauschfilter");
                    ui.selectable_value(&mut filter, NoiseFilter::Off, "Aus");
                    ui.selectable_value(&mut filter, NoiseFilter::Classic, "Klassisch");
                    ui.selectable_value(&mut filter, NoiseFilter::Adaptive, "Adaptiv");
                    ui.selectable_value(&mut filter, NoiseFilter::Strict, "Streng");
                });
                if filter != dev.noise_filter {
                    ctx.commands.push(UiCommand::Capture(CaptureCmd::SetNoiseFilter(filter)));
                }
            });
            ui.small(format!("Volumenbudget: {} MiB · Verfügbar: {} MiB · Prozess (RSS): {} MiB",
                dev.volume_budget_mb, dev.available_mb, dev.process_rss_mb));
            ui.small("Das Volumenbudget begrenzt nicht den gesamten Prozess. Raw bleibt unverändert.");
        });

        ui.add_space(8.0);

        // Card 5: Collapsible Raw Stream Recording
        collapsible_card(
            ui,
            "scan_raw_recording",
            "Raw Stream Recording",
            false,
            |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.raw_path)
                            .desired_width(ui.available_width() - 68.0),
                    );
                    let rec_col = if ctx.snap.recording_raw {
                        STATUS_RED
                    } else {
                        STATUS_YELLOW
                    };
                    if ui
                        .button(
                            RichText::new(if ctx.snap.recording_raw {
                                "Stop"
                            } else {
                                "Rec"
                            })
                            .color(rec_col)
                            .strong(),
                        )
                        .clicked()
                    {
                        let target = if ctx.snap.recording_raw {
                            None
                        } else {
                            Some(PathBuf::from(&self.raw_path))
                        };
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::ToggleRawRecording(target)));
                    }
                });
            },
        );

        ui.add_space(8.0);

        // Card 5: Collapsible Global Marker Map
        collapsible_card(
            ui,
            "scan_global_markers",
            "Global Marker Map",
            false,
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.markers_path)
                        .desired_width(ui.available_width()),
                );
                ui.add_space(4.0);
                ui.columns(3, |cols| {
                    if secondary_button(&mut cols[0], "Save Map", true).clicked() {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::SaveGlobalMarkers(
                                PathBuf::from(&self.markers_path),
                            )));
                    }
                    if secondary_button(&mut cols[1], "Load Map", true).clicked() {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::LoadGlobalMarkers(
                                PathBuf::from(&self.markers_path),
                            )));
                    }
                    if danger_button(&mut cols[2], "Reset", true)
                        .on_hover_text("Clear all loaded / scanned reference markers from memory")
                        .clicked()
                    {
                        ctx.commands
                            .push(UiCommand::Capture(CaptureCmd::ClearGlobalMarkers));
                    }
                });
            },
        );


    }
}
