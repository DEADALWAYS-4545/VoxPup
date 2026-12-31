#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    const HOTKEY_ID_MUTE: i32 = 1;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_QUIT: u32 = 0x0012;

    const MOD_ALT: u32 = 0x0001;
    const MOD_CONTROL: u32 = 0x0002;
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_WIN: u32 = 0x0008;
    const MOD_NOREPEAT: u32 = 0x4000;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        fn GetMessageW(msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
        fn PostThreadMessageW(thread_id: u32, msg: u32, wparam: usize, lparam: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ParsedHotkey {
        modifiers: u32,
        vk: u32,
    }

    fn parse_hotkey(spec: &str) -> Option<ParsedHotkey> {
        let mut modifiers = MOD_NOREPEAT;
        let mut vk: Option<u32> = None;

        for raw in spec.split('+') {
            let part = raw.trim();
            if part.is_empty() {
                continue;
            }
            let upper = part.to_ascii_uppercase();
            match upper.as_str() {
                "CTRL" | "CONTROL" => modifiers |= MOD_CONTROL,
                "ALT" => modifiers |= MOD_ALT,
                "SHIFT" => modifiers |= MOD_SHIFT,
                "WIN" | "SUPER" | "META" => modifiers |= MOD_WIN,
                _ => {
                    vk = Some(parse_vk(&upper)?);
                }
            }
        }

        Some(ParsedHotkey {
            modifiers,
            vk: vk?,
        })
    }

    fn parse_vk(upper: &str) -> Option<u32> {
        if upper.len() == 1 {
            let b = upper.as_bytes()[0];
            if b.is_ascii_alphabetic() || b.is_ascii_digit() {
                return Some(b as u32);
            }
        }
        if let Some(num_str) = upper.strip_prefix('F') {
            if let Ok(n) = num_str.parse::<u32>() {
                if (1..=24).contains(&n) {
                    return Some(0x70 + (n - 1));
                }
            }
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
            _ => None,
        }
    }

    pub struct GlobalHotkey {
        triggered: Arc<AtomicBool>,
        current: Mutex<Option<String>>,
        thread_id: Arc<AtomicU32>,
        thread: Option<JoinHandle<()>>,
        ctx: egui::Context,
        pub last_error: Option<String>,
    }

    impl GlobalHotkey {
        pub fn new(initial: Option<&str>, ctx: egui::Context) -> Self {
            let mut hk = Self {
                triggered: Arc::new(AtomicBool::new(false)),
                current: Mutex::new(None),
                thread_id: Arc::new(AtomicU32::new(0)),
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
            if let Ok(mut c) = self.current.lock() {
                *c = None;
            }

            let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
                return Ok(());
            };
            let parsed = parse_hotkey(raw)
                .ok_or_else(|| format!("Unsupported hotkey: {raw}"))?;

            let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
            let triggered = Arc::clone(&self.triggered);
            let tid_slot = Arc::clone(&self.thread_id);
            let ctx = self.ctx.clone();
            let raw_owned = raw.to_string();

            let handle = thread::spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                tid_slot.store(tid, Ordering::SeqCst);

                if RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID_MUTE, parsed.modifiers, parsed.vk)
                    == 0
                {
                    let _ = tx.send(Err(format!(
                        "Could not register {raw_owned} (already in use?)"
                    )));
                    tid_slot.store(0, Ordering::SeqCst);
                    return;
                }
                let _ = tx.send(Ok(()));

                let mut msg = Msg {
                    hwnd: std::ptr::null_mut(),
                    message: 0,
                    wparam: 0,
                    lparam: 0,
                    time: 0,
                    pt: Point { x: 0, y: 0 },
                };
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_HOTKEY && msg.wparam == HOTKEY_ID_MUTE as usize {
                        triggered.store(true, Ordering::SeqCst);
                        ctx.request_repaint();
                    } else if msg.message == WM_QUIT {
                        break;
                    }
                }

                UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID_MUTE);
                tid_slot.store(0, Ordering::SeqCst);
            });

            match rx.recv() {
                Ok(Ok(())) => {
                    self.thread = Some(handle);
                    if let Ok(mut c) = self.current.lock() {
                        *c = Some(raw.to_string());
                    }
                    Ok(())
                }
                Ok(Err(e)) => {
                    let _ = handle.join();
                    self.last_error = Some(e.clone());
                    Err(e)
                }
                Err(_) => {
                    let _ = handle.join();
                    let msg = "Hotkey listener failed to start".to_string();
                    self.last_error = Some(msg.clone());
                    Err(msg)
                }
            }
        }

        pub fn take_triggered(&self) -> bool {
            self.triggered.swap(false, Ordering::SeqCst)
        }

        fn stop_thread(&mut self) {
            let tid = self.thread_id.load(Ordering::SeqCst);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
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

pub use imp::GlobalHotkey;
