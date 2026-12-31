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
    use std::sync::{Arc, Mutex};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct TrayState {
        _icon: TrayIcon,
        mute_item: MenuItem,
        queue: Arc<Mutex<Vec<TrayAction>>>,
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

            // Wake egui immediately on tray clicks even when the window is hidden.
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
                    if let Ok(mut q) = q_click.lock() {
                        q.push(TrayAction::Show);
                    }
                    ctx_click.request_repaint();
                }
            }));

            let q_menu = Arc::clone(&queue);
            let ctx_menu = ctx;
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                let action = if ev.id == id_show {
                    Some(TrayAction::Show)
                } else if ev.id == id_mute {
                    Some(TrayAction::ToggleMute)
                } else if ev.id == id_obs {
                    Some(TrayAction::ToggleObs)
                } else if ev.id == id_quit {
                    Some(TrayAction::Quit)
                } else {
                    None
                };
                if let Some(a) = action {
                    if let Ok(mut q) = q_menu.lock() {
                        q.push(a);
                    }
                    ctx_menu.request_repaint();
                }
            }));

            Some(Self {
                _icon: tray,
                mute_item,
                queue,
            })
        }

        pub fn set_muted_label(&self, muted: bool) {
            self.mute_item.set_text(if muted {
                "Unmute Mic"
            } else {
                "Mute Mic"
            });
        }

        pub fn poll_events(&self) -> Vec<TrayAction> {
            match self.queue.lock() {
                Ok(mut q) => std::mem::take(&mut *q),
                Err(_) => Vec::new(),
            }
        }
    }

    impl Drop for TrayState {
        fn drop(&mut self) {
            TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
            MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::TrayAction;
    pub struct TrayState;
    impl TrayState {
        pub fn new(_initial_muted: bool, _ctx: egui::Context) -> Option<Self> {
            None
        }
        pub fn set_muted_label(&self, _muted: bool) {}
        pub fn poll_events(&self) -> Vec<TrayAction> {
            Vec::new()
        }
    }
}

pub use imp::TrayState;
