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
    let power_pref = if cfg.prefer_igpu {
        eframe::wgpu::PowerPreference::LowPower
    } else {
        eframe::wgpu::PowerPreference::None
    };

    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) = wgpu_options.wgpu_setup {
        create_new.power_preference = power_pref;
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
