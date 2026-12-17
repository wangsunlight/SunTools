use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use anyhow::Result;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColorRgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba {
    /// Apple HIG `systemRed` (`#FF3B30`).
    pub const RED: Self = Self {
        r: 255,
        g: 59,
        b: 48,
        a: 255,
    };
    /// Apple HIG `systemOrange` (`#FF9500`).
    pub const AMBER: Self = Self {
        r: 255,
        g: 149,
        b: 0,
        a: 255,
    };
    /// Apple HIG `systemGreen` (`#34C759`).
    pub const GREEN: Self = Self {
        r: 52,
        g: 199,
        b: 89,
        a: 255,
    };
    /// Apple HIG `systemBlue` (`#007AFF`).
    pub const BLUE: Self = Self {
        r: 0,
        g: 122,
        b: 255,
        a: 255,
    };
    pub const WHITE: Self = Self {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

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
#[derive(Debug, Clone, Default)]
pub struct AnnotationStack {
    items: Vec<Annotation>,
    redo: Vec<Annotation>,
    next_badge: u32,
}

impl AnnotationStack {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            redo: Vec::new(),
            next_badge: 1,
        }
    }

    pub fn items(&self) -> &[Annotation] {
        &self.items
    }

    pub fn push(&mut self, ann: Annotation) {
        if let AnnotationKind::Badge { number, .. } = &ann.kind {
            self.next_badge = self.next_badge.max(number + 1);
        }
        self.items.push(ann);
        self.redo.clear();
    }

    pub fn next_badge_number(&self) -> u32 {
        self.next_badge
    }

    pub fn undo(&mut self) -> bool {
        if let Some(last) = self.items.pop() {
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
            self.items.push(item);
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
        self.items.clear();
        self.redo.clear();
        self.next_badge = 1;
    }
}

/// Crops `source` (physical RGBA) using `crop_logical` and composites `annotations`
/// (in overlay logical coordinates) with DPI scaling `(scale_x, scale_y)`.
pub fn render_annotated_crop(
    source: &RgbaImage,
    crop_logical: Rect2D,
    scale_x: f32,
    scale_y: f32,
    annotations: &[Annotation],
) -> Result<RgbaImage> {
    let crop_n = crop_logical.normalized();
    let phys_rect = Rect2D {
        x: crop_n.x * scale_x,
        y: crop_n.y * scale_y,
        w: crop_n.w * scale_x,
        h: crop_n.h * scale_y,
    };
    let mut base = crate::crop_rgba(source, phys_rect)?;
    let ox = crop_n.x * scale_x;
    let oy = crop_n.y * scale_y;
    let scale = (scale_x + scale_y) * 0.5;

    // 1. Apply mosaic blocks directly on the un-premultiplied RGBA image first.
    for ann in annotations {
        if let AnnotationKind::Mosaic { rect, block_size } = ann.kind {
            let rn = rect.normalized();
            let rx = (rn.x * scale_x - ox).floor() as i32;
            let ry = (rn.y * scale_y - oy).floor() as i32;
            let rw = (rn.w * scale_x).ceil() as i32;
            let rh = (rn.h * scale_y).ceil() as i32;
            let bs = ((block_size as f32) * scale).round().max(4.0) as u32;
            apply_mosaic(&mut base, rx, ry, rw, rh, bs);
        }
    }

    // 2. Render anti-aliased vector shapes via tiny-skia.
    let w = base.width();
    let h = base.height();
    let Some(mut pixmap) = Pixmap::new(w, h) else {
        return Ok(base);
    };
    // Convert straight RGBA -> premultiplied RGBA for tiny-skia.
    for (src_px, dst_px) in base
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(pixmap.data_mut().as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src_px[3] as u32;
        dst_px[0] = ((src_px[0] as u32 * a + 127) / 255) as u8;
        dst_px[1] = ((src_px[1] as u32 * a + 127) / 255) as u8;
        dst_px[2] = ((src_px[2] as u32 * a + 127) / 255) as u8;
        dst_px[3] = src_px[3];
    }

    for ann in annotations {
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

        match &ann.kind {
            AnnotationKind::Rect { rect } => {
                let rn = rect.normalized();
                if let Some(sk_rect) = tiny_skia::Rect::from_xywh(
                    rn.x * scale_x - ox,
                    rn.y * scale_y - oy,
                    (rn.w * scale_x).max(1.0),
                    (rn.h * scale_y).max(1.0),
                ) {
                    let path = PathBuilder::from_rect(sk_rect);
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
            AnnotationKind::Ellipse { rect } => {
                let rn = rect.normalized();
                if let Some(sk_rect) = tiny_skia::Rect::from_xywh(
                    rn.x * scale_x - ox,
                    rn.y * scale_y - oy,
                    (rn.w * scale_x).max(1.0),
                    (rn.h * scale_y).max(1.0),
                ) && let Some(path) = PathBuilder::from_oval(sk_rect)
                {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
            AnnotationKind::Arrow { start, end } => {
                let x1 = start.x * scale_x - ox;
                let y1 = start.y * scale_y - oy;
                let x2 = end.x * scale_x - ox;
                let y2 = end.y * scale_y - oy;
                let mut pb = PathBuilder::new();
                pb.move_to(x1, y1);
                pb.line_to(x2, y2);
                if let Some(path) = pb.finish() {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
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
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
            AnnotationKind::Brush { points } => {
                if points.len() >= 2 {
                    let mut pb = PathBuilder::new();
                    pb.move_to(points[0].x * scale_x - ox, points[0].y * scale_y - oy);
                    for p in &points[1..] {
                        pb.line_to(p.x * scale_x - ox, p.y * scale_y - oy);
                    }
                    if let Some(path) = pb.finish() {
                        pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
            AnnotationKind::Badge { pos, radius, .. } => {
                let cx = pos.x * scale_x - ox;
                let cy = pos.y * scale_y - oy;
                let r = (*radius * scale).max(6.0);
                if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
            }
            AnnotationKind::Mosaic { .. } | AnnotationKind::Text { .. } => {}
        }
    }

    // Convert premultiplied RGBA back to straight RGBA.
    for (src_px, dst_px) in pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(base.as_mut().as_chunks_mut::<4>().0.iter_mut())
    {
        let a = src_px[3] as u32;
        if a == 0 {
            dst_px.copy_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            dst_px.copy_from_slice(src_px);
        } else {
            dst_px[0] = ((src_px[0] as u32 * 255) / a).min(255) as u8;
            dst_px[1] = ((src_px[1] as u32 * 255) / a).min(255) as u8;
            dst_px[2] = ((src_px[2] as u32 * 255) / a).min(255) as u8;
            dst_px[3] = src_px[3];
        }
    }

    // 3. Draw text & numbered badge glyphs using a loaded OS sans-serif font when available.
    if let Some(font) = system_font() {
        for ann in annotations {
            match &ann.kind {
                AnnotationKind::Text {
                    pos,
                    content,
                    font_size,
                } => {
                    draw_text(
                        &mut base,
                        font,
                        content,
                        pos.x * scale_x - ox,
                        pos.y * scale_y - oy,
                        *font_size * scale,
                        ann.color,
                    );
                }
                AnnotationKind::Badge {
                    pos,
                    number,
                    radius,
                } => {
                    let label = number.to_string();
                    let size = (*radius * 1.25 * scale).max(10.0);
                    let approx_w = label.len() as f32 * size * 0.52;
                    draw_text(
                        &mut base,
                        font,
                        &label,
                        pos.x * scale_x - ox - approx_w * 0.5,
                        pos.y * scale_y - oy - size * 0.55,
                        size,
                        ColorRgba::WHITE,
                    );
                }
                _ => {}
            }
        }
    }

    Ok(base)
}

fn apply_mosaic(img: &mut RgbaImage, rx: i32, ry: i32, rw: i32, rh: i32, block_size: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = rx.clamp(0, w) as u32;
    let y0 = ry.clamp(0, h) as u32;
    let x1 = (rx + rw).clamp(0, w) as u32;
    let y1 = (ry + rh).clamp(0, h) as u32;
    let bs = block_size.max(2);

    let mut by = y0;
    while by < y1 {
        let mut bx = x0;
        let by_end = (by + bs).min(y1);
        while bx < x1 {
            let bx_end = (bx + bs).min(x1);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for y in by..by_end {
                for x in bx..bx_end {
                    let p = img.get_pixel(x, y).0;
                    for i in 0..4 {
                        sum[i] += p[i] as u64;
                    }
                    count += 1;
                }
            }
            if let Some(avg_r) = sum[0].checked_div(count) {
                let avg = image::Rgba([
                    avg_r as u8,
                    (sum[1].checked_div(count).unwrap_or(0)) as u8,
                    (sum[2].checked_div(count).unwrap_or(0)) as u8,
                    (sum[3].checked_div(count).unwrap_or(0)) as u8,
                ]);
                for y in by..by_end {
                    for x in bx..bx_end {
                        img.put_pixel(x, y, avg);
                    }
                }
            }
            bx = bx_end;
        }
        by = by_end;
    }
}

pub(crate) fn system_font() -> Option<&'static FontArc> {
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    FONT.get_or_init(|| {
        let candidates: &[&str] = if cfg!(target_os = "windows") {
            &[
                r"C:\Windows\Fonts\msyh.ttc",
                r"C:\Windows\Fonts\segoeui.ttf",
                r"C:\Windows\Fonts\arial.ttf",
            ]
        } else if cfg!(target_os = "macos") {
            &[
                "/System/Library/Fonts/PingFang.ttc",
                "/System/Library/Fonts/SFNS.ttf",
                "/System/Library/Fonts/Helvetica.ttc",
            ]
        } else {
            &["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]
        };
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path)
                && let Ok(font) = FontArc::try_from_vec(bytes)
            {
                return Some(font);
            }
        }
        None
    })
    .as_ref()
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
    let scale = PxScale::from(px_size.max(8.0));
    let scaled = font.as_scaled(scale);
    let mut caret_x = x;
    let baseline = y + scaled.ascent();

    for ch in text.chars() {
        let glyph_id = scaled.glyph_id(ch);
        let glyph = glyph_id.with_scale_and_position(scale, point(caret_x, baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                if px < 0 || py < 0 || px >= img.width() as i32 || py >= img.height() as i32 {
                    return;
                }
                let alpha = (cov.clamp(0.0, 1.0) * (color.a as f32 / 255.0)).clamp(0.0, 1.0);
                let dst = img.get_pixel_mut(px as u32, py as u32);
                dst.0[0] = (color.r as f32 * alpha + dst.0[0] as f32 * (1.0 - alpha)) as u8;
                dst.0[1] = (color.g as f32 * alpha + dst.0[1] as f32 * (1.0 - alpha)) as u8;
                dst.0[2] = (color.b as f32 * alpha + dst.0[2] as f32 * (1.0 - alpha)) as u8;
                dst.0[3] = 255;
            });
        }
        caret_x += scaled.h_advance(glyph_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            color: ColorRgba::RED,
            stroke_width: 2.0,
        });
        assert_eq!(stack.next_badge_number(), 2);
        assert!(stack.undo());
        assert_eq!(stack.next_badge_number(), 1);
        assert!(stack.redo());
        assert_eq!(stack.items().len(), 1);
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
                color: ColorRgba::RED,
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
                color: ColorRgba::RED,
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
}
