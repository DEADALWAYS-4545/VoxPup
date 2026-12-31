use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

pub struct AudioCapture {
    level: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    stream: Option<Stream>,
    pub current_device: Option<String>,
    pub available_devices: Vec<String>,
    pub status_error: Option<String>,
}

impl AudioCapture {
    pub fn new(preferred_device: Option<&str>, muted: bool) -> Self {
        let mut capture = Self {
            level: Arc::new(AtomicU32::new(0.0_f32.to_bits())),
            muted: Arc::new(AtomicBool::new(muted)),
            stream: None,
            current_device: None,
            available_devices: Vec::new(),
            status_error: None,
        };
        capture.refresh_devices();
        capture.start_device(preferred_device);
        capture
    }

    pub fn refresh_devices(&mut self) {
        let host = cpal::default_host();
        self.available_devices = host
            .input_devices()
            .map(|devices| {
                devices
                    .filter_map(|d| d.name().ok())
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
        if muted {
            self.level.store(0.0_f32.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn raw_level(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) {
            return 0.0;
        }
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn start_device(&mut self, preferred_name: Option<&str>) {
        // Drop previous stream cleanly before opening a new one.
        self.stream = None;
        self.status_error = None;
        self.level.store(0.0_f32.to_bits(), Ordering::Relaxed);

        let host = cpal::default_host();

        let device = if let Some(name) = preferred_name {
            host.input_devices()
                .ok()
                .and_then(|mut ds| ds.find(|d| d.name().ok().as_deref() == Some(name)))
                .or_else(|| host.default_input_device())
        } else {
            host.default_input_device()
        };

        let Some(device) = device else {
            self.current_device = None;
            self.status_error = Some("No microphone input device found.".to_string());
            return;
        };

        let device_name = device
            .name()
            .unwrap_or_else(|_| "Unknown Microphone".to_string());

        let supported_config = match device.default_input_config() {
            Ok(cfg) => cfg,
            Err(e) => {
                self.current_device = Some(device_name);
                self.status_error = Some(format!("Failed to get mic config: {e}"));
                return;
            }
        };

        let sample_format = supported_config.sample_format();
        let config: StreamConfig = supported_config.into();
        let level = Arc::clone(&self.level);
        let muted = Arc::clone(&self.muted);

        let err_fn = |err| {
            eprintln!("Audio input stream error: {err}");
        };

        let stream_result = match sample_format {
            SampleFormat::F32 => {
                let level_cb = Arc::clone(&level);
                let muted_cb = Arc::clone(&muted);
                device.build_input_stream(
                    &config,
                    move |data: &[f32], _| {
                        if muted_cb.load(Ordering::Relaxed) || data.is_empty() {
                            level_cb.store(0.0_f32.to_bits(), Ordering::Relaxed);
                            return;
                        }
                        let sum_sq: f32 = data.iter().map(|&s| s * s).sum();
                        let rms = (sum_sq / data.len() as f32).sqrt();
                        update_smoothed_peak(&level_cb, rms);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => {
                let level_cb = Arc::clone(&level);
                let muted_cb = Arc::clone(&muted);
                device.build_input_stream(
                    &config,
                    move |data: &[i16], _| {
                        if muted_cb.load(Ordering::Relaxed) || data.is_empty() {
                            level_cb.store(0.0_f32.to_bits(), Ordering::Relaxed);
                            return;
                        }
                        let sum_sq: f32 = data
                            .iter()
                            .map(|&s| {
                                let v = s as f32 / i16::MAX as f32;
                                v * v
                            })
                            .sum();
                        let rms = (sum_sq / data.len() as f32).sqrt();
                        update_smoothed_peak(&level_cb, rms);
                    },
                    err_fn,
                    None,
                )
            }
            SampleFormat::U16 => {
                let level_cb = Arc::clone(&level);
                let muted_cb = Arc::clone(&muted);
                device.build_input_stream(
                    &config,
                    move |data: &[u16], _| {
                        if muted_cb.load(Ordering::Relaxed) || data.is_empty() {
                            level_cb.store(0.0_f32.to_bits(), Ordering::Relaxed);
                            return;
                        }
                        let sum_sq: f32 = data
                            .iter()
                            .map(|&s| {
                                let v = (s as f32 - 32768.0) / 32768.0;
                                v * v
                            })
                            .sum();
                        let rms = (sum_sq / data.len() as f32).sqrt();
                        update_smoothed_peak(&level_cb, rms);
                    },
                    err_fn,
                    None,
                )
            }
            other => {
                self.current_device = Some(device_name);
                self.status_error = Some(format!("Unsupported sample format: {other:?}"));
                return;
            }
        };

        match stream_result {
            Ok(stream) => {
                if let Err(e) = stream.play() {
                    self.current_device = Some(device_name);
                    self.status_error = Some(format!("Failed to start mic stream: {e}"));
                } else {
                    self.current_device = Some(device_name);
                    self.stream = Some(stream);
                }
            }
            Err(e) => {
                self.current_device = Some(device_name);
                self.status_error = Some(format!("Failed to open mic stream: {e}"));
            }
        }
    }
}

/// Fast attack, smooth release inside the atomic so short plosives are never missed between frames.
fn update_smoothed_peak(target: &AtomicU32, rms: f32) {
    let prev = f32::from_bits(target.load(Ordering::Relaxed));
    let next = if rms > prev {
        rms
    } else {
        prev * 0.85 + rms * 0.15
    };
    target.store(next.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}
