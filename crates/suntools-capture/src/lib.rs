pub mod annotate;

use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use std::path::Path;
use std::sync::Arc;

pub use annotate::{
    Annotation, AnnotationKind, AnnotationStack, ColorRgba, Point2D, Rect2D, render_annotated_crop,
};

/// A single frozen monitor frame captured prior to displaying the screenshot overlay.
#[derive(Clone)]
pub struct CapturedMonitor {
    pub monitor_id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    /// Original RGBA pixels in physical monitor resolution (used for cropping, saving & color pick).
    pub rgba: Arc<RgbaImage>,
    /// Visible top-level window bounds local to this monitor (in physical or monitor-native coords),
    /// ordered front-to-back for automatic hover snapping.
    pub snap_rects: Vec<Rect2D>,
}

impl CapturedMonitor {
    pub fn physical_width(&self) -> u32 {
        self.rgba.width()
    }

    pub fn physical_height(&self) -> u32 {
        self.rgba.height()
    }

    /// Reads the physical pixel `(px, py)` and returns `(r, g, b, a)` + uppercase `#RRGGBB`.
    pub fn sample_pixel(&self, px: u32, py: u32) -> ([u8; 4], String) {
        let x = px.min(self.rgba.width().saturating_sub(1));
        let y = py.min(self.rgba.height().saturating_sub(1));
        let p = self.rgba.get_pixel(x, y).0;
        (p, format!("#{:02X}{:02X}{:02X}", p[0], p[1], p[2]))
    }

    /// Converts an overlay-local logical coordinate to clamped physical pixel coordinates.
    pub fn logical_to_physical(&self, lx: f32, ly: f32, view_w: f32, view_h: f32) -> (u32, u32) {
        let sx = if view_w > 0.0 {
            self.physical_width() as f32 / view_w
        } else {
            self.scale_factor
        };
        let sy = if view_h > 0.0 {
            self.physical_height() as f32 / view_h
        } else {
            self.scale_factor
        };
        let px = (lx * sx)
            .round()
            .clamp(0.0, self.physical_width().saturating_sub(1) as f32) as u32;
        let py = (ly * sy)
            .round()
            .clamp(0.0, self.physical_height().saturating_sub(1) as f32) as u32;
        (px, py)
    }

    /// Extracts an `(2*radius+1) x (2*radius+1)` RGBA patch centered at `(cx, cy)` for the magnifier.
    pub fn sample_patch(&self, cx: i32, cy: i32, radius: i32) -> Vec<Vec<[u8; 4]>> {
        let w = self.rgba.width() as i32;
        let h = self.rgba.height() as i32;
        let mut grid = Vec::with_capacity((radius * 2 + 1) as usize);
        for dy in -radius..=radius {
            let mut row = Vec::with_capacity((radius * 2 + 1) as usize);
            for dx in -radius..=radius {
                let x = (cx + dx).clamp(0, w.saturating_sub(1)) as u32;
                let y = (cy + dy).clamp(0, h.saturating_sub(1)) as u32;
                row.push(self.rgba.get_pixel(x, y).0);
            }
            grid.push(row);
        }
        grid
    }
}

/// Captures all connected displays via `xcap` along with visible window bounds for snap-selection.
pub fn capture_all_monitors() -> Result<Vec<CapturedMonitor>> {
    let all_windows = collect_visible_window_rects();
    let monitors = xcap::Monitor::all().context("failed to enumerate displays")?;
    let mut out = Vec::with_capacity(monitors.len());
    for m in monitors {
        let rgba = m
            .capture_image()
            .with_context(|| format!("failed to capture display {:?}", m.name().ok()))?;
        let id = m.id().unwrap_or(0);
        let name = m.name().unwrap_or_else(|_| format!("Display {id}"));
        let x = m.x().unwrap_or(0);
        let y = m.y().unwrap_or(0);
        let width = m.width().unwrap_or(rgba.width());
        let height = m.height().unwrap_or(rgba.height());
        let scale_factor = m.scale_factor().unwrap_or(1.0);
        let is_primary = m.is_primary().unwrap_or(false);

        let mw = width.max(1) as f32;
        let mh = height.max(1) as f32;
        let mut snap_rects = Vec::new();
        for &(wx, wy, ww, wh) in &all_windows {
            // Convert virtual-desktop window rect to monitor-normalized [0..1] fraction coords
            // so it stays accurate regardless of logical vs physical xcap scaling.
            let lx = (wx - x) as f32;
            let ly = (wy - y) as f32;
            let rx = (lx + ww as f32).min(mw);
            let by = (ly + wh as f32).min(mh);
            let cx = lx.max(0.0);
            let cy = ly.max(0.0);
            let cw = rx - cx;
            let ch = by - cy;
            if cw >= 32.0 && ch >= 32.0 && !(cw > mw * 0.99 && ch > mh * 0.99) {
                snap_rects.push(Rect2D {
                    x: cx / mw,
                    y: cy / mh,
                    w: cw / mw,
                    h: ch / mh,
                });
            }
        }

        out.push(CapturedMonitor {
            monitor_id: id,
            name,
            x,
            y,
            logical_width: width,
            logical_height: height,
            scale_factor,
            is_primary,
            rgba: Arc::new(rgba),
            snap_rects,
        });
    }
    if out.is_empty() {
        anyhow::bail!("no displays available to capture");
    }
    Ok(out)
}

fn collect_visible_window_rects() -> Vec<(i32, i32, u32, u32)> {
    // `xcap::Window::all()` already yields windows front-to-back on both Windows
    // (`EnumWindows`) and macOS (`CGWindowListCopyWindowInfo`), avoiding an O(N^2)
    // re-enumeration per window via `w.z()` (where larger `z` means closer to front).
    let Ok(windows) = xcap::Window::all() else {
        return Vec::new();
    };
    let mut rects = Vec::new();
    for w in windows {
        if w.is_minimized().unwrap_or(true) {
            continue;
        }
        let width = w.width().unwrap_or(0);
        let height = w.height().unwrap_or(0);
        if width < 32 || height < 32 {
            continue;
        }
        // Launcher, screenshot overlays, and pin windows all have empty titles, so filtering
        // on non-empty title skips them while still allowing snap on titled SunTools tool/settings windows.
        let title = w.title().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let x = w.x().unwrap_or(0);
        let y = w.y().unwrap_or(0);
        rects.push((x, y, width, height));
    }
    rects
}

/// Decodes the first QR code found inside an RGBA image (V03-09).
pub fn decode_qr(img: &RgbaImage) -> Option<String> {
    if img.width() < 16 || img.height() < 16 {
        return None;
    }
    let w = img.width() as usize;
    let h = img.height() as usize;
    let mut gray = Vec::with_capacity(w * h);
    for px in img.as_raw().as_chunks::<4>().0 {
        let luma = ((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8;
        gray.push(luma);
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| gray[y * w + x]);
    let grids = prepared.detect_grids();
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Renders plain text into a crisp pinned note card image (V03-06).
pub fn render_text_card_rgba(text: &str, dark: bool) -> RgbaImage {
    let font = annotate::system_font();
    let font_size = 18.0_f32;
    let line_height = 28.0_f32;
    let pad_x = 24.0_f32;
    let pad_y = 20.0_f32;
    let max_chars_per_line = 58usize;
    let max_lines = 28usize;

    let mut lines: Vec<String> = Vec::new();
    for raw_line in text.replace("\r\n", "\n").lines() {
        if raw_line.is_empty() {
            lines.push(String::new());
            if lines.len() >= max_lines {
                break;
            }
            continue;
        }
        let mut cur = String::new();
        let mut col = 0usize;
        for ch in raw_line.chars() {
            let cw = if ch.is_ascii() { 1 } else { 2 };
            if col + cw > max_chars_per_line && !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
                col = 0;
                if lines.len() >= max_lines {
                    break;
                }
            }
            cur.push(ch);
            col += cw;
        }
        if !cur.is_empty() && lines.len() < max_lines {
            lines.push(cur);
        }
        if lines.len() >= max_lines {
            break;
        }
    }
    if lines.is_empty() {
        lines.push(" ".into());
    }

    let max_cols = lines
        .iter()
        .map(|l| {
            l.chars()
                .map(|c| if c.is_ascii() { 1 } else { 2 })
                .sum::<usize>()
        })
        .max()
        .unwrap_or(1)
        .clamp(12, max_chars_per_line);

    let width = ((max_cols as f32) * 10.2 + pad_x * 2.0)
        .clamp(240.0, 680.0)
        .ceil() as u32;
    let height = ((lines.len() as f32) * line_height + pad_y * 2.0)
        .clamp(80.0, 820.0)
        .ceil() as u32;

    let bg = if dark {
        image::Rgba([28, 28, 32, 248])
    } else {
        image::Rgba([255, 255, 255, 250])
    };
    let fg = if dark {
        ColorRgba {
            r: 242,
            g: 244,
            b: 248,
            a: 255,
        }
    } else {
        ColorRgba {
            r: 24,
            g: 24,
            b: 28,
            a: 255,
        }
    };
    let mut img = RgbaImage::from_pixel(width, height, bg);
    if let Some(f) = font {
        for (idx, line) in lines.iter().enumerate() {
            if !line.is_empty() {
                annotate::draw_text(
                    &mut img,
                    f,
                    line,
                    pad_x,
                    pad_y + (idx as f32) * line_height,
                    font_size,
                    fg,
                );
            }
        }
    }
    img
}

/// Converts an `RgbaImage` (R, G, B, A) into a BGRA-ordered `RgbaImage` required by GPUI `RenderImage`.
pub fn rgba_to_bgra(src: &RgbaImage) -> RgbaImage {
    let mut raw = src.as_raw().clone();
    for chunk in raw.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    RgbaImage::from_raw(src.width(), src.height(), raw).expect("buffer size matches")
}

/// Crops `src` to `rect` (clamped safely to image bounds).
pub fn crop_rgba(src: &RgbaImage, rect: Rect2D) -> Result<RgbaImage> {
    let n = rect.normalized();
    let x = (n.x.floor().max(0.0) as u32).min(src.width().saturating_sub(1));
    let y = (n.y.floor().max(0.0) as u32).min(src.height().saturating_sub(1));
    let max_w = src.width().saturating_sub(x);
    let max_h = src.height().saturating_sub(y);
    let w = (n.w.ceil().max(1.0) as u32).min(max_w);
    let h = (n.h.ceil().max(1.0) as u32).min(max_h);
    if w == 0 || h == 0 {
        anyhow::bail!("selection area is empty");
    }
    let mut out = RgbaImage::new(w, h);
    for row in 0..h {
        let src_start = (((y + row) * src.width() + x) * 4) as usize;
        let dst_start = ((row * w) * 4) as usize;
        let bytes = (w * 4) as usize;
        out.as_mut()[dst_start..dst_start + bytes]
            .copy_from_slice(&src.as_raw()[src_start..src_start + bytes]);
    }
    Ok(out)
}

/// Saves an `RgbaImage` to disk, inferring format from extension (PNG, JPG, WebP; default PNG).
pub fn save_rgba(img: &RgbaImage, path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_else(|| "png".into());
    match ext.as_str() {
        "jpg" | "jpeg" => {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            rgb.save_with_format(path, ImageFormat::Jpeg)
                .with_context(|| format!("failed to save JPEG to {}", path.display()))?;
        }
        "webp" => {
            img.save_with_format(path, ImageFormat::WebP)
                .with_context(|| format!("failed to save WebP to {}", path.display()))?;
        }
        _ => {
            img.save_with_format(path, ImageFormat::Png)
                .with_context(|| format!("failed to save PNG to {}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_channels() {
        let mut img = RgbaImage::new(1, 1);
        img.put_pixel(0, 0, image::Rgba([0x12, 0x34, 0x56, 0xFF]));
        let bgra = rgba_to_bgra(&img);
        assert_eq!(bgra.get_pixel(0, 0).0, [0x56, 0x34, 0x12, 0xFF]);
    }

    #[test]
    fn crop_clamps_out_of_bounds_rect() {
        let mut img = RgbaImage::new(10, 10);
        img.put_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        let cropped = crop_rgba(
            &img,
            Rect2D {
                x: 8.0,
                y: 8.0,
                w: 50.0,
                h: 50.0,
            },
        )
        .unwrap();
        assert_eq!((cropped.width(), cropped.height()), (2, 2));
        assert_eq!(cropped.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}
