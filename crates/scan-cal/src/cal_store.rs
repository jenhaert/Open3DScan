//! Host-side calibration override store (`~/.config/open3dscan/calibrations/`).
//!
//! Strictly read-only with respect to scanner SPI flash: stores refined stereo extrinsics
//! (`ir1_to_ir2`) and 7 blue-laser planes alongside validation summary metadata in a human-readable
//! text file, and applies them on top of the factory flash [`ScannerCalibration`] when active.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::calibrate_solve::CalibrationSolveReport;
use crate::model::{LaserPlane, RigidTransform, ScannerCalibration};

/// Persisted host-side CBR1 calibration override for one scanner driver.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedCalibrationOverride {
    pub driver_id: String,
    pub board_serial: String,
    pub active: bool,
    pub created_unix_s: u64,
    pub pose_count: usize,
    pub cmm_rms_3d_mm: f64,
    pub factory_cmm_rms_3d_mm: f64,
    pub laser_depth_rms_mm: f64,
    pub factory_laser_depth_rms_mm: f64,
    pub scale_error_180mm_mm: f64,
    pub ir1_to_ir2: RigidTransform,
    pub laser_planes: Vec<LaserPlane>,
}

impl SavedCalibrationOverride {
    /// Construct a host-side override from a completed [`CalibrationSolveReport`].
    pub fn from_report(
        driver_id: &str,
        board_serial: &str,
        report: &CalibrationSolveReport,
        active: bool,
    ) -> Self {
        let created_unix_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            driver_id: driver_id.to_string(),
            board_serial: board_serial.to_string(),
            active,
            created_unix_s,
            pose_count: report.calibrated_metrics.pose_count,
            cmm_rms_3d_mm: report.calibrated_metrics.cmm_rms_3d_mm,
            factory_cmm_rms_3d_mm: report.factory_metrics.cmm_rms_3d_mm,
            laser_depth_rms_mm: report.calibrated_metrics.laser_depth_rms_mm,
            factory_laser_depth_rms_mm: report.factory_metrics.laser_depth_rms_mm,
            scale_error_180mm_mm: report.calibrated_metrics.mean_scale_error_180mm_mm,
            ir1_to_ir2: report.calibrated.ir1_to_ir2,
            laser_planes: report.calibrated.laser_planes.clone(),
        }
    }

    /// Apply this override's stereo extrinsics and laser sheets onto a factory flash calibration,
    /// preserving factory intrinsics, Brown-Conrady distortion, RGB, IMU, and `frame_mapping`.
    pub fn apply_to_factory(&self, factory: &ScannerCalibration) -> ScannerCalibration {
        let mut out = factory.clone();
        out.ir1_to_ir2 = self.ir1_to_ir2;
        if !self.laser_planes.is_empty() {
            out.laser_planes = self.laser_planes.clone();
        }
        out
    }

    /// Serialize to a deterministic human-readable text format.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        s.push_str("# Open3DScan Host-Side CBR1 Calibration Override (Scanner Flash Read-Only)\n");
        s.push_str("version=1\n");
        s.push_str(&format!("driver_id={}\n", self.driver_id));
        s.push_str(&format!("board_serial={}\n", self.board_serial));
        s.push_str(&format!("active={}\n", self.active));
        s.push_str(&format!("created_unix_s={}\n", self.created_unix_s));
        s.push_str(&format!("pose_count={}\n", self.pose_count));
        s.push_str(&format!("cmm_rms_3d_mm={:.9}\n", self.cmm_rms_3d_mm));
        s.push_str(&format!(
            "factory_cmm_rms_3d_mm={:.9}\n",
            self.factory_cmm_rms_3d_mm
        ));
        s.push_str(&format!(
            "laser_depth_rms_mm={:.9}\n",
            self.laser_depth_rms_mm
        ));
        s.push_str(&format!(
            "factory_laser_depth_rms_mm={:.9}\n",
            self.factory_laser_depth_rms_mm
        ));
        s.push_str(&format!(
            "scale_error_180mm_mm={:.9}\n",
            self.scale_error_180mm_mm
        ));
        let r = &self.ir1_to_ir2.rotation;
        s.push_str(&format!(
            "ir1_to_ir2_r={:.12} {:.12} {:.12} {:.12} {:.12} {:.12} {:.12} {:.12} {:.12}\n",
            r[0][0], r[0][1], r[0][2], r[1][0], r[1][1], r[1][2], r[2][0], r[2][1], r[2][2]
        ));
        let t = &self.ir1_to_ir2.translation;
        s.push_str(&format!(
            "ir1_to_ir2_t={:.12} {:.12} {:.12}\n",
            t[0], t[1], t[2]
        ));
        for p in &self.laser_planes {
            s.push_str(&format!(
                "laser_plane_{}={:.12} {:.12} {:.12} {:.12} {:.12}\n",
                p.index, p.a, p.b, p.c, p.d, p.cy2
            ));
        }
        s
    }

    /// Parse from text serialized by [`Self::to_text`].
    pub fn from_text(text: &str) -> Result<Self, String> {
        let mut driver_id = String::new();
        let mut board_serial = String::new();
        let mut active = true;
        let mut created_unix_s = 0u64;
        let mut pose_count = 0usize;
        let mut cmm_rms_3d_mm = 0.0f64;
        let mut factory_cmm_rms_3d_mm = 0.0f64;
        let mut laser_depth_rms_mm = 0.0f64;
        let mut factory_laser_depth_rms_mm = 0.0f64;
        let mut scale_error_180mm_mm = 0.0f64;
        let mut r_opt: Option<[[f64; 3]; 3]> = None;
        let mut t_opt: Option<[f64; 3]> = None;
        let mut laser_planes: Vec<LaserPlane> = Vec::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let v = v.trim();
            match k {
                "version" => {
                    if v != "1" {
                        return Err(format!("Unsupported calibration override version '{v}'"));
                    }
                }
                "driver_id" => driver_id = v.to_string(),
                "board_serial" => board_serial = v.to_string(),
                "active" => active = v == "true" || v == "1",
                "created_unix_s" => created_unix_s = v.parse().unwrap_or(0),
                "pose_count" => pose_count = v.parse().unwrap_or(0),
                "cmm_rms_3d_mm" => cmm_rms_3d_mm = v.parse().unwrap_or(0.0),
                "factory_cmm_rms_3d_mm" => factory_cmm_rms_3d_mm = v.parse().unwrap_or(0.0),
                "laser_depth_rms_mm" => laser_depth_rms_mm = v.parse().unwrap_or(0.0),
                "factory_laser_depth_rms_mm" => factory_laser_depth_rms_mm = v.parse().unwrap_or(0.0),
                "scale_error_180mm_mm" => scale_error_180mm_mm = v.parse().unwrap_or(0.0),
                "ir1_to_ir2_r" => {
                    let nums: Vec<f64> = v
                        .split_whitespace()
                        .map(|s| s.parse::<f64>())
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("invalid ir1_to_ir2_r: {e}"))?;
                    if nums.len() != 9 || nums.iter().any(|x| !x.is_finite()) {
                        return Err("ir1_to_ir2_r requires 9 finite floats".into());
                    }
                    r_opt = Some([
                        [nums[0], nums[1], nums[2]],
                        [nums[3], nums[4], nums[5]],
                        [nums[6], nums[7], nums[8]],
                    ]);
                }
                "ir1_to_ir2_t" => {
                    let nums: Vec<f64> = v
                        .split_whitespace()
                        .map(|s| s.parse::<f64>())
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("invalid ir1_to_ir2_t: {e}"))?;
                    if nums.len() != 3 || nums.iter().any(|x| !x.is_finite()) {
                        return Err("ir1_to_ir2_t requires 3 finite floats".into());
                    }
                    t_opt = Some([nums[0], nums[1], nums[2]]);
                }
                other if other.starts_with("laser_plane_") => {
                    let idx: u8 = other
                        .trim_start_matches("laser_plane_")
                        .parse()
                        .map_err(|e| format!("invalid plane index in {other}: {e}"))?;
                    let nums: Vec<f64> = v
                        .split_whitespace()
                        .map(|s| s.parse::<f64>())
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("invalid {other}: {e}"))?;
                    if nums.len() != 5 || nums.iter().any(|x| !x.is_finite()) {
                        return Err(format!("{other} requires 5 finite floats"));
                    }
                    laser_planes.push(LaserPlane {
                        index: idx,
                        a: nums[0],
                        b: nums[1],
                        c: nums[2],
                        d: nums[3],
                        cy2: nums[4],
                    });
                }
                _ => {}
            }
        }

        let rotation = r_opt.ok_or("Missing ir1_to_ir2_r in calibration override")?;
        let translation = t_opt.ok_or("Missing ir1_to_ir2_t in calibration override")?;
        laser_planes.sort_unstable_by_key(|p| p.index);

        Ok(Self {
            driver_id,
            board_serial,
            active,
            created_unix_s,
            pose_count,
            cmm_rms_3d_mm,
            factory_cmm_rms_3d_mm,
            laser_depth_rms_mm,
            factory_laser_depth_rms_mm,
            scale_error_180mm_mm,
            ir1_to_ir2: RigidTransform {
                rotation,
                translation,
            },
            laser_planes,
        })
    }
}

/// Default config directory `~/.config/open3dscan/calibrations`.
pub fn default_calibration_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".config/open3dscan/calibrations"))
}

/// Default saved override file path for a scanner driver (`blue_laser` mode).
pub fn override_path_for_driver(driver_id: &str) -> Option<PathBuf> {
    let safe_id: String = driver_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    Some(default_calibration_dir()?.join(format!("{safe_id}_blue_laser.cal")))
}

/// Default saved CBR1 QR payload file path (`~/.config/open3dscan/cbr1_qr.txt`).
pub fn default_cbr1_qr_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join(".config/open3dscan/cbr1_qr.txt"))
}

/// Load a saved calibration override from `path` (returns `Ok(None)` if file does not exist).
pub fn load_override_from_path(path: &Path) -> Result<Option<SavedCalibrationOverride>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    SavedCalibrationOverride::from_text(&raw).map(Some)
}

/// Save a calibration override atomically to `path` (creating parent directories if needed).
pub fn save_override_to_path(path: &Path, ov: &SavedCalibrationOverride) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("cal.tmp");
    std::fs::write(&tmp, ov.to_text())
        .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .map_err(|e| format!("Failed to finalize {}: {e}", path.display()))?;
    Ok(())
}

/// Load the host-side calibration override for `driver_id` if present.
pub fn load_driver_override(driver_id: &str) -> Result<Option<SavedCalibrationOverride>, String> {
    let Some(path) = override_path_for_driver(driver_id) else {
        return Ok(None);
    };
    load_override_from_path(&path)
}

/// Save the host-side calibration override for `driver_id`.
pub fn save_driver_override(ov: &SavedCalibrationOverride) -> Result<PathBuf, String> {
    let path = override_path_for_driver(&ov.driver_id)
        .ok_or_else(|| "HOME not set; cannot determine calibration config path".to_string())?;
    save_override_to_path(&path, ov)?;
    Ok(path)
}

/// Toggle `active` flag on an existing saved override for `driver_id` without deleting it.
pub fn set_driver_override_active(driver_id: &str, active: bool) -> Result<bool, String> {
    let Some(path) = override_path_for_driver(driver_id) else {
        return Ok(false);
    };
    let Some(mut ov) = load_override_from_path(&path)? else {
        return Ok(false);
    };
    ov.active = active;
    save_override_to_path(&path, &ov)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BrownDistortion, CameraIntrinsics, ImuCalibration, StereoFrameMapping};

    #[test]
    fn roundtrips_calibration_override_text_and_applies_to_factory() {
        let ov = SavedCalibrationOverride {
            driver_id: "creality-raptor".into(),
            board_serial: "BCDH741002Y".into(),
            active: true,
            created_unix_s: 1734650000,
            pose_count: 9,
            cmm_rms_3d_mm: 0.0215,
            factory_cmm_rms_3d_mm: 0.0272,
            laser_depth_rms_mm: 0.0412,
            factory_laser_depth_rms_mm: 0.3455,
            scale_error_180mm_mm: -0.012,
            ir1_to_ir2: RigidTransform {
                rotation: [
                    [0.951056516295, 0.0, 0.309016994375],
                    [0.0, 1.0, 0.0],
                    [-0.309016994375, 0.0, 0.951056516295],
                ],
                translation: [-129.812345, 0.123456, 20.654321],
            },
            laser_planes: (0..7u8)
                .map(|p| LaserPlane::with_curvature(p, 1.0, -0.004, 0.30 - 0.06 * p as f64, -66.5, -1e-5))
                .collect(),
        };

        let text = ov.to_text();
        let parsed = SavedCalibrationOverride::from_text(&text).expect("round-trip parse");
        assert_eq!(parsed.driver_id, ov.driver_id);
        assert_eq!(parsed.board_serial, ov.board_serial);
        assert_eq!(parsed.active, ov.active);
        assert_eq!(parsed.laser_planes.len(), 7);
        for i in 0..3 {
            assert!((parsed.ir1_to_ir2.translation[i] - ov.ir1_to_ir2.translation[i]).abs() < 1e-9);
        }
        for (a, b) in parsed.laser_planes.iter().zip(ov.laser_planes.iter()) {
            assert_eq!(a.index, b.index);
            assert!((a.a - b.a).abs() < 1e-10);
            assert!((a.d - b.d).abs() < 1e-10);
            assert!((a.cy2 - b.cy2).abs() < 1e-10);
        }

        let k = CameraIntrinsics {
            width: 1920,
            height: 1200,
            fx: 2095.0,
            fy: 2095.0,
            cx: 972.0,
            cy: 608.0,
        };
        let factory = ScannerCalibration {
            ir1_intrinsics: k,
            ir1_distortion: BrownDistortion {
                k1: -0.08,
                ..Default::default()
            },
            ir2_intrinsics: k,
            ir2_distortion: BrownDistortion::default(),
            rgb_intrinsics: k,
            rgb_distortion: BrownDistortion::default(),
            ir1_to_ir2: RigidTransform::default(),
            ir1_to_rgb: RigidTransform::default(),
            laser_planes: Vec::new(),
            imu: ImuCalibration::default(),
            frame_mapping: StereoFrameMapping {
                swap_cameras: true,
                flip_x: true,
            },
        };
        let merged = parsed.apply_to_factory(&factory);
        assert_eq!(merged.ir1_distortion.k1, -0.08);
        assert_eq!(merged.frame_mapping, factory.frame_mapping);
        assert_eq!(merged.laser_planes.len(), 7);
        assert!((merged.ir1_to_ir2.translation[0] - (-129.812345)).abs() < 1e-6);
    }
}
