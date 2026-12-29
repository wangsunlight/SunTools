use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use anyhow::{Result, anyhow};
use image::{Pixel as _, Rgb, RgbaImage};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, PixmapMut, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect2D {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect2D {
    pub fn normalized(self) -> Self {
        let (x, w) = if self.w < 0.0 {
            (self.x + self.w, -self.w)
        } else {
            (self.x, self.w)
        };
        let (y, h) = if self.h < 0.0 {
            (self.y + self.h, -self.h)
        } else {
            (self.y, self.h)
        };
        Self { x, y, w, h }
    }

    /// Normalize reverse drags before clipping all four sides to the viewport.
    pub fn clamped_to(self, width: f32, height: f32) -> Self {
        let n = self.normalized();
        let x = n.x.clamp(0., width);
        let y = n.y.clamp(0., height);
        let w = (n.x + n.w).clamp(x, width) - x;
        let h = (n.y + n.h).clamp(y, height) - y;
        Self { x, y, w, h }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    pub const fn from_rgb(rgb: u32) -> Self {
        let [_, r, g, b] = rgb.to_be_bytes();
        Self { r, g, b, a: 255 }
    }

    /// Use the same contrasting digits for live and exported number badges.
    pub fn badge_text_color(self) -> Self {
        if Rgb([self.r, self.g, self.b]).to_luma()[0] >= 128 {
            Self::from_rgb(0x171717)
        } else {
            Self::WHITE
        }
    }

    fn to_skia(self) -> Color {
        Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn to_u32_rgb(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }
}

/// Vector/raster annotation stored in overlay-local logical coordinates.
#[derive(Debug, Clone)]
pub enum AnnotationKind {
    Rect {
        rect: Rect2D,
    },
    Ellipse {
        rect: Rect2D,
    },
    Arrow {
        start: Point2D,
        end: Point2D,
    },
    Brush {
        points: Vec<Point2D>,
    },
    Mosaic {
        rect: Rect2D,
        block_size: u32,
    },
    Text {
        pos: Point2D,
        content: String,
        font_size: f32,
    },
    Badge {
        pos: Point2D,
        number: u32,
        radius: f32,
    },
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub kind: AnnotationKind,
    pub color: ColorRgba,
    pub stroke_width: f32,
}

/// Undo/redo stack for screenshot annotations.
#[derive(Debug, Clone)]
pub struct AnnotationStack {
    items: Arc<Vec<Annotation>>,
    redo: Vec<Annotation>,
    next_badge: u32,
    revision: u64,
}

impl Default for AnnotationStack {
    fn default() -> Self {
        Self::new()
    }
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            items: Arc::default(),
            redo: Vec::new(),
            next_badge: 1,
            revision: 0,
        }
    }

    /// Monotonically incremented whenever the committed annotations change, allowing the overlay
    /// renderer to reuse cached GPU vector paths without per-frame re-tessellation.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    /// Share completed strokes with the canvas and background exports.
    pub fn snapshot(&self) -> Arc<Vec<Annotation>> {
        Arc::clone(&self.items)
    }

    pub fn push(&mut self, ann: Annotation) {
        if let AnnotationKind::Badge { number, .. } = &ann.kind {
            self.next_badge = self.next_badge.max(number.saturating_add(1));
        }
        Arc::make_mut(&mut self.items).push(ann);
        self.redo.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn next_badge_number(&self) -> u32 {
        self.next_badge
    }

    pub fn undo(&mut self) -> bool {
        if let Some(last) = Arc::make_mut(&mut self.items).pop() {
            if matches!(last.kind, AnnotationKind::Badge { .. }) {
                let max_badge = self
                    .items
                    .iter()
                    .filter_map(|ann| match ann.kind {
                        AnnotationKind::Badge { number, .. } => Some(number),
                        _ => None,
                    })
                    .max();
                self.next_badge = max_badge.map_or(1, |n| n.saturating_add(1));
            }
            self.redo.push(last);
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(item) = self.redo.pop() {
            if let AnnotationKind::Badge { number, .. } = item.kind {
                self.next_badge = self.next_badge.max(number.saturating_add(1));
            }
            Arc::make_mut(&mut self.items).push(item);
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.items.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        if !self.items.is_empty() || !self.redo.is_empty() {
            self.revision = self.revision.wrapping_add(1);
        }
        self.items = Arc::default();
        self.redo.clear();
        self.next_badge = 1;
    }
}

fn is_fully_opaque(img: &RgbaImage) -> bool {
    img.as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .all(|px| px[3] == 255)
}

fn straight_to_premul_in_place(img: &mut RgbaImage) {
    for px in img.as_mut().as_chunks_mut::<4>().0.iter_mut() {
        let a = px[3] as u32;
        if a == 0 {
            *px = [0, 0, 0, 0];
        } else if a < 255 {
            px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
            px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
            px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
        }
    }
}

fn premul_to_straight_in_place(img: &mut RgbaImage) {
    for px in img.as_mut().as_chunks_mut::<4>().0.iter_mut() {
        let a = px[3] as u32;
        if a == 0 {
            *px = [0, 0, 0, 0];
        } else if a < 255 {
            let half = a / 2;
            px[0] = ((px[0] as u32 * 255 + half) / a).min(255) as u8;
            px[1] = ((px[1] as u32 * 255 + half) / a).min(255) as u8;
            px[2] = ((px[2] as u32 * 255 + half) / a).min(255) as u8;
        }
    }
}

/// Crops `source` (physical RGBA) using `crop_logical` and composites `annotations`
/// (in overlay logical coordinates) in exact stack order with DPI scaling `(scale_x, scale_y)`.
pub fn render_annotated_crop(
    source: &RgbaImage,
    crop_logical: Rect2D,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
) -> Result<RgbaImage> {
    let phys_rect = logical_to_phys_rect(crop_logical, scale_x, scale_y)?;
    let (base, crop_x, crop_y) = crate::crop_rgba_with_origin(source, phys_rect)?;
    composite_annotations(base, crop_x, crop_y, scale_x, scale_y, annotations)
}

/// Crops `bgra` (physical BGRA bytes, e.g. straight from GPUI's `RenderImage`) into an RGBA image
/// and composites `annotations` in stack order without keeping a duplicate full-screen RGBA buffer.
pub fn render_annotated_crop_bgra(
    bgra: &[u8],
    width: u32,
    height: u32,
    crop_logical: Rect2D,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
) -> Result<RgbaImage> {
    let phys_rect = logical_to_phys_rect(crop_logical, scale_x, scale_y)?;
    let (base, crop_x, crop_y) =
        crate::crop_bgra_to_rgba_with_origin(bgra, width, height, phys_rect)?;
    composite_annotations(base, crop_x, crop_y, scale_x, scale_y, annotations)
}

/// Crops `bgra` and composites `annotations` directly into a BGRA8 image ready for GPUI
/// `RenderImage`. When `annotations` is empty, crops raw BGRA bytes with zero channel swizzle.
pub fn render_annotated_crop_to_bgra(
    bgra: &[u8],
    width: u32,
    height: u32,
    crop_logical: Rect2D,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
) -> Result<RgbaImage> {
    if annotations.is_empty() {
        let phys_rect = logical_to_phys_rect(crop_logical, scale_x, scale_y)?;
        let (cropped, _, _) = crate::crop_bgra_with_origin(bgra, width, height, phys_rect)?;
        return Ok(cropped);
    }
    let rgba = render_annotated_crop_bgra(
        bgra,
        width,
        height,
        crop_logical,
        scale_x,
        scale_y,
        annotations,
    )?;
    Ok(crate::rgba_to_bgra_in_place(rgba))
}

fn logical_to_phys_rect(crop_logical: Rect2D, scale_x: f32, scale_y: f32) -> Result<Rect2D> {
    if !scale_x.is_finite() || !scale_y.is_finite() || scale_x <= 0.0 || scale_y <= 0.0 {
        anyhow::bail!("invalid scale factor ({scale_x}, {scale_y})");
    }
    let crop_n = crop_logical.normalized();
    Ok(Rect2D {
        x: crop_n.x * scale_x,
        y: crop_n.y * scale_y,
        w: crop_n.w * scale_x,
        h: crop_n.h * scale_y,
    })
}

fn composite_annotations(
    mut base: RgbaImage,
    crop_x: u32,
    crop_y: u32,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
) -> Result<RgbaImage> {
    if annotations.is_empty() {
        return Ok(base);
    }
    let ox = crop_x as f32;
    let oy = crop_y as f32;
    let scale = (scale_x + scale_y) * 0.5;
    let (img_w, img_h) = base.dimensions();

    let needs_font = annotations.iter().any(|ann| match &ann.kind {
        AnnotationKind::Text { content, .. } => !content.is_empty(),
        AnnotationKind::Badge { .. } => true,
        _ => false,
    });
    let fonts = if needs_font {
        Some(system_fonts()?)
    } else {
        None
    };

    // Captured screenshots are almost always opaque (alpha == 255), where straight RGBA and
    // premultiplied RGBA are identical. Translucent inputs are converted in place once so every
    // vector, text, badge, and mosaic operation runs zero-allocation directly on `base`.
    let opaque = is_fully_opaque(&base);
    if !opaque {
        straight_to_premul_in_place(&mut base);
    }

    // Single-pass compositing strictly in `annotations` stack order so mosaics obscure
    // earlier annotations and overlapping badges never bleed earlier digits through.
    for ann in annotations {
        match &ann.kind {
            AnnotationKind::Mosaic { rect, block_size } => {
                let rn = rect.normalized();
                if !rn.x.is_finite() || !rn.y.is_finite() || !rn.w.is_finite() || !rn.h.is_finite()
                {
                    continue;
                }
                let x0_f = f64::from(rn.x) * f64::from(scale_x) - f64::from(ox);
                let y0_f = f64::from(rn.y) * f64::from(scale_y) - f64::from(oy);
                let x1_f = (f64::from(rn.x) + f64::from(rn.w)) * f64::from(scale_x) - f64::from(ox);
                let y1_f = (f64::from(rn.y) + f64::from(rn.h)) * f64::from(scale_y) - f64::from(oy);
                let rx = x0_f.floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                let ry = y0_f.floor().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                let rx2 = x1_f.ceil().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                let ry2 = y1_f.ceil().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
                let rw = rx2.saturating_sub(rx);
                let rh = ry2.saturating_sub(ry);
                let bs = ((*block_size as f32) * scale).round().max(4.0) as u32;
                apply_mosaic_premul(&mut base, rx, ry, rw, rh, bs);
            }
            AnnotationKind::Text {
                pos,
                content,
                font_size,
            } => {
                if content.is_empty() {
                    continue;
                }
                if let Some(f) = fonts {
                    draw_text_premul(
                        &mut base,
                        f,
                        content,
                        pos.x * scale_x - ox,
                        pos.y * scale_y - oy,
                        *font_size * scale,
                        ann.color,
                    );
                }
            }
            AnnotationKind::Badge {
                pos,
                number,
                radius,
            } => {
                let cx = pos.x * scale_x - ox;
                let cy = pos.y * scale_y - oy;
                let r = (*radius * scale).max(6.0);
                if let Some(mut pm) = PixmapMut::from_bytes(base.as_mut(), img_w, img_h)
                    && let Some(path) = PathBuilder::from_circle(cx, cy, r)
                {
                    let mut paint = Paint {
                        anti_alias: true,
                        ..Default::default()
                    };
                    paint.set_color(ann.color.to_skia());
                    pm.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                if let Some(f) = fonts {
                    let label = number.to_string();
                    let size = (*radius * 1.25 * scale).max(10.0);
                    draw_badge_label_premul(
                        &mut base,
                        f,
                        &label,
                        cx,
                        cy,
                        r,
                        size,
                        ann.color.badge_text_color(),
                    );
                }
            }
            AnnotationKind::Rect { rect } => {
                if let Some(mut pm) = PixmapMut::from_bytes(base.as_mut(), img_w, img_h) {
                    let (paint, stroke) = vector_style(ann, scale);
                    let rn = rect.normalized();
                    if let Some(sk_rect) = tiny_skia::Rect::from_xywh(
                        rn.x * scale_x - ox,
                        rn.y * scale_y - oy,
                        (rn.w * scale_x).max(1.0),
                        (rn.h * scale_y).max(1.0),
                    ) {
                        let path = PathBuilder::from_rect(sk_rect);
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
            AnnotationKind::Ellipse { rect } => {
                if let Some(mut pm) = PixmapMut::from_bytes(base.as_mut(), img_w, img_h) {
                    let (paint, stroke) = vector_style(ann, scale);
                    let rn = rect.normalized();
                    if let Some(sk_rect) = tiny_skia::Rect::from_xywh(
                        rn.x * scale_x - ox,
                        rn.y * scale_y - oy,
                        (rn.w * scale_x).max(1.0),
                        (rn.h * scale_y).max(1.0),
                    ) && let Some(path) = PathBuilder::from_oval(sk_rect)
                    {
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
            AnnotationKind::Arrow { start, end } => {
                let x1 = start.x * scale_x - ox;
                let y1 = start.y * scale_y - oy;
                let x2 = end.x * scale_x - ox;
                let y2 = end.y * scale_y - oy;
                let dx = x2 - x1;
                let dy = y2 - y1;
                let len = dx.hypot(dy);
                if !len.is_finite() || len < 1e-3 {
                    continue;
                }
                if let Some(mut pm) = PixmapMut::from_bytes(base.as_mut(), img_w, img_h) {
                    let (paint, stroke) = vector_style(ann, scale);
                    let sw = if ann.stroke_width.is_finite() {
                        ann.stroke_width.max(0.0)
                    } else {
                        0.0
                    };
                    let head_len = (14.0 + sw * 2.0) * scale;
                    let spread = std::f32::consts::PI / 6.5;
                    let ux = dx / len;
                    let uy = dy / len;
                    let nx = -uy;
                    let ny = ux;
                    let head_depth = head_len * spread.cos();
                    let half_head_w = head_len * spread.sin();
                    let bx = x2 - ux * head_depth;
                    let by = y2 - uy * head_depth;
                    let lx = bx + nx * half_head_w;
                    let ly = by + ny * half_head_w;
                    let rx = bx - nx * half_head_w;
                    let ry = by - ny * half_head_w;

                    // Single filled polygon stops the shaft cleanly at the arrowhead base:
                    // sharp tip with no round-cap protrusion and no translucent double-blending.
                    let mut pb = PathBuilder::new();
                    if len > head_depth {
                        let hw = (stroke.width * 0.5).min(half_head_w * 0.95);
                        pb.move_to(x1 + nx * hw, y1 + ny * hw);
                        pb.line_to(bx + nx * hw, by + ny * hw);
                        pb.line_to(lx, ly);
                        pb.line_to(x2, y2);
                        pb.line_to(rx, ry);
                        pb.line_to(bx - nx * hw, by - ny * hw);
                        pb.line_to(x1 - nx * hw, y1 - ny * hw);
                        pb.close();
                    } else {
                        pb.move_to(x2, y2);
                        pb.line_to(lx, ly);
                        pb.line_to(rx, ry);
                        pb.close();
                    }
                    if let Some(path) = pb.finish() {
                        pm.fill_path(
                            &path,
                            &paint,
                            FillRule::Winding,
                            Transform::identity(),
                            None,
                        );
                    }
                }
            }
            AnnotationKind::Brush { points } => {
                if points.is_empty() {
                    continue;
                }
                if let Some(mut pm) = PixmapMut::from_bytes(base.as_mut(), img_w, img_h) {
                    let (paint, stroke) = vector_style(ann, scale);
                    let first = points[0];
                    let single_dot = points.len() == 1
                        || points
                            .iter()
                            .all(|p| (p.x - first.x).abs() < 1e-3 && (p.y - first.y).abs() < 1e-3);
                    if single_dot {
                        let cx = first.x * scale_x - ox;
                        let cy = first.y * scale_y - oy;
                        let r = (stroke.width * 0.5).max(0.5);
                        if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
                            pm.fill_path(
                                &path,
                                &paint,
                                FillRule::Winding,
                                Transform::identity(),
                                None,
                            );
                        }
                    } else {
                        let mut pb = PathBuilder::new();
                        pb.move_to(first.x * scale_x - ox, first.y * scale_y - oy);
                        for p in &points[1..] {
                            pb.line_to(p.x * scale_x - ox, p.y * scale_y - oy);
                        }
                        if let Some(path) = pb.finish() {
                            pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                        }
                    }
                }
            }
        }
    }

    if !opaque {
        premul_to_straight_in_place(&mut base);
    }
    Ok(base)
}

fn vector_style(ann: &Annotation, scale: f32) -> (Paint<'static>, Stroke) {
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color(ann.color.to_skia());

    let width = if ann.stroke_width.is_finite() {
        (ann.stroke_width * scale).max(1.0)
    } else {
        1.0
    };
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    (paint, stroke)
}

/// Applies block mosaic directly on a premultiplied RGBA8 buffer.
/// Averaging premultiplied channels produces the exact alpha-weighted color average so
/// transparent pixels never bleed dark fringes into adjacent opaque regions.
fn apply_mosaic_premul(img: &mut RgbaImage, rx: i32, ry: i32, rw: i32, rh: i32, block_size: u32) {
    if rw <= 0 || rh <= 0 {
        return;
    }
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = rx.clamp(0, w) as usize;
    let y0 = ry.clamp(0, h) as usize;
    let x1 = rx.saturating_add(rw).clamp(0, w) as usize;
    let y1 = ry.saturating_add(rh).clamp(0, h) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let bs = block_size.max(2) as usize;
    let stride = img.width() as usize * 4;
    let raw = img.as_mut();

    let mut by = y0;
    while by < y1 {
        let mut bx = x0;
        let by_end = (by + bs).min(y1);
        while bx < x1 {
            let bx_end = (bx + bs).min(x1);
            let mut sum = [0u64; 4];
            let count = ((by_end - by) * (bx_end - bx)) as u64;
            for y in by..by_end {
                let row_start = y * stride + bx * 4;
                let row_end = y * stride + bx_end * 4;
                for px in raw[row_start..row_end].as_chunks::<4>().0 {
                    sum[0] += px[0] as u64;
                    sum[1] += px[1] as u64;
                    sum[2] += px[2] as u64;
                    sum[3] += px[3] as u64;
                }
            }
            if count > 0 {
                let half = count / 2;
                let avg_a = ((sum[3] + half) / count).min(255) as u8;
                let avg = if avg_a == 0 {
                    [0, 0, 0, 0]
                } else {
                    [
                        ((sum[0] + half) / count).min(avg_a as u64) as u8,
                        ((sum[1] + half) / count).min(avg_a as u64) as u8,
                        ((sum[2] + half) / count).min(avg_a as u64) as u8,
                        avg_a,
                    ]
                };
                for y in by..by_end {
                    let row_start = y * stride + bx * 4;
                    let row_end = y * stride + bx_end * 4;
                    for px in raw[row_start..row_end].as_chunks_mut::<4>().0 {
                        *px = avg;
                    }
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
}

#[cfg(target_os = "macos")]
fn find_file_bounded(dir: &std::path::Path, filename: &str, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_file() && entry.file_name() == filename {
            out.push(path);
        } else if ft.is_dir() && depth > 0 {
            find_file_bounded(&path, filename, depth - 1, out);
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_mobile_asset_fonts(filename: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir("/System/Library/AssetsV2") else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("com_apple_MobileAsset_Font"))
        {
            find_file_bounded(&entry.path(), filename, 4, &mut found);
        }
    }
    found.sort();
    found
}

fn platform_font_groups() -> Vec<Vec<PathBuf>> {
    if cfg!(target_os = "windows") {
        let windir = std::env::var_os("WINDIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let fonts_dir = windir.join("Fonts");
        let group = |names: &[&str]| names.iter().map(|n| fonts_dir.join(n)).collect();
        vec![
            group(&["msyh.ttc", "msyhbd.ttc", "simhei.ttf", "simsun.ttc"]),
            group(&["segoeui.ttf", "arial.ttf"]),
            group(&["seguisym.ttf", "seguiemj.ttf"]),
        ]
    } else if cfg!(target_os = "macos") {
        let mut cjk = vec![PathBuf::from("/System/Library/Fonts/PingFang.ttc")];
        #[cfg(target_os = "macos")]
        cjk.extend(macos_mobile_asset_fonts("PingFang.ttc"));
        cjk.extend(
            [
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "/System/Library/Fonts/STHeiti Light.ttc",
                "/System/Library/Fonts/Supplemental/Songti.ttc",
            ]
            .into_iter()
            .map(PathBuf::from),
        );
        let latin = [
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let symbols = vec![PathBuf::from("/System/Library/Fonts/Apple Symbols.ttf")];
        vec![cjk, latin, symbols]
    } else {
        let cjk = [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansSC-Regular.otf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let latin = [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        let symbols = [
            "/usr/share/fonts/truetype/noto/NotoSansSymbols-Regular.ttf",
            "/usr/share/fonts/truetype/ancient-scripts/Symbola_hint.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect();
        vec![cjk, latin, symbols]
    }
}

fn load_font_from_paths(paths: &[PathBuf]) -> Result<FontArc> {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path)
            && let Ok(font) = FontArc::try_from_vec(bytes)
        {
            return Ok(font);
        }
    }
    Err(anyhow!(
        "no usable system font found among {} candidate paths",
        paths.len()
    ))
}

fn load_font_chain(groups: &[Vec<PathBuf>]) -> Result<Vec<FontArc>> {
    let mut chain = Vec::with_capacity(groups.len());
    let mut total_candidates = 0usize;
    for group in groups {
        total_candidates += group.len();
        if let Ok(font) = load_font_from_paths(group) {
            chain.push(font);
        }
    }
    if chain.is_empty() {
        Err(anyhow!(
            "no usable system font found among {total_candidates} candidate paths"
        ))
    } else {
        Ok(chain)
    }
}

/// Loads the system font fallback chain, caching only successful loads so transient errors can retry.
pub(crate) fn system_fonts() -> Result<&'static [FontArc]> {
    static FONTS: OnceLock<Vec<FontArc>> = OnceLock::new();
    if let Some(fonts) = FONTS.get() {
        return Ok(fonts.as_slice());
    }
    let loaded = load_font_chain(&platform_font_groups())?;
    Ok(FONTS.get_or_init(|| loaded).as_slice())
}

#[inline]
fn resolve_glyph(fonts: &[FontArc], ch: char) -> (usize, &FontArc, GlyphId) {
    let primary = &fonts[0];
    let primary_id = primary.glyph_id(ch);
    if primary_id != GlyphId(0) {
        return (0, primary, primary_id);
    }
    for (idx, fallback) in fonts.iter().enumerate().skip(1) {
        let id = fallback.glyph_id(ch);
        if id != GlyphId(0) {
            return (idx, fallback, id);
        }
    }
    (0, primary, primary_id)
}

#[inline]
fn blend_source_over(dst: &mut [u8; 4], color: ColorRgba, cov: f32) {
    let sa = (cov.clamp(0.0, 1.0) * (color.a as f32 / 255.0)).clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let inv_sa_da = da * (1.0 - sa);
    let out_a = sa + inv_sa_da;
    if out_a <= 0.0 {
        return;
    }
    dst[0] = ((color.r as f32 * sa + dst[0] as f32 * inv_sa_da) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[1] = ((color.g as f32 * sa + dst[1] as f32 * inv_sa_da) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[2] = ((color.b as f32 * sa + dst[2] as f32 * inv_sa_da) / out_a)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[inline]
fn blend_source_over_premul(dst: &mut [u8; 4], color: ColorRgba, cov: f32) {
    let sa = (cov.clamp(0.0, 1.0) * (color.a as f32 / 255.0)).clamp(0.0, 1.0);
    if sa <= 0.0 {
        return;
    }
    let inv_sa = 1.0 - sa;
    let out_a = (sa * 255.0 + dst[3] as f32 * inv_sa)
        .round()
        .clamp(0.0, 255.0) as u8;
    let max_c = out_a as f32;
    dst[0] = (color.r as f32 * sa + dst[0] as f32 * inv_sa)
        .round()
        .clamp(0.0, max_c) as u8;
    dst[1] = (color.g as f32 * sa + dst[1] as f32 * inv_sa)
        .round()
        .clamp(0.0, max_c) as u8;
    dst[2] = (color.b as f32 * sa + dst[2] as f32 * inv_sa)
        .round()
        .clamp(0.0, max_c) as u8;
    dst[3] = out_a;
}

/// Measures single-line advance width using the font fallback chain (expanding `\t` to 4 spaces).
pub(crate) fn measure_text_width(fonts: &[FontArc], text: &str, px_size: f32) -> f32 {
    if fonts.is_empty() || !px_size.is_finite() {
        return 0.0;
    }
    let scale = PxScale::from(px_size.clamp(8.0, 512.0));
    let mut caret_x = 0.0_f32;
    let mut prev_glyph: Option<(usize, GlyphId)> = None;
    let mut advance_char = |ch: char| {
        let (font_idx, font, glyph_id) = resolve_glyph(fonts, ch);
        let scaled = font.as_scaled(scale);
        if let Some((prev_idx, prev_id)) = prev_glyph
            && prev_idx == font_idx
        {
            caret_x += scaled.kern(prev_id, glyph_id);
        }
        caret_x += scaled.h_advance(glyph_id);
        prev_glyph = Some((font_idx, glyph_id));
    };

    for ch in text.chars() {
        if ch == '\r' || ch == '\n' {
            continue;
        }
        if ch == '\t' {
            for _ in 0..4 {
                advance_char(' ');
            }
            continue;
        }
        advance_char(ch);
    }
    caret_x
}

fn measure_single_line_ink_bounds(
    fonts: &[FontArc],
    text: &str,
    px_size: f32,
) -> Option<(f32, f32, f32, f32)> {
    if fonts.is_empty() || !px_size.is_finite() {
        return None;
    }
    let scale = PxScale::from(px_size.clamp(8.0, 512.0));
    let mut caret_x = 0.0_f32;
    let mut prev_glyph: Option<(usize, GlyphId)> = None;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ch in text.chars() {
        let (font_idx, font, glyph_id) = resolve_glyph(fonts, ch);
        let scaled = font.as_scaled(scale);
        if let Some((prev_idx, prev_id)) = prev_glyph
            && prev_idx == font_idx
        {
            caret_x += scaled.kern(prev_id, glyph_id);
        }
        let glyph = glyph_id.with_scale_and_position(scale, point(caret_x, 0.0));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let b = outlined.px_bounds();
            min_x = min_x.min(b.min.x);
            min_y = min_y.min(b.min.y);
            max_x = max_x.max(b.max.x);
            max_y = max_y.max(b.max.y);
        }
        caret_x += scaled.h_advance(glyph_id);
        prev_glyph = Some((font_idx, glyph_id));
    }

    if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_badge_label_premul(
    img: &mut RgbaImage,
    fonts: &[FontArc],
    label: &str,
    cx: f32,
    cy: f32,
    radius: f32,
    base_px_size: f32,
    color: ColorRgba,
) {
    if fonts.is_empty() || !cx.is_finite() || !cy.is_finite() || !base_px_size.is_finite() {
        return;
    }
    let initial_size = base_px_size.clamp(8.0, 512.0);
    let mut px_size = initial_size;
    let initial_bounds = measure_single_line_ink_bounds(fonts, label, px_size);
    if let Some((min_x, _, max_x, _)) = initial_bounds {
        let ink_w = max_x - min_x;
        let max_allowed_w = radius * 1.55;
        if ink_w > max_allowed_w && ink_w > 0.0 {
            px_size = (px_size * (max_allowed_w / ink_w)).clamp(8.0, 512.0);
        }
    }
    let bounds = if (px_size - initial_size).abs() < f32::EPSILON {
        initial_bounds
    } else {
        measure_single_line_ink_bounds(fonts, label, px_size)
    };
    let scale = PxScale::from(px_size);
    let primary_scaled = fonts[0].as_scaled(scale);
    let (draw_x, draw_y) = if let Some((min_x, min_y, max_x, max_y)) = bounds {
        let ink_cx = (min_x + max_x) * 0.5;
        let ink_cy = (min_y + max_y) * 0.5;
        (cx - ink_cx, cy - ink_cy - primary_scaled.ascent())
    } else {
        let approx_w = label.len() as f32 * px_size * 0.52;
        (cx - approx_w * 0.5, cy - px_size * 0.55)
    };
    draw_text_premul(img, fonts, label, draw_x, draw_y, px_size, color);
}

pub(crate) fn draw_text(
    img: &mut RgbaImage,
    fonts: &[FontArc],
    text: &str,
    x: f32,
    y: f32,
    px_size: f32,
    color: ColorRgba,
) {
    draw_text_impl(img, fonts, text, x, y, px_size, color, false);
}

fn draw_text_premul(
    img: &mut RgbaImage,
    fonts: &[FontArc],
    text: &str,
    x: f32,
    y: f32,
    px_size: f32,
    color: ColorRgba,
) {
    draw_text_impl(img, fonts, text, x, y, px_size, color, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_impl(
    img: &mut RgbaImage,
    fonts: &[FontArc],
    text: &str,
    x: f32,
    y: f32,
    px_size: f32,
    color: ColorRgba,
    premultiplied: bool,
) {
    if fonts.is_empty() || !x.is_finite() || !y.is_finite() || !px_size.is_finite() {
        return;
    }
    let clamped_size = px_size.clamp(8.0, 512.0);
    let scale = PxScale::from(clamped_size);
    let primary_scaled = fonts[0].as_scaled(scale);
    let line_advance =
        (primary_scaled.height() + primary_scaled.line_gap()).max(clamped_size * 1.15);
    let mut caret_x = x;
    let mut baseline = y + primary_scaled.ascent();
    let mut prev_glyph: Option<(usize, GlyphId)> = None;
    let img_w = i64::from(img.width());
    let img_h = i64::from(img.height());
    let img_wf = img.width() as f32;
    let img_hf = img.height() as f32;

    let mut draw_char =
        |ch: char, caret_x: &mut f32, baseline: f32, prev_glyph: &mut Option<(usize, GlyphId)>| {
            let (font_idx, font, glyph_id) = resolve_glyph(fonts, ch);
            let scaled = font.as_scaled(scale);
            if let Some((prev_idx, prev_id)) = *prev_glyph
                && prev_idx == font_idx
            {
                *caret_x += scaled.kern(prev_id, glyph_id);
            }
            let glyph = glyph_id.with_scale_and_position(scale, point(*caret_x, baseline));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                if bounds.min.x.is_finite()
                    && bounds.min.y.is_finite()
                    && bounds.max.x >= 0.0
                    && bounds.max.y >= 0.0
                    && bounds.min.x < img_wf
                    && bounds.min.y < img_hf
                {
                    let base_px = bounds.min.x.floor() as i64;
                    let base_py = bounds.min.y.floor() as i64;
                    outlined.draw(|gx, gy, cov| {
                        let Some(px) = base_px.checked_add(i64::from(gx)) else {
                            return;
                        };
                        let Some(py) = base_py.checked_add(i64::from(gy)) else {
                            return;
                        };
                        if px < 0 || py < 0 || px >= img_w || py >= img_h {
                            return;
                        }
                        let dst = img.get_pixel_mut(px as u32, py as u32);
                        if premultiplied {
                            blend_source_over_premul(&mut dst.0, color, cov);
                        } else {
                            blend_source_over(&mut dst.0, color, cov);
                        }
                    });
                }
            }
            *caret_x += scaled.h_advance(glyph_id);
            *prev_glyph = Some((font_idx, glyph_id));
        };

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            caret_x = x;
            baseline += line_advance;
            prev_glyph = None;
            continue;
        }
        if ch == '\t' {
            for _ in 0..4 {
                draw_char(' ', &mut caret_x, baseline, &mut prev_glyph);
            }
            continue;
        }
        draw_char(ch, &mut caret_x, baseline, &mut prev_glyph);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_digits_contrast_with_light_and_dark_fills() {
        for fill in [0xffffff, 0xffc300, 0x91d000, 0x10aeff] {
            let color = ColorRgba::from_rgb(fill);
            assert_eq!(color.to_u32_rgb(), fill);
            assert_eq!(color.badge_text_color().to_u32_rgb(), 0x171717);
        }
        for fill in [0x4c4c4c, 0xfa5151] {
            assert_eq!(
                ColorRgba::from_rgb(fill).badge_text_color(),
                ColorRgba::WHITE
            );
        }
    }

    #[test]
    fn reversed_and_offscreen_drags_stay_inside_the_viewport() {
        let bounds = Rect2D {
            x: 90.,
            y: 120.,
            w: -105.,
            h: -100.,
        }
        .clamped_to(80., 60.);
        assert_eq!(
            (bounds.x, bounds.y, bounds.w, bounds.h),
            (0., 20., 80., 40.)
        );
        let outside = Rect2D {
            x: 110.,
            y: -50.,
            w: 15.,
            h: 30.,
        }
        .clamped_to(80., 60.);
        assert_eq!(
            (outside.x, outside.y, outside.w, outside.h),
            (80., 0., 0., 0.)
        );
    }

    #[test]
    fn stack_undo_redo_and_badge_counter() {
        let mut stack = AnnotationStack::new();
        assert_eq!(stack.next_badge_number(), 1);
        stack.push(Annotation {
            kind: AnnotationKind::Badge {
                pos: Point2D { x: 10.0, y: 10.0 },
                number: 1,
                radius: 10.0,
            },
            color: ColorRgba::from_rgb(0xFF3B30),
            stroke_width: 2.0,
        });
        assert_eq!(stack.next_badge_number(), 2);
        assert!(stack.can_undo() && !stack.can_redo());
        let frame = stack.snapshot();
        assert!(Arc::ptr_eq(&frame, &stack.snapshot()));
        assert!(stack.undo());
        assert_eq!(frame.len(), 1);
        assert!(!stack.can_undo() && stack.can_redo());
        assert_eq!(stack.next_badge_number(), 1);
        assert!(stack.redo());
        assert!(stack.can_undo() && !stack.can_redo());
        assert_eq!(stack.items().len(), 1);
    }

    #[test]
    fn unannotated_scaled_crop_preserves_every_rgba_channel() {
        let src = RgbaImage::from_fn(64, 64, |x, y| {
            image::Rgba([x as u8, y as u8, 123, (x + y) as u8])
        });
        let output = render_annotated_crop(
            &src,
            Rect2D {
                x: 2.,
                y: 3.,
                w: 14.,
                h: 11.,
            },
            1.5,
            2.,
            &[],
        )
        .unwrap();
        let (direct, _, _) = crate::crop_rgba_with_origin(
            &src,
            Rect2D {
                x: 3.,
                y: 6.,
                w: 21.,
                h: 22.,
            },
        )
        .unwrap();
        assert_eq!(output, direct);
    }

    #[test]
    fn renders_rect_and_mosaic_onto_crop() {
        let mut src = RgbaImage::new(40, 40);
        for y in 0..40 {
            for x in 0..40 {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                src.put_pixel(x, y, image::Rgba([v, v, v, 255]));
            }
        }
        let anns = vec![
            Annotation {
                kind: AnnotationKind::Mosaic {
                    rect: Rect2D {
                        x: 4.0,
                        y: 4.0,
                        w: 8.0,
                        h: 8.0,
                    },
                    block_size: 4,
                },
                color: ColorRgba::from_rgb(0xFF3B30),
                stroke_width: 2.0,
            },
            Annotation {
                kind: AnnotationKind::Rect {
                    rect: Rect2D {
                        x: 2.0,
                        y: 2.0,
                        w: 16.0,
                        h: 16.0,
                    },
                },
                color: ColorRgba::from_rgb(0xFF3B30),
                stroke_width: 2.0,
            },
        ];
        let out = render_annotated_crop(
            &src,
            Rect2D {
                x: 0.0,
                y: 0.0,
                w: 20.0,
                h: 20.0,
            },
            1.0,
            1.0,
            &anns,
        )
        .unwrap();
        // Mosaic averaged checkerboard pixels to ~127.
        let p = out.get_pixel(5, 5).0;
        assert!(
            p[0] > 100 && p[0] < 160,
            "expected averaged gray, got {p:?}"
        );
        // Top stroke edge should have strong red component.
        let edge = out.get_pixel(10, 2).0;
        assert!(
            edge[0] > 200 && edge[1] < 100,
            "expected red edge, got {edge:?}"
        );
    }

    #[test]
    fn default_stack_starts_badge_at_one() {
        let stack = AnnotationStack::default();
        assert_eq!(stack.next_badge_number(), 1);
    }

    #[test]
    fn render_annotated_crop_aligns_annotations_with_negative_crop_origin() {
        let src = RgbaImage::from_pixel(30, 30, image::Rgba([0, 0, 0, 255]));
        let anns = vec![Annotation {
            kind: AnnotationKind::Rect {
                rect: Rect2D {
                    x: 6.0,
                    y: 6.0,
                    w: 8.0,
                    h: 8.0,
                },
            },
            color: ColorRgba::from_rgb(0xFF3B30),
            stroke_width: 2.0,
        }];
        let out = render_annotated_crop(
            &src,
            Rect2D {
                x: -5.0,
                y: -4.0,
                w: 20.0,
                h: 20.0,
            },
            1.0,
            1.0,
            &anns,
        )
        .unwrap();
        assert_eq!(out.dimensions(), (15, 16));
        // Actual crop starts at (0, 0), so the rect top edge stays at (10, 6), not shifted by +5/+4.
        let top_edge = out.get_pixel(10, 6).0;
        assert!(
            top_edge[0] > 200 && top_edge[1] < 100,
            "expected aligned red edge at (10, 6), got {top_edge:?}"
        );
        let interior = out.get_pixel(10, 10).0;
        assert!(
            interior[0] < 30,
            "expected dark interior at (10, 10), got {interior:?}"
        );
    }

    #[test]
    fn mosaic_drawn_after_rect_obscures_earlier_rect() {
        let src = RgbaImage::from_pixel(40, 40, image::Rgba([255, 255, 255, 255]));
        let anns = vec![
            Annotation {
                kind: AnnotationKind::Rect {
                    rect: Rect2D {
                        x: 8.0,
                        y: 8.0,
                        w: 20.0,
                        h: 20.0,
                    },
                },
                color: ColorRgba::from_rgb(0xFF3B30),
                stroke_width: 2.0,
            },
            Annotation {
                kind: AnnotationKind::Mosaic {
                    rect: Rect2D {
                        x: 4.0,
                        y: 4.0,
                        w: 32.0,
                        h: 32.0,
                    },
                    block_size: 8,
                },
                color: ColorRgba::from_rgb(0xFF3B30),
                stroke_width: 2.0,
            },
        ];
        let out = render_annotated_crop(
            &src,
            Rect2D {
                x: 0.0,
                y: 0.0,
                w: 40.0,
                h: 40.0,
            },
            1.0,
            1.0,
            &anns,
        )
        .unwrap();
        // Both (18, 8) (on the red rect edge) and (18, 5) (white above it) lie inside the same
        // 8x8 mosaic block [12..20, 4..12) and must be averaged to the exact same pixel color.
        let on_edge = out.get_pixel(18, 8).0;
        let beside_edge = out.get_pixel(18, 5).0;
        assert_eq!(
            on_edge, beside_edge,
            "mosaic should average earlier rect stroke uniformly across block"
        );
        assert!(
            on_edge[1] > 150 && on_edge[1] < 255,
            "expected mosaic-diluted reddish block, got {on_edge:?}"
        );
    }

    #[test]
    fn porter_duff_source_over_preserves_translucent_alpha() {
        // Zero coverage leaves translucent destination untouched (no forced alpha=255).
        let mut px = [28, 28, 32, 248];
        blend_source_over(&mut px, ColorRgba::WHITE, 0.0);
        assert_eq!(px, [28, 28, 32, 248]);

        // Compositing onto fully transparent pixel preserves straight RGB and sets output alpha.
        let mut empty = [0, 0, 0, 0];
        blend_source_over(&mut empty, ColorRgba::from_rgb(0xFF3B30), 0.5);
        assert_eq!(empty[0], 255);
        assert_eq!(empty[1], 59);
        assert_eq!(empty[2], 48);
        assert!((empty[3] as i32 - 128).abs() <= 1);

        // Compositing 50% red over 50% blue yields alpha ~191 and straight ~(170, 0, 85).
        let mut semi = [0, 0, 255, 128];
        blend_source_over(
            &mut semi,
            ColorRgba {
                r: 255,
                g: 0,
                b: 0,
                a: 255,
            },
            0.5,
        );
        assert!((semi[0] as i32 - 170).abs() <= 2, "got {semi:?}");
        assert_eq!(semi[1], 0);
        assert!((semi[2] as i32 - 85).abs() <= 2, "got {semi:?}");
        assert!((semi[3] as i32 - 191).abs() <= 2, "got {semi:?}");
    }

    #[test]
    fn draw_text_supports_multiline_and_preserves_alpha() {
        let Ok(fonts) = system_fonts() else {
            return;
        };
        let mut img = RgbaImage::from_pixel(80, 80, image::Rgba([28, 28, 32, 248]));
        draw_text(&mut img, fonts, "A\nB", 10.0, 10.0, 16.0, ColorRgba::WHITE);
        // Untouched corner preserves background alpha (248, not 255).
        assert_eq!(img.get_pixel(0, 0).0, [28, 28, 32, 248]);
        let line1_lit = (10..30).any(|y| (8..30).any(|x| img.get_pixel(x, y).0[0] > 100));
        let line2_lit = (28..64).any(|y| (8..30).any(|x| img.get_pixel(x, y).0[0] > 100));
        assert!(line1_lit, "expected first line glyph pixels");
        assert!(line2_lit, "expected second line glyph pixels after newline");
    }

    #[test]
    fn load_font_from_paths_errors_when_no_font_found() {
        let res = load_font_from_paths(&[PathBuf::from("__nonexistent_suntools_font_xyz.ttf")]);
        assert!(res.is_err());
    }

    #[test]
    fn stack_undo_recomputes_max_badge_and_saturates_u32_max() {
        let mut stack = AnnotationStack::new();
        let make_badge = |number| Annotation {
            kind: AnnotationKind::Badge {
                pos: Point2D { x: 10.0, y: 10.0 },
                number,
                radius: 10.0,
            },
            color: ColorRgba::from_rgb(0xFF3B30),
            stroke_width: 2.0,
        };
        stack.push(make_badge(1));
        stack.push(make_badge(5));
        stack.push(make_badge(2));
        assert_eq!(stack.next_badge_number(), 6);
        assert!(stack.undo()); // pops #2; #5 remains so next must stay 6
        assert_eq!(stack.next_badge_number(), 6);
        assert!(stack.undo()); // pops #5; #1 remains so next becomes 2
        assert_eq!(stack.next_badge_number(), 2);
        assert!(stack.undo()); // pops #1; empty so next becomes 1
        assert_eq!(stack.next_badge_number(), 1);

        // Must not panic on u32::MAX badge number in push or redo.
        stack.push(make_badge(u32::MAX));
        assert_eq!(stack.next_badge_number(), u32::MAX);
        assert!(stack.undo());
        assert_eq!(stack.next_badge_number(), 1);
        assert!(stack.redo());
        assert_eq!(stack.next_badge_number(), u32::MAX);
    }

    #[test]
    fn invalid_scale_factors_are_rejected() {
        let src = RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 255]));
        let rect = Rect2D {
            x: 0.0,
            y: 0.0,
            w: 8.0,
            h: 8.0,
        };
        for (sx, sy) in [
            (-1.0, 1.0),
            (1.0, -1.0),
            (0.0, 1.0),
            (f32::NAN, 1.0),
            (1.0, f32::INFINITY),
        ] {
            assert!(render_annotated_crop(&src, rect, sx, sy, &[]).is_err());
        }
    }

    #[test]
    fn mosaic_fractional_dpi_covers_right_bottom_edge_and_avoids_alpha_bleed() {
        // Fractional DPI test: x=10.7, w=10.7 -> covers pixels [10..22), including pixel 21.
        let mut src = RgbaImage::from_pixel(30, 30, image::Rgba([0, 0, 0, 255]));
        src.put_pixel(21, 21, image::Rgba([255, 255, 255, 255]));
        let anns = vec![Annotation {
            kind: AnnotationKind::Mosaic {
                rect: Rect2D {
                    x: 10.7,
                    y: 10.7,
                    w: 10.7,
                    h: 10.7,
                },
                block_size: 4,
            },
            color: ColorRgba::WHITE,
            stroke_width: 2.0,
        }];
        let out = render_annotated_crop(
            &src,
            Rect2D {
                x: 0.0,
                y: 0.0,
                w: 30.0,
                h: 30.0,
            },
            1.0,
            1.0,
            &anns,
        )
        .unwrap();
        // Pixel (21, 21) was white [255,255,255] inside a block of mostly black pixels, so mosaic
        // must average it down below 200 rather than leaving it untouched.
        assert!(out.get_pixel(21, 21).0[0] < 200);

        // Premultiplied mosaic over half opaque red + half fully transparent black must NOT darken red.
        let mut semi = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 0]));
        for y in 0..8 {
            for x in 0..4 {
                semi.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let mosaic_anns = vec![Annotation {
            kind: AnnotationKind::Mosaic {
                rect: Rect2D {
                    x: 0.0,
                    y: 0.0,
                    w: 8.0,
                    h: 8.0,
                },
                block_size: 8,
            },
            color: ColorRgba::WHITE,
            stroke_width: 1.0,
        }];
        let out_semi = render_annotated_crop(
            &semi,
            Rect2D {
                x: 0.0,
                y: 0.0,
                w: 8.0,
                h: 8.0,
            },
            1.0,
            1.0,
            &mosaic_anns,
        )
        .unwrap();
        let px = out_semi.get_pixel(2, 2).0;
        assert!(
            px[0] >= 250,
            "expected pure red without black bleed, got {px:?}"
        );
        assert_eq!(px[1], 0);
        assert_eq!(px[2], 0);
        assert!((px[3] as i32 - 128).abs() <= 2, "got {px:?}");

        // Extreme coordinates must not panic on i32 overflow.
        apply_mosaic_premul(&mut semi, i32::MAX, i32::MAX, 100, 100, 4);
    }

    #[test]
    fn arrow_skips_degenerate_and_avoids_translucent_double_blend_and_single_brush_draws_dot() {
        let src = RgbaImage::from_pixel(60, 40, image::Rgba([0, 0, 0, 255]));
        let crop = Rect2D {
            x: 0.0,
            y: 0.0,
            w: 60.0,
            h: 40.0,
        };

        // Zero-length arrow must produce no pixels.
        let zero_arrow = vec![Annotation {
            kind: AnnotationKind::Arrow {
                start: Point2D { x: 20.0, y: 20.0 },
                end: Point2D { x: 20.0, y: 20.0 },
            },
            color: ColorRgba::from_rgb(0xFF0000),
            stroke_width: 4.0,
        }];
        let out_zero = render_annotated_crop(&src, crop, 1.0, 1.0, &zero_arrow).unwrap();
        assert_eq!(out_zero, src);

        // Translucent arrow must have uniform max red channel <= ~128 (no double-blending at join).
        let semi_arrow = vec![Annotation {
            kind: AnnotationKind::Arrow {
                start: Point2D { x: 5.0, y: 20.0 },
                end: Point2D { x: 50.0, y: 20.0 },
            },
            color: ColorRgba {
                r: 255,
                g: 0,
                b: 0,
                a: 128,
            },
            stroke_width: 6.0,
        }];
        let out_semi = render_annotated_crop(&src, crop, 1.0, 1.0, &semi_arrow).unwrap();
        let max_red = out_semi.pixels().map(|p| p.0[0]).max().unwrap_or(0);
        assert!(
            (120..=135).contains(&max_red),
            "expected uniform ~128 semi-transparent arrow without overlap, max_red={max_red}"
        );

        // Single-point brush draws a visible dot.
        let dot_brush = vec![Annotation {
            kind: AnnotationKind::Brush {
                points: vec![Point2D { x: 30.0, y: 20.0 }],
            },
            color: ColorRgba::from_rgb(0x00FF00),
            stroke_width: 6.0,
        }];
        let out_dot = render_annotated_crop(&src, crop, 1.0, 1.0, &dot_brush).unwrap();
        assert!(out_dot.get_pixel(30, 20).0[1] > 200);
    }

    #[test]
    fn draw_text_handles_extreme_coords_sizes_and_tabs() {
        let Ok(fonts) = system_fonts() else {
            return;
        };
        let mut img = RgbaImage::from_pixel(120, 40, image::Rgba([0, 0, 0, 255]));
        // Non-finite or huge coordinates/sizes must never panic or OOM.
        draw_text(
            &mut img,
            fonts,
            "A",
            f32::INFINITY,
            10.0,
            16.0,
            ColorRgba::WHITE,
        );
        draw_text(&mut img, fonts, "A", 1e30, 1e30, 1e9, ColorRgba::WHITE);
        draw_text(&mut img, fonts, "A", 10.0, 10.0, f32::NAN, ColorRgba::WHITE);
        assert!(img.pixels().all(|p| p.0 == [0, 0, 0, 255]));

        // Tab expands to 4 spaces so width of "A\tB" equals "A    B".
        let w_tab = measure_text_width(fonts, "A\tB", 16.0);
        let w_spaces = measure_text_width(fonts, "A    B", 16.0);
        assert!((w_tab - w_spaces).abs() < 0.01, "{w_tab} vs {w_spaces}");
    }

    #[test]
    fn translucent_badge_and_text_composite_in_place() {
        let Ok(_) = system_fonts() else {
            return;
        };
        let src = RgbaImage::from_pixel(80, 80, image::Rgba([20, 40, 60, 180]));
        let anns = vec![
            Annotation {
                kind: AnnotationKind::Badge {
                    pos: Point2D { x: 40.0, y: 40.0 },
                    number: 7,
                    radius: 14.0,
                },
                color: ColorRgba::from_rgb(0xFA5151),
                stroke_width: 2.0,
            },
            Annotation {
                kind: AnnotationKind::Text {
                    pos: Point2D { x: 8.0, y: 8.0 },
                    content: "Hi".into(),
                    font_size: 14.0,
                },
                color: ColorRgba::WHITE,
                stroke_width: 2.0,
            },
        ];
        let out = render_annotated_crop(
            &src,
            Rect2D {
                x: 0.0,
                y: 0.0,
                w: 80.0,
                h: 80.0,
            },
            1.0,
            1.0,
            &anns,
        )
        .unwrap();
        // Corner untouched retains exact translucent background pixel.
        assert_eq!(out.get_pixel(0, 79).0, [20, 40, 60, 180]);
        // Badge interior should be opaque reddish or white digit.
        assert_eq!(out.get_pixel(40, 40).0[3], 255);
    }

    #[test]
    fn render_annotated_crop_to_bgra_matches_rgba_pipeline_for_empty_and_annotated() {
        // Source in BGRA order representing RGBA [210, 120, 40, 255].
        let bgra_src = RgbaImage::from_pixel(40, 30, image::Rgba([40, 120, 210, 255]));
        let crop = Rect2D {
            x: 5.0,
            y: 5.0,
            w: 20.0,
            h: 15.0,
        };
        let empty_bgra =
            render_annotated_crop_to_bgra(bgra_src.as_raw(), 40, 30, crop, 1.0, 1.0, &[]).unwrap();
        assert_eq!(empty_bgra.dimensions(), (20, 15));
        assert_eq!(empty_bgra.get_pixel(0, 0).0, [40, 120, 210, 255]);

        let rect_ann = vec![Annotation {
            kind: AnnotationKind::Rect {
                rect: Rect2D {
                    x: 8.0,
                    y: 8.0,
                    w: 10.0,
                    h: 8.0,
                },
            },
            color: ColorRgba::from_rgb(0xFF0000),
            stroke_width: 2.0,
        }];
        let via_bgra =
            render_annotated_crop_to_bgra(bgra_src.as_raw(), 40, 30, crop, 1.0, 1.0, &rect_ann)
                .unwrap();
        let via_rgba = crate::rgba_to_bgra(
            &render_annotated_crop_bgra(bgra_src.as_raw(), 40, 30, crop, 1.0, 1.0, &rect_ann)
                .unwrap(),
        );
        assert_eq!(via_bgra.as_raw(), via_rgba.as_raw());
    }
}
