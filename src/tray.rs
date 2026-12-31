#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    ToggleMute,
    ToggleObs,
    Quit,
}

#[cfg(target_os = "windows")]
mod imp {
    use super::TrayAction;
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;
    const WM_CLOSE: u32 = 0x0010;

    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut c_void;
        fn ShowWindow(hwnd: *mut c_void, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn PostMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    fn find_app_hwnd() -> *mut c_void {
        let title: Vec<u16> = "VoxPup".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { FindWindowW(ptr::null(), title.as_ptr()) }
    }

    pub fn show_app_window() {
        let hwnd = find_app_hwnd();
        if !hwnd.is_null() {
            unsafe {
                ShowWindow(hwnd, SW_SHOW);
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn hide_app_window() {
        let hwnd = find_app_hwnd();
        if !hwnd.is_null() {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn is_app_window_visible() -> bool {
        let hwnd = find_app_hwnd();
        if hwnd.is_null() {
            return true;
        }
        unsafe { IsWindowVisible(hwnd) != 0 }
    }

    fn post_close_to_app_window() {
        let hwnd = find_app_hwnd();
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    pub struct TrayState {
        icon: Option<TrayIcon>,
        mute_item: MenuItem,
        queue: Arc<Mutex<Vec<TrayAction>>>,
        quit_requested: Arc<AtomicBool>,
    }

    impl TrayState {
        pub fn new(initial_muted: bool, ctx: egui::Context) -> Option<Self> {
            let png = include_bytes!("../assets/icon.png");
            let img = image::load_from_memory(png).ok()?.into_rgba8();
            let (w, h) = img.dimensions();
            let icon = Icon::from_rgba(img.into_raw(), w, h).ok()?;

            let menu = Menu::new();
            let show_item = MenuItem::new("Show VoxPup", true, None);
            let mute_label = if initial_muted {
                "Unmute Mic"
            } else {
                "Mute Mic"
            };
            let mute_item = MenuItem::new(mute_label, true, None);
            let obs_item = MenuItem::new("Toggle OBS Mode", true, None);
            let quit_item = MenuItem::new("Quit VoxPup", true, None);

            let id_show = show_item.id().clone();
            let id_mute = mute_item.id().clone();
            let id_obs = obs_item.id().clone();
            let id_quit = quit_item.id().clone();

            menu.append(&show_item).ok()?;
            menu.append(&mute_item).ok()?;
            menu.append(&obs_item).ok()?;
            menu.append(&PredefinedMenuItem::separator()).ok()?;
            menu.append(&quit_item).ok()?;

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("VoxPup")
                .with_icon(icon)
                .build()
                .ok()?;

            let queue: Arc<Mutex<Vec<TrayAction>>> = Arc::new(Mutex::new(Vec::new()));
            let quit_requested = Arc::new(AtomicBool::new(false));

            // Handle tray icon clicks directly via Win32 so restoring works even if egui is paused.
            let q_click = Arc::clone(&queue);
            let ctx_click = ctx.clone();
            TrayIconEvent::set_event_handler(Some(move |ev| {
                let trigger = matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                );
                if trigger {
                    show_app_window();
                    if let Ok(mut q) = q_click.lock() {
                        q.push(TrayAction::Show);
                    }
                    ctx_click.request_repaint();
                }
            }));

            let q_menu = Arc::clone(&queue);
            let quit_flag = Arc::clone(&quit_requested);
            let ctx_menu = ctx;
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                if ev.id == id_show {
                    show_app_window();
                    if let Ok(mut q) = q_menu.lock() {
                        q.push(TrayAction::Show);
                    }
                    ctx_menu.request_repaint();
                } else if ev.id == id_mute {
                    if let Ok(mut q) = q_menu.lock() {
                        q.push(TrayAction::ToggleMute);
                    }
                    ctx_menu.request_repaint();
                } else if ev.id == id_obs {
                    show_app_window();
                    if let Ok(mut q) = q_menu.lock() {
                        q.push(TrayAction::ToggleObs);
                    }
                    ctx_menu.request_repaint();
                } else if ev.id == id_quit {
                    quit_flag.store(true, Ordering::SeqCst);
                    if let Ok(mut q) = q_menu.lock() {
                        q.push(TrayAction::Quit);
                    }
                    // Show + post WM_CLOSE so the app event loop wakes up and shuts down cleanly even when hidden.
                    show_app_window();
                    post_close_to_app_window();
                    ctx_menu.request_repaint();
                }
            }));

            Some(Self {
                icon: Some(tray),
                mute_item,
                queue,
                quit_requested,
            })
        }

        pub fn set_muted_label(&self, muted: bool) {
            self.mute_item.set_text(if muted {
                "Unmute Mic"
            } else {
                "Mute Mic"
            });
        }

        pub fn quit_requested(&self) -> bool {
            self.quit_requested.load(Ordering::SeqCst)
        }

        pub fn poll_events(&self) -> Vec<TrayAction> {
            match self.queue.lock() {
                Ok(mut q) => std::mem::take(&mut *q),
                Err(_) => Vec::new(),
            }
        }

        pub fn remove(&mut self) {
            TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
            MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
            let _ = self.icon.take();
        }
    }

    impl Drop for TrayState {
        fn drop(&mut self) {
            self.remove();
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::TrayAction;
    pub fn show_app_window() {}
    pub fn hide_app_window() {}
    pub fn is_app_window_visible() -> bool {
        true
    }
    pub struct TrayState;
    impl TrayState {
        pub fn new(_initial_muted: bool, _ctx: egui::Context) -> Option<Self> {
            None
        }
        pub fn set_muted_label(&self, _muted: bool) {}
        pub fn quit_requested(&self) -> bool {
            false
        }
        pub fn poll_events(&self) -> Vec<TrayAction> {
            Vec::new()
        }
        pub fn remove(&mut self) {}
    }
}

pub use imp::{hide_app_window, is_app_window_visible, show_app_window, TrayState};
