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
mod hotkey;
mod tray;
mod updater;

use app::PngTuberApp;

fn main() -> eframe::Result<()> {
    #[cfg(target_os = "windows")]
    let _instance_guard = match win_single_instance::acquire() {
        Some(guard) => guard,
        None => return Ok(()),
    };

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = std::env::temp_dir().join("voxpup-panic.log");
        let _ = std::fs::write(&log_path, format!("{info}\n"));
        default_hook(info);
    }));

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("VoxPup")
        .with_inner_size([1000.0, 680.0])
        .with_min_inner_size([640.0, 420.0])
        .with_transparent(true);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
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

#[cfg(target_os = "windows")]
mod win_single_instance {
    use std::ffi::c_void;
    use std::ptr;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    }

    pub struct InstanceGuard(*mut c_void);

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Returns `Some(guard)` if this is the first instance, or `None` after focusing the existing window.
    pub fn acquire() -> Option<InstanceGuard> {
        let name = to_wide("VoxPupSingleInstanceMutex");
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Some(InstanceGuard(ptr::null_mut()));
        }
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            let title = to_wide("VoxPup");
            unsafe {
                let hwnd = FindWindowW(ptr::null(), title.as_ptr());
                if !hwnd.is_null() {
                    ShowWindow(hwnd, SW_SHOW);
                    ShowWindow(hwnd, SW_RESTORE);
                    SetForegroundWindow(hwnd);
                }
                CloseHandle(handle);
            }
            return None;
        }
        Some(InstanceGuard(handle))
    }
}
