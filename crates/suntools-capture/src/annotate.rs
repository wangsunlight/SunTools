use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont, point};
use anyhow::{Result, anyhow};
use image::{Pixel as _, Rgb, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point2D {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
        }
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
            self.next_badge = self.next_badge.max(number + 1);
        }
        Arc::make_mut(&mut self.items).push(ann);
        self.redo.clear();
    }

    pub fn next_badge_number(&self) -> u32 {
        self.next_badge
    }

    pub fn undo(&mut self) -> bool {
        if let Some(last) = Arc::make_mut(&mut self.items).pop() {
            if let AnnotationKind::Badge { number, .. } = last.kind {
                self.next_badge = number.min(self.next_badge);
            }
            self.redo.push(last);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(item) = self.redo.pop() {
            if let AnnotationKind::Badge { number, .. } = item.kind {
                self.next_badge = self.next_badge.max(number + 1);
            }
            Arc::make_mut(&mut self.items).push(item);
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
        self.items = Arc::default();
        self.redo.clear();
        self.next_badge = 1;
    }
}

fn straight_to_premul(base: &RgbaImage, pixmap: &mut Pixmap) {
    let src = base.as_raw();
    let dst = pixmap.data_mut();
    // Captured screenshots are almost always 100% opaque (alpha == 255): fast memcpy path.
    if src.as_chunks::<4>().0.iter().all(|px| px[3] == 255) {
        dst.copy_from_slice(src);
        return;
    }
    for (src_px, dst_px) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src_px[3] as u32;
        if a == 255 {
            dst_px.copy_from_slice(src_px);
        } else {
            dst_px[0] = ((src_px[0] as u32 * a + 127) / 255) as u8;
            dst_px[1] = ((src_px[1] as u32 * a + 127) / 255) as u8;
            dst_px[2] = ((src_px[2] as u32 * a + 127) / 255) as u8;
            dst_px[3] = src_px[3];
        }
    }
}

fn premul_to_straight(pixmap: &Pixmap, base: &mut RgbaImage) {
    let src = pixmap.data();
    let dst = base.as_mut();
    if src.as_chunks::<4>().0.iter().all(|px| px[3] == 255) {
        dst.copy_from_slice(src);
        return;
    }
    for (src_px, dst_px) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src_px[3] as u32;
        if a == 0 {
            dst_px.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst_px.copy_from_slice(src_px);
        } else {
            let half = a / 2;
            dst_px[0] = ((src_px[0] as u32 * 255 + half) / a).min(255) as u8;
            dst_px[1] = ((src_px[1] as u32 * 255 + half) / a).min(255) as u8;
            dst_px[2] = ((src_px[2] as u32 * 255 + half) / a).min(255) as u8;
            dst_px[3] = src_px[3];
        }
    }
}

fn flush_pixmap(base: &mut RgbaImage, pixmap: &Option<Pixmap>, dirty: &mut bool) {
    if *dirty {
        if let Some(pm) = pixmap.as_ref() {
            premul_to_straight(pm, base);
        }
        *dirty = false;
    }
}

fn ensure_pixmap<'a>(
    base: &RgbaImage,
    pixmap: &'a mut Option<Pixmap>,
    dirty: &mut bool,
) -> Option<&'a mut Pixmap> {
    if pixmap.is_none() {
        *pixmap = Pixmap::new(base.width(), base.height());
    }
    let pm = pixmap.as_mut()?;
    if !*dirty {
        straight_to_premul(base, pm);
        *dirty = true;
    }
    Some(pm)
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
    let phys_rect = logical_to_phys_rect(crop_logical, scale_x, scale_y);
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
    let phys_rect = logical_to_phys_rect(crop_logical, scale_x, scale_y);
    let (base, crop_x, crop_y) =
        crate::crop_bgra_to_rgba_with_origin(bgra, width, height, phys_rect)?;
    composite_annotations(base, crop_x, crop_y, scale_x, scale_y, annotations)
}

fn logical_to_phys_rect(crop_logical: Rect2D, scale_x: f32, scale_y: f32) -> Rect2D {
    let crop_n = crop_logical.normalized();
    Rect2D {
        x: crop_n.x * scale_x,
        y: crop_n.y * scale_y,
        w: crop_n.w * scale_x,
        h: crop_n.h * scale_y,
    }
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

    let needs_font = annotations.iter().any(|ann| match &ann.kind {
        AnnotationKind::Text { content, .. } => !content.is_empty(),
        AnnotationKind::Badge { .. } => true,
        _ => false,
    });
    let font = if needs_font {
        Some(system_font()?)
    } else {
        None
    };

    let mut pixmap: Option<Pixmap> = None;
    let mut pixmap_dirty = false;

    // Single-pass compositing strictly in `annotations` stack order so mosaics obscure
    // earlier annotations and overlapping badges never bleed earlier digits through.
    for ann in annotations {
        match &ann.kind {
            AnnotationKind::Mosaic { rect, block_size } => {
                flush_pixmap(&mut base, &pixmap, &mut pixmap_dirty);
                let rn = rect.normalized();
                let rx = (rn.x * scale_x - ox).floor() as i32;
                let ry = (rn.y * scale_y - oy).floor() as i32;
                let rw = (rn.w * scale_x).ceil() as i32;
                let rh = (rn.h * scale_y).ceil() as i32;
                let bs = ((*block_size as f32) * scale).round().max(4.0) as u32;
                apply_mosaic(&mut base, rx, ry, rw, rh, bs);
            }
            AnnotationKind::Text {
                pos,
                content,
                font_size,
            } => {
                if content.is_empty() {
                    continue;
                }
                flush_pixmap(&mut base, &pixmap, &mut pixmap_dirty);
                if let Some(f) = font {
                    draw_text(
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
                if let Some(pm) = ensure_pixmap(&base, &mut pixmap, &mut pixmap_dirty)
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
                flush_pixmap(&mut base, &pixmap, &mut pixmap_dirty);
                if let Some(f) = font {
                    let label = number.to_string();
                    let size = (*radius * 1.25 * scale).max(10.0);
                    draw_badge_label(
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
                if let Some(pm) = ensure_pixmap(&base, &mut pixmap, &mut pixmap_dirty) {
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
                if let Some(pm) = ensure_pixmap(&base, &mut pixmap, &mut pixmap_dirty) {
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
                if let Some(pm) = ensure_pixmap(&base, &mut pixmap, &mut pixmap_dirty) {
                    let (paint, stroke) = vector_style(ann, scale);
                    let x1 = start.x * scale_x - ox;
                    let y1 = start.y * scale_y - oy;
                    let x2 = end.x * scale_x - ox;
                    let y2 = end.y * scale_y - oy;
                    let mut pb = PathBuilder::new();
                    pb.move_to(x1, y1);
                    pb.line_to(x2, y2);
                    if let Some(path) = pb.finish() {
                        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                    let angle = (y2 - y1).atan2(x2 - x1);
                    let head_len = (14.0 + ann.stroke_width * 2.0) * scale;
                    let spread = std::f32::consts::PI / 6.5;
                    let lx = x2 - head_len * (angle - spread).cos();
                    let ly = y2 - head_len * (angle - spread).sin();
                    let rx = x2 - head_len * (angle + spread).cos();
                    let ry = y2 - head_len * (angle + spread).sin();
                    let mut hp = PathBuilder::new();
                    hp.move_to(x2, y2);
                    hp.line_to(lx, ly);
                    hp.line_to(rx, ry);
                    hp.close();
                    if let Some(path) = hp.finish() {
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
                if points.len() >= 2
                    && let Some(pm) = ensure_pixmap(&base, &mut pixmap, &mut pixmap_dirty)
                {
                    let (paint, stroke) = vector_style(ann, scale);
                    let mut pb = PathBuilder::new();
                    pb.move_to(points[0].x * scale_x - ox, points[0].y * scale_y - oy);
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

    flush_pixmap(&mut base, &pixmap, &mut pixmap_dirty);
    Ok(base)
}

fn vector_style(ann: &Annotation, scale: f32) -> (Paint<'static>, Stroke) {
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color(ann.color.to_skia());

    let stroke = Stroke {
        width: (ann.stroke_width * scale).max(1.0),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    (paint, stroke)
}

fn apply_mosaic(img: &mut RgbaImage, rx: i32, ry: i32, rw: i32, rh: i32, block_size: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = rx.clamp(0, w) as usize;
    let y0 = ry.clamp(0, h) as usize;
    let x1 = (rx + rw).clamp(0, w) as usize;
    let y1 = (ry + rh).clamp(0, h) as usize;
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
            if let Some(avg_r) = sum[0].checked_div(count) {
                let avg = [
                    avg_r as u8,
                    (sum[1].checked_div(count).unwrap_or(0)) as u8,
                    (sum[2].checked_div(count).unwrap_or(0)) as u8,
                    (sum[3].checked_div(count).unwrap_or(0)) as u8,
                ];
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

fn platform_font_candidates() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        [
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\msyhbd.ttc",
            r"C:\Windows\Fonts\simhei.ttf",
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
    } else if cfg!(target_os = "macos") {
        let mut paths = vec![PathBuf::from("/System/Library/Fonts/PingFang.ttc")];
        #[cfg(target_os = "macos")]
        paths.extend(macos_mobile_asset_fonts("PingFang.ttc"));
        paths.extend(
            [
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "/System/Library/Fonts/STHeiti Light.ttc",
                "/System/Library/Fonts/Supplemental/Songti.ttc",
                "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
                "/System/Library/Fonts/Supplemental/Arial.ttf",
                "/System/Library/Fonts/SFNS.ttf",
                "/System/Library/Fonts/Helvetica.ttc",
            ]
            .into_iter()
            .map(PathBuf::from),
        );
        paths
    } else {
        [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansSC-Regular.otf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect()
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

pub(crate) fn system_font() -> Result<&'static FontArc> {
    static FONT: OnceLock<std::result::Result<FontArc, String>> = OnceLock::new();
    match FONT.get_or_init(|| {
        let candidates = platform_font_candidates();
        load_font_from_paths(&candidates).map_err(|e| e.to_string())
    }) {
        Ok(font) => Ok(font),
        Err(msg) => Err(anyhow!("{msg}")),
    }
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

fn measure_single_line_ink_bounds(
    font: &FontArc,
    text: &str,
    px_size: f32,
) -> Option<(f32, f32, f32, f32)> {
    let scale = PxScale::from(px_size.max(8.0));
    let scaled = font.as_scaled(scale);
    let mut caret_x = 0.0_f32;
    let mut prev_glyph: Option<GlyphId> = None;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ch in text.chars() {
        let glyph_id = scaled.glyph_id(ch);
        if let Some(prev) = prev_glyph {
            caret_x += scaled.kern(prev, glyph_id);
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
        prev_glyph = Some(glyph_id);
    }

    if min_x.is_finite() && max_x.is_finite() && min_y.is_finite() && max_y.is_finite() {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_badge_label(
    img: &mut RgbaImage,
    font: &FontArc,
    label: &str,
    cx: f32,
    cy: f32,
    radius: f32,
    base_px_size: f32,
    color: ColorRgba,
) {
    let mut px_size = base_px_size.max(8.0);
    if let Some((min_x, _, max_x, _)) = measure_single_line_ink_bounds(font, label, px_size) {
        let ink_w = max_x - min_x;
        let max_allowed_w = radius * 1.55;
        if ink_w > max_allowed_w && ink_w > 0.0 {
            px_size = (px_size * (max_allowed_w / ink_w)).max(8.0);
        }
    }
    let scale = PxScale::from(px_size);
    let scaled = font.as_scaled(scale);
    let (draw_x, draw_y) = if let Some((min_x, min_y, max_x, max_y)) =
        measure_single_line_ink_bounds(font, label, px_size)
    {
        let ink_cx = (min_x + max_x) * 0.5;
        let ink_cy = (min_y + max_y) * 0.5;
        (cx - ink_cx, cy - ink_cy - scaled.ascent())
    } else {
        let approx_w = label.len() as f32 * px_size * 0.52;
        (cx - approx_w * 0.5, cy - px_size * 0.55)
    };
    draw_text(img, font, label, draw_x, draw_y, px_size, color);
}

pub(crate) fn draw_text(
    img: &mut RgbaImage,
    font: &FontArc,
    text: &str,
    x: f32,
    y: f32,
    px_size: f32,
    color: ColorRgba,
) {
    let clamped_size = px_size.max(8.0);
    let scale = PxScale::from(clamped_size);
    let scaled = font.as_scaled(scale);
    let line_advance = (scaled.height() + scaled.line_gap()).max(clamped_size * 1.15);
    let mut caret_x = x;
    let mut baseline = y + scaled.ascent();
    let mut prev_glyph: Option<GlyphId> = None;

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
        let glyph_id = scaled.glyph_id(ch);
        if let Some(prev) = prev_glyph {
            caret_x += scaled.kern(prev, glyph_id);
        }
        let glyph = glyph_id.with_scale_and_position(scale, point(caret_x, baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let base_px = bounds.min.x.floor() as i32;
            let base_py = bounds.min.y.floor() as i32;
            outlined.draw(|gx, gy, cov| {
                let px = base_px + gx as i32;
                let py = base_py + gy as i32;
                if px < 0 || py < 0 || px >= img.width() as i32 || py >= img.height() as i32 {
                    return;
                }
                let dst = img.get_pixel_mut(px as u32, py as u32);
                blend_source_over(&mut dst.0, color, cov);
            });
        }
        caret_x += scaled.h_advance(glyph_id);
        prev_glyph = Some(glyph_id);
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
        let Ok(font) = system_font() else {
            return;
        };
        let mut img = RgbaImage::from_pixel(80, 80, image::Rgba([28, 28, 32, 248]));
        draw_text(&mut img, font, "A\nB", 10.0, 10.0, 16.0, ColorRgba::WHITE);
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
}
