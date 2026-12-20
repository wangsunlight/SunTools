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

    /// A 9×9 magnifier sample, repeating the nearest pixel at each edge.
    pub fn sample_patch(&self, cx: u32, cy: u32) -> [[[u8; 4]; 9]; 9] {
        let (w, h) = self.rgba.dimensions();
        std::array::from_fn(|row| {
            let y = cy.saturating_add_signed(row as i32 - 4).min(h - 1);
            std::array::from_fn(|col| {
                let x = cx.saturating_add_signed(col as i32 - 4).min(w - 1);
                self.rgba.get_pixel(x, y).0
            })
        })
    }
}

/// Captures all connected displays via `xcap` along with visible window bounds for snap-selection.
pub fn capture_all_monitors() -> Result<Vec<CapturedMonitor>> {
    let all_windows = collect_visible_window_rects();
    let monitors = xcap::Monitor::all().context("failed to enumerate displays")?;
    let mut out = Vec::with_capacity(monitors.len());
    let mut last_err: Option<anyhow::Error> = None;
    for m in monitors {
        let rgba = match m.capture_image() {
            Ok(img) => img,
            Err(err) => {
                last_err = Some(
                    anyhow::Error::new(err)
                        .context(format!("failed to capture display {:?}", m.name().ok())),
                );
                continue;
            }
        };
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
        if let Some(err) = last_err {
            return Err(err);
        }
        anyhow::bail!("no displays available to capture");
    }
    Ok(out)
}

#[cfg(target_os = "windows")]
fn is_window_cloaked(hwnd_id: u32) -> bool {
    use windows_sys::Win32::Foundation::{HWND, S_OK};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    if hwnd_id == 0 {
        return false;
    }
    let hwnd = hwnd_id as usize as HWND;
    let mut cloaked: u32 = 0;
    // SAFETY: `DwmGetWindowAttribute` writes a `u32` into `cloaked` for `DWMWA_CLOAKED`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast::<std::ffi::c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr == S_OK && cloaked != 0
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
        #[cfg(target_os = "windows")]
        if let Ok(id) = w.id()
            && is_window_cloaked(id)
        {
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
    find_qr_codes(img, true)
        .into_iter()
        .next()
        .map(|s| s.trim().to_string())
}

/// Return the original contents of every readable QR code, including whitespace.
pub fn decode_qr_codes(img: &RgbaImage) -> Vec<String> {
    find_qr_codes(img, false)
}

fn find_qr_codes(img: &RgbaImage, first_only: bool) -> Vec<String> {
    let mut codes = Vec::new();
    if img.width() < 16 || img.height() < 16 {
        return codes;
    }
    let w = img.width() as usize;
    let h = img.height() as usize;
    let pixels = img.as_raw().as_chunks::<4>().0;
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
        let [r, g, b, a] = pixels[y * w + x].map(u32::from);
        let gray = (r * 299 + g * 587 + b * 114) / 1000;
        // QR exports often have transparent backgrounds. Composite over white.
        (255 - (255 - gray) * a / 255) as u8
    });
    for grid in prepared.detect_grids() {
        if let Ok((_, content)) = grid.decode()
            && !content.trim().is_empty()
        {
            codes.push(content);
            if first_only {
                break;
            }
        }
    }
    codes
}

/// A text pin must have a usable font. Never open a blank card on font failure.
pub fn render_text_card_rgba(text: &str, dark: bool) -> Result<RgbaImage> {
    let font = annotate::system_font()?;
    let font_size = 18.0_f32;
    let line_height = 28.0_f32;
    let pad_x = 24.0_f32;
    let pad_y = 20.0_f32;
    let max_chars_per_line = 58usize;
    let max_lines = 28usize;

    let mut lines: Vec<String> = Vec::new();
    for raw_line in text.lines() {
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
    for (idx, line) in lines.iter().enumerate() {
        if !line.is_empty() {
            annotate::draw_text(
                &mut img,
                font,
                line,
                pad_x,
                pad_y + (idx as f32) * line_height,
                font_size,
                fg,
            );
        }
    }
    Ok(img)
}

/// Converts an `RgbaImage` (R, G, B, A) into a BGRA-ordered `RgbaImage` required by GPUI `RenderImage`.
pub fn rgba_to_bgra(src: &RgbaImage) -> RgbaImage {
    let mut raw = src.as_raw().clone();
    for chunk in raw.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    RgbaImage::from_raw(src.width(), src.height(), raw).expect("buffer size matches")
}

/// Crops `src` to `rect` (adjusting width/height for negative offsets and clamping safely to
/// image bounds) and returns `(cropped_image, actual_origin_x, actual_origin_y)`.
pub fn crop_rgba_with_origin(src: &RgbaImage, rect: Rect2D) -> Result<(RgbaImage, u32, u32)> {
    if src.width() == 0 || src.height() == 0 {
        anyhow::bail!("selection area is empty");
    }
    let n = rect.normalized();
    if !n.x.is_finite() || !n.y.is_finite() || !n.w.is_finite() || !n.h.is_finite() {
        anyhow::bail!("selection area is invalid");
    }
    let (x_f, w_f) = if n.x < 0.0 {
        (0.0, n.w + n.x)
    } else {
        (n.x, n.w)
    };
    let (y_f, h_f) = if n.y < 0.0 {
        (0.0, n.h + n.y)
    } else {
        (n.y, n.h)
    };
    if w_f <= 0.0 || h_f <= 0.0 || x_f >= src.width() as f32 || y_f >= src.height() as f32 {
        anyhow::bail!("selection area is empty");
    }
    let x = x_f.floor() as u32;
    let y = y_f.floor() as u32;
    let max_w = src.width().saturating_sub(x);
    let max_h = src.height().saturating_sub(y);
    let w = if w_f >= max_w as f32 {
        max_w
    } else {
        (w_f.ceil() as u32).min(max_w)
    };
    let h = if h_f >= max_h as f32 {
        max_h
    } else {
        (h_f.ceil() as u32).min(max_h)
    };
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
    Ok((out, x, y))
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
            use image::buffer::ConvertBuffer as _;
            let rgb: image::RgbImage = img.convert();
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
        let (cropped, ox, oy) = crop_rgba_with_origin(
            &img,
            Rect2D {
                x: 8.0,
                y: 8.0,
                w: 50.0,
                h: 50.0,
            },
        )
        .unwrap();
        assert_eq!((ox, oy), (8, 8));
        assert_eq!((cropped.width(), cropped.height()), (2, 2));
        assert_eq!(cropped.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn crop_negative_origin_subtracts_offset_and_reports_origin() {
        let src = RgbaImage::from_fn(20, 20, |x, y| {
            image::Rgba([(x * 10) as u8, (y * 10) as u8, 42, 255])
        });
        let rect = Rect2D {
            x: -4.0,
            y: -3.0,
            w: 10.0,
            h: 8.0,
        };
        let (cropped, ox, oy) = crop_rgba_with_origin(&src, rect).unwrap();
        assert_eq!((ox, oy), (0, 0));
        assert_eq!(cropped.dimensions(), (6, 5));
        assert_eq!(cropped.get_pixel(0, 0).0, [0, 0, 42, 255]);
        assert_eq!(cropped.get_pixel(5, 4).0, [50, 40, 42, 255]);
    }

    #[test]
    fn crop_completely_out_of_bounds_or_empty_errors() {
        let src = RgbaImage::new(10, 10);
        assert!(
            crop_rgba_with_origin(
                &src,
                Rect2D {
                    x: -10.0,
                    y: 0.0,
                    w: 5.0,
                    h: 5.0,
                }
            )
            .is_err()
        );
        assert!(
            crop_rgba_with_origin(
                &src,
                Rect2D {
                    x: 10.0,
                    y: 0.0,
                    w: 5.0,
                    h: 5.0,
                }
            )
            .is_err()
        );
        assert!(
            crop_rgba_with_origin(
                &src,
                Rect2D {
                    x: 2.0,
                    y: 2.0,
                    w: 0.0,
                    h: 5.0,
                }
            )
            .is_err()
        );
    }
}
