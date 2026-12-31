use egui::ColorImage;
use image::codecs::gif::GifDecoder;
use image::AnimationDecoder;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarSlot {
    Idle,
    Speaking,
    IdleBlink,
    SpeakingBlink,
    Muted,
}

impl AvatarSlot {
    pub fn title(self) -> &'static str {
        match self {
            AvatarSlot::Idle => "Idle",
            AvatarSlot::Speaking => "Speaking",
            AvatarSlot::IdleBlink => "Idle Blink",
            AvatarSlot::SpeakingBlink => "Speaking Blink",
            AvatarSlot::Muted => "Muted",
        }
    }
}

pub struct LoadedFrame {
    pub image: ColorImage,
    pub delay: Duration,
}

/// Loads a static image (PNG, JPEG, WebP) or an animated GIF into full-resolution frames.
pub fn load_image_frames(path: &Path) -> Result<Vec<LoadedFrame>, String> {
    let is_gif = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gif"));

    if is_gif {
        match load_gif_frames(path) {
            Ok(frames) if !frames.is_empty() => return Ok(frames),
            Ok(_) => {}
            Err(e) => eprintln!("GIF decode fallback for {}: {e}", path.display()),
        }
    }

    let img = image::open(path).map_err(|e| format!("Failed to open image: {e}"))?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = rgba.into_raw();
    Ok(vec![LoadedFrame {
        image: ColorImage::from_rgba_unmultiplied(size, &pixels),
        delay: Duration::from_millis(100),
    }])
}

fn load_gif_frames(path: &Path) -> Result<Vec<LoadedFrame>, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open GIF: {e}"))?;
    let decoder = GifDecoder::new(BufReader::new(file))
        .map_err(|e| format!("Failed to decode GIF: {e}"))?;
    let raw_frames = decoder
        .into_frames()
        .collect_frames()
        .map_err(|e| format!("Failed to read GIF frames: {e}"))?;

    let mut out = Vec::with_capacity(raw_frames.len());
    for frame in raw_frames {
        let (num, den) = frame.delay().numer_denom_ms();
        let ms = if den == 0 {
            100
        } else {
            (num as f32 / den as f32).round() as u64
        };
        let delay = Duration::from_millis(ms.clamp(20, 2000));
        let buf = frame.into_buffer();
        let size = [buf.width() as usize, buf.height() as usize];
        out.push(LoadedFrame {
            image: ColorImage::from_rgba_unmultiplied(size, &buf.into_raw()),
            delay,
        });
    }
    Ok(out)
}

/// Procedurally generates a crisp default PNGTuber mascot so the app works immediately out of the box.
pub fn generate_default_avatar(speaking: bool, blinking: bool) -> ColorImage {
    let size = 512usize;
    let mut pixels = vec![0u8; size * size * 4];
    let cx = size as f32 * 0.5;
    let cy = size as f32 * 0.54;

    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let dx = px - cx;
            let dy = py - cy;

            let mut r = 0.0_f32;
            let mut g = 0.0_f32;
            let mut b = 0.0_f32;
            let mut a = 0.0_f32;

            // Soft backdrop circle
            let bg_d = (dx * dx + (py - size as f32 * 0.5).powi(2)).sqrt() - 238.0;
            if bg_d < 1.5 {
                let cov = smooth_cov(bg_d);
                let t = (py / size as f32).clamp(0.0, 1.0);
                let (br, bg, bb) = if speaking {
                    lerp3((64.0, 128.0, 210.0), (48.0, 86.0, 152.0), t)
                } else {
                    lerp3((72.0, 80.0, 118.0), (44.0, 48.0, 74.0), t)
                };
                blend(&mut r, &mut g, &mut b, &mut a, br, bg, bb, cov);
            }

            // Headphone band arch
            let band_r = ((dx * 0.96).powi(2) + (dy + 12.0).powi(2)).sqrt();
            let band_d = (band_r - 166.0).abs() - 16.0;
            if py < cy - 10.0 && band_d < 1.5 {
                let cov = smooth_cov(band_d);
                blend(&mut r, &mut g, &mut b, &mut a, 46.0, 50.0, 66.0, cov);
            }

            // Shoulders / hoodie
            let body_d = ((dx / 172.0).powi(2) + ((py - 465.0) / 115.0).powi(2)).sqrt() - 1.0;
            let body_px_d = body_d * 140.0;
            if body_px_d < 1.5 && py > 340.0 {
                let cov = smooth_cov(body_px_d);
                let (hr, hg, hb) = if speaking {
                    (88.0, 194.0, 128.0)
                } else {
                    (92.0, 108.0, 184.0)
                };
                blend(&mut r, &mut g, &mut b, &mut a, hr, hg, hb, cov);
            }

            // Ears
            let ear_l = ((dx + 106.0).powi(2) + (dy + 114.0).powi(2)).sqrt() - 48.0;
            let ear_r = ((dx - 106.0).powi(2) + (dy + 114.0).powi(2)).sqrt() - 48.0;
            let ear_d = ear_l.min(ear_r);
            if ear_d < 1.5 {
                let cov = smooth_cov(ear_d);
                blend(&mut r, &mut g, &mut b, &mut a, 248.0, 232.0, 214.0, cov);
            }
            let inner_l = ((dx + 106.0).powi(2) + (dy + 112.0).powi(2)).sqrt() - 26.0;
            let inner_r = ((dx - 106.0).powi(2) + (dy + 112.0).powi(2)).sqrt() - 26.0;
            let inner_d = inner_l.min(inner_r);
            if inner_d < 1.5 {
                let cov = smooth_cov(inner_d);
                blend(&mut r, &mut g, &mut b, &mut a, 244.0, 166.0, 178.0, cov);
            }

            // Head
            let head_d = ((dx / 150.0).powi(2) + (dy / 138.0).powi(2)).sqrt() - 1.0;
            let head_px_d = head_d * 144.0;
            if head_px_d < 1.5 {
                let cov = smooth_cov(head_px_d);
                let shade = ((dy + 120.0) / 260.0).clamp(0.0, 1.0);
                let (hr, hg, hb) = lerp3((255.0, 244.0, 230.0), (242.0, 218.0, 198.0), shade);
                blend(&mut r, &mut g, &mut b, &mut a, hr, hg, hb, cov);
            }

            // Headphone ear cups
            let cup_l = rounded_rect_sdf(dx + 158.0, dy + 6.0, 28.0, 56.0, 22.0);
            let cup_r = rounded_rect_sdf(dx - 158.0, dy + 6.0, 28.0, 56.0, 22.0);
            let cup_d = cup_l.min(cup_r);
            if cup_d < 1.5 {
                let cov = smooth_cov(cup_d);
                blend(&mut r, &mut g, &mut b, &mut a, 54.0, 58.0, 76.0, cov);
            }
            let led_l = rounded_rect_sdf(dx + 166.0, dy + 6.0, 7.0, 30.0, 7.0);
            let led_r = rounded_rect_sdf(dx - 166.0, dy + 6.0, 7.0, 30.0, 7.0);
            let led_d = led_l.min(led_r);
            if led_d < 1.5 {
                let cov = smooth_cov(led_d);
                let (lr, lg, lb) = if speaking {
                    (67.0, 225.0, 128.0)
                } else {
                    (122.0, 148.0, 255.0)
                };
                blend(&mut r, &mut g, &mut b, &mut a, lr, lg, lb, cov);
            }

            // Blush cheeks
            let blush_l = (((dx + 76.0) / 26.0).powi(2) + ((dy - 24.0) / 14.0).powi(2)).sqrt() - 1.0;
            let blush_r = (((dx - 76.0) / 26.0).powi(2) + ((dy - 24.0) / 14.0).powi(2)).sqrt() - 1.0;
            let blush_d = blush_l.min(blush_r) * 18.0;
            if blush_d < 1.5 {
                let cov = smooth_cov(blush_d) * if speaking { 0.65 } else { 0.42 };
                blend(&mut r, &mut g, &mut b, &mut a, 246.0, 134.0, 152.0, cov);
            }

            // Eyes
            if blinking {
                let eye_l = rounded_rect_sdf(dx + 52.0, dy + 12.0, 22.0, 5.5, 5.0);
                let eye_r = rounded_rect_sdf(dx - 52.0, dy + 12.0, 22.0, 5.5, 5.0);
                let eye_d = eye_l.min(eye_r);
                if eye_d < 1.5 {
                    let cov = smooth_cov(eye_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 44.0, 38.0, 54.0, cov);
                }
            } else {
                let eye_l = (((dx + 52.0) / 20.0).powi(2) + ((dy + 12.0) / 26.0).powi(2)).sqrt() - 1.0;
                let eye_r = (((dx - 52.0) / 20.0).powi(2) + ((dy + 12.0) / 26.0).powi(2)).sqrt() - 1.0;
                let eye_d = eye_l.min(eye_r) * 22.0;
                if eye_d < 1.5 {
                    let cov = smooth_cov(eye_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 42.0, 36.0, 56.0, cov);
                }
                let hi_l = ((dx + 58.0).powi(2) + (dy + 22.0).powi(2)).sqrt() - 7.5;
                let hi_r = ((dx - 46.0).powi(2) + (dy + 22.0).powi(2)).sqrt() - 7.5;
                let hi_d = hi_l.min(hi_r);
                if hi_d < 1.5 {
                    let cov = smooth_cov(hi_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 255.0, 255.0, 255.0, cov);
                }
            }

            // Mouth
            if speaking {
                let m_d = ((dx / 30.0).powi(2) + ((dy - 46.0) / 26.0).powi(2)).sqrt() - 1.0;
                let m_px_d = m_d * 28.0;
                if m_px_d < 1.5 {
                    let cov = smooth_cov(m_px_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 86.0, 40.0, 58.0, cov);
                }
                let t_d = ((dx / 20.0).powi(2) + ((dy - 60.0) / 14.0).powi(2)).sqrt() - 1.0;
                if t_d * 16.0 < 1.5 && m_px_d < 0.0 {
                    let cov = smooth_cov(t_d * 16.0) * smooth_cov(m_px_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 240.0, 122.0, 142.0, cov);
                }
            } else {
                let smile_r = (dx * dx + (dy - 28.0).powi(2)).sqrt();
                let smile_d = (smile_r - 22.0).abs() - 4.0;
                if dy > 36.0 && smile_d < 1.5 {
                    let cov = smooth_cov(smile_d);
                    blend(&mut r, &mut g, &mut b, &mut a, 58.0, 44.0, 62.0, cov);
                }
            }

            let idx = (y * size + x) * 4;
            pixels[idx] = (r.clamp(0.0, 255.0)) as u8;
            pixels[idx + 1] = (g.clamp(0.0, 255.0)) as u8;
            pixels[idx + 2] = (b.clamp(0.0, 255.0)) as u8;
            pixels[idx + 3] = (a.clamp(0.0, 1.0) * 255.0) as u8;
        }
    }

    ColorImage::from_rgba_unmultiplied([size, size], &pixels)
}

fn smooth_cov(dist: f32) -> f32 {
    (0.5 - dist).clamp(0.0, 1.0)
}

fn rounded_rect_sdf(px: f32, py: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = px.abs() - hw + r;
    let qy = py.abs() - hh + r;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn lerp3(a: (f32, f32, f32), b: (f32, f32, f32), t: f32) -> (f32, f32, f32) {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

fn blend(
    dr: &mut f32,
    dg: &mut f32,
    db: &mut f32,
    da: &mut f32,
    sr: f32,
    sg: f32,
    sb: f32,
    sa: f32,
) {
    if sa <= 0.0 {
        return;
    }
    let out_a = sa + *da * (1.0 - sa);
    if out_a <= 0.0001 {
        return;
    }
    *dr = (sr * sa + *dr * *da * (1.0 - sa)) / out_a;
    *dg = (sg * sa + *dg * *da * (1.0 - sa)) / out_a;
    *db = (sb * sa + *db * *da * (1.0 - sa)) / out_a;
    *da = out_a;
}
