#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    const VK_CONTROL: i32 = 0x11;
    const VK_MENU: i32 = 0x12; // Alt
    const VK_SHIFT: i32 = 0x10;
    const VK_LWIN: i32 = 0x5B;
    const VK_RWIN: i32 = 0x5C;

    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ParsedHotkey {
        ctrl: bool,
        alt: bool,
        shift: bool,
        win: bool,
        vk: i32,
    }

    fn parse_hotkey(spec: &str) -> Option<ParsedHotkey> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut vk: Option<i32> = None;

        for raw in spec.split('+') {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            let upper = part.to_ascii_uppercase();
            match upper.as_str() {
                "CTRL" | "CONTROL" => ctrl = true,
                "ALT" => alt = true,
                "SHIFT" => shift = true,
                "WIN" | "SUPER" | "META" => win = true,
                _ => {
                    vk = Some(parse_vk(&upper)?);
                }
            }
        }

        Some(ParsedHotkey {
            ctrl,
            alt,
            shift,
            win,
            vk: vk?,
        })
    }

    /// Special helper so strings like "Ctrl+Numpad+" or "Numpad+" split safely without losing the trailing '+'.
    fn parse_hotkey_safe(spec: &str) -> Option<ParsedHotkey> {
        let trimmed = spec.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(prefix) = lower.strip_suffix("numpad+") {
            let mut parsed = ParsedHotkey {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
                vk: 0x6B, // VK_ADD
            };
            for tok in prefix.split('+') {
                match tok.trim() {
                    "ctrl" | "control" => parsed.ctrl = true,
                    "alt" => parsed.alt = true,
                    "shift" => parsed.shift = true,
                    "win" | "super" | "meta" => parsed.win = true,
                    "" => {}
                    _ => return None,
                }
            }
            return Some(parsed);
        }
        if let Some(prefix) = lower.strip_suffix("plus") {
            let mut parsed = ParsedHotkey {
                ctrl: false,
                alt: false,
                shift: false,
                win: false,
                vk: 0xBB, // VK_OEM_PLUS
            };
            for tok in prefix.split('+') {
                match tok.trim() {
                    "ctrl" | "control" => parsed.ctrl = true,
                    "alt" => parsed.alt = true,
                    "shift" => parsed.shift = true,
                    "win" | "super" | "meta" => parsed.win = true,
                    "" => {}
                    _ => return None,
                }
            }
            return Some(parsed);
        }
        parse_hotkey(trimmed)
    }

    fn parse_vk(upper: &str) -> Option<i32> {
        if upper.len() == 1 {
            let b = upper.as_bytes()[0];
            if b.is_ascii_alphabetic() || b.is_ascii_digit() {
                return Some(b as i32);
            }
        }
        if let Some(num_str) = upper.strip_prefix('F') {
            if let Ok(n) = num_str.parse::<i32>() {
                if (1..=24).contains(&n) {
                    return Some(0x70 + (n - 1));
                }
            }
        }
        if let Some(num_str) = upper.strip_prefix("NUMPAD") {
            if num_str.len() == 1 {
                let b = num_str.as_bytes()[0];
                if b.is_ascii_digit() {
                    return Some(0x60 + (b - b'0') as i32);
                }
            }
            return match num_str {
                "+" | "ADD" | "PLUS" => Some(0x6B),
                "-" | "SUB" | "SUBTRACT" | "MINUS" => Some(0x6D),
                "*" | "MUL" | "MULTIPLY" => Some(0x6A),
                "/" | "DIV" | "DIVIDE" => Some(0x6F),
                "." | "DEC" | "DECIMAL" => Some(0x6E),
                _ => None,
            };
        }
        match upper {
            "SPACE" => Some(0x20),
            "INSERT" | "INS" => Some(0x2D),
            "DELETE" | "DEL" => Some(0x2E),
            "HOME" => Some(0x24),
            "END" => Some(0x23),
            "PAGEUP" | "PGUP" => Some(0x21),
            "PAGEDOWN" | "PGDN" => Some(0x22),
            "PAUSE" => Some(0x13),
            "SCROLLLOCK" => Some(0x91),
            "MINUS" | "-" => Some(0xBD),
            "EQUALS" | "=" => Some(0xBB),
            "COMMA" | "," => Some(0xBC),
            "PERIOD" | "." => Some(0xBE),
            "SLASH" | "/" => Some(0xBF),
            "SEMICOLON" | ";" => Some(0xBA),
            "QUOTE" | "'" => Some(0xDE),
            "BACKTICK" | "`" => Some(0xC0),
            "BACKSLASH" | "\\" => Some(0xDC),
            "LBRACKET" | "[" => Some(0xDB),
            "RBRACKET" | "]" => Some(0xDD),
            "ADD" => Some(0x6B),
            "SUBTRACT" => Some(0x6D),
            "MULTIPLY" => Some(0x6A),
            "DIVIDE" => Some(0x6F),
            "DECIMAL" => Some(0x6E),
            _ => None,
        }
    }

    fn key_down(vk: i32) -> bool {
        unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
    }

    /// Passive detector for numpad keys during hotkey recording so Numpad+ can be captured directly.
    pub fn poll_recording_numpad_key() -> Option<String> {
        let numpad = [
            (0x6B, "Numpad+"),
            (0x6D, "Numpad-"),
            (0x6A, "Numpad*"),
            (0x6F, "Numpad/"),
            (0x6E, "Numpad."),
            (0x60, "Numpad0"),
            (0x61, "Numpad1"),
            (0x62, "Numpad2"),
            (0x63, "Numpad3"),
            (0x64, "Numpad4"),
            (0x65, "Numpad5"),
            (0x66, "Numpad6"),
            (0x67, "Numpad7"),
            (0x68, "Numpad8"),
            (0x69, "Numpad9"),
        ];
        let mut mods = Vec::new();
        if key_down(VK_CONTROL) {
            mods.push("Ctrl");
        }
        if key_down(VK_MENU) {
            mods.push("Alt");
        }
        if key_down(VK_SHIFT) {
            mods.push("Shift");
        }
        for (vk, name) in numpad {
            if key_down(vk) {
                if mods.is_empty() {
                    return Some(name.to_string());
                } else {
                    return Some(format!("{}+{name}", mods.join("+")));
                }
            }
        }
        None
    }

    /// Passive global hotkey listener using GetAsyncKeyState so keys are NEVER blocked
    /// and can be shared in parallel with Discord, OBS, and Stream Deck.
    pub struct GlobalHotkey {
        triggered: Arc<AtomicBool>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
        ctx: egui::Context,
        pub last_error: Option<String>,
    }

    impl GlobalHotkey {
        pub fn new(initial: Option<&str>, ctx: egui::Context) -> Self {
            let mut hk = Self {
                triggered: Arc::new(AtomicBool::new(false)),
                stop: Arc::new(AtomicBool::new(false)),
                thread: None,
                ctx,
                last_error: None,
            };
            if let Some(spec) = initial {
                let _ = hk.set(Some(spec));
            }
            hk
        }

        pub fn set(&mut self, spec: Option<&str>) -> Result<(), String> {
            self.stop_thread();
            self.last_error = None;

            let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(());
            };
            let Some(parsed) = parse_hotkey_safe(raw) else {
                let msg = format!("Unsupported hotkey: {raw}");
                self.last_error = Some(msg.clone());
                return Err(msg);
            };

            let triggered = Arc::clone(&self.triggered);
            let stop = Arc::new(AtomicBool::new(false));
            self.stop = Arc::clone(&stop);
            let ctx = self.ctx.clone();

            self.thread = Some(thread::spawn(move || {
                // Avoid firing immediately if the key is still held right after recording.
                let mut was_down = true;
                while !stop.load(Ordering::Relaxed) {
                    let main_down = key_down(parsed.vk);
                    let mods_ok = (!parsed.ctrl || key_down(VK_CONTROL))
                        && (!parsed.alt || key_down(VK_MENU))
                        && (!parsed.shift || key_down(VK_SHIFT))
                        && (!parsed.win || key_down(VK_LWIN) || key_down(VK_RWIN));

                    let is_down = main_down && mods_ok;
                    if is_down && !was_down {
                        triggered.store(true, Ordering::SeqCst);
                        ctx.request_repaint();
                    }
                    was_down = is_down;
                    thread::sleep(Duration::from_millis(25));
                }
            }));

            Ok(())
        }

        pub fn take_triggered(&self) -> bool {
            self.triggered.swap(false, Ordering::SeqCst)
        }

        fn stop_thread(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }

    impl Drop for GlobalHotkey {
        fn drop(&mut self) {
            self.stop_thread();
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn poll_recording_numpad_key() -> Option<String> {
        None
    }
    pub struct GlobalHotkey {
        pub last_error: Option<String>,
    }
    impl GlobalHotkey {
        pub fn new(_initial: Option<&str>, _ctx: egui::Context) -> Self {
            Self { last_error: None }
        }
        pub fn set(&mut self, _spec: Option<&str>) -> Result<(), String> {
            Ok(())
        }
        pub fn take_triggered(&self) -> bool {
            false
        }
    }
}

pub use imp::{poll_recording_numpad_key, GlobalHotkey};
