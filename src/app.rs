use crate::audio::AudioCapture;
use crate::avatar::{generate_default_avatar, load_image_frames, AvatarSlot, LoadedFrame};
use crate::config::{AppConfig, BgMode, MaskMode, UpdateChannel};
use crate::hotkey::GlobalHotkey;
use crate::tray::{TrayAction, TrayState};
use crate::updater::{self, UpdateInfo};
use egui::{
    Align, Align2, Color32, ColorImage, CornerRadius, FontId, Key, Layout, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

// Modern dark obsidian palette
const BG_STAGE: Color32 = Color32::from_rgb(13, 15, 20);
const BG_PANEL: Color32 = Color32::from_rgb(20, 23, 32);
const BG_CARD: Color32 = Color32::from_rgb(27, 31, 43);
const BG_CONTROL: Color32 = Color32::from_rgb(36, 41, 56);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(42, 48, 66);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 240, 248);
const TEXT_MUTED: Color32 = Color32::from_rgb(142, 150, 172);
const ACCENT: Color32 = Color32::from_rgb(108, 123, 255);
const ACCENT_GREEN: Color32 = Color32::from_rgb(46, 204, 113);
const ACCENT_RED: Color32 = Color32::from_rgb(255, 92, 108);
const ACCENT_AMBER: Color32 = Color32::from_rgb(255, 196, 86);

struct AnimFrame {
    /// Held only until uploaded to the GPU, then immediately dropped to minimize RAM.
    pending_image: Option<ColorImage>,
    delay: Duration,
    stage_tex: Option<TextureHandle>,
    preview_tex: Option<TextureHandle>,
}

struct SharedAsset {
    key: String,
    source_path: Option<String>,
    frames: Vec<AnimFrame>,
    is_custom: bool,
    display_name: String,
    default_speaking: bool,
    default_blinking: bool,
}

impl SharedAsset {
    fn from_single(
        key: String,
        source_path: Option<String>,
        image: ColorImage,
        is_custom: bool,
        display_name: String,
        default_speaking: bool,
        default_blinking: bool,
    ) -> Self {
        Self {
            key,
            source_path,
            frames: vec![AnimFrame {
                pending_image: Some(image),
                delay: Duration::from_millis(100),
                stage_tex: None,
                preview_tex: None,
            }],
            is_custom,
            display_name,
            default_speaking,
            default_blinking,
        }
    }

    fn from_loaded_frames(
        key: String,
        source_path: Option<String>,
        loaded: Vec<LoadedFrame>,
        is_custom: bool,
        display_name: String,
    ) -> Self {
        let frames = loaded
            .into_iter()
            .map(|f| AnimFrame {
                pending_image: Some(f.image),
                delay: f.delay,
                stage_tex: None,
                preview_tex: None,
            })
            .collect();
        Self {
            key,
            source_path,
            frames,
            is_custom,
            display_name,
            default_speaking: false,
            default_blinking: false,
        }
    }

    fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }

    fn ensure_textures(&mut self, ctx: &egui::Context, mask: MaskMode, prefer_igpu: bool) {
        let hw_max = ctx.input(|i| i.max_texture_side).max(64);
        // In iGPU mode, cap extreme textures (>2048px, e.g. 4500x4500 = 81 MB) at 2048px
        // (16 MB — 80% less shared RAM, still razor-sharp for any avatar window).
        // Images & GIFs <= 2048px keep 100% original resolution untouched.
        let max_side = if prefer_igpu { hw_max.min(2048) } else { hw_max };

        let needs_reload = self
            .frames
            .iter()
            .any(|f| f.stage_tex.is_none() && f.pending_image.is_none());
        if needs_reload {
            if let Some(ref p) = self.source_path {
                if let Ok(loaded) = load_image_frames(Path::new(p)) {
                    for (frame, lf) in self.frames.iter_mut().zip(loaded.into_iter()) {
                        if frame.stage_tex.is_none() {
                            frame.pending_image = Some(lf.image);
                        }
                    }
                }
            } else if let Some(frame) = self.frames.first_mut() {
                frame.pending_image = Some(generate_default_avatar(
                    self.default_speaking,
                    self.default_blinking,
                ));
            }
        }

        for (idx, frame) in self.frames.iter_mut().enumerate() {
            if let Some(raw) = frame.pending_image.take() {
                let small_enough_to_share = raw.size[0] <= 512 && raw.size[1] <= 512;
                let fits_cap = raw.size[0] <= max_side && raw.size[1] <= max_side;

                if frame.preview_tex.is_none() && !small_enough_to_share {
                    let thumb = downscale_color_image(&raw, 96.min(max_side));
                    frame.preview_tex = Some(ctx.load_texture(
                        format!("{}_preview_{}", self.key, idx),
                        thumb,
                        TextureOptions::LINEAR,
                    ));
                }

                if frame.stage_tex.is_none() {
                    let stage_img = if mask == MaskMode::None && fits_cap {
                        raw
                    } else if fits_cap {
                        apply_mask(&raw, mask)
                    } else {
                        let capped = downscale_color_image(&raw, max_side);
                        apply_mask(&capped, mask)
                    };
                    let handle = ctx.load_texture(
                        format!("{}_stage_{}", self.key, idx),
                        stage_img,
                        TextureOptions::LINEAR,
                    );
                    if small_enough_to_share && frame.preview_tex.is_none() {
                        // Reuse the same GPU texture for preview on <=512px images & GIFs!
                        frame.preview_tex = Some(handle.clone());
                    }
                    frame.stage_tex = Some(handle);
                }
                // `raw` is dropped here, freeing full RGBA pixels from system RAM immediately.
            }
        }
    }

    fn invalidate_stage_textures(&mut self) {
        for frame in &mut self.frames {
            frame.stage_tex = None;
        }
    }
}

struct SlotState {
    asset_key: String,
    frame_idx: usize,
    elapsed: Duration,
}

impl SlotState {
    fn new(asset_key: String) -> Self {
        Self {
            asset_key,
            frame_idx: 0,
            elapsed: Duration::ZERO,
        }
    }

    fn advance(&mut self, assets: &HashMap<String, SharedAsset>, dt: Duration) {
        let Some(asset) = assets.get(&self.asset_key) else {
            return;
        };
        if asset.frames.len() <= 1 {
            self.frame_idx = 0;
            return;
        }
        self.elapsed += dt;
        loop {
            let delay = asset.frames[self.frame_idx].delay;
            if self.elapsed >= delay {
                self.elapsed -= delay;
                self.frame_idx = (self.frame_idx + 1) % asset.frames.len();
            } else {
                break;
            }
        }
    }

    fn stage_tex<'a>(&self, assets: &'a HashMap<String, SharedAsset>) -> Option<&'a TextureHandle> {
        let asset = assets.get(&self.asset_key)?;
        asset.frames.get(self.frame_idx)?.stage_tex.as_ref()
    }

    fn preview_tex<'a>(&self, assets: &'a HashMap<String, SharedAsset>) -> Option<&'a TextureHandle> {
        let asset = assets.get(&self.asset_key)?;
        asset.frames.get(self.frame_idx)?.preview_tex.as_ref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Avatar,
    Mic,
    Stage,
    App,
}

enum UpdateState {
    Idle,
    Checking,
    Available(UpdateInfo),
    UpToDate,
    Downloading(UpdateInfo),
    Applying(UpdateInfo),
    Error(String),
}

enum UpdateEvent {
    CheckFinished {
        manual: bool,
        result: Result<Option<UpdateInfo>, String>,
    },
    DownloadFinished {
        info: UpdateInfo,
        result: Result<PathBuf, String>,
    },
}

pub struct PngTuberApp {
    config: AppConfig,
    audio: AudioCapture,
    hide_ui: bool,

    // Deduplicated asset pool: identical file paths share ONE GPU texture,
    // and raw uncompressed CPU pixels are freed right after upload.
    assets: HashMap<String, SharedAsset>,
    idle: SlotState,
    speaking: SlotState,
    idle_blink: Option<SlotState>,
    speaking_blink: Option<SlotState>,
    muted_slot: Option<SlotState>,
    applied_mask: MaskMode,

    // Reactive state
    smoothed_level: f32,
    is_speaking: bool,
    last_voice_time: Option<Instant>,
    test_speak_held: bool,
    speak_blend: f32,
    bounce_offset: f32,
    bounce_vel: f32,
    was_speaking: bool,
    start_time: Instant,

    // Blink state
    is_blinking: bool,
    next_blink_at: Instant,
    blink_until: Option<Instant>,

    // UI status / drag-drop / onboarding
    status_toast: Option<(String, Instant)>,
    hovered_drop_slot: Option<AvatarSlot>,
    config_dirty: bool,
    last_save: Instant,
    show_onboarding: bool,
    onboarding_step: usize,
    pending_prefer_igpu: Option<bool>,

    // Git-driven auto-updater state
    update_state: UpdateState,
    update_dismissed: bool,
    update_rx: Option<Receiver<UpdateEvent>>,

    // UI tabs & system tray
    active_tab: EditorTab,
    tray: Option<TrayState>,
    hidden_to_tray: bool,
    allow_quit: bool,

    // Global mute hotkey (Discord / Stream Deck style)
    hotkey: GlobalHotkey,
    recording_hotkey: bool,
}

impl PngTuberApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        configure_theme(ctx);

        let config = AppConfig::load();
        let audio = AudioCapture::new(config.selected_device.as_deref(), config.muted);
        let mask = config.mask_mode;

        let mut assets: HashMap<String, SharedAsset> = HashMap::new();

        let idle_key = Self::resolve_slot_key(&mut assets, config.idle_image.as_deref(), false, false);
        let speaking_key =
            Self::resolve_slot_key(&mut assets, config.speaking_image.as_deref(), true, false);
        let idle_blink = config
            .idle_blink_image
            .as_deref()
            .and_then(|p| Self::load_path_into_pool(&mut assets, p))
            .map(SlotState::new);
        let speaking_blink = config
            .speaking_blink_image
            .as_deref()
            .and_then(|p| Self::load_path_into_pool(&mut assets, p))
            .map(SlotState::new);
        let muted_slot = config
            .muted_image
            .as_deref()
            .and_then(|p| Self::load_path_into_pool(&mut assets, p))
            .map(SlotState::new);

        let now = Instant::now();
        let next_blink_at = now + Duration::from_secs_f32(config.blink_interval_s.max(1.0));

        if config.always_on_top {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
        }

        let show_onboarding = !config.onboarding_done;
        let auto_check = config.auto_check_updates;
        let update_channel = config.update_channel;
        let tray = TrayState::new(config.muted, ctx.clone());
        let hotkey = GlobalHotkey::new(config.mute_hotkey.as_deref(), ctx.clone());

        let mut app = Self {
            config,
            audio,
            hide_ui: false,
            assets,
            idle: SlotState::new(idle_key),
            speaking: SlotState::new(speaking_key),
            idle_blink,
            speaking_blink,
            muted_slot,
            applied_mask: mask,
            smoothed_level: 0.0,
            is_speaking: false,
            last_voice_time: None,
            test_speak_held: false,
            speak_blend: 0.0,
            bounce_offset: 0.0,
            bounce_vel: 0.0,
            was_speaking: false,
            start_time: now,
            is_blinking: false,
            next_blink_at,
            blink_until: None,
            status_toast: None,
            hovered_drop_slot: None,
            config_dirty: false,
            last_save: now,
            show_onboarding,
            onboarding_step: 0,
            pending_prefer_igpu: None,
            update_state: UpdateState::Idle,
            update_dismissed: false,
            update_rx: None,
            active_tab: EditorTab::Avatar,
            tray,
            hidden_to_tray: false,
            allow_quit: false,
            hotkey,
            recording_hotkey: false,
        };

        if auto_check {
            app.start_update_check(update_channel, false);
        }

        app
    }

    fn start_update_check(&mut self, channel: UpdateChannel, manual: bool) {
        if matches!(
            self.update_state,
            UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Applying(_)
        ) {
            return;
        }
        self.update_state = UpdateState::Checking;
        if manual {
            self.update_dismissed = false;
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = updater::check_for_updates(channel);
            let _ = tx.send(UpdateEvent::CheckFinished { manual, result });
        });
    }

    fn start_update_download(&mut self, info: UpdateInfo) {
        if matches!(
            self.update_state,
            UpdateState::Downloading(_) | UpdateState::Applying(_)
        ) {
            return;
        }
        self.update_state = UpdateState::Downloading(info.clone());
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = updater::download_and_verify(&info);
            let _ = tx.send(UpdateEvent::DownloadFinished { info, result });
        });
    }

    fn poll_update_events(&mut self) {
        let Some(ref rx) = self.update_rx else {
            return;
        };
        let Ok(event) = rx.try_recv() else {
            return;
        };
        self.update_rx = None;

        match event {
            UpdateEvent::CheckFinished { manual, result } => match result {
                Ok(Some(info)) => {
                    self.update_dismissed = false;
                    self.update_state = UpdateState::Available(info);
                }
                Ok(None) => {
                    self.update_state = UpdateState::UpToDate;
                    if manual {
                        self.toast("You're on the latest version");
                    }
                }
                Err(err) => {
                    self.update_state = if manual {
                        self.toast(format!("Update check failed: {err}"));
                        UpdateState::Error(err)
                    } else {
                        UpdateState::Idle
                    };
                }
            },
            UpdateEvent::DownloadFinished { info, result } => match result {
                Ok(path) => {
                    self.update_state = UpdateState::Applying(info.clone());
                    if let Err(err) = updater::launch_apply_and_exit(&info, &path) {
                        self.toast(format!("Update failed: {err}"));
                        self.update_state = UpdateState::Error(err);
                    }
                }
                Err(err) => {
                    self.toast(format!("Update failed: {err}"));
                    self.update_state = UpdateState::Error(err);
                }
            },
        }
    }

    fn draw_update_banner(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if self.update_dismissed {
            return;
        }
        let info_clone = match &self.update_state {
            UpdateState::Available(info)
            | UpdateState::Downloading(info)
            | UpdateState::Applying(info) => info.clone(),
            _ => return,
        };
        let is_downloading = matches!(self.update_state, UpdateState::Downloading(_));
        let is_applying = matches!(self.update_state, UpdateState::Applying(_));

        egui::Frame::new()
            .fill(Color32::from_rgb(28, 34, 52))
            .stroke(Stroke::new(1.0_f32, ACCENT))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Update v{}", info_clone.version))
                            .size(12.5)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    let badge_text = if info_clone.prerelease { "Beta" } else { "Stable" };
                    let badge_color = if info_clone.prerelease {
                        ACCENT_AMBER
                    } else {
                        ACCENT_GREEN
                    };
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(
                            badge_color.r(),
                            badge_color.g(),
                            badge_color.b(),
                            38,
                        ))
                        .stroke(Stroke::new(1.0_f32, badge_color))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(5, 1))
                        .show(ui, |ui| {
                            ui.label(RichText::new(badge_text).size(10.0).strong().color(badge_color));
                        });
                });

                if info_clone.expected_sha256.is_some() {
                    ui.label(
                        RichText::new("SHA-256 verified release")
                            .size(10.5)
                            .color(ACCENT_GREEN),
                    );
                }

                let notes = updater::format_notes_for_display(&info_clone.release_notes);
                if !notes.is_empty() {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("update_notes_scroll")
                        .max_height(68.0)
                        .show(ui, |ui| {
                            ui.label(RichText::new(notes).size(11.0).color(TEXT_MUTED));
                        });
                }

                ui.add_space(6.0);
                if is_downloading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Downloading & verifying SHA-256…")
                                .size(11.5)
                                .color(TEXT_PRIMARY),
                        );
                    });
                } else if is_applying {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new("Installing & restarting…")
                                .size(11.5)
                                .color(TEXT_PRIMARY),
                        );
                    });
                } else {
                    ui.horizontal(|ui| {
                        let apply_btn = egui::Button::new(
                            RichText::new("Update & Restart")
                                .size(11.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(118.0, 26.0));
                        if ui.add(apply_btn).clicked() {
                            self.start_update_download(info_clone.clone());
                        }

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Download").size(11.0).color(TEXT_PRIMARY),
                                )
                                .fill(BG_CONTROL)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(72.0, 26.0)),
                            )
                            .clicked()
                        {
                            ctx.open_url(egui::OpenUrl::new_tab(info_clone.html_url.clone()));
                        }

                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Dismiss").size(11.0).color(TEXT_MUTED),
                                )
                                .fill(Color32::TRANSPARENT)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(56.0, 26.0)),
                            )
                            .clicked()
                        {
                            self.update_dismissed = true;
                        }
                    });
                }
            });

        ui.add_space(10.0);
    }

    fn builtin_key(speaking: bool, blinking: bool) -> String {
        format!("__builtin_{speaking}_{blinking}")
    }

    fn ensure_builtin(
        assets: &mut HashMap<String, SharedAsset>,
        speaking: bool,
        blinking: bool,
    ) -> String {
        let key = Self::builtin_key(speaking, blinking);
        if !assets.contains_key(&key) {
            assets.insert(
                key.clone(),
                SharedAsset::from_single(
                    key.clone(),
                    None,
                    generate_default_avatar(speaking, blinking),
                    false,
                    "Built-in".to_string(),
                    speaking,
                    blinking,
                ),
            );
        }
        key
    }

    fn load_path_into_pool(
        assets: &mut HashMap<String, SharedAsset>,
        path: &str,
    ) -> Option<String> {
        let key = path.to_string();
        if assets.contains_key(&key) {
            return Some(key);
        }
        let frames = load_image_frames(Path::new(path)).ok()?;
        assets.insert(
            key.clone(),
            SharedAsset::from_loaded_frames(key.clone(), Some(key.clone()), frames, true, file_label(path)),
        );
        Some(key)
    }

    fn resolve_slot_key(
        assets: &mut HashMap<String, SharedAsset>,
        path: Option<&str>,
        speaking: bool,
        blinking: bool,
    ) -> String {
        if let Some(p) = path {
            if let Some(key) = Self::load_path_into_pool(assets, p) {
                return key;
            }
        }
        Self::ensure_builtin(assets, speaking, blinking)
    }

    fn gc_unused_assets(&mut self) {
        let mut live = HashSet::new();
        live.insert(self.idle.asset_key.clone());
        live.insert(self.speaking.asset_key.clone());
        if let Some(ref s) = self.idle_blink {
            live.insert(s.asset_key.clone());
        }
        if let Some(ref s) = self.speaking_blink {
            live.insert(s.asset_key.clone());
        }
        if let Some(ref s) = self.muted_slot {
            live.insert(s.asset_key.clone());
        }
        // Keep built-in blink fallback only if corresponding main slot is built-in and blink is enabled
        if self.config.blink_enabled {
            if self.idle_blink.is_none()
                && self
                    .assets
                    .get(&self.idle.asset_key)
                    .is_some_and(|a| !a.is_custom)
            {
                live.insert(Self::builtin_key(false, true));
            }
            if self.speaking_blink.is_none()
                && self
                    .assets
                    .get(&self.speaking.asset_key)
                    .is_some_and(|a| !a.is_custom)
            {
                live.insert(Self::builtin_key(true, true));
            }
        }
        self.assets.retain(|k, _| live.contains(k));
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
    }

    fn mark_dirty(&mut self) {
        self.config_dirty = true;
    }

    fn draw_restart_popup(&mut self, ctx: &egui::Context) {
        let Some(target_igpu) = self.pending_prefer_igpu else {
            return;
        };

        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("restart_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(8, 10, 14, 185),
                );
            });

        egui::Window::new("restart_required_popup")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(370.0, 168.0))
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, ACCENT))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(20.0),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new("Restart to Change GPU?")
                        .size(18.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.add_space(8.0);
                let mode_text = if target_igpu {
                    "Switch to integrated GPU (iGPU)?"
                } else {
                    "Switch back to default GPU?"
                };
                ui.label(
                    RichText::new(format!(
                        "{mode_text}\nThis change only applies after restarting."
                    ))
                    .size(12.5)
                    .color(TEXT_MUTED),
                );
                ui.add_space(18.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let restart_btn = egui::Button::new(
                        RichText::new("Restart Now")
                            .size(12.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(ACCENT)
                    .corner_radius(CornerRadius::same(9))
                    .min_size(Vec2::new(112.0, 32.0));
                    if ui.add(restart_btn).clicked() {
                        self.config.prefer_igpu = target_igpu;
                        self.pending_prefer_igpu = None;
                        self.restart_app(ctx);
                    }

                    let later_btn = egui::Button::new(
                        RichText::new("Cancel / Later").size(12.0).color(TEXT_PRIMARY),
                    )
                    .fill(BG_CONTROL)
                    .corner_radius(CornerRadius::same(9))
                    .min_size(Vec2::new(104.0, 32.0));
                    if ui.add(later_btn).clicked() {
                        self.pending_prefer_igpu = None;
                    }
                });
            });
    }

    fn restart_app(&mut self, ctx: &egui::Context) {
        let _ = self.config.save();
        if let Ok(exe) = std::env::current_exe() {
            if std::process::Command::new(exe).spawn().is_ok() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        }
        self.toast("Could not relaunch automatically");
    }

    fn draw_onboarding_overlay(&mut self, ctx: &egui::Context) {
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("onboarding_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(8, 10, 14, 195),
                );
            });

        let steps = [
            (
                "Welcome to VoxPup",
                "Step 1 of 4 · Avatar & GIFs",
                "Choose your own PNG, animated GIF, WebP, or JPG for Idle and Speaking — or drag & drop files straight onto any slot card.\n\nA built-in mascot is loaded so you can test right away.",
            ),
            (
                "Connect Your Mic",
                "Step 2 of 4 · Voice Detection",
                "Pick your microphone under MICROPHONE, then adjust the Threshold slider until the bar lights up green when you talk.\n\nUse Hold to Test anytime to preview your animation without speaking.",
            ),
            (
                "What is Prefer iGPU?",
                "Step 3 of 4 · Integrated GPU (Optional)",
                "An iGPU is the low-power graphics chip built into your CPU. On dual-GPU PCs/laptops, turning on Prefer iGPU keeps your dedicated GPU free for games or OBS.\n\nNote: iGPU mode uses more system RAM (it shares RAM instead of VRAM). Leave it OFF on single-GPU or low-RAM PCs.",
            ),
            (
                "Effects & OBS Capture",
                "Step 4 of 4 · Ready to Go",
                "Toggle Dim when quiet, Bounce, or Speaking ring anytime.\n\nPress Tab for clean OBS Mode (move your mouse or press Tab / Esc to return). You can reopen this guide anytime with the Guide button.",
            ),
        ];

        let (title, subtitle, body) = steps[self.onboarding_step.min(steps.len() - 1)];

        egui::Window::new("onboarding_modal")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .order(egui::Order::Tooltip)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(420.0, 250.0))
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0_f32, ACCENT))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(22.0),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(subtitle).size(11.0).strong().color(ACCENT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Skip").size(11.5).color(TEXT_MUTED),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            self.show_onboarding = false;
                            self.config.onboarding_done = true;
                            self.mark_dirty();
                        }
                    });
                });

                ui.add_space(6.0);
                ui.label(RichText::new(title).size(22.0).strong().color(TEXT_PRIMARY));
                ui.add_space(10.0);
                ui.label(RichText::new(body).size(13.0).color(TEXT_MUTED));
                ui.add_space(20.0);

                // Step indicator dots
                ui.horizontal(|ui| {
                    for i in 0..steps.len() {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(18.0, 6.0), Sense::hover());
                        let col = if i == self.onboarding_step {
                            ACCENT
                        } else {
                            BG_CONTROL
                        };
                        ui.painter().rect_filled(dot_rect, CornerRadius::same(3), col);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let is_last = self.onboarding_step + 1 >= steps.len();
                        let primary_label = if is_last { "Get Started" } else { "Next" };
                        let primary = egui::Button::new(
                            RichText::new(primary_label)
                                .size(12.5)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(ACCENT)
                        .corner_radius(CornerRadius::same(9))
                        .min_size(Vec2::new(104.0, 32.0));
                        if ui.add(primary).clicked() {
                            if is_last {
                                self.show_onboarding = false;
                                self.config.onboarding_done = true;
                                self.mark_dirty();
                            } else {
                                self.onboarding_step += 1;
                            }
                        }

                        if self.onboarding_step > 0 {
                            let back = egui::Button::new(
                                RichText::new("Back").size(12.0).color(TEXT_PRIMARY),
                            )
                            .fill(BG_CONTROL)
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(68.0, 32.0));
                            if ui.add(back).clicked() {
                                self.onboarding_step -= 1;
                            }
                        }
                    });
                });
            });
    }

    fn rebuild_all_masks(&mut self) {
        for asset in self.assets.values_mut() {
            asset.invalidate_stage_textures();
        }
        self.applied_mask = self.config.mask_mode;
    }

    fn ensure_all_textures(&mut self, ctx: &egui::Context) {
        let mask = self.config.mask_mode;
        let prefer_igpu = self.config.prefer_igpu;
        for asset in self.assets.values_mut() {
            asset.ensure_textures(ctx, mask, prefer_igpu);
        }
    }

    fn set_slot_image(&mut self, ctx: &egui::Context, slot: AvatarSlot, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        let label = file_label(&path_str);
        match Self::load_path_into_pool(&mut self.assets, &path_str) {
            Some(key) => {
                let frame_count = self.assets.get(&key).map(|a| a.frames.len()).unwrap_or(1);
                match slot {
                    AvatarSlot::Idle => {
                        self.idle = SlotState::new(key);
                        self.config.idle_image = Some(path_str);
                    }
                    AvatarSlot::Speaking => {
                        self.speaking = SlotState::new(key);
                        self.config.speaking_image = Some(path_str);
                    }
                    AvatarSlot::IdleBlink => {
                        self.idle_blink = Some(SlotState::new(key));
                        self.config.idle_blink_image = Some(path_str);
                    }
                    AvatarSlot::SpeakingBlink => {
                        self.speaking_blink = Some(SlotState::new(key));
                        self.config.speaking_blink_image = Some(path_str);
                    }
                    AvatarSlot::Muted => {
                        self.muted_slot = Some(SlotState::new(key));
                        self.config.muted_image = Some(path_str);
                    }
                }
                self.gc_unused_assets();
                self.ensure_all_textures(ctx);
                self.mark_dirty();
                if frame_count > 1 {
                    self.toast(format!("Loaded GIF ({frame_count} frames) -> {}", slot.title()));
                } else {
                    self.toast(format!("Loaded {label} -> {}", slot.title()));
                }
            }
            None => {
                self.toast(format!("Failed to load {label}"));
            }
        }
    }

    fn reset_slot(&mut self, ctx: &egui::Context, slot: AvatarSlot) {
        match slot {
            AvatarSlot::Idle => {
                let key = Self::ensure_builtin(&mut self.assets, false, false);
                self.idle = SlotState::new(key);
                self.config.idle_image = None;
            }
            AvatarSlot::Speaking => {
                let key = Self::ensure_builtin(&mut self.assets, true, false);
                self.speaking = SlotState::new(key);
                self.config.speaking_image = None;
            }
            AvatarSlot::IdleBlink => {
                self.idle_blink = None;
                self.config.idle_blink_image = None;
            }
            AvatarSlot::SpeakingBlink => {
                self.speaking_blink = None;
                self.config.speaking_blink_image = None;
            }
            AvatarSlot::Muted => {
                self.muted_slot = None;
                self.config.muted_image = None;
            }
        }
        self.gc_unused_assets();
        self.ensure_all_textures(ctx);
        self.mark_dirty();
        self.toast(format!("Reset {}", slot.title()));
    }

    fn pick_image_for_slot(&mut self, ctx: &egui::Context, slot: AvatarSlot) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Images & GIFs", &["png", "gif", "webp", "jpg", "jpeg"])
            .set_title(&format!("Choose image or GIF for {}", slot.title()))
            .pick_file()
        {
            self.set_slot_image(ctx, slot, &path);
        }
    }

    fn update_simulation(&mut self, dt: f32) {
        let now = Instant::now();
        let dt_dur = Duration::from_secs_f32(dt);

        // Advance GIF animations smoothly
        self.idle.advance(&self.assets, dt_dur);
        self.speaking.advance(&self.assets, dt_dur);
        if let Some(ref mut s) = self.idle_blink {
            s.advance(&self.assets, dt_dur);
        }
        if let Some(ref mut s) = self.speaking_blink {
            s.advance(&self.assets, dt_dur);
        }
        if let Some(ref mut s) = self.muted_slot {
            s.advance(&self.assets, dt_dur);
        }

        // Mic level
        let raw = self.audio.raw_level();
        let amplified = (raw * self.config.gain).clamp(0.0, 1.0);
        if amplified > self.smoothed_level {
            self.smoothed_level = self.smoothed_level * 0.35 + amplified * 0.65;
        } else {
            self.smoothed_level = self.smoothed_level * 0.80 + amplified * 0.20;
        }

        // Voice detection with hold time
        let voice_triggered = self.test_speak_held || self.smoothed_level >= self.config.threshold;
        if voice_triggered {
            self.last_voice_time = Some(now);
            self.is_speaking = true;
        } else if let Some(last) = self.last_voice_time {
            let hold = Duration::from_millis(self.config.hold_ms as u64);
            self.is_speaking = now.duration_since(last) < hold;
        } else {
            self.is_speaking = false;
        }

        // Smooth blend
        let target_blend = if self.is_speaking { 1.0 } else { 0.0 };
        let blend_speed = if self.is_speaking { 18.0 } else { 10.0 };
        self.speak_blend += (target_blend - self.speak_blend) * (dt * blend_speed).clamp(0.0, 1.0);

        // Bounce spring
        if self.is_speaking && !self.was_speaking && self.config.bounce_height > 0.0 {
            self.bounce_vel = -self.config.bounce_height * 14.5;
        }
        self.was_speaking = self.is_speaking;

        let stiffness = 210.0;
        let damping = 18.0;
        let acc = -stiffness * self.bounce_offset - damping * self.bounce_vel;
        self.bounce_vel += acc * dt;
        self.bounce_offset += self.bounce_vel * dt;
        if self.bounce_offset.abs() < 0.05 && self.bounce_vel.abs() < 0.05 {
            self.bounce_offset = 0.0;
            self.bounce_vel = 0.0;
        }

        // Blinking timer
        if self.config.blink_enabled {
            if let Some(until) = self.blink_until {
                if now >= until {
                    self.is_blinking = false;
                    self.blink_until = None;
                    let jitter =
                        ((now.elapsed().subsec_nanos() as f32 / 1_000_000_000.0) - 0.5) * 1.4;
                    let wait = (self.config.blink_interval_s + jitter).max(0.8);
                    self.next_blink_at = now + Duration::from_secs_f32(wait);
                }
            } else if now >= self.next_blink_at {
                self.is_blinking = true;
                self.blink_until =
                    Some(now + Duration::from_millis(self.config.blink_duration_ms.max(40) as u64));
            }
        } else {
            self.is_blinking = false;
            self.blink_until = None;
        }

        // Debounced auto-save
        if self.config_dirty && now.duration_since(self.last_save) >= Duration::from_millis(400) {
            if let Err(e) = self.config.save() {
                self.toast(format!("Save error: {e}"));
            }
            self.config_dirty = false;
            self.last_save = now;
        }
    }

    fn current_stage_texture(&self) -> Option<&TextureHandle> {
        if self.config.muted {
            if let Some(ref m) = self.muted_slot {
                if let Some(tex) = m.stage_tex(&self.assets) {
                    return Some(tex);
                }
            }
        }
        if self.is_speaking {
            if self.is_blinking && self.config.blink_enabled {
                if let Some(ref b) = self.speaking_blink {
                    return b.stage_tex(&self.assets);
                }
                if self
                    .assets
                    .get(&self.speaking.asset_key)
                    .is_some_and(|a| !a.is_custom)
                {
                    let bk = Self::builtin_key(true, true);
                    if let Some(a) = self.assets.get(&bk) {
                        if let Some(tex) = a.frames.first().and_then(|f| f.stage_tex.as_ref()) {
                            return Some(tex);
                        }
                    }
                }
            }
            self.speaking.stage_tex(&self.assets)
        } else {
            if self.is_blinking && self.config.blink_enabled {
                if let Some(ref b) = self.idle_blink {
                    return b.stage_tex(&self.assets);
                }
                if self
                    .assets
                    .get(&self.idle.asset_key)
                    .is_some_and(|a| !a.is_custom)
                {
                    let bk = Self::builtin_key(false, true);
                    if let Some(a) = self.assets.get(&bk) {
                        if let Some(tex) = a.frames.first().and_then(|f| f.stage_tex.as_ref()) {
                            return Some(tex);
                        }
                    }
                }
            }
            self.idle.stage_tex(&self.assets)
        }
    }

    fn stage_bg_color(&self) -> Color32 {
        match self.config.bg_mode {
            BgMode::Dark => BG_STAGE,
            BgMode::Transparent => Color32::TRANSPARENT,
            BgMode::GreenScreen => Color32::from_rgb(0, 255, 0),
            BgMode::BlueScreen => Color32::from_rgb(0, 0, 255),
            BgMode::MagentaScreen => Color32::from_rgb(255, 0, 255),
            BgMode::Custom => {
                let [r, g, b] = self.config.custom_bg_color;
                Color32::from_rgb(r, g, b)
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        let target_slot = self.hovered_drop_slot.unwrap_or(if self.is_speaking {
            AvatarSlot::Speaking
        } else {
            AvatarSlot::Idle
        });
        for file in dropped {
            if let Some(path) = file.path {
                self.set_slot_image(ctx, target_slot, &path);
                break;
            }
        }
    }

    fn draw_stage(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let painter = ui.painter_at(rect);

        if self.config.bg_mode == BgMode::Transparent && !self.hide_ui {
            draw_checkerboard(&painter, rect, 20.0);
        } else if self.config.bg_mode != BgMode::Transparent {
            painter.rect_filled(rect, 0.0, self.stage_bg_color());
        }

        let base_dim = (rect.width().min(rect.height()) * 0.64).clamp(120.0, 620.0);
        let Some(tex) = self.current_stage_texture() else {
            return;
        };
        let tex_size = tex.size_vec2();
        let aspect = if tex_size.y > 0.0 {
            tex_size.x / tex_size.y
        } else {
            1.0
        };

        let (mut draw_w, mut draw_h) = if aspect >= 1.0 {
            (base_dim, base_dim / aspect)
        } else {
            (base_dim * aspect, base_dim)
        };

        if self.config.mask_mode != MaskMode::None {
            draw_w = base_dim;
            draw_h = base_dim;
        }

        let speak_scale_factor = 1.0 + (self.config.speaking_scale - 1.0) * self.speak_blend;
        let total_scale = self.config.avatar_scale * speak_scale_factor;
        draw_w *= total_scale;
        draw_h *= total_scale;

        let t = self.start_time.elapsed().as_secs_f32();
        let talk_bob = if self.config.speaking_bounce && self.is_speaking {
            (t * 15.0).sin().abs() * -(self.config.bounce_height * 0.28)
        } else {
            0.0
        };

        let center = Pos2::new(
            rect.center().x + self.config.offset_x,
            rect.center().y + self.config.offset_y + self.bounce_offset + talk_bob,
        );
        let avatar_rect = Rect::from_center_size(center, Vec2::new(draw_w, draw_h));

        let brightness = if self.config.muted {
            if self.config.dim_when_muted {
                self.config.dim_inactive
            } else {
                1.0
            }
        } else if self.config.dim_enabled {
            self.config.dim_inactive + (1.0 - self.config.dim_inactive) * self.speak_blend
        } else {
            1.0
        };
        let b = (brightness.clamp(0.1, 1.0) * 255.0) as u8;
        let tint = Color32::from_rgb(b, b, b);

        // Optional speaking ring
        if self.config.show_ring && self.speak_blend > 0.02 {
            let [rr, rg, rb] = self.config.ring_color;
            let ring_col =
                Color32::from_rgba_unmultiplied(rr, rg, rb, (self.speak_blend * 255.0) as u8);
            let glow_col =
                Color32::from_rgba_unmultiplied(rr, rg, rb, (self.speak_blend * 80.0) as u8);
            let ring_w = self.config.ring_width;

            match self.config.mask_mode {
                MaskMode::Circle => {
                    let radius = draw_w.min(draw_h) * 0.5 + ring_w * 0.65;
                    painter.circle_stroke(center, radius + 3.0, Stroke::new(ring_w + 6.0, glow_col));
                    painter.circle_stroke(center, radius, Stroke::new(ring_w, ring_col));
                }
                MaskMode::Rounded => {
                    let r_rect = avatar_rect.expand(ring_w * 0.65);
                    let cr = CornerRadius::same((draw_w.min(draw_h) * 0.16) as u8);
                    painter.rect_stroke(
                        r_rect.expand(2.0),
                        cr,
                        Stroke::new(ring_w + 5.0, glow_col),
                        StrokeKind::Outside,
                    );
                    painter.rect_stroke(
                        r_rect,
                        cr,
                        Stroke::new(ring_w, ring_col),
                        StrokeKind::Outside,
                    );
                }
                MaskMode::None => {
                    let r_rect = avatar_rect.expand(ring_w * 0.65);
                    painter.rect_stroke(
                        r_rect,
                        CornerRadius::same(16),
                        Stroke::new(ring_w, ring_col),
                        StrokeKind::Outside,
                    );
                }
            }
        }

        let uv = if self.config.flip_x {
            Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))
        } else {
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0))
        };
        painter.image(tex.id(), avatar_rect, uv, tint);

        // In-app muted icon (clean coral-red mic with slash, tucked at bottom-left edge of the avatar)
        if self.config.muted && self.config.show_mute_icon {
            let icon_r = (draw_w.min(draw_h) * 0.135).clamp(22.0, 56.0);
            let icon_center = Pos2::new(
                avatar_rect.left() + avatar_rect.width() * 0.28,
                avatar_rect.bottom() - icon_r * 0.82,
            );
            draw_mute_badge(&painter, icon_center, icon_r);
        }

        let stage_resp = ui.interact(rect, ui.id().with("stage_interact"), Sense::click());
        if self.hide_ui && stage_resp.double_clicked() {
            self.hide_ui = false;
        }
        stage_resp.context_menu(|ui| {
            if ui
                .button(if self.hide_ui {
                    "Show Controls (Tab)"
                } else {
                    "Hide Controls / OBS Mode (Tab)"
                })
                .clicked()
            {
                self.hide_ui = !self.hide_ui;
                ui.close_menu();
            }
            if ui
                .button(if self.config.muted {
                    "Unmute Mic"
                } else {
                    "Mute Mic"
                })
                .clicked()
            {
                self.config.muted = !self.config.muted;
                self.audio.set_muted(self.config.muted);
                self.mark_dirty();
                ui.close_menu();
            }
        });

        // Hover-only exit pill in OBS Mode
        let pointer_in_stage =
            ui.input(|i| i.pointer.hover_pos().is_some_and(|p| rect.contains(p)));
        if self.hide_ui && pointer_in_stage {
            let exit_rect = Rect::from_min_size(
                Pos2::new(rect.right() - 196.0, rect.bottom() - 42.0),
                Vec2::new(182.0, 30.0),
            );
            let exit_resp = ui.interact(exit_rect, ui.id().with("exit_obs_hover"), Sense::click());
            let bg = if exit_resp.hovered() {
                ACCENT
            } else {
                Color32::from_rgba_unmultiplied(20, 23, 32, 225)
            };
            painter.rect_filled(exit_rect, CornerRadius::same(15), bg);
            painter.rect_stroke(
                exit_rect,
                CornerRadius::same(15),
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 36)),
                StrokeKind::Inside,
            );
            painter.text(
                exit_rect.center(),
                Align2::CENTER_CENTER,
                "Show Controls (Tab / Esc)",
                FontId::proportional(11.5),
                Color32::WHITE,
            );
            if exit_resp.clicked() {
                self.hide_ui = false;
            }
        }

        // Sleek floating status bar on stage
        if !self.hide_ui {
            let pill_rect = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.bottom() - 30.0),
                Vec2::new(360.0, 38.0),
            );
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(19),
                Color32::from_rgba_unmultiplied(18, 21, 29, 230),
            );
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(19),
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
                StrokeKind::Inside,
            );

            let (status_color, status_text) = if self.config.muted {
                (ACCENT_RED, "MUTED")
            } else if self.is_speaking {
                (ACCENT_GREEN, "SPEAKING")
            } else {
                (TEXT_MUTED, "IDLE")
            };

            let dot_pos = Pos2::new(pill_rect.left() + 20.0, pill_rect.center().y);
            if self.is_speaking && !self.config.muted {
                painter.circle_filled(
                    dot_pos,
                    8.5,
                    Color32::from_rgba_unmultiplied(46, 204, 113, 60),
                );
            }
            painter.circle_filled(dot_pos, 4.5, status_color);
            painter.text(
                Pos2::new(pill_rect.left() + 33.0, pill_rect.center().y),
                Align2::LEFT_CENTER,
                status_text,
                FontId::proportional(11.5),
                TEXT_PRIMARY,
            );

            let bar_rect = Rect::from_min_size(
                Pos2::new(pill_rect.left() + 114.0, pill_rect.center().y - 3.5),
                Vec2::new(118.0, 7.0),
            );
            painter.rect_filled(bar_rect, CornerRadius::same(4), BG_CONTROL);
            let fill_w = bar_rect.width() * self.smoothed_level.clamp(0.0, 1.0);
            if fill_w > 1.0 {
                painter.rect_filled(
                    Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height())),
                    CornerRadius::same(4),
                    status_color,
                );
            }
            let thresh_x =
                bar_rect.left() + bar_rect.width() * self.config.threshold.clamp(0.0, 1.0);
            painter.line_segment(
                [
                    Pos2::new(thresh_x, bar_rect.top() - 2.5),
                    Pos2::new(thresh_x, bar_rect.bottom() + 2.5),
                ],
                Stroke::new(2.0_f32, ACCENT_AMBER),
            );

            let btn_rect = Rect::from_min_size(
                Pos2::new(pill_rect.right() - 108.0, pill_rect.top() + 6.0),
                Vec2::new(100.0, 26.0),
            );
            let btn_resp = ui.interact(btn_rect, ui.id().with("obs_mode_pill"), Sense::click());
            let btn_bg = if btn_resp.hovered() {
                ACCENT
            } else {
                BG_CONTROL
            };
            painter.rect_filled(btn_rect, CornerRadius::same(13), btn_bg);
            painter.text(
                btn_rect.center(),
                Align2::CENTER_CENTER,
                "OBS Mode (Tab)",
                FontId::proportional(11.0),
                Color32::WHITE,
            );
            if btn_resp.clicked() {
                self.hide_ui = true;
            }
        }

        // Toast
        if let Some((ref msg, until)) = self.status_toast {
            if Instant::now() < until {
                let toast_pos = Pos2::new(rect.center().x, rect.top() + 28.0);
                let toast_rect = Rect::from_center_size(toast_pos, Vec2::new(320.0, 32.0));
                painter.rect_filled(
                    toast_rect,
                    CornerRadius::same(16),
                    Color32::from_rgba_unmultiplied(20, 23, 32, 238),
                );
                painter.rect_stroke(
                    toast_rect,
                    CornerRadius::same(16),
                    Stroke::new(1.0_f32, BORDER_SUBTLE),
                    StrokeKind::Inside,
                );
                painter.text(
                    toast_rect.center(),
                    Align2::CENTER_CENTER,
                    msg,
                    FontId::proportional(12.0),
                    TEXT_PRIMARY,
                );
            } else {
                self.status_toast = None;
            }
        }
    }

    fn draw_editor_panel(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        self.hovered_drop_slot = None;

        // Clean modern header
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("VoxPup")
                        .size(19.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                );
                ui.label(
                    RichText::new("PNG · GIF · WebP · JPG")
                        .size(11.0)
                        .color(TEXT_MUTED),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mute_text = if self.config.muted { "Muted" } else { "Mic On" };
                let mute_fill = if self.config.muted {
                    Color32::from_rgba_unmultiplied(255, 92, 108, 45)
                } else {
                    Color32::from_rgba_unmultiplied(46, 204, 113, 40)
                };
                let mute_border = if self.config.muted {
                    ACCENT_RED
                } else {
                    ACCENT_GREEN
                };
                let btn = egui::Button::new(
                    RichText::new(mute_text)
                        .size(12.0)
                        .strong()
                        .color(mute_border),
                )
                .fill(mute_fill)
                .stroke(Stroke::new(1.0_f32, mute_border))
                .corner_radius(CornerRadius::same(14))
                .min_size(Vec2::new(72.0, 28.0));
                if ui.add(btn).clicked() {
                    self.config.muted = !self.config.muted;
                    self.audio.set_muted(self.config.muted);
                    if let Some(ref tray) = self.tray {
                        tray.set_muted_label(self.config.muted);
                    }
                    self.mark_dirty();
                }
            });
        });

        ui.add_space(10.0);

        self.draw_update_banner(ctx, ui);

        // Clean 4-tab bar so the panel never feels crowded
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let tab_w = ((ui.available_width() - 18.0) / 4.0).max(54.0);
            for (tab, label) in [
                (EditorTab::Avatar, "Avatar"),
                (EditorTab::Mic, "Mic"),
                (EditorTab::Stage, "Stage"),
                (EditorTab::App, "App"),
            ] {
                let selected = self.active_tab == tab;
                let btn = egui::Button::new(
                    RichText::new(label).size(11.5).strong().color(if selected {
                        Color32::WHITE
                    } else {
                        TEXT_MUTED
                    }),
                )
                .fill(if selected { ACCENT } else { BG_CARD })
                .stroke(Stroke::new(
                    1.0_f32,
                    if selected { ACCENT } else { BORDER_SUBTLE },
                ))
                .corner_radius(CornerRadius::same(9))
                .min_size(Vec2::new(tab_w, 28.0));
                if ui.add(btn).clicked() {
                    self.active_tab = tab;
                }
            }
        });

        ui.add_space(10.0);

        // Reserve space for the sticky footer button
        let footer_h = 46.0;
        let scroll_h = (ui.available_height() - footer_h).max(120.0);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(scroll_h)
            .show(ui, |ui| {
                self.draw_modern_controls(ctx, ui);
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let obs_btn = egui::Button::new(
                RichText::new("OBS Mode (Tab)")
                    .size(12.5)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(ACCENT)
            .corner_radius(CornerRadius::same(10));
            if ui
                .add_sized([ui.available_width(), 34.0], obs_btn)
                .clicked()
            {
                self.hide_ui = true;
            }
        });
    }

    fn draw_modern_controls(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut changed = false;
        let is_dragging = ctx.input(|i| !i.raw.hovered_files.is_empty());

        match self.active_tab {
            EditorTab::Avatar => {
                section_header(ui, "CORE FRAMES");
                self.draw_slot_card(ctx, ui, AvatarSlot::Idle, is_dragging);
                self.draw_slot_card(ctx, ui, AvatarSlot::Speaking, is_dragging);

                ui.add_space(8.0);
                card_frame().show(ui, |ui| {
                    egui::CollapsingHeader::new(
                        RichText::new("Blink & muted frames (optional)")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    )
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        self.draw_slot_card(ctx, ui, AvatarSlot::Muted, is_dragging);
                        self.draw_slot_card(ctx, ui, AvatarSlot::IdleBlink, is_dragging);
                        self.draw_slot_card(ctx, ui, AvatarSlot::SpeakingBlink, is_dragging);
                    });
                });
            }
            EditorTab::Mic => {
                section_header(ui, "INPUT DEVICE");
                card_frame().show(ui, |ui| {
                    if let Some(ref err) = self.audio.status_error {
                        ui.label(RichText::new(err).size(11.5).color(ACCENT_RED));
                        ui.add_space(4.0);
                    }

                    let selected_label = self
                        .audio
                        .current_device
                        .clone()
                        .unwrap_or_else(|| "System Default".to_string());

                    let mut pick_device: Option<Option<String>> = None;
                    egui::ComboBox::from_id_salt("mic_device_combo")
                        .width(ui.available_width())
                        .selected_text(selected_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(
                                    self.config.selected_device.is_none(),
                                    "System Default",
                                )
                                .clicked()
                            {
                                pick_device = Some(None);
                            }
                            for dev in &self.audio.available_devices {
                                let is_sel =
                                    self.config.selected_device.as_deref() == Some(dev.as_str());
                                if ui.selectable_label(is_sel, dev).clicked() {
                                    pick_device = Some(Some(dev.clone()));
                                }
                            }
                        });

                    if let Some(new_dev) = pick_device {
                        self.config.selected_device = new_dev;
                        self.audio
                            .start_device(self.config.selected_device.as_deref());
                        changed = true;
                    }

                    ui.add_space(10.0);

                    let bar_size = Vec2::new(ui.available_width(), 14.0);
                    let (bar_rect, _) = ui.allocate_exact_size(bar_size, Sense::hover());
                    let painter = ui.painter();
                    painter.rect_filled(bar_rect, CornerRadius::same(7), BG_STAGE);
                    let fill_w = bar_rect.width() * self.smoothed_level.clamp(0.0, 1.0);
                    if fill_w > 1.0 {
                        let col = if self.is_speaking {
                            ACCENT_GREEN
                        } else {
                            ACCENT
                        };
                        painter.rect_filled(
                            Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height())),
                            CornerRadius::same(7),
                            col,
                        );
                    }
                    let thresh_x = bar_rect.left()
                        + bar_rect.width() * self.config.threshold.clamp(0.0, 1.0);
                    painter.line_segment(
                        [
                            Pos2::new(thresh_x, bar_rect.top() - 2.0),
                            Pos2::new(thresh_x, bar_rect.bottom() + 2.0),
                        ],
                        Stroke::new(2.5_f32, ACCENT_AMBER),
                    );

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let test_btn = egui::Button::new(
                            RichText::new("Hold to Test")
                                .size(12.0)
                                .color(Color32::WHITE),
                        )
                        .fill(if self.test_speak_held {
                            ACCENT_GREEN
                        } else {
                            BG_CONTROL
                        })
                        .corner_radius(CornerRadius::same(8))
                        .min_size(Vec2::new(108.0, 28.0));
                        self.test_speak_held = ui.add(test_btn).is_pointer_button_down_on();

                        if ui
                            .add(
                                egui::Button::new(RichText::new("Refresh").size(12.0))
                                    .fill(BG_CONTROL)
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(Vec2::new(76.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.audio.refresh_devices();
                            self.toast("Refreshed mic list");
                        }
                    });
                });

                ui.add_space(10.0);
                section_header(ui, "SENSITIVITY");
                card_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Threshold").size(12.0).color(TEXT_MUTED));
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut self.config.threshold, 0.01..=0.90)
                                    .show_value(false),
                            )
                            .changed();
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Gain").size(12.0).color(TEXT_MUTED));
                        changed |= ui
                            .add(egui::Slider::new(&mut self.config.gain, 0.5..=8.0).suffix("x"))
                            .changed();
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Hold").size(12.0).color(TEXT_MUTED));
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut self.config.hold_ms, 50..=1000)
                                    .suffix(" ms"),
                            )
                            .changed();
                    });
                });

                ui.add_space(10.0);
                section_header(ui, "MUTE & KEYBIND");
                card_frame().show(ui, |ui| {
                    changed |= toggle_row(ui, "Show mute icon", &mut self.config.show_mute_icon);
                    ui.add_space(4.0);
                    changed |= toggle_row(ui, "Dim when muted", &mut self.config.dim_when_muted);
                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Mute hotkey").size(12.0).color(TEXT_MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if self.config.mute_hotkey.is_some()
                                && !self.recording_hotkey
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Clear").size(11.0).color(TEXT_MUTED),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .corner_radius(CornerRadius::same(7))
                                        .min_size(Vec2::new(42.0, 24.0)),
                                    )
                                    .clicked()
                            {
                                self.config.mute_hotkey = None;
                                let _ = self.hotkey.set(None);
                                changed = true;
                            }

                            let btn_label = if self.recording_hotkey {
                                "Press key…".to_string()
                            } else {
                                self.config
                                    .mute_hotkey
                                    .clone()
                                    .unwrap_or_else(|| "Set keybind".to_string())
                            };
                            let btn_fill = if self.recording_hotkey {
                                ACCENT
                            } else {
                                BG_CONTROL
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(btn_label).size(11.5).color(Color32::WHITE),
                                    )
                                    .fill(btn_fill)
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(Vec2::new(112.0, 26.0)),
                                )
                                .clicked()
                            {
                                self.recording_hotkey = !self.recording_hotkey;
                            }
                        });
                    });
                    if let Some(ref err) = self.hotkey.last_error {
                        ui.add_space(3.0);
                        ui.label(RichText::new(err).size(10.5).color(ACCENT_RED));
                    } else {
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Works globally & with Stream Deck")
                                .size(10.5)
                                .color(TEXT_MUTED),
                        );
                    }
                });
            }
            EditorTab::Stage => {
                section_header(ui, "CANVAS");
                card_frame().show(ui, |ui| {
                    ui.label(RichText::new("Frame").size(11.5).color(TEXT_MUTED));
                    ui.add_space(3.0);
                    let old_mask = self.config.mask_mode;
                    ui.horizontal(|ui| {
                        for mode in [MaskMode::None, MaskMode::Rounded, MaskMode::Circle] {
                            if seg_pill(ui, mode.label(), self.config.mask_mode == mode) {
                                self.config.mask_mode = mode;
                                changed = true;
                            }
                        }
                    });
                    if self.config.mask_mode != old_mask
                        || self.applied_mask != self.config.mask_mode
                    {
                        self.rebuild_all_masks();
                        self.ensure_all_textures(ctx);
                    }

                    ui.add_space(8.0);
                    ui.label(RichText::new("Background").size(11.5).color(TEXT_MUTED));
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        for mode in [
                            BgMode::Dark,
                            BgMode::Transparent,
                            BgMode::GreenScreen,
                            BgMode::BlueScreen,
                            BgMode::MagentaScreen,
                            BgMode::Custom,
                        ] {
                            if seg_pill(ui, mode.label(), self.config.bg_mode == mode) {
                                self.config.bg_mode = mode;
                                changed = true;
                            }
                        }
                    });
                    if self.config.bg_mode == BgMode::Custom {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Pick color").size(12.0).color(TEXT_MUTED));
                            changed |= ui
                                .color_edit_button_srgb(&mut self.config.custom_bg_color)
                                .changed();
                        });
                    }
                });

                ui.add_space(10.0);
                section_header(ui, "EFFECTS");
                card_frame().show(ui, |ui| {
                    changed |= toggle_row(ui, "Dim when quiet", &mut self.config.dim_enabled);
                    if self.config.dim_enabled {
                        ui.add_space(2.0);
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut self.config.dim_inactive, 0.15..=1.0)
                                    .text("Brightness")
                                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                            )
                            .changed();
                    }

                    ui.add_space(4.0);
                    let mut bounce_on = self.config.bounce_height > 0.0;
                    if toggle_row(ui, "Bounce on speak", &mut bounce_on) {
                        self.config.bounce_height = if bounce_on { 22.0 } else { 0.0 };
                        changed = true;
                    }
                    if bounce_on {
                        ui.add_space(2.0);
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut self.config.bounce_height, 4.0..=60.0)
                                    .text("Height")
                                    .suffix(" px"),
                            )
                            .changed();
                        changed |=
                            toggle_row(ui, "Continuous bob", &mut self.config.speaking_bounce);
                    }

                    ui.add_space(4.0);
                    changed |= toggle_row(ui, "Speaking ring", &mut self.config.show_ring);
                    if self.config.show_ring {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Color").size(12.0).color(TEXT_MUTED));
                            changed |= ui
                                .color_edit_button_srgb(&mut self.config.ring_color)
                                .changed();
                            changed |= ui
                                .add(
                                    egui::Slider::new(&mut self.config.ring_width, 2.0..=16.0)
                                        .suffix(" px"),
                                )
                                .changed();
                        });
                    }

                    ui.add_space(4.0);
                    if toggle_row(ui, "Auto blink", &mut self.config.blink_enabled) {
                        self.gc_unused_assets();
                        if self.config.blink_enabled {
                            if self.idle_blink.is_none()
                                && self
                                    .assets
                                    .get(&self.idle.asset_key)
                                    .is_some_and(|a| !a.is_custom)
                            {
                                Self::ensure_builtin(&mut self.assets, false, true);
                            }
                            if self.speaking_blink.is_none()
                                && self
                                    .assets
                                    .get(&self.speaking.asset_key)
                                    .is_some_and(|a| !a.is_custom)
                            {
                                Self::ensure_builtin(&mut self.assets, true, true);
                            }
                            self.ensure_all_textures(ctx);
                        }
                        changed = true;
                    }
                });

                ui.add_space(10.0);
                section_header(ui, "SIZE & POSITION");
                card_frame().show(ui, |ui| {
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.config.speaking_scale, 1.0..=1.30)
                                .text("Talk zoom")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        )
                        .changed();
                    ui.add_space(2.0);
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut self.config.avatar_scale, 0.4..=1.8)
                                .text("Scale")
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        )
                        .changed();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        changed |= ui
                            .add(egui::DragValue::new(&mut self.config.offset_x).prefix("X "))
                            .changed();
                        changed |= ui
                            .add(egui::DragValue::new(&mut self.config.offset_y).prefix("Y "))
                            .changed();
                        if ui.small_button("Center").clicked() {
                            self.config.offset_x = 0.0;
                            self.config.offset_y = 0.0;
                            changed = true;
                        }
                    });
                    ui.add_space(4.0);
                    changed |= toggle_row(ui, "Flip horizontal", &mut self.config.flip_x);
                });
            }
            EditorTab::App => {
                section_header(ui, "WINDOW & SYSTEM");
                card_frame().show(ui, |ui| {
                    changed |= toggle_row(
                        ui,
                        "Close to system tray",
                        &mut self.config.close_to_tray,
                    );
                    ui.add_space(4.0);
                    if toggle_row(ui, "Always on top", &mut self.config.always_on_top) {
                        let level = if self.config.always_on_top {
                            egui::WindowLevel::AlwaysOnTop
                        } else {
                            egui::WindowLevel::Normal
                        };
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                        changed = true;
                    }
                    ui.add_space(4.0);
                    let mut desired_igpu = self.config.prefer_igpu;
                    if toggle_row(ui, "Prefer iGPU (restart)", &mut desired_igpu) {
                        self.pending_prefer_igpu = Some(desired_igpu);
                    }
                });

                ui.add_space(10.0);
                section_header(ui, &format!("UPDATES  ·  v{}", updater::CURRENT_VERSION));
                card_frame().show(ui, |ui| {
                    let mut beta_enabled = self.config.update_channel == UpdateChannel::Beta;
                    if toggle_row(ui, "Beta updates", &mut beta_enabled) {
                        self.config.update_channel = if beta_enabled {
                            UpdateChannel::Beta
                        } else {
                            UpdateChannel::Stable
                        };
                        changed = true;
                    }
                    ui.add_space(4.0);
                    changed |= toggle_row(
                        ui,
                        "Auto-check on startup",
                        &mut self.config.auto_check_updates,
                    );
                    ui.add_space(8.0);

                    let busy = matches!(
                        self.update_state,
                        UpdateState::Checking
                            | UpdateState::Downloading(_)
                            | UpdateState::Applying(_)
                    );
                    ui.horizontal(|ui| {
                        let check_label = match self.update_state {
                            UpdateState::Checking => "Checking…",
                            UpdateState::Downloading(_) => "Downloading…",
                            UpdateState::Applying(_) => "Installing…",
                            _ => "Check for Updates",
                        };
                        if ui
                            .add_enabled(
                                !busy,
                                egui::Button::new(
                                    RichText::new(check_label).size(11.5).color(TEXT_PRIMARY),
                                )
                                .fill(BG_CONTROL)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(136.0, 28.0)),
                            )
                            .clicked()
                        {
                            self.start_update_check(self.config.update_channel, true);
                        }

                        match &self.update_state {
                            UpdateState::UpToDate => {
                                ui.label(
                                    RichText::new("Up to date").size(11.0).color(ACCENT_GREEN),
                                );
                            }
                            UpdateState::Available(info) => {
                                ui.label(
                                    RichText::new(format!("v{} available", info.version))
                                        .size(11.0)
                                        .color(ACCENT_AMBER),
                                );
                            }
                            UpdateState::Error(err) => {
                                ui.label(
                                    RichText::new("Check failed").size(11.0).color(ACCENT_RED),
                                )
                                .on_hover_text(err);
                            }
                            _ => {}
                        }
                    });
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let half_w = ((ui.available_width() - 8.0) / 2.0).max(80.0);
                    let guide_btn = egui::Button::new(
                        RichText::new("Guide").size(12.0).color(TEXT_PRIMARY),
                    )
                    .fill(BG_CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(CornerRadius::same(9))
                    .min_size(Vec2::new(half_w, 30.0));
                    if ui.add(guide_btn).clicked() {
                        self.onboarding_step = 0;
                        self.show_onboarding = true;
                    }

                    let reset_btn =
                        egui::Button::new(RichText::new("Reset").size(12.0).color(TEXT_MUTED))
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(9))
                            .min_size(Vec2::new(ui.available_width(), 30.0));
                    if ui.add(reset_btn).clicked() {
                        self.config = AppConfig::default();
                        self.config.onboarding_done = true;
                        self.pending_prefer_igpu = None;
                        self.audio.set_muted(false);
                        self.audio.start_device(None);
                        if let Some(ref tray) = self.tray {
                            tray.set_muted_label(false);
                        }
                        self.reset_slot(ctx, AvatarSlot::Idle);
                        self.reset_slot(ctx, AvatarSlot::Speaking);
                        self.reset_slot(ctx, AvatarSlot::IdleBlink);
                        self.reset_slot(ctx, AvatarSlot::SpeakingBlink);
                        self.reset_slot(ctx, AvatarSlot::Muted);
                        let _ = self.hotkey.set(None);
                        self.rebuild_all_masks();
                        self.ensure_all_textures(ctx);
                        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(
                            egui::WindowLevel::Normal,
                        ));
                        changed = true;
                        self.toast("Reset all settings");
                    }
                });
            }
        }

        ui.add_space(6.0);

        if changed {
            self.mark_dirty();
        }
    }

    fn draw_slot_card(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        slot: AvatarSlot,
        is_dragging: bool,
    ) {
        let (tex_id, name, is_custom, is_gif) = match slot {
            AvatarSlot::Idle => {
                let a = self.assets.get(&self.idle.asset_key);
                (
                    self.idle.preview_tex(&self.assets).map(|t| t.id()),
                    a.map(|a| a.display_name.clone()).unwrap_or_default(),
                    a.is_some_and(|a| a.is_custom),
                    a.is_some_and(|a| a.is_animated()),
                )
            }
            AvatarSlot::Speaking => {
                let a = self.assets.get(&self.speaking.asset_key);
                (
                    self.speaking.preview_tex(&self.assets).map(|t| t.id()),
                    a.map(|a| a.display_name.clone()).unwrap_or_default(),
                    a.is_some_and(|a| a.is_custom),
                    a.is_some_and(|a| a.is_animated()),
                )
            }
            AvatarSlot::IdleBlink => match self.idle_blink {
                Some(ref s) => {
                    let a = self.assets.get(&s.asset_key);
                    (
                        s.preview_tex(&self.assets).map(|t| t.id()),
                        a.map(|a| a.display_name.clone()).unwrap_or_default(),
                        true,
                        a.is_some_and(|a| a.is_animated()),
                    )
                }
                None => (None, "Optional".to_string(), false, false),
            },
            AvatarSlot::SpeakingBlink => match self.speaking_blink {
                Some(ref s) => {
                    let a = self.assets.get(&s.asset_key);
                    (
                        s.preview_tex(&self.assets).map(|t| t.id()),
                        a.map(|a| a.display_name.clone()).unwrap_or_default(),
                        true,
                        a.is_some_and(|a| a.is_animated()),
                    )
                }
                None => (None, "Optional".to_string(), false, false),
            },
            AvatarSlot::Muted => match self.muted_slot {
                Some(ref s) => {
                    let a = self.assets.get(&s.asset_key);
                    (
                        s.preview_tex(&self.assets).map(|t| t.id()),
                        a.map(|a| a.display_name.clone()).unwrap_or_default(),
                        true,
                        a.is_some_and(|a| a.is_animated()),
                    )
                }
                None => (None, "Optional".to_string(), false, false),
            },
        };

        let border = if is_dragging { ACCENT } else { BORDER_SUBTLE };
        let frame_resp = egui::Frame::new()
            .fill(BG_CARD)
            .stroke(Stroke::new(1.0_f32, border))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (thumb_rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                    ui.painter()
                        .rect_filled(thumb_rect, CornerRadius::same(10), BG_STAGE);
                    if let Some(id) = tex_id {
                        ui.painter().image(
                            id,
                            thumb_rect.shrink(2.0),
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        ui.painter().text(
                            thumb_rect.center(),
                            Align2::CENTER_CENTER,
                            "—",
                            FontId::proportional(14.0),
                            TEXT_MUTED,
                        );
                    }

                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(slot.title())
                                    .size(13.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            if is_gif {
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(108, 123, 255, 50))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(egui::Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("GIF")
                                                .size(9.5)
                                                .strong()
                                                .color(ACCENT),
                                        );
                                    });
                            }
                        });
                        ui.label(
                            RichText::new(truncate_name(&name, 26))
                                .size(11.0)
                                .color(if is_custom { ACCENT_GREEN } else { TEXT_MUTED }),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if is_custom
                            && ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("✕").size(11.0).color(TEXT_MUTED),
                                    )
                                    .fill(BG_CONTROL)
                                    .corner_radius(CornerRadius::same(7))
                                    .min_size(Vec2::splat(24.0)),
                                )
                                .on_hover_text("Reset slot")
                                .clicked()
                        {
                            self.reset_slot(ctx, slot);
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Choose").size(11.5).color(TEXT_PRIMARY),
                                )
                                .fill(BG_CONTROL)
                                .corner_radius(CornerRadius::same(8))
                                .min_size(Vec2::new(58.0, 26.0)),
                            )
                            .clicked()
                        {
                            self.pick_image_for_slot(ctx, slot);
                        }
                    });
                });
            });

        if frame_resp.response.hovered() {
            self.hovered_drop_slot = Some(slot);
        }
        ui.add_space(6.0);
    }
}

impl eframe::App for PngTuberApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if self.config.bg_mode == BgMode::Transparent && self.hide_ui {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [0.051, 0.059, 0.078, 1.0]
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Global mute / unmute hotkey (works even when unfocused, in OBS mode, or in tray)
        if self.hotkey.take_triggered() {
            self.config.muted = !self.config.muted;
            self.audio.set_muted(self.config.muted);
            if let Some(ref tray) = self.tray {
                tray.set_muted_label(self.config.muted);
            }
            self.mark_dirty();
        }

        // Capture a new mute hotkey when recording
        if self.recording_hotkey {
            if let Some(captured) = capture_hotkey_input(ctx) {
                self.recording_hotkey = false;
                match captured {
                    Some(spec) => {
                        match self.hotkey.set(Some(&spec)) {
                            Ok(()) => {
                                self.config.mute_hotkey = Some(spec.clone());
                                self.mark_dirty();
                                self.toast(format!("Mute hotkey: {spec}"));
                            }
                            Err(err) => self.toast(err),
                        }
                    }
                    None => {}
                }
            }
        }

        // Check if tray Quit was requested from the menu callback
        let tray_quit = self.tray.as_ref().is_some_and(|t| t.quit_requested());
        if tray_quit {
            self.allow_quit = true;
            let _ = self.config.save();
            if let Some(mut tray) = self.tray.take() {
                tray.remove();
            }
            std::process::exit(0);
        }

        // Handle system tray menu & click actions
        let tray_actions = self
            .tray
            .as_ref()
            .map(|t| t.poll_events())
            .unwrap_or_default();
        for action in tray_actions {
            match action {
                TrayAction::Show => {
                    self.hidden_to_tray = false;
                    crate::tray::show_app_window();
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayAction::ToggleMute => {
                    self.config.muted = !self.config.muted;
                    self.audio.set_muted(self.config.muted);
                    if let Some(ref tray) = self.tray {
                        tray.set_muted_label(self.config.muted);
                    }
                    self.mark_dirty();
                }
                TrayAction::ToggleObs => {
                    self.hidden_to_tray = false;
                    self.hide_ui = !self.hide_ui;
                    crate::tray::show_app_window();
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayAction::Quit => {
                    self.allow_quit = true;
                    let _ = self.config.save();
                    if let Some(mut tray) = self.tray.take() {
                        tray.remove();
                    }
                    std::process::exit(0);
                }
            }
        }

        // Intercept window close -> hide to system tray when enabled (using Win32 ShowWindow
        // so winit keeps pumping tray/menu messages).
        if self.config.close_to_tray
            && self.tray.is_some()
            && !self.allow_quit
            && ctx.input(|i| i.viewport().close_requested())
        {
            let _ = self.config.save();
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            crate::tray::hide_app_window();
            self.hidden_to_tray = true;
        }

        // Keep hidden_to_tray synced if another launch restored our window via ShowWindow.
        if self.hidden_to_tray && crate::tray::is_app_window_visible() {
            self.hidden_to_tray = false;
        }

        // When hidden in tray, avoid busy rendering while staying responsive to tray events.
        if self.hidden_to_tray {
            self.poll_update_events();
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }

        let toggle_obs = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Tab));
        if toggle_obs {
            self.hide_ui = !self.hide_ui;
        } else if self.hide_ui && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.hide_ui = false;
        }

        let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.05);
        self.poll_update_events();
        self.ensure_all_textures(ctx);
        self.update_simulation(dt);

        if !self.hide_ui {
            egui::SidePanel::right("editor_panel")
                .exact_width(344.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(BG_PANEL)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .inner_margin(14.0),
                )
                .show(ctx, |ui| {
                    self.draw_editor_panel(ctx, ui);
                });
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                self.draw_stage(ui);
            });

        self.handle_dropped_files(ctx);
        if self.show_onboarding && !self.hide_ui {
            self.draw_onboarding_overlay(ctx);
        } else if self.pending_prefer_igpu.is_some() && !self.hide_ui {
            self.draw_restart_popup(ctx);
        }
        let active_is_gif = if self.is_speaking {
            self.assets
                .get(&self.speaking.asset_key)
                .is_some_and(|a| a.is_animated())
        } else {
            self.assets
                .get(&self.idle.asset_key)
                .is_some_and(|a| a.is_animated())
        };
        let needs_fast_tick =
            self.is_speaking || self.bounce_offset.abs() > 0.1 || self.is_blinking || active_is_gif;
        let repaint_ms = if needs_fast_tick { 16 } else { 33 };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let _ = self.config.save();
        drop(self.tray.take());
    }
}

// ── Modern UI helpers ──────────────────────────────────────────────────────

fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(12.0)
}

fn section_header(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(10.5).strong().color(TEXT_MUTED));
    ui.add_space(4.0);
}

fn seg_pill(ui: &mut egui::Ui, label: &str, selected: bool) -> bool {
    let btn = egui::Button::new(
        RichText::new(label).size(11.5).color(if selected {
            Color32::WHITE
        } else {
            TEXT_MUTED
        }),
    )
    .fill(if selected { ACCENT } else { BG_CONTROL })
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 26.0));
    ui.add(btn).clicked()
}

fn toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.5).color(TEXT_PRIMARY));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let desired = Vec2::new(36.0, 20.0);
            let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
            if resp.clicked() {
                *value = !*value;
                changed = true;
            }
            let how_on = ui.ctx().animate_bool_responsive(resp.id, *value);
            let track_col = Color32::from_rgb(
                lerp_u8(BG_CONTROL.r(), ACCENT.r(), how_on),
                lerp_u8(BG_CONTROL.g(), ACCENT.g(), how_on),
                lerp_u8(BG_CONTROL.b(), ACCENT.b(), how_on),
            );
            ui.painter()
                .rect_filled(rect, CornerRadius::same(10), track_col);
            let cx = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), how_on);
            ui.painter()
                .circle_filled(Pos2::new(cx, rect.center().y), 7.0, Color32::WHITE);
        });
    });
    changed
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t).round() as u8
}

fn truncate_name(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_PANEL;
    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(52, 58, 78);
    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.selection.bg_fill = ACCENT;
    visuals.extreme_bg_color = Color32::from_rgb(16, 18, 25);
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(28, 32, 44);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: false,
        bar_width: 6.0,
        handle_min_length: 28.0,
        bar_inner_margin: 6.0,
        bar_outer_margin: 2.0,
        ..egui::style::ScrollStyle::solid()
    };
    ctx.set_style(style);
}

fn draw_mute_badge(painter: &egui::Painter, center: Pos2, radius: f32) {
    // Clean transparent-background coral-red mic with diagonal slash (bottom-left -> top-right)
    let red = Color32::from_rgb(242, 63, 67);
    let stroke_w = (radius * 0.165).clamp(2.8, 7.0);

    // Microphone capsule (top rounded body)
    let cap_w = radius * 0.54;
    let cap_h = radius * 0.86;
    let cap_rect = Rect::from_center_size(
        Pos2::new(center.x, center.y - radius * 0.18),
        Vec2::new(cap_w, cap_h),
    );
    painter.rect_filled(cap_rect, CornerRadius::same((cap_w * 0.5) as u8), red);

    // Stand U-arc
    let arc_y = center.y - radius * 0.04;
    let arc_r = radius * 0.50;
    let mut pts = Vec::with_capacity(17);
    for i in 0..=16 {
        let a = std::f32::consts::PI * (i as f32 / 16.0);
        pts.push(Pos2::new(
            center.x + a.cos() * arc_r,
            arc_y + a.sin() * arc_r * 0.92,
        ));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(stroke_w * 0.92, red)));

    // Stem + flat horizontal base
    let stem_top = arc_y + arc_r * 0.92;
    let stem_bot = center.y + radius * 0.72;
    painter.line_segment(
        [Pos2::new(center.x, stem_top), Pos2::new(center.x, stem_bot)],
        Stroke::new(stroke_w * 0.95, red),
    );
    painter.line_segment(
        [
            Pos2::new(center.x - radius * 0.34, stem_bot),
            Pos2::new(center.x + radius * 0.34, stem_bot),
        ],
        Stroke::new(stroke_w * 0.95, red),
    );

    // Cutout gap along slash so the slash visibly separates the mic parts
    let p_bl = Pos2::new(center.x - radius * 0.74, center.y + radius * 0.68);
    let p_tr = Pos2::new(center.x + radius * 0.74, center.y - radius * 0.68);
    painter.line_segment([p_bl, p_tr], Stroke::new(stroke_w * 1.9, Color32::TRANSPARENT));

    // Bold diagonal red slash (bottom-left to top-right) with rounded caps
    painter.line_segment([p_bl, p_tr], Stroke::new(stroke_w * 0.98, red));
    painter.circle_filled(p_bl, stroke_w * 0.49, red);
    painter.circle_filled(p_tr, stroke_w * 0.49, red);
}

fn capture_hotkey_input(ctx: &egui::Context) -> Option<Option<String>> {
    // Check numpad keys directly via Win32 so Numpad+ / Numpad- / etc. always capture accurately.
    if let Some(numpad_spec) = crate::hotkey::poll_recording_numpad_key() {
        return Some(Some(numpad_spec));
    }

    ctx.input(|i| {
        if i.key_pressed(Key::Escape) {
            return Some(None);
        }
        let mods = i.modifiers;
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } = ev
            {
                let key_name = match key {
                    Key::A => "A",
                    Key::B => "B",
                    Key::C => "C",
                    Key::D => "D",
                    Key::E => "E",
                    Key::F => "F",
                    Key::G => "G",
                    Key::H => "H",
                    Key::I => "I",
                    Key::J => "J",
                    Key::K => "K",
                    Key::L => "L",
                    Key::M => "M",
                    Key::N => "N",
                    Key::O => "O",
                    Key::P => "P",
                    Key::Q => "Q",
                    Key::R => "R",
                    Key::S => "S",
                    Key::T => "T",
                    Key::U => "U",
                    Key::V => "V",
                    Key::W => "W",
                    Key::X => "X",
                    Key::Y => "Y",
                    Key::Z => "Z",
                    Key::Num0 => "0",
                    Key::Num1 => "1",
                    Key::Num2 => "2",
                    Key::Num3 => "3",
                    Key::Num4 => "4",
                    Key::Num5 => "5",
                    Key::Num6 => "6",
                    Key::Num7 => "7",
                    Key::Num8 => "8",
                    Key::Num9 => "9",
                    Key::F1 => "F1",
                    Key::F2 => "F2",
                    Key::F3 => "F3",
                    Key::F4 => "F4",
                    Key::F5 => "F5",
                    Key::F6 => "F6",
                    Key::F7 => "F7",
                    Key::F8 => "F8",
                    Key::F9 => "F9",
                    Key::F10 => "F10",
                    Key::F11 => "F11",
                    Key::F12 => "F12",
                    Key::Space => "Space",
                    Key::Insert => "Insert",
                    Key::Delete => "Delete",
                    Key::Home => "Home",
                    Key::End => "End",
                    Key::PageUp => "PageUp",
                    Key::PageDown => "PageDown",
                    Key::Plus => "Plus",
                    Key::Minus => "Minus",
                    Key::Comma => "Comma",
                    Key::Period => "Period",
                    Key::Slash => "Slash",
                    Key::Semicolon => "Semicolon",
                    Key::Quote => "Quote",
                    Key::Backtick => "Backtick",
                    Key::Backslash => "Backslash",
                    Key::OpenBracket => "LBracket",
                    Key::CloseBracket => "RBracket",
                    Key::Equals => "Equals",
                    _ => continue,
                };

                let mut parts = Vec::new();
                if mods.ctrl {
                    parts.push("Ctrl");
                }
                if mods.alt {
                    parts.push("Alt");
                }
                if mods.shift {
                    parts.push("Shift");
                }
                parts.push(key_name);
                return Some(Some(parts.join("+")));
            }
        }
        None
    })
}

fn draw_checkerboard(painter: &egui::Painter, rect: Rect, tile: f32) {
    let c1 = Color32::from_rgb(24, 27, 36);
    let c2 = Color32::from_rgb(33, 37, 49);
    let cols = (rect.width() / tile).ceil() as i32;
    let rows = (rect.height() / tile).ceil() as i32;
    for r in 0..rows {
        for c in 0..cols {
            let x = rect.left() + c as f32 * tile;
            let y = rect.top() + r as f32 * tile;
            let tr = Rect::from_min_size(Pos2::new(x, y), Vec2::splat(tile));
            let col = if (r + c) % 2 == 0 { c1 } else { c2 };
            painter.rect_filled(tr, 0.0, col);
        }
    }
}

fn file_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn downscale_color_image(src: &ColorImage, max_side: usize) -> ColorImage {
    let w = src.size[0];
    let h = src.size[1];
    if w <= max_side && h <= max_side {
        return src.clone();
    }
    let scale = (max_side as f32 / w as f32).min(max_side as f32 / h as f32);
    let nw = ((w as f32 * scale).round() as usize).max(1);
    let nh = ((h as f32 * scale).round() as usize).max(1);
    let mut pixels = vec![Color32::TRANSPARENT; nw * nh];
    for y in 0..nh {
        let sy = (y * h) / nh;
        for x in 0..nw {
            let sx = (x * w) / nw;
            pixels[y * nw + x] = src.pixels[sy * w + sx];
        }
    }
    ColorImage {
        size: [nw, nh],
        pixels,
    }
}

fn apply_mask(src: &ColorImage, mask: MaskMode) -> ColorImage {
    if mask == MaskMode::None {
        return src.clone();
    }

    let w = src.size[0];
    let h = src.size[1];
    let side = w.min(h);
    let x_off = (w - side) / 2;
    let y_off = (h - side) / 2;

    let half = side as f32 * 0.5;
    let corner_r = match mask {
        MaskMode::Circle => half,
        MaskMode::Rounded => side as f32 * 0.16,
        MaskMode::None => 0.0,
    };

    let mut out = vec![Color32::TRANSPARENT; side * side];
    for y in 0..side {
        for x in 0..side {
            let px = (x as f32 + 0.5) - half;
            let py = (y as f32 + 0.5) - half;

            let qx = px.abs() - half + corner_r;
            let qy = py.abs() - half + corner_r;
            let ox = qx.max(0.0);
            let oy = qy.max(0.0);
            let dist = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - corner_r;

            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }

            let src_pixel = src.pixels[(y + y_off) * w + (x + x_off)];
            let a = (src_pixel.a() as f32 * cov).round() as u8;
            out[y * side + x] = Color32::from_rgba_premultiplied(
                (src_pixel.r() as f32 * cov).round() as u8,
                (src_pixel.g() as f32 * cov).round() as u8,
                (src_pixel.b() as f32 * cov).round() as u8,
                a,
            );
        }
    }

    ColorImage {
        size: [side, side],
        pixels: out,
    }
}
