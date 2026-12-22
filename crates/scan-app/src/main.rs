pub mod app;
pub mod icons;
pub mod interaction;
mod launch;
pub mod panels;
mod preferences;
mod controls;
mod calibration_library;
mod scanner_settings;
mod quick_test;
mod performance_profile;
mod settings;
mod settings_nav;
pub mod theme;
pub mod ui_kit;
pub mod viewport;
pub mod window_state;

use app::RaptorStudioApp;
use scan_api::ScannerBackend;
use scan_backend::{MockScannerBackend, WorkerBackend};
use window_state::WindowState;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("{}", launch::version());
        return Ok(());
    }
    let use_mock = args.iter().any(|a| a == "--mock");
    let use_live = args.iter().any(|a| a == "--live");
    let smoke_frames = args
        .windows(2)
        .find(|w| w[0] == "--smoke-frames")
        .and_then(|w| w[1].parse::<u32>().ok());

    let mode = match launch::select_backend(use_mock, use_live, smoke_frames.is_some()) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    eprintln!("{}", launch::version());
    let prefs = preferences::Preferences::load();
    scan_compute::gpu::set_compute_choice(prefs.compute.clone());
    let target = match prefs.render {
        scan_compute::gpu::DeviceChoice::Adapter { vendor, device } => Some((vendor, device)),
        _ => None,
    };
    let backend: Box<dyn ScannerBackend> = match mode {
        launch::BackendMode::Mock => {
            eprintln!("Explicit MOCK/SMOKE mode: synthetic data, not a hardware recording");
            Box::new(MockScannerBackend::new())
        }
        launch::BackendMode::Live => Box::new(WorkerBackend::new()),
    };

    let wgpu_options = egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
            instance_descriptor: wgpu::InstanceDescriptor {
                backends: wgpu::Backends::VULKAN,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            },
            power_preference: wgpu::PowerPreference::HighPerformance,
            native_adapter_selector: Some(std::sync::Arc::new(move |adapters, surface| {
                let cards: Vec<_> = adapters
                    .iter()
                    .map(|adapter| {
                        let info = adapter.get_info();
                        let rank = match info.device_type {
                            wgpu::DeviceType::DiscreteGpu => 3,
                            wgpu::DeviceType::IntegratedGpu => 2,
                            wgpu::DeviceType::Cpu => 0,
                            _ => 1,
                        };
                        (
                            info.vendor,
                            info.device,
                            surface.is_none_or(|s| adapter.is_surface_supported(s)),
                            rank,
                        )
                    })
                    .collect();
                let index = settings_nav::select(&cards, target)
                    .ok_or_else(|| "No compatible Vulkan presentation adapter".to_owned())?;
                let chosen = &adapters[index];
                eprintln!(
                    "Viewport Vulkan: {} ({:04x}:{:04x})",
                    chosen.get_info().name,
                    cards[index].0,
                    cards[index].1
                );
                if target.is_some_and(|id| id != (cards[index].0, cards[index].1)) {
                    eprintln!("Requested viewport GPU unavailable; automatic fallback");
                }
                Ok(chosen.clone())
            })),
            ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
        }),
        ..Default::default()
    };

    let saved_window = WindowState::load();
    let viewport = saved_window.apply_to_viewport(
        egui::ViewportBuilder::default()
            .with_title("Open3DScan — Capture RC1 (T14 pausiert)")
            .with_min_inner_size([960.0, 620.0]),
    );

    let options = eframe::NativeOptions {
        viewport,
        multisampling: 0,
        depth_buffer: 0,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };

    eframe::run_native(
        "CrealityRaptorReverse",
        options,
        Box::new(move |cc| {
            Ok(Box::new(RaptorStudioApp::new(
                cc,
                backend,
                saved_window,
                smoke_frames,
            )))
        }),
    )
}
