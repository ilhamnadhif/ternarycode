//! Custom background wallpaper loader, fast separable box-blur processor, and cover-fit renderer.
//! Decoding and blurring happen once off the UI thread whenever the image path or blur radius
//! changes; per-frame drawing is a single textured quad on `Order::Background`.

use std::path::Path;

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2};

/// Maximum file size we accept for a background image (50 MB) to prevent OOM on giant files.
const MAX_IMAGE_BYTES: u64 = 50 * 1024 * 1024;
/// Longer edge cap for the decoded wallpaper texture (keeps GPU memory bounded to ~8 MB).
const MAX_DIM: u32 = 1920;

/// Cache key: `(file_path, blur_px_rounded)`.
pub type BackdropKey = (String, u32);

/// Runtime state of the custom wallpaper texture on `App`.
#[derive(Default)]
pub struct BackdropState {
    pub requested: Option<BackdropKey>,
    pub loaded: Option<BackdropKey>,
    pub texture: Option<TextureHandle>,
    pub size: [usize; 2],
    pub loading: bool,
    pub error: Option<String>,
}

impl BackdropState {
    /// Releases the GPU texture and clears any pending request (called when leaving `Image` mode).
    pub fn clear(&mut self) {
        self.requested = None;
        self.loaded = None;
        self.texture = None;
        self.size = [0, 0];
        self.loading = false;
        self.error = None;
    }

    /// Uploads a newly decoded & blurred RGBA image into an egui texture if it still matches the
    /// active request.
    pub fn finish(&mut self, ctx: &egui::Context, key: BackdropKey, result: Result<(Vec<u8>, [usize; 2]), String>) {
        if self.requested.as_ref() != Some(&key) {
            return;
        }
        self.loading = false;
        match result {
            Ok((rgba, size)) => {
                let image = ColorImage::from_rgba_unmultiplied(size, &rgba);
                self.texture = Some(ctx.load_texture("tc-backdrop-image", image, TextureOptions::LINEAR));
                self.size = size;
                self.loaded = Some(key);
                self.error = None;
            }
            Err(err) => {
                self.texture = None;
                self.size = [0, 0];
                self.loaded = None;
                self.error = Some(err);
            }
        }
    }
}

/// Decodes `path`, caps its dimensions at [`MAX_DIM`], and applies a fast 3-pass separable box blur
/// (`O(W*H)` independent of radius) when `blur_px >= 0.5`. Runs on a background thread.
pub fn decode_and_blur(path: &Path, blur_px: f32) -> Result<(Vec<u8>, [usize; 2]), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Could not read image: {e}"))?;
    if !meta.is_file() {
        return Err("Selected path is not a file.".into());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err("Image file is larger than 50 MB.".into());
    }
    let img = image::open(path).map_err(|e| format!("Unsupported or unreadable image: {e}"))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("Image has zero dimensions.".into());
    }
    let resized = if w > MAX_DIM || h > MAX_DIM {
        img.resize(MAX_DIM, MAX_DIM, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (rw, rh) = (rgba.width() as usize, rgba.height() as usize);
    let mut pixels = rgba.into_raw();
    let radius = (blur_px.clamp(0.0, 36.0) * 0.65).round() as usize;
    if radius > 0 && rw > 1 && rh > 1 {
        box_blur_rgba(&mut pixels, rw, rh, radius);
    }
    Ok((pixels, [rw, rh]))
}

/// 3-pass separable box blur over premultiplied-free RGBA8 bytes (closely approximates Gaussian
/// blur in linear `O(W*H)` time regardless of `radius`).
pub fn box_blur_rgba(pixels: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 || pixels.len() < w * h * 4 {
        return;
    }
    let mut scratch = vec![0u8; w * h * 4];
    for _ in 0..3 {
        blur_horizontal(pixels, &mut scratch, w, h, radius);
        blur_vertical(&scratch, pixels, w, h, radius);
    }
}

fn blur_horizontal(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let win = (radius * 2 + 1) as u32;
    let half = win / 2;
    let r = radius as isize;
    let w_isize = w as isize;
    for y in 0..h {
        let row = y * w * 4;
        let mut sum = [0u32; 4];
        for dx in -r..=r {
            let x = dx.clamp(0, w_isize - 1) as usize;
            let idx = row + x * 4;
            for c in 0..4 {
                sum[c] += u32::from(src[idx + c]);
            }
        }
        for x in 0..w {
            let out = row + x * 4;
            for c in 0..4 {
                dst[out + c] = ((sum[c] + half) / win) as u8;
            }
            let x_out = (x as isize - r).clamp(0, w_isize - 1) as usize;
            let x_in = (x as isize + r + 1).clamp(0, w_isize - 1) as usize;
            let o = row + x_out * 4;
            let i = row + x_in * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[i + c]) - u32::from(src[o + c]);
            }
        }
    }
}

fn blur_vertical(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: usize) {
    let win = (radius * 2 + 1) as u32;
    let half = win / 2;
    let r = radius as isize;
    let h_isize = h as isize;
    let stride = w * 4;
    for x in 0..w {
        let col = x * 4;
        let mut sum = [0u32; 4];
        for dy in -r..=r {
            let y = dy.clamp(0, h_isize - 1) as usize;
            let idx = y * stride + col;
            for c in 0..4 {
                sum[c] += u32::from(src[idx + c]);
            }
        }
        for y in 0..h {
            let out = y * stride + col;
            for c in 0..4 {
                dst[out + c] = ((sum[c] + half) / win) as u8;
            }
            let y_out = (y as isize - r).clamp(0, h_isize - 1) as usize;
            let y_in = (y as isize + r + 1).clamp(0, h_isize - 1) as usize;
            let o = y_out * stride + col;
            let i = y_in * stride + col;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(src[i + c]) - u32::from(src[o + c]);
            }
        }
    }
}

/// Computes centered `object-fit: cover` UV coordinates for painting an image of `img_size` into
/// `rect` without distorting its aspect ratio.
pub fn cover_uv(rect: Rect, img_size: [usize; 2]) -> Rect {
    let (iw, ih) = (img_size[0] as f32, img_size[1] as f32);
    let (rw, rh) = (rect.width(), rect.height());
    if iw <= 0.0 || ih <= 0.0 || rw <= 0.0 || rh <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let img_ar = iw / ih;
    let rect_ar = rw / rh;
    if img_ar > rect_ar {
        // Image is wider than window: crop horizontally.
        let keep = (rect_ar / img_ar).clamp(0.01, 1.0);
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        // Image is taller than window: crop vertically.
        let keep = (img_ar / rect_ar).clamp(0.01, 1.0);
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
    }
}

/// Paints the wallpaper texture across the full window directly on the root `Ui` painter before
/// any panels are drawn (`object-fit: cover`), so it stays strictly behind every translucent layer.
pub fn paint_cover(ui: &egui::Ui, texture: &TextureHandle, size: [usize; 2]) {
    let rect = ui.ctx().content_rect();
    let uv = cover_uv(rect, size);
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_blur_preserves_solid_color_and_smooths_impulse() {
        // Solid image stays identical after blur.
        let mut solid = [42u8, 128, 210, 255].repeat(16 * 16);
        box_blur_rgba(&mut solid, 16, 16, 4);
        for chunk in solid.as_chunks::<4>().0 {
            assert_eq!(chunk, &[42, 128, 210, 255]);
        }

        // Single bright impulse spreads smoothly to neighbors without overflowing.
        let mut img = vec![0u8; 11 * 11 * 4];
        let center = (5 * 11 + 5) * 4;
        img[center..center + 4].copy_from_slice(&[255, 255, 255, 255]);
        box_blur_rgba(&mut img, 11, 11, 2);
        assert!(img[center] < 255 && img[center] > 0);
        let neighbor = (5 * 11 + 6) * 4;
        assert!(img[neighbor] > 0 && img[neighbor] <= img[center]);
    }

    #[test]
    fn cover_uv_maintains_aspect_ratio_without_stretching() {
        // 16:9 image in a square 500x500 rect crops left/right symmetrically.
        let uv = cover_uv(Rect::from_min_max(pos2(0.0, 0.0), pos2(500.0, 500.0)), [1600, 900]);
        assert!((uv.min.y - 0.0).abs() < 1e-5);
        assert!((uv.max.y - 1.0).abs() < 1e-5);
        assert!((uv.width() - (9.0 / 16.0)).abs() < 1e-4);
        assert!((uv.center().x - 0.5).abs() < 1e-5);
    }
}
