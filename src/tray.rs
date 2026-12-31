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
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct TrayState {
        _icon: TrayIcon,
        id_show: MenuId,
        id_mute: MenuId,
        id_obs: MenuId,
        id_quit: MenuId,
        mute_item: MenuItem,
    }

    impl TrayState {
        pub fn new(initial_muted: bool) -> Option<Self> {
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

            Some(Self {
                _icon: tray,
                id_show,
                id_mute,
                id_obs,
                id_quit,
                mute_item,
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
            let mut actions = Vec::new();
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = ev
                {
                    actions.push(TrayAction::Show);
                } else if let TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } = ev
                {
                    actions.push(TrayAction::Show);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == self.id_show {
                    actions.push(TrayAction::Show);
                } else if ev.id == self.id_mute {
                    actions.push(TrayAction::ToggleMute);
                } else if ev.id == self.id_obs {
                    actions.push(TrayAction::ToggleObs);
                } else if ev.id == self.id_quit {
                    actions.push(TrayAction::Quit);
                }
            }
            actions
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::TrayAction;
    pub struct TrayState;
    impl TrayState {
        pub fn new(_initial_muted: bool) -> Option<Self> {
            None
        }
        pub fn set_muted_label(&self, _muted: bool) {}
        pub fn poll_events(&self) -> Vec<TrayAction> {
            Vec::new()
        }
    }
}

pub use imp::TrayState;
