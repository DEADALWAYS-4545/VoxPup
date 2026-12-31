use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaskMode {
    None,
    Rounded,
    Circle,
}

impl MaskMode {
    pub fn label(self) -> &'static str {
        match self {
            MaskMode::None => "Full PNG",
            MaskMode::Rounded => "Rounded",
            MaskMode::Circle => "Circle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl UpdateChannel {
    pub fn label(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "Stable",
            UpdateChannel::Beta => "Beta",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BgMode {
    Dark,
    Transparent,
    GreenScreen,
    BlueScreen,
    MagentaScreen,
    Custom,
}

impl BgMode {
    pub fn label(self) -> &'static str {
        match self {
            BgMode::Dark => "Dark",
            BgMode::Transparent => "Transparent",
            BgMode::GreenScreen => "Green Screen",
            BgMode::BlueScreen => "Blue Screen",
            BgMode::MagentaScreen => "Magenta",
            BgMode::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    // Editable image slots (Fugi Reactive style)
    pub idle_image: Option<String>,
    pub speaking_image: Option<String>,
    pub idle_blink_image: Option<String>,
    pub speaking_blink_image: Option<String>,
    pub muted_image: Option<String>,

    // Audio settings
    pub selected_device: Option<String>,
    pub threshold: f32,
    pub gain: f32,
    pub hold_ms: u32,
    pub muted: bool,
    pub show_mute_icon: bool,
    pub dim_when_muted: bool,
    pub mute_hotkey: Option<String>,

    // Fugi Reactive visual effects
    pub dim_enabled: bool,
    pub dim_inactive: f32,
    pub bounce_height: f32,
    pub speaking_bounce: bool,
    pub speaking_scale: f32,
    pub avatar_scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub flip_x: bool,

    // Discord-style avatar frame
    pub mask_mode: MaskMode,
    pub show_ring: bool,
    pub ring_color: [u8; 3],
    pub ring_width: f32,

    // Blinking
    pub blink_enabled: bool,
    pub blink_interval_s: f32,
    pub blink_duration_ms: u32,

    // Stage / OBS settings
    pub bg_mode: BgMode,
    pub custom_bg_color: [u8; 3],
    pub always_on_top: bool,
    pub prefer_igpu: bool,
    pub onboarding_done: bool,
    pub close_to_tray: bool,

    // Updates
    pub update_channel: UpdateChannel,
    pub auto_check_updates: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            idle_image: None,
            speaking_image: None,
            idle_blink_image: None,
            speaking_blink_image: None,
            muted_image: None,

            selected_device: None,
            threshold: 0.08,
            gain: 2.5,
            hold_ms: 220,
            muted: false,
            show_mute_icon: true,
            dim_when_muted: true,
            mute_hotkey: None,

            // Classic Fugi Reactive feel
            dim_enabled: true,
            dim_inactive: 0.55,
            bounce_height: 22.0,
            speaking_bounce: true,
            speaking_scale: 1.05,
            avatar_scale: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            flip_x: false,

            mask_mode: MaskMode::None,
            show_ring: false,
            ring_color: [59, 165, 92],
            ring_width: 6.0,

            blink_enabled: true,
            blink_interval_s: 3.8,
            blink_duration_ms: 140,

            bg_mode: BgMode::Dark,
            custom_bg_color: [24, 26, 32],
            always_on_top: false,
            prefer_igpu: false,
            onboarding_done: false,
            close_to_tray: true,

            update_channel: UpdateChannel::Stable,
            auto_check_updates: true,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        if let Some(proj_dirs) = ProjectDirs::from("com", "voxpup", "voxpup") {
            let dir = proj_dirs.config_dir();
            let _ = fs::create_dir_all(dir);
            return dir.join("config.json");
        }
        PathBuf::from("voxpup_config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&content) {
                return cfg;
            }
        }
        // Migrate existing settings from the old name seamlessly.
        if let Some(old_dirs) = ProjectDirs::from("com", "pngtuber", "pngtuber-rust") {
            let old_path = old_dirs.config_dir().join("config.json");
            if let Ok(content) = fs::read_to_string(&old_path) {
                if let Ok(cfg) = serde_json::from_str::<AppConfig>(&content) {
                    let _ = cfg.save();
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(&path, json).map_err(|e| format!("Failed to write config: {e}"))
    }
}
