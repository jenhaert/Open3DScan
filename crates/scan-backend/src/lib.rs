//! Hardware-agnostic live, worker, and mock 3D scanning backends.
//!
//! Orchestrates [`scan_driver::ScannerRegistry`], [`scan_compute::DepthPipeline`],
//! [`scan_slam`], [`scan_geom`], and [`scan_io`] behind the [`scan_api::ScannerBackend`] trait.

pub mod auto_exposure;
mod capture_session;
pub mod calibration_worker;
mod fusion_worker;
pub mod live;
pub mod mock;
pub mod ops;
mod performance;
mod surface;
mod timeline;
pub mod worker;

/// Studio opt-in. Read only on arm; never interrupt an existing recording.
static CLASSIC_CAPTURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_classic_capture(classic: bool) {
    CLASSIC_CAPTURE.store(classic, std::sync::atomic::Ordering::Relaxed);
}

/// Presentation only. Default keeps CLI and non-Studio clients at native cadence.
static PREVIEW_LEVEL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(5);

pub fn set_preview_profile(p: scan_api::preview_profile::Profile) {
    PREVIEW_LEVEL.store(p.level, std::sync::atomic::Ordering::Relaxed);
}

pub fn current_preview_profile() -> scan_api::preview_profile::Profile {
    scan_api::preview_profile::profile(PREVIEW_LEVEL.load(std::sync::atomic::Ordering::Relaxed), 5)
}

pub use live::LiveScannerBackend;
pub use mock::MockScannerBackend;
pub use scan_api::*;
pub use worker::WorkerBackend;
