pub mod annotate;

use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use std::path::Path;
use std::sync::Arc;

pub use annotate::{
    Annotation, AnnotationKind, AnnotationStack, ColorRgba, Point2D, Rect2D, render_annotated_crop,
    render_annotated_crop_bgra,
};

/// Lightweight display metadata without pixel storage, paired with a single BGRA `RenderImage`.
#[derive(Clone)]
pub struct MonitorMeta {
    pub x: i32,
    pub y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    pub snap_rects: Vec<Rect2D>,
}

impl MonitorMeta {
    pub fn physical_width(&self) -> u32 {
        self.physical_width
    }

    pub fn physical_height(&self) -> u32 {
        self.physical_height
    }
}

/// A single frozen monitor frame captured prior to displaying the screenshot overlay.
#[derive(Clone)]
pub struct CapturedMonitor {
    pub x: i32,
    pub y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    /// Original RGBA pixels in physical monitor resolution (used for cropping and saving).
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

    /// Splits into lightweight metadata and owned pixels (zero-copy when unshared).
    pub fn into_parts(self) -> (MonitorMeta, RgbaImage) {
        let meta = MonitorMeta {
            x: self.x,
            y: self.y,
            logical_width: self.logical_width,
            logical_height: self.logical_height,
            physical_width: self.rgba.width(),
            physical_height: self.rgba.height(),
            scale_factor: self.scale_factor,
            is_primary: self.is_primary,
            snap_rects: self.snap_rects,
        };
        let rgba = Arc::try_unwrap(self.rgba).unwrap_or_else(|arc| (*arc).clone());
        (meta, rgba)
    }
}

/// A frozen monitor frame already in top-down BGRA8 pixel order (matching GPUI's `RenderImage`).
pub struct CapturedMonitorBgra {
    pub meta: MonitorMeta,
    pub bgra: RgbaImage,
}

fn build_snap_rects(
    cap_x: i32,
    cap_y: i32,
    cap_w: u32,
    cap_h: u32,
    all_windows: &[(i32, i32, u32, u32)],
) -> Vec<Rect2D> {
    let mw = cap_w.max(1) as f32;
    let mh = cap_h.max(1) as f32;
    let mut snap_rects = Vec::new();
    for &(wx, wy, ww, wh) in all_windows {
        // Convert virtual-desktop window rect to monitor-normalized [0..1] fraction coords
        // so it stays accurate regardless of logical vs physical xcap scaling.
        let lx = (wx - cap_x) as f32;
        let ly = (wy - cap_y) as f32;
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
    snap_rects
}

/// Captures all connected displays directly into top-down BGRA8 frames (zero RGBA<->BGRA double
/// swizzle on Windows; parallel capture + in-place BGRA conversion on macOS/other) while
/// concurrently collecting visible top-level window bounds for snap selection.
pub fn capture_all_monitors_bgra() -> Result<Vec<CapturedMonitorBgra>> {
    if cfg!(target_os = "windows") {
        let (all_windows, native_captures) = std::thread::scope(|scope| {
            let win_handle = scope.spawn(collect_visible_window_rects);
            let native = suntools_platform::capture_monitors_bgra();
            let windows = win_handle.join().unwrap_or_default();
            (windows, native)
        });
        if let Some(Ok(monitors)) = native_captures {
            let mut out = Vec::with_capacity(monitors.len());
            for m in monitors {
                let snap_rects =
                    build_snap_rects(m.x, m.y, m.logical_width, m.logical_height, &all_windows);
                let meta = MonitorMeta {
                    x: m.x,
                    y: m.y,
                    logical_width: m.logical_width,
                    logical_height: m.logical_height,
                    physical_width: m.bgra.width(),
                    physical_height: m.bgra.height(),
                    scale_factor: m.scale_factor,
                    is_primary: m.is_primary,
                    snap_rects,
                };
                out.push(CapturedMonitorBgra { meta, bgra: m.bgra });
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }
    }

    struct RawBgraCapture {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale_factor: f32,
        is_primary: bool,
        bgra: RgbaImage,
    }

    let (all_windows, raw_captures, last_err) = std::thread::scope(|scope| {
        let win_handle = scope.spawn(collect_visible_window_rects);
        let monitors = xcap::Monitor::all().context("failed to enumerate displays");
        let (raws, last_err) = match monitors {
            Ok(monitors) => {
                let mut raws = Vec::with_capacity(monitors.len());
                let mut last_err = None;
                for m in monitors {
                    match m.capture_image() {
                        Ok(rgba) => {
                            let width = m.width().unwrap_or(rgba.width());
                            let height = m.height().unwrap_or(rgba.height());
                            raws.push(RawBgraCapture {
                                x: m.x().unwrap_or(0),
                                y: m.y().unwrap_or(0),
                                width,
                                height,
                                scale_factor: m.scale_factor().unwrap_or(1.0),
                                is_primary: m.is_primary().unwrap_or(false),
                                bgra: rgba_to_bgra_in_place(rgba),
                            });
                        }
                        Err(err) => {
                            last_err =
                                Some(anyhow::Error::new(err).context(format!(
                                    "failed to capture display {:?}",
                                    m.name().ok()
                                )));
                        }
                    }
                }
                (Ok(raws), last_err)
            }
            Err(err) => (Err(err), None),
        };
        let windows = win_handle.join().unwrap_or_default();
        (windows, raws, last_err)
    });

    let raw_captures = raw_captures?;
    let mut out = Vec::with_capacity(raw_captures.len());
    for cap in raw_captures {
        let snap_rects = build_snap_rects(cap.x, cap.y, cap.width, cap.height, &all_windows);
        let meta = MonitorMeta {
            x: cap.x,
            y: cap.y,
            logical_width: cap.width,
            logical_height: cap.height,
            physical_width: cap.bgra.width(),
            physical_height: cap.bgra.height(),
            scale_factor: cap.scale_factor,
            is_primary: cap.is_primary,
            snap_rects,
        };
        out.push(CapturedMonitorBgra {
            meta,
            bgra: cap.bgra,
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

/// Captures all connected displays via `xcap` while concurrently collecting visible window bounds
/// for snap-selection.
pub fn capture_all_monitors() -> Result<Vec<CapturedMonitor>> {
    struct RawCapture {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale_factor: f32,
        is_primary: bool,
        rgba: RgbaImage,
    }

    let (all_windows, raw_captures, last_err) = std::thread::scope(|scope| {
        let win_handle = scope.spawn(collect_visible_window_rects);
        let monitors = xcap::Monitor::all().context("failed to enumerate displays");
        let (raws, last_err) = match monitors {
            Ok(monitors) => {
                let mut raws = Vec::with_capacity(monitors.len());
                let mut last_err: Option<anyhow::Error> = None;
                for m in monitors {
                    let rgba = match m.capture_image() {
                        Ok(img) => img,
                        Err(err) => {
                            last_err =
                                Some(anyhow::Error::new(err).context(format!(
                                    "failed to capture display {:?}",
                                    m.name().ok()
                                )));
                            continue;
                        }
                    };
                    let width = m.width().unwrap_or(rgba.width());
                    let height = m.height().unwrap_or(rgba.height());
                    raws.push(RawCapture {
                        x: m.x().unwrap_or(0),
                        y: m.y().unwrap_or(0),
                        width,
                        height,
                        scale_factor: m.scale_factor().unwrap_or(1.0),
                        is_primary: m.is_primary().unwrap_or(false),
                        rgba,
                    });
                }
                (Ok(raws), last_err)
            }
            Err(err) => (Err(err), None),
        };
        let windows = win_handle.join().unwrap_or_default();
        (windows, raws, last_err)
    });

    let raw_captures = raw_captures?;
    let mut out = Vec::with_capacity(raw_captures.len());
    for cap in raw_captures {
        let snap_rects = build_snap_rects(cap.x, cap.y, cap.width, cap.height, &all_windows);

        out.push(CapturedMonitor {
            x: cap.x,
            y: cap.y,
            logical_width: cap.width,
            logical_height: cap.height,
            scale_factor: cap.scale_factor,
            is_primary: cap.is_primary,
            rgba: Arc::new(cap.rgba),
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

fn collect_visible_window_rects() -> Vec<(i32, i32, u32, u32)> {
    if let Some(rects) = suntools_platform::collect_visible_window_rects() {
        return rects;
    }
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
        if let Ok(id) = w.id()
            && suntools_platform::is_window_cloaked(id)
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

#[inline]
fn swap_rb_slice(raw: &mut [u8]) {
    // Word-level bit-twiddling enables LLVM SIMD auto-vectorization (SSE/AVX2/NEON).
    for px in raw.as_chunks_mut::<4>().0 {
        let v = u32::from_ne_bytes(*px);
        let swapped = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
        *px = swapped.to_ne_bytes();
    }
}

/// Swaps RGBA <-> BGRA channels in place with zero extra allocation, using SIMD-friendly
/// word swaps and automatic multi-threading for large (>= 1 MP) displays.
pub fn rgba_to_bgra_in_place(mut src: RgbaImage) -> RgbaImage {
    const PARALLEL_THRESHOLD_BYTES: usize = 1024 * 1024 * 4;
    let raw = src.as_mut();
    if raw.len() >= PARALLEL_THRESHOLD_BYTES {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1);
        if threads > 1 {
            let pixels = raw.len() / 4;
            let chunk_bytes = pixels.div_ceil(threads) * 4;
            std::thread::scope(|scope| {
                for chunk in raw.chunks_mut(chunk_bytes) {
                    scope.spawn(move || swap_rb_slice(chunk));
                }
            });
            return src;
        }
    }
    swap_rb_slice(raw);
    src
}

/// Converts an `RgbaImage` (R, G, B, A) into a BGRA-ordered `RgbaImage` required by GPUI `RenderImage`.
pub fn rgba_to_bgra(src: &RgbaImage) -> RgbaImage {
    rgba_to_bgra_in_place(src.clone())
}

fn clamp_crop_bounds(src_w: u32, src_h: u32, rect: Rect2D) -> Result<(u32, u32, u32, u32)> {
    if src_w == 0 || src_h == 0 {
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
    if w_f <= 0.0 || h_f <= 0.0 || x_f >= src_w as f32 || y_f >= src_h as f32 {
        anyhow::bail!("selection area is empty");
    }
    let x = x_f.floor() as u32;
    let y = y_f.floor() as u32;
    let max_w = src_w.saturating_sub(x);
    let max_h = src_h.saturating_sub(y);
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
    Ok((x, y, w, h))
}

/// Crops `src` to `rect` (adjusting width/height for negative offsets and clamping safely to
/// image bounds) and returns `(cropped_image, actual_origin_x, actual_origin_y)`.
pub fn crop_rgba_with_origin(src: &RgbaImage, rect: Rect2D) -> Result<(RgbaImage, u32, u32)> {
    let (x, y, w, h) = clamp_crop_bounds(src.width(), src.height(), rect)?;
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

/// Crops a BGRA8 buffer to `rect` and converts only the cropped region back to straight RGBA8.
pub fn crop_bgra_to_rgba_with_origin(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    rect: Rect2D,
) -> Result<(RgbaImage, u32, u32)> {
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
    anyhow::ensure!(bgra.len() >= expected, "BGRA buffer truncated");
    let (x, y, w, h) = clamp_crop_bounds(src_w, src_h, rect)?;
    let mut out = RgbaImage::new(w, h);
    let out_raw = out.as_mut();
    let row_bytes = (w * 4) as usize;
    let src_stride = (src_w * 4) as usize;
    for row in 0..h {
        let src_start = ((y + row) as usize) * src_stride + (x as usize) * 4;
        let dst_start = (row as usize) * row_bytes;
        let dst_slice = &mut out_raw[dst_start..dst_start + row_bytes];
        dst_slice.copy_from_slice(&bgra[src_start..src_start + row_bytes]);
        swap_rb_slice(dst_slice);
    }
    Ok((out, x, y))
}

/// Saves an `RgbaImage` to disk, inferring format from extension (PNG, JPG, WebP; default PNG).
/// Uses buffered fast-compression PNG encoding for sub-100ms 4K screenshot saves.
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
            use image::ImageEncoder as _;
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            let file = std::fs::File::create(path)
                .with_context(|| format!("failed to create PNG at {}", path.display()))?;
            let writer = std::io::BufWriter::with_capacity(64 * 1024, file);
            let encoder =
                PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Sub);
            encoder
                .write_image(
                    img.as_raw(),
                    img.width(),
                    img.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .with_context(|| format!("failed to save PNG to {}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_crop_matches_rgba_bit_for_bit() {
        let src = RgbaImage::from_fn(20, 16, |x, y| {
            image::Rgba([(x * 11) as u8, (y * 13) as u8, ((x + y) * 7) as u8, 255])
        });
        let bgra = rgba_to_bgra_in_place(src.clone());
        let raw = bgra.as_raw();
        let rect = Rect2D {
            x: 3.0,
            y: 2.0,
            w: 10.0,
            h: 8.0,
        };
        let (rgba_crop, rx, ry) = crop_rgba_with_origin(&src, rect).unwrap();
        let (bgra_crop, bx, by) = crop_bgra_to_rgba_with_origin(raw, 20, 16, rect).unwrap();
        assert_eq!((rx, ry), (bx, by));
        assert_eq!(rgba_crop.as_raw(), bgra_crop.as_raw());
    }

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_channels() {
        let mut img = RgbaImage::new(1, 1);
        img.put_pixel(0, 0, image::Rgba([0x12, 0x34, 0x56, 0xFF]));
        let bgra = rgba_to_bgra(&img);
        assert_eq!(bgra.get_pixel(0, 0).0, [0x56, 0x34, 0x12, 0xFF]);
    }

    #[test]
    fn parallel_rgba_to_bgra_in_place_matches_scalar_across_thread_boundaries() {
        // Exceeds PARALLEL_THRESHOLD_BYTES (1 MP) with an odd pixel count per row so thread
        // chunks split mid-row.
        let (w, h) = (1027u32, 1025u32);
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..(w * h) {
            raw.push((i & 0xFF) as u8);
            raw.push(((i >> 8) & 0xFF) as u8);
            raw.push(((i.wrapping_mul(37)) & 0xFF) as u8);
            raw.push(255);
        }
        let img = RgbaImage::from_raw(w, h, raw).unwrap();
        let bgra = rgba_to_bgra_in_place(img);
        for (i, px) in bgra.as_raw().as_chunks::<4>().0.iter().enumerate() {
            let i = i as u32;
            let expected = [
                ((i.wrapping_mul(37)) & 0xFF) as u8,
                ((i >> 8) & 0xFF) as u8,
                (i & 0xFF) as u8,
                255,
            ];
            assert_eq!(*px, expected, "mismatch at pixel {i}");
        }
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
