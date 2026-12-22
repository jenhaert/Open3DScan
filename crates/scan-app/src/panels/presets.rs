//! Persistent scan presets (built-in + user-saved in `~/.config/open3dscan/scan_presets.ini`).

use std::path::PathBuf;

use scan_api::resolution::ResolutionMode;
use scan_api::{ButtonMappingConfig, DetectionTuning, NoiseFilter, ScannerButtonAction};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PresetRam {
    /// Built-ins and legacy presets do not change the device's memory policy.
    Keep,
    Auto,
    Manual(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScanPreset {
    pub name: String,
    pub builtin: bool,
    pub auto_exposure: bool,
    pub exposure_us: u32,
    pub gain: u32,
    pub noise_filter: NoiseFilter,
    pub ram: PresetRam,
    pub reserve_pct: u8,
    pub tuning: DetectionTuning,
    /// Persisted TSDF mesh resolution mode (see `scan_api::resolution`). Older INI
    /// files without this key fall back to the default fixed resolution.
    pub mesh_resolution: ResolutionMode,
}

impl ScanPreset {
    pub fn needs_confirmation(&self, dev: &scan_api::DeviceStatus) -> bool {
        !dev.fusion_ram_auto && self.ram == PresetRam::Auto
    }

    pub fn fusion_commands(&self, dev: &scan_api::DeviceStatus) -> Vec<scan_api::CaptureCmd> {
        use scan_api::{CaptureCmd, ScanSessionState};
        if matches!(dev.session_state, ScanSessionState::Paused | ScanSessionState::Scanning) {
            return Vec::new();
        }
        let mut commands = vec![CaptureCmd::SetNoiseFilter(self.noise_filter)];
        let manual_mb = match self.ram {
            PresetRam::Keep => return commands,
            PresetRam::Auto => dev.fusion_ram_mb,
            PresetRam::Manual(mb) => mb,
        };
        commands.push(CaptureCmd::SetMemoryPolicy {
            automatic: self.ram == PresetRam::Auto,
            manual_mb,
            reserve_pct: self.reserve_pct,
        });
        commands
    }

    pub fn builtins() -> Vec<Self> {
        vec![
            Self {
                name: "Standard (Default)".into(),
                builtin: true,
                auto_exposure: true,
                exposure_us: 2403,
                gain: 1000,
                noise_filter: NoiseFilter::Classic,
                ram: PresetRam::Keep,
                reserve_pct: 20,
                tuning: DetectionTuning::default(),
                mesh_resolution: ResolutionMode::Fixed { voxel_mm: 0.5 },
            },
            Self {
                name: "3D-Scanspray (Matt / Weiß)".into(),
                builtin: true,
                auto_exposure: false,
                exposure_us: 1400,
                gain: 2000,
                noise_filter: NoiseFilter::Classic,
                ram: PresetRam::Keep,
                reserve_pct: 20,
                tuning: DetectionTuning {
                    marker_threshold_min: 110,
                    marker_threshold_offset: 28,
                    laser_threshold_min: 28,
                    laser_threshold_offset: 12,
                    live_voxel_mm: 0.3,
                },
                mesh_resolution: ResolutionMode::Fixed { voxel_mm: 0.3 },
            },
            Self {
                name: "Dunkles / Schwarzes Bauteil".into(),
                builtin: true,
                auto_exposure: false,
                exposure_us: 2800,
                gain: 5000,
                noise_filter: NoiseFilter::Classic,
                ram: PresetRam::Keep,
                reserve_pct: 20,
                tuning: DetectionTuning {
                    marker_threshold_min: 95,
                    marker_threshold_offset: 24,
                    laser_threshold_min: 14,
                    laser_threshold_offset: 6,
                    live_voxel_mm: 0.5,
                },
                mesh_resolution: ResolutionMode::Fixed { voxel_mm: 0.5 },
            },
            Self {
                name: "Glänzend / Metallisch".into(),
                builtin: true,
                auto_exposure: false,
                exposure_us: 1200,
                gain: 1500,
                noise_filter: NoiseFilter::Classic,
                ram: PresetRam::Keep,
                reserve_pct: 20,
                tuning: DetectionTuning {
                    marker_threshold_min: 135,
                    marker_threshold_offset: 36,
                    laser_threshold_min: 36,
                    laser_threshold_offset: 16,
                    live_voxel_mm: 0.4,
                },
                mesh_resolution: ResolutionMode::Fixed { voxel_mm: 0.4 },
            },
        ]
    }
}

pub struct PresetStore {
    pub presets: Vec<ScanPreset>,
    path: PathBuf,
}

impl Default for PresetStore {
    fn default() -> Self {
        let path = presets_file_path();
        let mut presets = ScanPreset::builtins();
        presets.extend(load_custom_presets(&path));
        Self { presets, path }
    }
}

impl PresetStore {
    pub fn save_custom(&mut self, mut preset: ScanPreset) {
        preset.builtin = false;
        let name = preset.name.trim().to_string();
        if name.is_empty() {
            return;
        }
        preset.name = name;
        if let Some(existing) = self
            .presets
            .iter_mut()
            .find(|p| !p.builtin && p.name.eq_ignore_ascii_case(&preset.name))
        {
            *existing = preset;
        } else {
            self.presets.push(preset);
        }
        let _ = write_custom_presets(&self.path, &self.presets);
    }

    pub fn delete_custom(&mut self, name: &str) {
        let before = self.presets.len();
        self.presets.retain(|p| p.builtin || p.name != name);
        if self.presets.len() != before {
            let _ = write_custom_presets(&self.path, &self.presets);
        }
    }
}

fn presets_file_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg)
            .join("open3dscan")
            .join("scan_presets.ini");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("open3dscan")
            .join("scan_presets.ini");
    }
    PathBuf::from("scan_presets.ini")
}

fn load_custom_presets(path: &PathBuf) -> Vec<ScanPreset> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cur: Option<ScanPreset> = None;
    let mut explicit_filter = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if let Some(p) = cur.take() {
                out.push(p);
            }
            explicit_filter = false;
            let name = line[1..line.len() - 1].trim().to_string();
            if !name.is_empty() {
                cur = Some(ScanPreset {
                    name,
                    builtin: false,
                    auto_exposure: true,
                    exposure_us: 2403,
                    gain: 1000,
                    noise_filter: NoiseFilter::Classic,
                    ram: PresetRam::Keep,
                    reserve_pct: 20,
                    tuning: DetectionTuning::default(),
                    mesh_resolution: ResolutionMode::default(),
                });
            }
            continue;
        }
        if let Some(p) = cur.as_mut()
            && let Some((k, v)) = line.split_once('=')
        {
            let k = k.trim();
            let v = v.trim();
            match k {
                "auto_exposure" => {
                    if let Ok(b) = v.parse() {
                        p.auto_exposure = b;
                    }
                }
                "exposure_us" => {
                    if let Ok(n) = v.parse() {
                        p.exposure_us = n;
                    }
                }
                "gain" => {
                    if let Ok(n) = v.parse() {
                        p.gain = n;
                    }
                }
                "prune_noise_voxels" if !explicit_filter => {
                    if let Ok(b) = v.parse() {
                        p.noise_filter = if b { NoiseFilter::Classic } else { NoiseFilter::Off };
                    }
                }
                "noise_filter" => {
                    p.noise_filter = match v {
                        "off" => NoiseFilter::Off,
                        "classic" => NoiseFilter::Classic,
                        "adaptive" => NoiseFilter::Adaptive,
                        "strict" => NoiseFilter::Strict,
                        _ => continue,
                    };
                    explicit_filter = true;
                }
                "fusion_ram_mb" => {
                    if v == "auto" {
                        p.ram = PresetRam::Auto;
                    } else if let Ok(mb) = v.parse::<u32>() {
                        p.ram = PresetRam::Manual(mb.clamp(scan_api::FUSION_RAM_MIN_MB, scan_api::FUSION_RAM_MAX_MB));
                    }
                }
                "reserve_pct" => {
                    if let Ok(n) = v.parse::<u8>() {
                        p.reserve_pct = n.clamp(10, 40);
                    }
                }
                "marker_threshold_min" => {
                    if let Ok(n) = v.parse() {
                        p.tuning.marker_threshold_min = n;
                    }
                }
                "marker_threshold_offset" => {
                    if let Ok(n) = v.parse() {
                        p.tuning.marker_threshold_offset = n;
                    }
                }
                "laser_threshold_min" => {
                    if let Ok(n) = v.parse() {
                        p.tuning.laser_threshold_min = n;
                    }
                }
                "laser_threshold_offset" => {
                    if let Ok(n) = v.parse() {
                        p.tuning.laser_threshold_offset = n;
                    }
                }
                "live_voxel_mm" => {
                    if let Ok(n) = v.parse() {
                        p.tuning.live_voxel_mm = n;
                    }
                }
                "mesh_resolution" => {
                    // Encoded as `fixed:<mm>` or `adaptive:<min>:<max>` (mm).
                    if let Some(rest) = v.strip_prefix("fixed:")
                        && let Ok(n) = rest.parse()
                    {
                        p.mesh_resolution = ResolutionMode::Fixed { voxel_mm: n };
                    } else if let Some(rest) = v.strip_prefix("adaptive:") {
                        let mut it = rest.split(':').filter_map(|t| t.trim().parse().ok());
                        if let (Some(min_mm), Some(max_mm)) = (it.next(), it.next()) {
                            p.mesh_resolution = ResolutionMode::Adaptive { min_mm, max_mm };
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(p) = cur {
        out.push(p);
    }
    out
}

fn write_custom_presets(path: &PathBuf, presets: &[ScanPreset]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = String::from("# Open3DScan custom scan presets\n");
    for p in presets.iter().filter(|p| !p.builtin) {
        let safe_name = p.name.replace(['[', ']', '\n', '\r'], " ");
        out.push_str(&format!("\n[{safe_name}]\n"));
        out.push_str(&format!("auto_exposure = {}\n", p.auto_exposure));
        out.push_str(&format!("exposure_us = {}\n", p.exposure_us));
        out.push_str(&format!("gain = {}\n", p.gain));
        let ram = match p.ram {
            PresetRam::Keep => None,
            PresetRam::Auto => Some("auto".to_owned()),
            PresetRam::Manual(mb) => Some(mb.to_string()),
        };
        if let Some(ram) = ram {
            out.push_str(&format!("fusion_ram_mb = {ram}\nreserve_pct = {}\n", p.reserve_pct));
        }
        let prune = p.noise_filter != NoiseFilter::Off;
        let filter = match p.noise_filter {
            NoiseFilter::Off => "off",
            NoiseFilter::Classic => "classic",
            NoiseFilter::Adaptive => "adaptive",
            NoiseFilter::Strict => "strict",
        };
        out.push_str(&format!("prune_noise_voxels = {prune}\nnoise_filter = {filter}\n"));
        out.push_str(&format!(
            "marker_threshold_min = {}\n",
            p.tuning.marker_threshold_min
        ));
        out.push_str(&format!(
            "marker_threshold_offset = {}\n",
            p.tuning.marker_threshold_offset
        ));
        out.push_str(&format!(
            "laser_threshold_min = {}\n",
            p.tuning.laser_threshold_min
        ));
        out.push_str(&format!(
            "laser_threshold_offset = {}\n",
            p.tuning.laser_threshold_offset
        ));
        out.push_str(&format!("live_voxel_mm = {:.2}\n", p.tuning.live_voxel_mm));
        match p.mesh_resolution {
            ResolutionMode::Fixed { voxel_mm } => {
                out.push_str(&format!("mesh_resolution = fixed:{voxel_mm:.3}\n"));
            }
            ResolutionMode::Adaptive { min_mm, max_mm } => {
                out.push_str(&format!(
                    "mesh_resolution = adaptive:{min_mm:.3}:{max_mm:.3}\n"
                ));
            }
        }
    }
    std::fs::write(path, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fusion_commands_preserve_manual_size_and_lock_after_arm() {
        use scan_api::{CaptureCmd, DeviceStatus, ScanSessionState};
        let mut dev = DeviceStatus {
            session_state: ScanSessionState::Ready,
            fusion_ram_mb: 32768,
            fusion_ram_auto: false,
            ..Default::default()
        };
        let mut preset = ScanPreset::builtins().remove(0);
        assert!(matches!(preset.fusion_commands(&dev).as_slice(), [CaptureCmd::SetNoiseFilter(_)]));
        preset.ram = PresetRam::Auto;
        preset.noise_filter = NoiseFilter::Strict;
        assert!(preset.needs_confirmation(&dev));
        assert!(matches!(preset.fusion_commands(&dev).as_slice(), [
            CaptureCmd::SetNoiseFilter(NoiseFilter::Strict),
            CaptureCmd::SetMemoryPolicy { automatic: true, manual_mb: 32768, reserve_pct: 20 },
        ]));
        preset.ram = PresetRam::Manual(65536);
        assert!(matches!(preset.fusion_commands(&dev).last(), Some(
            CaptureCmd::SetMemoryPolicy { automatic: false, manual_mb: 65536, .. }
        )));
        for state in [ScanSessionState::Paused, ScanSessionState::Scanning] {
            dev.session_state = state;
            assert!(preset.fusion_commands(&dev).is_empty());
        }
    }

    #[test]
    fn custom_presets_round_trip_memory_and_filter() {
        let path = std::env::temp_dir().join(format!("scan-policy-{}.ini", std::process::id()));
        std::fs::write(&path, concat!(
            "[A]\nfusion_ram_mb = auto\nreserve_pct = 1\nnoise_filter = adaptive\n",
            "prune_noise_voxels = true\n[B]\nreserve_pct = 80\nfusion_ram_mb = 65536\nnoise_filter = strict\n",
        )).unwrap();
        let presets = load_custom_presets(&path);
        write_custom_presets(&path, &presets).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let reloaded = load_custom_presets(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(presets, reloaded);
        assert_eq!(reloaded[0].noise_filter, NoiseFilter::Adaptive);
        assert_eq!(reloaded[1].noise_filter, NoiseFilter::Strict);
        assert!(text.contains("fusion_ram_mb = auto\nreserve_pct = 10\n"));
        assert!(text.contains("fusion_ram_mb = 65536\nreserve_pct = 40\n"));
    }

    #[test]
    fn legacy_presets_migrate_filter_without_adding_a_memory_policy() {
        let path = std::env::temp_dir().join(format!("scan-legacy-{}.ini", std::process::id()));
        std::fs::write(&path, "[A]\nprune_noise_voxels = false\n[B]\nprune_noise_voxels = true\n").unwrap();
        let presets = load_custom_presets(&path);
        write_custom_presets(&path, &presets).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.contains("noise_filter = off\n"));
        assert!(text.contains("noise_filter = classic\n"));
        assert!(!text.contains("fusion_ram"));
    }
}

fn button_config_path() -> PathBuf {
    presets_file_path().with_file_name("button_config.ini")
}

pub fn load_button_config() -> ButtonMappingConfig {
    let mut cfg = ButtonMappingConfig::default();
    let Ok(text) = std::fs::read_to_string(button_config_path()) else {
        return cfg;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "center_short" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.center_short = a;
                    }
                }
                "center_long" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.center_long = a;
                    }
                }
                "brightness_up" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.brightness_up = a;
                    }
                }
                "brightness_down" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.brightness_down = a;
                    }
                }
                "zoom_in" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.zoom_in = a;
                    }
                }
                "zoom_out" => {
                    if let Some(a) = ScannerButtonAction::from_key(v) {
                        cfg.zoom_out = a;
                    }
                }
                "exposure_step_us" => {
                    if let Ok(n) = v.parse::<u32>() {
                        cfg.exposure_step_us = n.clamp(50, 1000);
                    }
                }
                "center_double_press_stop" => {
                    if let Ok(b) = v.parse() {
                        cfg.center_double_press_stop = b;
                    }
                }
                "double_press_ms" => {
                    if let Ok(n) = v.parse::<u32>() {
                        cfg.double_press_ms = n.clamp(250, 1000);
                    }
                }
                _ => {}
            }
        }
    }
    cfg
}

pub fn save_button_config(cfg: &ButtonMappingConfig) {
    let path = button_config_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = format!(
        "# Open3DScan Raptor physical button bindings\n\
center_short = {}\n\
center_long = {}\n\
brightness_up = {}\n\
brightness_down = {}\n\
zoom_in = {}\n\
zoom_out = {}\n\
exposure_step_us = {}\n\
center_double_press_stop = {}\n\
double_press_ms = {}\n",
        cfg.center_short.as_key(),
        cfg.center_long.as_key(),
        cfg.brightness_up.as_key(),
        cfg.brightness_down.as_key(),
        cfg.zoom_in.as_key(),
        cfg.zoom_out.as_key(),
        cfg.exposure_step_us,
        cfg.center_double_press_stop,
        cfg.double_press_ms,
    );
    let _ = std::fs::write(path, out);
}
