#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Optional Windows hybrid-GPU driver hints (enabled via `--features prefer-igpu`).
// Read by NVIDIA/AMD drivers before `main()` runs; single-GPU PCs ignore them.
#[cfg(all(target_os = "windows", feature = "prefer-igpu"))]
#[no_mangle]
pub static NvOptimusEnablement: u32 = 0x0000_0000;

#[cfg(all(target_os = "windows", feature = "prefer-igpu"))]
#[no_mangle]
pub static AmdPowerXpressRequestHighPerformance: u32 = 0x0000_0000;

mod app;
mod audio;
mod avatar;
mod config;
mod updater;

use app::PngTuberApp;
use config::AppConfig;

fn main() -> eframe::Result<()> {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = std::env::temp_dir().join("voxpup-panic.log");
        let _ = std::fs::write(&log_path, format!("{info}\n"));
        default_hook(info);
    }));

    let cfg = AppConfig::load();
    let prefer_igpu = cfg.prefer_igpu;
    let power_pref = if prefer_igpu {
        eframe::wgpu::PowerPreference::LowPower
    } else {
        eframe::wgpu::PowerPreference::None
    };

    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) = wgpu_options.wgpu_setup {
        create_new.power_preference = power_pref;
        // Include GL fallback alongside primary backends so Windows has an alpha-capable swapchain.
        create_new.instance_descriptor.backends = eframe::wgpu::Backends::PRIMARY
            | eframe::wgpu::Backends::GL;
        create_new.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, surface| {
            use eframe::wgpu::{Backend, CompositeAlphaMode, DeviceType};

            let best = adapters
                .iter()
                .filter(|a| surface.map_or(true, |s| a.is_surface_supported(s)))
                .max_by_key(|a| {
                    let info = a.get_info();
                    let supports_alpha = surface.is_some_and(|s| {
                        let modes = s.get_capabilities(a).alpha_modes;
                        modes.contains(&CompositeAlphaMode::PreMultiplied)
                            || modes.contains(&CompositeAlphaMode::PostMultiplied)
                    });
                    let mut score = 0i32;
                    if supports_alpha {
                        score += 100;
                    }
                    if prefer_igpu && info.device_type == DeviceType::IntegratedGpu {
                        score += 20;
                    } else if !prefer_igpu && info.device_type == DeviceType::DiscreteGpu {
                        score += 20;
                    }
                    match info.backend {
                        Backend::Vulkan => score += 5,
                        Backend::Dx12 => score += 3,
                        Backend::Gl => score += 2,
                        _ => {}
                    }
                    score
                })
                .cloned();

            best.ok_or_else(|| "No compatible GPU adapter found".to_string())
        }));
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("VoxPup")
        .with_inner_size([1000.0, 680.0])
        .with_min_inner_size([640.0, 420.0])
        .with_transparent(true);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "VoxPup",
        options,
        Box::new(|cc| Ok(Box::new(PngTuberApp::new(cc)))),
    )
}

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}
