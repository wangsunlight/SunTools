pub mod annotate;

use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use std::path::Path;
use std::sync::Arc;

pub use annotate::{
    Annotation, AnnotationKind, AnnotationStack, ColorRgba, Point2D, Rect2D, render_annotated_crop,
    render_annotated_crop_bgra, render_annotated_crop_to_bgra,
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
        let lx = (i64::from(wx) - i64::from(cap_x)) as f32;
        let ly = (i64::from(wy) - i64::from(cap_y)) as f32;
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
#[cfg(target_os = "windows")]
pub fn capture_all_monitors_bgra() -> Result<Vec<CapturedMonitorBgra>> {
    let (all_windows, native_captures) = std::thread::scope(|scope| {
        let win_handle = scope.spawn(collect_visible_window_rects);
        let native = suntools_platform::capture_monitors_bgra();
        let windows = win_handle.join().unwrap_or_default();
        (windows, native)
    });
    let monitors = native_captures
        .ok_or_else(|| anyhow::anyhow!("native Windows display capture unavailable"))??;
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
    if out.is_empty() {
        anyhow::bail!("no displays available to capture");
    }
    Ok(out)
}

/// Captures all connected displays directly into top-down BGRA8 frames (zero RGBA<->BGRA double
/// swizzle on Windows; parallel capture + in-place BGRA conversion on macOS/other) while
/// concurrently collecting visible top-level window bounds for snap selection.
#[cfg(not(target_os = "windows"))]
pub fn capture_all_monitors_bgra() -> Result<Vec<CapturedMonitorBgra>> {
    struct RawBgraCapture {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        scale_factor: f32,
        is_primary: bool,
        bgra: RgbaImage,
    }

    fn capture_one(m: xcap::Monitor) -> Result<RawBgraCapture> {
        let rgba = m.capture_image().map_err(|err| {
            anyhow::Error::new(err)
                .context(format!("failed to capture display {:?}", m.name().ok()))
        })?;
        let scale_factor = m
            .scale_factor()
            .ok()
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);
        let fallback_scale = scale_factor.max(1.0);
        let width =
            m.width().ok().filter(|&w| w > 0).unwrap_or_else(|| {
                ((rgba.width() as f32) / fallback_scale).round().max(1.0) as u32
            });
        let height =
            m.height().ok().filter(|&h| h > 0).unwrap_or_else(|| {
                ((rgba.height() as f32) / fallback_scale).round().max(1.0) as u32
            });
        Ok(RawBgraCapture {
            x: m.x().unwrap_or(0),
            y: m.y().unwrap_or(0),
            width,
            height,
            scale_factor,
            is_primary: m.is_primary().unwrap_or(false),
            bgra: rgba_to_bgra_in_place(rgba),
        })
    }

    let (all_windows, raw_captures, last_err) = std::thread::scope(|scope| {
        let win_handle = scope.spawn(collect_visible_window_rects);
        let monitors = xcap::Monitor::all().context("failed to enumerate displays");
        let (raws, last_err) = match monitors {
            Ok(monitors) => {
                let mut raws = Vec::with_capacity(monitors.len());
                let mut last_err = None;
                if monitors.len() <= 1 {
                    for m in monitors {
                        match capture_one(m) {
                            Ok(cap) => raws.push(cap),
                            Err(err) => last_err = Some(err),
                        }
                    }
                } else {
                    let handles: Vec<_> = monitors
                        .into_iter()
                        .map(|m| scope.spawn(move || capture_one(m)))
                        .collect();
                    for handle in handles {
                        match handle.join() {
                            Ok(Ok(cap)) => raws.push(cap),
                            Ok(Err(err)) => last_err = Some(err),
                            Err(_) => {
                                last_err = Some(anyhow::anyhow!("display capture thread panicked"));
                            }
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

#[cfg(target_os = "windows")]
fn collect_visible_window_rects() -> Vec<(i32, i32, u32, u32)> {
    suntools_platform::collect_visible_window_rects().unwrap_or_default()
}

#[cfg(not(target_os = "windows"))]
fn collect_visible_window_rects() -> Vec<(i32, i32, u32, u32)> {
    // `xcap::Window::all()` already yields windows front-to-back on macOS
    // (`CGWindowListCopyWindowInfo`), avoiding an O(N^2) re-enumeration per window via `w.z()`.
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
    find_qr_codes(img, true)
        .into_iter()
        .next()
        .map(|s| s.trim().to_string())
}

/// Return the original contents of every readable QR code, including whitespace.
pub fn decode_qr_codes(img: &RgbaImage) -> Vec<String> {
    find_qr_codes(img, false)
}

fn decode_qr_from_gray_fn(
    w: usize,
    h: usize,
    first_only: bool,
    f: impl FnMut(usize, usize) -> u8,
) -> Vec<String> {
    let mut codes = Vec::new();
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, f);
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

fn decode_qr_with_quiet_zone(
    gray: &[u8],
    w: usize,
    h: usize,
    pad: usize,
    first_only: bool,
) -> Vec<String> {
    let (Some(pw), Some(ph)) = (
        pad.checked_mul(2).and_then(|p| w.checked_add(p)),
        pad.checked_mul(2).and_then(|p| h.checked_add(p)),
    ) else {
        return Vec::new();
    };
    decode_qr_from_gray_fn(pw, ph, first_only, |x, y| {
        if x < pad || y < pad || x >= pad + w || y >= pad + h {
            255
        } else {
            gray[(y - pad) * w + (x - pad)]
        }
    })
}

fn find_qr_codes(img: &RgbaImage, first_only: bool) -> Vec<String> {
    if img.width() < 16 || img.height() < 16 {
        return Vec::new();
    }
    let w = img.width() as usize;
    let h = img.height() as usize;
    let Some(pixel_count) = w.checked_mul(h) else {
        return Vec::new();
    };
    let pixels = img.as_raw().as_chunks::<4>().0;
    if pixels.len() < pixel_count {
        return Vec::new();
    }

    // Build white-composite grayscale once in a contiguous SIMD-friendly pass so Pass 0 and
    // quiet-zone / inverted fallback passes reuse the same buffer without recomputing luma.
    let mut gray_white = vec![0u8; pixel_count];
    let mut has_transparency = false;
    for (px, dst) in pixels[..pixel_count].iter().zip(gray_white.iter_mut()) {
        let [r, g, b, a] = px.map(u32::from);
        let gray = (r * 299 + g * 587 + b * 114) / 1000;
        *dst = if a == 255 {
            gray as u8
        } else {
            has_transparency = true;
            (255 - (255 - gray) * a / 255) as u8
        };
    }

    // Pass 0: default white-background composite.
    let codes = decode_qr_from_gray_fn(w, h, first_only, |x, y| gray_white[y * w + x]);
    if !codes.is_empty() {
        return codes;
    }

    let pad = (w.min(h) / 10).clamp(16, 64);

    // Fallback 1: add white quiet-zone border for tightly cropped QR codes.
    let codes = decode_qr_with_quiet_zone(&gray_white, w, h, pad, first_only);
    if !codes.is_empty() {
        return codes;
    }

    // Fallback 2: invert grayscale in place for dark-mode light-on-dark QR codes (direct + quiet-zone).
    for v in &mut gray_white {
        *v = 255 - *v;
    }
    let codes = decode_qr_from_gray_fn(w, h, first_only, |x, y| gray_white[y * w + x]);
    if !codes.is_empty() {
        return codes;
    }
    let codes = decode_qr_with_quiet_zone(&gray_white, w, h, pad, first_only);
    if !codes.is_empty() {
        return codes;
    }

    // Fallback 3: for images with transparency (e.g. white QR modules on transparent PNG),
    // composite over black and invert in place so white modules become dark on white.
    if has_transparency {
        for (px, dst) in pixels[..pixel_count].iter().zip(gray_white.iter_mut()) {
            let [r, g, b, a] = px.map(u32::from);
            let gray = (r * 299 + g * 587 + b * 114) / 1000;
            let on_black = (gray * a / 255) as u8;
            *dst = 255 - on_black;
        }
        let codes = decode_qr_from_gray_fn(w, h, first_only, |x, y| gray_white[y * w + x]);
        if !codes.is_empty() {
            return codes;
        }
        let codes = decode_qr_with_quiet_zone(&gray_white, w, h, pad, first_only);
        if !codes.is_empty() {
            return codes;
        }
    }

    Vec::new()
}

/// A text pin must have a usable font. Never open a blank card on font failure.
pub fn render_text_card_rgba(text: &str, dark: bool) -> Result<RgbaImage> {
    let fonts = annotate::system_fonts()?;
    let font_size = 18.0_f32;
    let line_height = 28.0_f32;
    let pad_x = 24.0_f32;
    let pad_y = 20.0_f32;
    let max_card_width = 680.0_f32;
    let max_text_width = max_card_width - pad_x * 2.0 - 4.0;
    let max_lines = 28usize;

    let mut lines: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut raw_iter = text.lines().peekable();
    while let Some(raw_line) = raw_iter.next() {
        if lines.len() >= max_lines {
            truncated = true;
            break;
        }
        if raw_line.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for ch in raw_line.chars() {
            if ch == '\r' {
                continue;
            }
            let prev_len = cur.len();
            cur.push(ch);
            if prev_len > 0 && annotate::measure_text_width(fonts, &cur, font_size) > max_text_width
            {
                cur.truncate(prev_len);
                lines.push(std::mem::take(&mut cur));
                if lines.len() >= max_lines {
                    truncated = true;
                    break;
                }
                cur.push(ch);
            }
        }
        if truncated {
            break;
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        if lines.len() >= max_lines && raw_iter.peek().is_some() {
            truncated = true;
            break;
        }
    }
    if lines.is_empty() {
        lines.push(" ".into());
    } else if truncated && let Some(last) = lines.last_mut() {
        loop {
            let mut candidate = last.clone();
            candidate.push('…');
            if last.is_empty()
                || annotate::measure_text_width(fonts, &candidate, font_size) <= max_text_width
            {
                *last = candidate;
                break;
            }
            last.pop();
        }
    }

    let max_line_width = lines
        .iter()
        .map(|l| annotate::measure_text_width(fonts, l, font_size))
        .fold(0.0_f32, f32::max);

    let width = (max_line_width + pad_x * 2.0 + 2.0)
        .clamp(240.0, max_card_width)
        .ceil() as u32;
    let max_card_height = (max_lines as f32) * line_height + pad_y * 2.0;
    let height = ((lines.len() as f32) * line_height + pad_y * 2.0)
        .clamp(80.0, max_card_height)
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
                fonts,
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

/// Asymmetric gap-bridge hysteresis for automatic window snapping.
///
/// Moving into a smaller or sibling window snaps immediately (returns `false`), whereas suddenly
/// falling back from a focused small window to an enclosing background window (>= 2.6x area and
/// covering >= 68% of the current rect) returns `true` so the caller can wait briefly before
/// expanding and eliminate hover flicker across tight window borders.
pub fn should_defer_snap_expansion(current: Rect2D, next: Rect2D) -> bool {
    const MIN_TARGET_AREA: f32 = 19_200.0; // 160x120 logical px
    const EXPANSION_AREA_RATIO: f32 = 2.6;
    const CONTAINMENT_RATIO: f32 = 0.68;

    let cur = current.normalized();
    let nxt = next.normalized();
    let cur_area = cur.w * cur.h;
    let nxt_area = nxt.w * nxt.h;
    if cur_area <= 0.0 || nxt_area < MIN_TARGET_AREA {
        return false;
    }
    if nxt_area < cur_area * EXPANSION_AREA_RATIO {
        return false;
    }
    let il = cur.x.max(nxt.x);
    let it = cur.y.max(nxt.y);
    let ir = (cur.x + cur.w).min(nxt.x + nxt.w);
    let ib = (cur.y + cur.h).min(nxt.y + nxt.h);
    let inter_area = (ir - il).max(0.0) * (ib - it).max(0.0);
    inter_area / cur_area >= CONTAINMENT_RATIO
}

#[inline]
fn swap_rb_slice(raw: &mut [u8]) {
    // Word-level bit-twiddling enables LLVM SIMD auto-vectorization (SSE/AVX2/NEON).
    for px in raw.as_chunks_mut::<4>().0 {
        let v = u32::from_le_bytes(*px);
        let swapped = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
        *px = swapped.to_le_bytes();
    }
}

#[inline]
fn swap_rb_copy_slice(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    for (s, d) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let v = u32::from_le_bytes(*s);
        let swapped = (v & 0xFF00_FF00) | ((v & 0x00FF_0000) >> 16) | ((v & 0x0000_00FF) << 16);
        *d = swapped.to_le_bytes();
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

fn swap_rb_copy_image(raw_src: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    const PARALLEL_THRESHOLD_BYTES: usize = 1024 * 1024 * 4;
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
    anyhow::ensure!(raw_src.len() >= len, "pixel buffer truncated");
    let src_slice = &raw_src[..len];

    let mut out: Vec<u8> = Vec::with_capacity(len);
    let spare = &mut out.spare_capacity_mut()[..len];

    if len >= PARALLEL_THRESHOLD_BYTES {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1);
        if threads > 1 {
            let pixels = len / 4;
            let chunk_bytes = pixels.div_ceil(threads) * 4;
            std::thread::scope(|scope| {
                for (s_chunk, d_chunk) in src_slice
                    .chunks(chunk_bytes)
                    .zip(spare.chunks_mut(chunk_bytes))
                {
                    scope.spawn(move || {
                        // SAFETY: `d_chunk` is exclusively owned and fully initialized before `set_len`.
                        let d_bytes = unsafe {
                            std::slice::from_raw_parts_mut(
                                d_chunk.as_mut_ptr().cast::<u8>(),
                                d_chunk.len(),
                            )
                        };
                        swap_rb_copy_slice(s_chunk, d_bytes);
                    });
                }
            });
            // SAFETY: every byte in `0..len` was initialized above.
            unsafe {
                out.set_len(len);
            }
            return RgbaImage::from_raw(width, height, out)
                .ok_or_else(|| anyhow::anyhow!("swizzled output dimensions mismatch"));
        }
    }

    // SAFETY: `spare` covers `0..len` and `len` is a multiple of 4 (`width * height * 4`).
    let d_bytes = unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast::<u8>(), len) };
    swap_rb_copy_slice(src_slice, d_bytes);
    unsafe {
        out.set_len(len);
    }
    RgbaImage::from_raw(width, height, out)
        .ok_or_else(|| anyhow::anyhow!("swizzled output dimensions mismatch"))
}

/// Converts an `RgbaImage` (R, G, B, A) into a BGRA-ordered `RgbaImage` required by GPUI
/// `RenderImage` in a single copy+swizzle pass (multi-threaded for >= 1 MP images), avoiding
/// the extra full-frame read/write pass of `clone()` + in-place swap.
pub fn rgba_to_bgra(src: &RgbaImage) -> RgbaImage {
    swap_rb_copy_image(src.as_raw(), src.width(), src.height())
        .expect("BGRA output length matches source RGBA dimensions")
}

/// Converts raw BGRA8 bytes (e.g. from GPUI's `RenderImage::as_bytes(0)`) into a straight RGBA8
/// `RgbaImage` in a single copy+swizzle pass (multi-threaded for >= 1 MP images).
pub fn bgra_bytes_to_rgba(bgra: &[u8], width: u32, height: u32) -> Result<RgbaImage> {
    swap_rb_copy_image(bgra, width, height)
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
    let x2 = ((f64::from(x_f) + f64::from(w_f))
        .ceil()
        .min(f64::from(src_w)) as u32)
        .min(src_w);
    let y2 = ((f64::from(y_f) + f64::from(h_f))
        .ceil()
        .min(f64::from(src_h)) as u32)
        .min(src_h);
    let w = x2.saturating_sub(x);
    let h = y2.saturating_sub(y);
    if w == 0 || h == 0 {
        anyhow::bail!("selection area is empty");
    }
    Ok((x, y, w, h))
}

/// Crops `src` to `rect` (adjusting width/height for negative offsets and clamping safely to
/// image bounds) and returns `(cropped_image, actual_origin_x, actual_origin_y)`.
pub fn crop_rgba_with_origin(src: &RgbaImage, rect: Rect2D) -> Result<(RgbaImage, u32, u32)> {
    let (x, y, w, h) = clamp_crop_bounds(src.width(), src.height(), rect)?;
    let src_stride = (src.width() as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!("image stride overflow"))?;
    let row_bytes = (w as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!("crop stride overflow"))?;
    let x_bytes = (x as usize)
        .checked_mul(4)
        .ok_or_else(|| anyhow::anyhow!("crop offset overflow"))?;
    let mut out = RgbaImage::new(w, h);
    let out_raw = out.as_mut();
    let src_raw = src.as_raw();
    for row in 0..h {
        let src_start = (y as usize)
            .checked_add(row as usize)
            .and_then(|r| r.checked_mul(src_stride))
            .and_then(|o| o.checked_add(x_bytes))
            .ok_or_else(|| anyhow::anyhow!("source crop offset overflow"))?;
        let dst_start = (row as usize)
            .checked_mul(row_bytes)
            .ok_or_else(|| anyhow::anyhow!("destination crop offset overflow"))?;
        out_raw[dst_start..dst_start + row_bytes]
            .copy_from_slice(&src_raw[src_start..src_start + row_bytes]);
    }
    Ok((out, x, y))
}

/// Crops a BGRA8 buffer to `rect` directly into a BGRA8 `RgbaImage` with zero channel swizzle
/// (multi-threaded for >= 1 MP crops), ideal when feeding GPUI `RenderImage` directly (e.g. Pin).
pub fn crop_bgra_with_origin(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    rect: Rect2D,
) -> Result<(RgbaImage, u32, u32)> {
    const PARALLEL_THRESHOLD_BYTES: usize = 1024 * 1024 * 4;
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
    anyhow::ensure!(bgra.len() >= expected, "BGRA buffer truncated");
    let (x, y, w, h) = clamp_crop_bounds(src_w, src_h, rect)?;
    let row_bytes = (w as usize) * 4;
    let total_bytes = row_bytes
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("crop buffer size overflow"))?;
    let src_stride = (src_w as usize) * 4;
    let x_bytes = (x as usize) * 4;
    let y_start = y as usize;

    let mut out_vec: Vec<u8> = Vec::with_capacity(total_bytes);
    let spare = &mut out_vec.spare_capacity_mut()[..total_bytes];

    let rows = h as usize;
    let threads = if total_bytes >= PARALLEL_THRESHOLD_BYTES && rows >= 8 {
        std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1)
    } else {
        1
    };

    if threads > 1 {
        let rows_per_chunk = rows.div_ceil(threads);
        let chunk_bytes = rows_per_chunk * row_bytes;
        std::thread::scope(|scope| {
            for (chunk_idx, dst_chunk) in spare.chunks_mut(chunk_bytes).enumerate() {
                let row_begin = chunk_idx * rows_per_chunk;
                let chunk_rows = dst_chunk.len() / row_bytes;
                scope.spawn(move || {
                    // SAFETY: each row slice inside `dst_chunk` is written completely before `set_len`.
                    let dst_bytes = unsafe {
                        std::slice::from_raw_parts_mut(
                            dst_chunk.as_mut_ptr().cast::<u8>(),
                            dst_chunk.len(),
                        )
                    };
                    for local_r in 0..chunk_rows {
                        let src_row = y_start + row_begin + local_r;
                        let src_start = src_row * src_stride + x_bytes;
                        let dst_start = local_r * row_bytes;
                        dst_bytes[dst_start..dst_start + row_bytes]
                            .copy_from_slice(&bgra[src_start..src_start + row_bytes]);
                    }
                });
            }
        });
    } else {
        // SAFETY: `spare` covers `0..total_bytes` and every row is written completely.
        let dst_bytes =
            unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast::<u8>(), total_bytes) };
        for row in 0..rows {
            let src_start = (y_start + row) * src_stride + x_bytes;
            let dst_start = row * row_bytes;
            dst_bytes[dst_start..dst_start + row_bytes]
                .copy_from_slice(&bgra[src_start..src_start + row_bytes]);
        }
    }

    // SAFETY: all `total_bytes` bytes were initialized above.
    unsafe {
        out_vec.set_len(total_bytes);
    }
    let out = RgbaImage::from_raw(w, h, out_vec)
        .ok_or_else(|| anyhow::anyhow!("cropped BGRA output dimensions mismatch"))?;
    Ok((out, x, y))
}

/// Crops a BGRA8 buffer to `rect` and converts only the cropped region back to straight RGBA8
/// in a single copy+swizzle pass (multi-threaded for >= 1 MP crops to accelerate 4K exports).
pub fn crop_bgra_to_rgba_with_origin(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    rect: Rect2D,
) -> Result<(RgbaImage, u32, u32)> {
    const PARALLEL_THRESHOLD_BYTES: usize = 1024 * 1024 * 4;
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("image dimensions overflow"))?;
    anyhow::ensure!(bgra.len() >= expected, "BGRA buffer truncated");
    let (x, y, w, h) = clamp_crop_bounds(src_w, src_h, rect)?;
    let row_bytes = (w as usize) * 4;
    let total_bytes = row_bytes
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow::anyhow!("crop buffer size overflow"))?;
    let src_stride = (src_w as usize) * 4;
    let x_bytes = (x as usize) * 4;
    let y_start = y as usize;

    let mut out_vec: Vec<u8> = Vec::with_capacity(total_bytes);
    let spare = &mut out_vec.spare_capacity_mut()[..total_bytes];

    let rows = h as usize;
    let threads = if total_bytes >= PARALLEL_THRESHOLD_BYTES && rows >= 8 {
        std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1)
    } else {
        1
    };

    if threads > 1 {
        let rows_per_chunk = rows.div_ceil(threads);
        let chunk_bytes = rows_per_chunk * row_bytes;
        std::thread::scope(|scope| {
            for (chunk_idx, dst_chunk) in spare.chunks_mut(chunk_bytes).enumerate() {
                let row_begin = chunk_idx * rows_per_chunk;
                let chunk_rows = dst_chunk.len() / row_bytes;
                scope.spawn(move || {
                    // SAFETY: each row slice inside `dst_chunk` is written completely before `set_len`.
                    let dst_bytes = unsafe {
                        std::slice::from_raw_parts_mut(
                            dst_chunk.as_mut_ptr().cast::<u8>(),
                            dst_chunk.len(),
                        )
                    };
                    for local_r in 0..chunk_rows {
                        let src_row = y_start + row_begin + local_r;
                        let src_start = src_row * src_stride + x_bytes;
                        let dst_start = local_r * row_bytes;
                        swap_rb_copy_slice(
                            &bgra[src_start..src_start + row_bytes],
                            &mut dst_bytes[dst_start..dst_start + row_bytes],
                        );
                    }
                });
            }
        });
    } else {
        // SAFETY: `spare` covers `0..total_bytes` and every row is written completely.
        let dst_bytes =
            unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast::<u8>(), total_bytes) };
        for row in 0..rows {
            let src_start = (y_start + row) * src_stride + x_bytes;
            let dst_start = row * row_bytes;
            swap_rb_copy_slice(
                &bgra[src_start..src_start + row_bytes],
                &mut dst_bytes[dst_start..dst_start + row_bytes],
            );
        }
    }

    // SAFETY: all `total_bytes` bytes were initialized above.
    unsafe {
        out_vec.set_len(total_bytes);
    }
    let out = RgbaImage::from_raw(w, h, out_vec)
        .ok_or_else(|| anyhow::anyhow!("cropped RGBA output dimensions mismatch"))?;
    Ok((out, x, y))
}

enum SaveFormat {
    Png,
    Jpeg,
    WebP,
    Bmp,
    Tiff,
}

fn composite_rgba_over_white(img: &RgbaImage) -> image::RgbImage {
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (src_px, dst_px) in img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgb.as_mut().as_chunks_mut::<3>().0.iter_mut())
    {
        let a = src_px[3] as u32;
        if a == 255 {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
        } else if a == 0 {
            *dst_px = [255, 255, 255];
        } else {
            let inv = 255 - a;
            dst_px[0] = ((src_px[0] as u32 * a + 255 * inv + 127) / 255) as u8;
            dst_px[1] = ((src_px[1] as u32 * a + 255 * inv + 127) / 255) as u8;
            dst_px[2] = ((src_px[2] as u32 * a + 255 * inv + 127) / 255) as u8;
        }
    }
    rgb
}

struct TempFileGuard(Option<std::path::PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn create_sibling_temp_file(target: &Path) -> Result<(std::fs::File, std::path::PathBuf)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image");
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{stem}.{pid}.{seq}.tmp"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to create temp file near {}", target.display())
                });
            }
        }
    }
    anyhow::bail!(
        "failed to allocate unique temp file near {}",
        target.display()
    )
}

/// Saves an `RgbaImage` to disk atomically via a sibling temporary file, inferring format from
/// extension (PNG, JPG/JPEG, WebP, BMP, TIFF; default PNG when no extension is present).
/// Uses buffered fast-compression PNG encoding for sub-100ms 4K screenshot saves.
pub fn save_rgba(img: &RgbaImage, path: &Path) -> Result<()> {
    use std::io::Write as _;

    let format = match path.extension() {
        None => SaveFormat::Png,
        Some(os_ext) => {
            let ext = os_ext
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("unsupported non-UTF-8 image extension"))?;
            match ext.to_ascii_lowercase().as_str() {
                "png" => SaveFormat::Png,
                "jpg" | "jpeg" => SaveFormat::Jpeg,
                "webp" => SaveFormat::WebP,
                "bmp" => SaveFormat::Bmp,
                "tif" | "tiff" => SaveFormat::Tiff,
                other => anyhow::bail!("unsupported image format extension: .{other}"),
            }
        }
    };

    let (file, tmp_path) = create_sibling_temp_file(path)?;
    let mut guard = TempFileGuard(Some(tmp_path.clone()));
    {
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, file);
        match format {
            SaveFormat::Jpeg => {
                let rgb = composite_rgba_over_white(img);
                rgb.write_to(&mut writer, ImageFormat::Jpeg)
                    .with_context(|| format!("failed to save JPEG to {}", path.display()))?;
            }
            SaveFormat::WebP => {
                img.write_to(&mut writer, ImageFormat::WebP)
                    .with_context(|| format!("failed to save WebP to {}", path.display()))?;
            }
            SaveFormat::Bmp => {
                img.write_to(&mut writer, ImageFormat::Bmp)
                    .with_context(|| format!("failed to save BMP to {}", path.display()))?;
            }
            SaveFormat::Tiff => {
                img.write_to(&mut writer, ImageFormat::Tiff)
                    .with_context(|| format!("failed to save TIFF to {}", path.display()))?;
            }
            SaveFormat::Png => {
                use image::ImageEncoder as _;
                use image::codecs::png::{CompressionType, FilterType, PngEncoder};
                let encoder = PngEncoder::new_with_quality(
                    &mut writer,
                    CompressionType::Fast,
                    FilterType::Sub,
                );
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
        writer
            .flush()
            .with_context(|| format!("failed to flush image data for {}", path.display()))?;
    }

    std::fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to commit saved image to {}", path.display()))?;
    guard.0 = None;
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
    fn parallel_single_pass_bgra_copy_and_crop_match_scalar() {
        let (w, h) = (1027u32, 1025u32);
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..(w * h) {
            raw.push((i & 0xFF) as u8);
            raw.push(((i >> 8) & 0xFF) as u8);
            raw.push(((i.wrapping_mul(37)) & 0xFF) as u8);
            raw.push(255);
        }
        let src = RgbaImage::from_raw(w, h, raw).unwrap();
        let bgra = rgba_to_bgra(&src);
        let rect = Rect2D {
            x: 13.0,
            y: 7.0,
            w: 1010.0,
            h: 1012.0,
        };
        let (rgba_crop, rx, ry) = crop_rgba_with_origin(&src, rect).unwrap();
        let (bgra_crop, bx, by) = crop_bgra_to_rgba_with_origin(bgra.as_raw(), w, h, rect).unwrap();
        assert_eq!((rx, ry), (bx, by));
        assert_eq!(rgba_crop.as_raw(), bgra_crop.as_raw());
    }

    #[test]
    fn snap_expansion_hysteresis_defers_only_enclosing_large_fallbacks() {
        let small = Rect2D {
            x: 100.0,
            y: 100.0,
            w: 200.0,
            h: 120.0,
        };
        let enclosing_large = Rect2D {
            x: 0.0,
            y: 0.0,
            w: 1200.0,
            h: 800.0,
        };
        assert!(should_defer_snap_expansion(small, enclosing_large));
        // Moving from large to small snaps immediately.
        assert!(!should_defer_snap_expansion(enclosing_large, small));
        // Moving to a non-overlapping larger sibling snaps immediately.
        let sibling_large = Rect2D {
            x: 400.0,
            y: 0.0,
            w: 900.0,
            h: 800.0,
        };
        assert!(!should_defer_snap_expansion(small, sibling_large));
    }

    #[test]
    fn annotation_stack_revision_tracks_all_mutations() {
        let mut stack = AnnotationStack::new();
        assert_eq!(stack.revision(), 0);
        stack.push(Annotation {
            kind: AnnotationKind::Rect {
                rect: Rect2D {
                    x: 1.0,
                    y: 2.0,
                    w: 10.0,
                    h: 10.0,
                },
            },
            color: ColorRgba::WHITE,
            stroke_width: 2.0,
        });
        let r1 = stack.revision();
        assert!(r1 > 0);
        assert!(stack.undo());
        let r2 = stack.revision();
        assert!(r2 > r1);
        assert!(stack.redo());
        let r3 = stack.revision();
        assert!(r3 > r2);
        stack.clear();
        assert!(stack.revision() > r3);
        let r4 = stack.revision();
        stack.clear(); // No-op clear does not bump revision.
        assert_eq!(stack.revision(), r4);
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

    #[test]
    fn crop_fractional_dpi_retains_right_and_bottom_pixel() {
        let src = RgbaImage::from_fn(30, 30, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        let (cropped, ox, oy) = crop_rgba_with_origin(
            &src,
            Rect2D {
                x: 10.7,
                y: 10.7,
                w: 10.7,
                h: 10.7,
            },
        )
        .unwrap();
        assert_eq!((ox, oy), (10, 10));
        // Right/bottom edge is 21.4 -> ceil 22 -> width/height must be 12 (pixels 10..=21).
        assert_eq!(cropped.dimensions(), (12, 12));
        assert_eq!(cropped.get_pixel(11, 11).0, [21, 21, 0, 255]);
    }

    #[test]
    fn build_snap_rects_handles_extreme_i32_coordinates_without_overflow() {
        let rects = build_snap_rects(
            i32::MAX,
            i32::MAX,
            1920,
            1080,
            &[(i32::MIN, i32::MIN, 500, 500)],
        );
        assert!(rects.is_empty());
    }

    #[test]
    fn save_rgba_supports_formats_composites_jpeg_white_and_rejects_unknown_ext() {
        let dir = std::env::temp_dir().join(format!("suntools_save_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut img = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 0]));
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));

        // JPEG composites transparent pixels over white instead of turning them black.
        let jpg_path = dir.join("out.jpg");
        save_rgba(&img, &jpg_path).unwrap();
        let reloaded = image::open(&jpg_path).unwrap().to_rgb8();
        let bg_px = reloaded.get_pixel(3, 3).0;
        assert!(
            bg_px[0] > 240 && bg_px[1] > 240 && bg_px[2] > 240,
            "expected white background in JPEG, got {bg_px:?}"
        );

        // Explicit BMP, TIFF, WebP, PNG, and overwrite succeed.
        for name in ["out.bmp", "out.tiff", "out.webp", "out.png"] {
            let p = dir.join(name);
            save_rgba(&img, &p).unwrap();
            save_rgba(&img, &p).unwrap();
            assert!(image::open(&p).is_ok(), "failed to re-open {name}");
        }

        // Unknown extension returns an error instead of silently writing PNG bytes.
        let bad = dir.join("out.unknown_fmt");
        assert!(save_rgba(&img, &bad).is_err());
        assert!(!bad.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn render_text_card_measures_wide_ascii_and_preserves_28_line_padding() {
        let Ok(_) = annotate::system_fonts() else {
            return;
        };
        let wide = "W".repeat(80);
        let card_wide = render_text_card_rgba(&wide, false).unwrap();
        assert!(card_wide.width() <= 680);
        // Must have wrapped into >= 2 lines so height > single-line minimum (80px).
        assert!(card_wide.height() >= 80);

        let lines_28 = (1..=28)
            .map(|i| format!("Line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let card_28 = render_text_card_rgba(&lines_28, true).unwrap();
        // 28 * 28 + 20 * 2 = 824px (no clipping at 820px).
        assert_eq!(card_28.height(), 824);

        let lines_35 = (1..=35)
            .map(|i| format!("Line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let card_35 = render_text_card_rgba(&lines_35, true).unwrap();
        assert_eq!(card_35.height(), 824);
    }

    #[test]
    fn qr_fallbacks_decode_tight_crop_inverted_and_white_on_transparent() {
        // ISO/IEC 18004 Annex I Version 1-M QR matrix encoding "01234567" (21x21).
        const QR_ANNEX_I: [&str; 21] = [
            "#######..#.##.#######",
            "#.....#..####.#.....#",
            "#.###.#.#.....#.###.#",
            "#.###.#.##....#.###.#",
            "#.###.#.#.###.#.###.#",
            "#.....#.#...#.#.....#",
            "#######.#.#.#.#######",
            "........#..##........",
            "#.#####..#..#.#####..",
            "...#.#.##.#.#..#.##..",
            "..#...##.#.#.#..#####",
            "....#....#.....####..",
            "...######..#.#..#....",
            "........#.#####..##..",
            "#######..##.#.##.....",
            "#.....#.#.#####...#.#",
            "#.###.#.#...#..#.##..",
            "#.###.#.##..#..#.....",
            "#.###.#.#.##.#..#.#..",
            "#.....#........##.##.",
            "#######.####.#..#.#..",
        ];
        let scale = 4u32;
        let render = |dark_px: [u8; 4], light_px: [u8; 4], margin_modules: u32| {
            let dim = (21 + margin_modules * 2) * scale;
            RgbaImage::from_fn(dim, dim, |x, y| {
                let mx = x / scale;
                let my = y / scale;
                if mx < margin_modules
                    || my < margin_modules
                    || mx >= margin_modules + 21
                    || my >= margin_modules + 21
                {
                    return image::Rgba(light_px);
                }
                let row = QR_ANNEX_I[(my - margin_modules) as usize].as_bytes();
                if row[(mx - margin_modules) as usize] == b'#' {
                    image::Rgba(dark_px)
                } else {
                    image::Rgba(light_px)
                }
            })
        };

        // 1. Tightly cropped black-on-white (0px quiet zone) -> quiet-zone fallback.
        let tight = render([0, 0, 0, 255], [255, 255, 255, 255], 0);
        assert_eq!(decode_qr(&tight).as_deref(), Some("01234567"));

        // 2. Inverted dark-mode QR (light modules on dark background, with & without quiet zone).
        let inverted = render([245, 245, 245, 255], [20, 20, 24, 255], 4);
        assert_eq!(decode_qr(&inverted).as_deref(), Some("01234567"));
        let inverted_tight = render([245, 245, 245, 255], [20, 20, 24, 255], 0);
        assert_eq!(decode_qr(&inverted_tight).as_deref(), Some("01234567"));

        // 3. White modules on fully transparent background PNG (with & without quiet zone).
        let white_transparent = render([255, 255, 255, 255], [0, 0, 0, 0], 4);
        assert_eq!(decode_qr(&white_transparent).as_deref(), Some("01234567"));
        let white_transparent_tight = render([255, 255, 255, 255], [0, 0, 0, 0], 0);
        assert_eq!(
            decode_qr(&white_transparent_tight).as_deref(),
            Some("01234567")
        );
    }

    #[test]
    fn crop_bgra_and_bgra_bytes_to_rgba_preserve_pixels_without_double_swizzle() {
        let bgra_src = RgbaImage::from_fn(12, 10, |x, y| {
            // Stored in BGRA order: [B, G, R, A]
            image::Rgba([(x * 10) as u8, (y * 20) as u8, 200, 255])
        });
        let rect = Rect2D {
            x: 2.0,
            y: 3.0,
            w: 5.0,
            h: 4.0,
        };
        let (cropped_bgra, ox, oy) =
            crop_bgra_with_origin(bgra_src.as_raw(), 12, 10, rect).unwrap();
        assert_eq!((ox, oy), (2, 3));
        assert_eq!(cropped_bgra.dimensions(), (5, 4));
        assert_eq!(cropped_bgra.get_pixel(0, 0).0, [20, 60, 200, 255]);

        let rgba = bgra_bytes_to_rgba(cropped_bgra.as_raw(), 5, 4).unwrap();
        assert_eq!(rgba.get_pixel(0, 0).0, [200, 60, 20, 255]);
        assert!(bgra_bytes_to_rgba(&[0u8; 4], 5, 4).is_err());
    }
}
