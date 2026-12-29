mod export;
mod palette;
mod selection;

#[cfg(all(test, feature = "ui-tests"))]
use crate::state::into_render_image;
use crate::state::{bgra_into_render_image, spawn_shell_action};
#[cfg(not(all(test, feature = "ui-tests")))]
use crate::state::{copy_image_to_clipboard, copy_text_to_clipboard};
use crate::ui::{
    OVERLAY_EDGE_PAD, Palette, RADIUS_CHIP, RADIUS_ITEM, RADIUS_PANEL, SPACE_1, SPACE_2, TEXT_SM,
    TEXT_XS, floating_shadow, font_mono, readonly_output, toolbar_top,
};
use crate::window_manager;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::separator::Separator;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(all(test, feature = "ui-tests"))]
use interaction_tests::{copy_image_to_clipboard, copy_text_to_clipboard};
use std::sync::Arc;
#[cfg(all(test, feature = "ui-tests"))]
use suntools_capture::CapturedMonitor;
use suntools_capture::{
    Annotation, AnnotationKind, AnnotationStack, CapturedMonitorBgra, ColorRgba, MonitorMeta,
    Point2D, Rect2D, render_annotated_crop_bgra, render_annotated_crop_to_bgra, save_rgba,
};

const BAR_HEIGHT: f32 = 48.;
const PALETTE_HEIGHT: f32 = 40.;
const PALETTE_GAP: f32 = 4.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DrawTool {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Brush,
    Mosaic,
    Text,
    Badge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
    Move,
}

enum DragState {
    None,
    NewSelection {
        start: Point2D,
        /// Absorbs pointer overshoot when Space-panning hits a screen edge so releasing Space
        /// resumes resizing smoothly without jumping.
        corner_offset: Point2D,
    },
    AdjustSelection {
        handle: ResizeHandle,
        start: Point2D,
        origin: Rect2D,
    },
    Drawing {
        start: Point2D,
        current: Annotation,
    },
}

struct PendingText {
    pos: Point2D,
    input: Entity<InputState>,
    _sub: Subscription,
}

struct ScanPopup {
    title: &'static str,
    content: String,
    field: Option<Entity<TextareaState>>,
    is_url: bool,
}

pub(crate) struct OverlayFrame {
    pub monitor: MonitorMeta,
    render_image: Arc<RenderImage>,
}

const LOUPE_GRID: usize = 11;
const LOUPE_CELL_PX: f32 = 10.0;
const LOUPE_SIZE_PX: f32 = (LOUPE_GRID as f32) * LOUPE_CELL_PX;
const LOUPE_INFO_H: f32 = 42.0;
const LOUPE_OFFSET_PX: f32 = 18.0;

#[derive(Clone)]
enum CachedPaintOp {
    RectStroke {
        rect: Rect2D,
        stroke_width: f32,
        color: Hsla,
    },
    Path {
        path: Path,
        color: Hsla,
    },
    Quads {
        quads: Vec<(Bounds<Pixels>, Hsla)>,
    },
}

struct CachedVectorLayer {
    revision: u64,
    ops: Arc<Vec<CachedPaintOp>>,
}

#[derive(Clone, Copy)]
struct LoupeSample {
    anchor: Point2D,
    phys_x: u32,
    phys_y: u32,
    center_rgb: [u8; 3],
}

fn loupe_box_origin(pointer: Point2D, vw: f32, vh: f32) -> Point2D {
    let total_w = LOUPE_SIZE_PX;
    let total_h = LOUPE_SIZE_PX + LOUPE_INFO_H;
    let mut x = pointer.x + LOUPE_OFFSET_PX;
    let mut y = pointer.y + LOUPE_OFFSET_PX;
    if x + total_w + OVERLAY_EDGE_PAD > vw {
        x = (pointer.x - LOUPE_OFFSET_PX - total_w).max(OVERLAY_EDGE_PAD);
    }
    if y + total_h + OVERLAY_EDGE_PAD > vh {
        y = (pointer.y - LOUPE_OFFSET_PX - total_h).max(OVERLAY_EDGE_PAD);
    }
    Point2D {
        x: x.clamp(
            OVERLAY_EDGE_PAD,
            (vw - total_w - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD),
        ),
        y: y.clamp(
            OVERLAY_EDGE_PAD,
            (vh - total_h - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD),
        ),
    }
}

fn sample_bgra_pixel(bgra: &[u8], w: u32, h: u32, px_x: i32, px_y: i32) -> Option<[u8; 3]> {
    if px_x < 0 || px_y < 0 || px_x >= w as i32 || px_y >= h as i32 {
        return None;
    }
    let idx = ((px_y as usize) * (w as usize) + (px_x as usize)) * 4;
    let slice = bgra.get(idx..idx + 3)?;
    Some([slice[2], slice[1], slice[0]]) // BGRA -> RGB
}

fn compile_annotation_ops(ann: &Annotation, out: &mut Vec<CachedPaintOp>) {
    let color: Hsla = rgb(ann.color.to_u32_rgb()).into();
    match &ann.kind {
        AnnotationKind::Rect { rect } => {
            out.push(CachedPaintOp::RectStroke {
                rect: *rect,
                stroke_width: ann.stroke_width,
                color,
            });
        }
        AnnotationKind::Ellipse { rect } => {
            const KAPPA: f32 = 0.552_284_8;
            let r = rect.normalized();
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            let rx = (r.w * 0.5).max(1.0);
            let ry = (r.h * 0.5).max(1.0);
            let kx = rx * KAPPA;
            let ky = ry * KAPPA;
            let mut pb = PathBuilder::stroke(px(ann.stroke_width));
            pb.move_to(point(px(cx + rx), px(cy)));
            pb.cubic_bezier_to(
                point(px(cx), px(cy + ry)),
                point(px(cx + rx), px(cy + ky)),
                point(px(cx + kx), px(cy + ry)),
            );
            pb.cubic_bezier_to(
                point(px(cx - rx), px(cy)),
                point(px(cx - kx), px(cy + ry)),
                point(px(cx - rx), px(cy + ky)),
            );
            pb.cubic_bezier_to(
                point(px(cx), px(cy - ry)),
                point(px(cx - rx), px(cy - ky)),
                point(px(cx - kx), px(cy - ry)),
            );
            pb.cubic_bezier_to(
                point(px(cx + rx), px(cy)),
                point(px(cx + kx), px(cy - ry)),
                point(px(cx + rx), px(cy - ky)),
            );
            pb.close();
            if let Ok(path) = pb.build() {
                out.push(CachedPaintOp::Path { path, color });
            }
        }
        AnnotationKind::Arrow { start, end } => {
            let mut pb = PathBuilder::stroke(px(ann.stroke_width));
            pb.move_to(point(px(start.x), px(start.y)));
            pb.line_to(point(px(end.x), px(end.y)));
            if let Ok(path) = pb.build() {
                out.push(CachedPaintOp::Path { path, color });
            }
            let angle = (end.y - start.y).atan2(end.x - start.x);
            let head_len = 14.0 + ann.stroke_width * 2.0;
            let spread = std::f32::consts::PI / 6.5;
            let mut hp = PathBuilder::fill();
            hp.move_to(point(px(end.x), px(end.y)));
            hp.line_to(point(
                px(end.x - head_len * (angle - spread).cos()),
                px(end.y - head_len * (angle - spread).sin()),
            ));
            hp.line_to(point(
                px(end.x - head_len * (angle + spread).cos()),
                px(end.y - head_len * (angle + spread).sin()),
            ));
            hp.close();
            if let Ok(path) = hp.build() {
                out.push(CachedPaintOp::Path { path, color });
            }
        }
        AnnotationKind::Brush { points } => {
            if points.len() >= 2 {
                let mut pb = PathBuilder::stroke(px(ann.stroke_width));
                pb.move_to(point(px(points[0].x), px(points[0].y)));
                for p in &points[1..] {
                    pb.line_to(point(px(p.x), px(p.y)));
                }
                if let Ok(path) = pb.build() {
                    out.push(CachedPaintOp::Path { path, color });
                }
            }
        }
        AnnotationKind::Mosaic { rect, .. } => {
            let r = rect.normalized();
            if r.w <= 0.0 || r.h <= 0.0 {
                return;
            }
            // Crisp translucent checkered preview; exact averaged mosaic is baked on export.
            // Scale grid step with region area so quads per frame stay bounded (<= ~400).
            const MAX_PREVIEW_QUADS: f32 = 400.0;
            let cell = (r.w * r.h / MAX_PREVIEW_QUADS)
                .sqrt()
                .max(r.w / MAX_PREVIEW_QUADS)
                .max(r.h / MAX_PREVIEW_QUADS)
                .ceil()
                .max(10.0);
            let mut quads = Vec::new();
            let mut y = r.y;
            let mut row = 0;
            while y < r.y + r.h {
                let mut x = r.x;
                let mut col = 0;
                let ch = cell.min(r.y + r.h - y);
                while x < r.x + r.w {
                    let cw = cell.min(r.x + r.w - x);
                    let shade = if (row + col) % 2 == 0 {
                        Hsla::from(rgb(0x1C1C1E)).opacity(0.68)
                    } else {
                        Hsla::from(rgb(0x48484A)).opacity(0.62)
                    };
                    quads.push((
                        Bounds::new(point(px(x), px(y)), size(px(cw), px(ch))),
                        shade,
                    ));
                    x += cell;
                    col += 1;
                }
                y += cell;
                row += 1;
            }
            if !quads.is_empty() {
                out.push(CachedPaintOp::Quads { quads });
            }
        }
        AnnotationKind::Text { .. } | AnnotationKind::Badge { .. } => {}
    }
}

fn paint_cached_op(op: &CachedPaintOp, window: &mut Window) {
    match op {
        CachedPaintOp::RectStroke {
            rect,
            stroke_width,
            color,
        } => paint_rect_stroke(*rect, *stroke_width, *color, window),
        CachedPaintOp::Path { path, color } => window.paint_path(path.clone(), *color),
        CachedPaintOp::Quads { quads } => {
            for (bounds, color) in quads {
                window.paint_quad(fill(*bounds, *color));
            }
        }
    }
}

impl OverlayFrame {
    pub(crate) fn from_bgra(captured: CapturedMonitorBgra) -> Self {
        Self {
            monitor: captured.meta,
            render_image: bgra_into_render_image(captured.bgra),
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
impl From<CapturedMonitor> for OverlayFrame {
    fn from(monitor: CapturedMonitor) -> Self {
        let (meta, rgba) = monitor.into_parts();
        let render_image = into_render_image(rgba);
        Self {
            monitor: meta,
            render_image,
        }
    }
}

pub struct ScreenshotOverlayView {
    monitor: MonitorMeta,
    qr_epoch: Option<u64>,
    display_id: Option<DisplayId>,
    display_origin: (f32, f32),
    render_image: Arc<RenderImage>,
    focus_handle: FocusHandle,
    view_size: (f32, f32),
    hover_snap: Option<Rect2D>,
    snap_defer_task: Option<Task<()>>,
    snap_defer_gen: u64,
    last_pointer: Option<Point2D>,
    last_loupe_key: Option<(i32, i32, u32, u32)>,
    space_pan_active: bool,
    selection: Option<Rect2D>,
    tool: DrawTool,
    palette_open: bool,
    color: ColorRgba,
    mark_size: palette::MarkSize,
    stack: AnnotationStack,
    vector_cache: CachedVectorLayer,
    last_click_badge: Option<u32>,
    drag: DragState,
    pending_text: Option<PendingText>,
    scan_popup: Option<ScanPopup>,
    scan_task: Option<Task<()>>,
    toast: Option<String>,
    closing: bool,
}

impl ScreenshotOverlayView {
    pub(crate) fn is_qr_mode(&self) -> bool {
        self.qr_epoch.is_some()
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing
    }

    pub(crate) fn has_valid_selection(&self) -> bool {
        self.selection.is_some_and(|r| {
            let n = r.normalized();
            n.w > 0.0 && n.h > 0.0
        })
    }

    fn close_scan_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scan_popup = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn new(
        frame: OverlayFrame,
        display_id: Option<DisplayId>,
        display_origin: (f32, f32),
        qr_epoch: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let OverlayFrame {
            monitor,
            render_image,
        } = frame;
        let focus_handle = cx.focus_handle();
        let vb = window.viewport_size();
        let sf = monitor.scale_factor.max(1.0);
        #[cfg(target_os = "windows")]
        let fallback_size = (
            monitor.physical_width().max(1) as f32 / sf,
            monitor.physical_height().max(1) as f32 / sf,
        );
        #[cfg(not(target_os = "windows"))]
        let fallback_size = {
            let _ = sf;
            (
                monitor.logical_width.max(1) as f32,
                monitor.logical_height.max(1) as f32,
            )
        };
        let view_size = if f32::from(vb.width) > 1.0 && f32::from(vb.height) > 1.0 {
            (f32::from(vb.width), f32::from(vb.height))
        } else {
            fallback_size
        };
        window.focus(&focus_handle, cx);
        cx.on_release(|view: &mut Self, cx| {
            cx.drop_image(view.render_image.clone(), None);
        })
        .detach();

        Self {
            monitor,
            qr_epoch,
            display_id,
            display_origin,
            render_image,
            focus_handle,
            view_size,
            hover_snap: None,
            snap_defer_task: None,
            snap_defer_gen: 0,
            last_pointer: None,
            last_loupe_key: None,
            space_pan_active: false,
            selection: None,
            tool: DrawTool::Select,
            palette_open: false,
            color: palette::RED,
            mark_size: palette::MarkSize::MEDIUM,
            stack: AnnotationStack::new(),
            vector_cache: CachedVectorLayer {
                revision: 0,
                ops: Arc::new(Vec::new()),
            },
            last_click_badge: None,
            drag: DragState::None,
            pending_text: None,
            scan_popup: None,
            scan_task: None,
            toast: None,
            closing: false,
        }
    }

    /// Rebuilds the tessellated GPU vector path cache only when `self.stack.revision()` changes,
    /// avoiding O(N) CPU path re-tessellation on every pointer-move frame.
    fn cached_vector_ops(&mut self) -> Arc<Vec<CachedPaintOp>> {
        let rev = self.stack.revision();
        if self.vector_cache.revision != rev {
            let mut ops = Vec::with_capacity(self.stack.items().len());
            for ann in self.stack.items() {
                compile_annotation_ops(ann, &mut ops);
            }
            self.vector_cache = CachedVectorLayer {
                revision: rev,
                ops: Arc::new(ops),
            };
        }
        Arc::clone(&self.vector_cache.ops)
    }

    fn loupe_sample(&self) -> Option<LoupeSample> {
        if self.qr_epoch.is_some() || self.scan_popup.is_some() || self.pending_text.is_some() {
            return None;
        }
        let show_loupe = self.selection.is_none()
            || matches!(
                self.drag,
                DragState::NewSelection { .. }
                    | DragState::AdjustSelection {
                        handle: ResizeHandle::Nw
                            | ResizeHandle::N
                            | ResizeHandle::Ne
                            | ResizeHandle::E
                            | ResizeHandle::Se
                            | ResizeHandle::S
                            | ResizeHandle::Sw
                            | ResizeHandle::W,
                        ..
                    }
            );
        if !show_loupe {
            return None;
        }
        let ptr = self.last_pointer?;
        let bgra = self.render_image.as_bytes(0)?;
        let pw = self.monitor.physical_width();
        let ph = self.monitor.physical_height();
        if pw == 0 || ph == 0 {
            return None;
        }
        let (sx, sy) = self.scales();
        let phys_x = ((ptr.x * sx).floor() as i32).clamp(0, pw as i32 - 1);
        let phys_y = ((ptr.y * sy).floor() as i32).clamp(0, ph as i32 - 1);
        let center_rgb = sample_bgra_pixel(bgra, pw, ph, phys_x, phys_y)?;
        let (vw, vh) = self.view_size;
        Some(LoupeSample {
            anchor: loupe_box_origin(ptr, vw, vh),
            phys_x: phys_x as u32,
            phys_y: phys_y as u32,
            center_rgb,
        })
    }

    pub(super) fn loupe_key(&self) -> Option<(i32, i32, u32, u32)> {
        self.loupe_sample().map(|s| {
            (
                s.anchor.x.round() as i32,
                s.anchor.y.round() as i32,
                s.phys_x,
                s.phys_y,
            )
        })
    }

    fn has_repeatable_selection(&self, cx: &App) -> bool {
        cx.global::<crate::state::AppState>()
            .windows
            .lock()
            .last_screenshot_selection
            .is_some_and(|((mx, my), _)| (mx, my) == (self.monitor.x, self.monitor.y))
    }

    fn copy_loupe_color(&mut self, cx: &mut Context<Self>) {
        if let Some(sample) = self.loupe_sample() {
            let [r, g, b] = sample.center_rgb;
            let hex = format!("#{r:02X}{g:02X}{b:02X}");
            match copy_text_to_clipboard(&hex) {
                Ok(()) => self.toast = Some(format!("已复制色值 {hex}")),
                Err(_) => self.toast = Some("复制色值失败，请重试".into()),
            }
            cx.notify();
        }
    }

    fn restore_last_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let saved = cx
            .global::<crate::state::AppState>()
            .windows
            .lock()
            .last_screenshot_selection;
        let Some(((mx, my), rect)) = saved else {
            return false;
        };
        if (mx, my) != (self.monitor.x, self.monitor.y) {
            return false;
        }
        let (vw, vh) = self.view_size;
        let clamped = rect.clamped_to(vw, vh);
        if clamped.w >= 4.0 && clamped.h >= 4.0 {
            self.selection = Some(clamped);
            self.hover_snap = None;
            self.snap_defer_task = None;
            self.toast = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    fn select_tool(&mut self, tool: DrawTool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.palette_open = false;
        cx.notify();
    }

    fn sync_view_size(&mut self, window: &Window) {
        let vb = window.viewport_size();
        let w = f32::from(vb.width);
        let h = f32::from(vb.height);
        if w > 1.0 && h > 1.0 {
            self.view_size = (w, h);
        }
    }

    fn scales(&self) -> (f32, f32) {
        let (vw, vh) = self.view_size;
        let sx = if vw > 0.0 {
            self.monitor.physical_width() as f32 / vw
        } else {
            self.monitor.scale_factor
        };
        let sy = if vh > 0.0 {
            self.monitor.physical_height() as f32 / vh
        } else {
            self.monitor.scale_factor
        };
        (sx, sy)
    }

    pub(super) fn clamp_pending_text_pos(&self, pos: Point2D) -> Point2D {
        let (vw, vh) = self.view_size;
        Point2D {
            x: pos.x.clamp(
                OVERLAY_EDGE_PAD,
                (vw - 208.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD),
            ),
            y: pos.y.clamp(
                OVERLAY_EDGE_PAD,
                (vh - 44.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD),
            ),
        }
    }

    fn commit_pending_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pt) = self.pending_text.take() {
            let content = pt.input.read(cx).value().trim().to_string();
            if !content.is_empty() {
                let pos = self.clamp_pending_text_pos(pt.pos);
                self.stack.push(Annotation {
                    kind: AnnotationKind::Text {
                        pos,
                        content,
                        font_size: self.mark_size.font_size,
                    },
                    color: self.color,
                    stroke_width: self.mark_size.stroke_width,
                });
            }
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }
}

/// Paints an axis-aligned rectangle outline using 4 non-overlapping quads so interactive
/// borders never trigger CPU `tiny_skia` stroking, `path_winding::bin`, or GPU path buffer uploads.
fn paint_rect_stroke(rect: Rect2D, stroke_width: f32, color: Hsla, window: &mut Window) {
    let r = rect.normalized();
    let t = stroke_width.max(1.0);
    let half = t * 0.5;
    window.paint_quad(fill(
        Bounds::new(
            point(px(r.x - half), px(r.y - half)),
            size(px(r.w + t), px(t)),
        ),
        color,
    ));
    window.paint_quad(fill(
        Bounds::new(
            point(px(r.x - half), px(r.y + r.h - half)),
            size(px(r.w + t), px(t)),
        ),
        color,
    ));
    let side_h = (r.h - t).max(0.0);
    if side_h > 0.0 {
        window.paint_quad(fill(
            Bounds::new(
                point(px(r.x - half), px(r.y + half)),
                size(px(t), px(side_h)),
            ),
            color,
        ));
        window.paint_quad(fill(
            Bounds::new(
                point(px(r.x + r.w - half), px(r.y + half)),
                size(px(t), px(side_h)),
            ),
            color,
        ));
    }
}

fn paint_annotation(ann: &Annotation, window: &mut Window) {
    let mut ops = Vec::with_capacity(2);
    compile_annotation_ops(ann, &mut ops);
    for op in &ops {
        paint_cached_op(op, window);
    }
}

impl Render for ScreenshotOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_view_size(window);
        let (vw, vh) = self.view_size;
        let selection = self.selection.map(Rect2D::normalized);
        let (sx, sy) = self.scales();
        let loupe = self.loupe_sample();
        let cached_ops = self.cached_vector_ops();

        let drawing_ann = match &self.drag {
            DragState::Drawing { current, .. } => Some(current),
            _ => None,
        };
        // Text and badge overlays built directly from borrows (avoid double-cloning annotations).
        let text_nodes: Vec<AnyElement> = if self.stack.items().is_empty() && drawing_ann.is_none()
        {
            Vec::new()
        } else {
            self.stack
                .items()
                .iter()
                .chain(drawing_ann)
                .filter_map(|ann| match &ann.kind {
                    AnnotationKind::Text {
                        pos,
                        content,
                        font_size,
                    } => Some(
                        div()
                            .absolute()
                            .left(px(pos.x))
                            .top(px(pos.y))
                            .text_size(px(*font_size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ann.color.to_u32_rgb()))
                            .child(content.clone())
                            .into_any_element(),
                    ),
                    AnnotationKind::Badge {
                        pos,
                        number,
                        radius,
                    } => Some(
                        div()
                            .absolute()
                            .left(px(pos.x - *radius))
                            .top(px(pos.y - *radius))
                            .size(px(*radius * 2.0))
                            .rounded_full()
                            .bg(rgb(ann.color.to_u32_rgb()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(*radius))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(ann.color.badge_text_color().to_u32_rgb()))
                            .child(number.to_string())
                            .into_any_element(),
                    ),
                    _ => None,
                })
                .collect()
        };
        let drawing_ann = drawing_ann.cloned();
        let render_image_for_loupe = loupe.map(|_| self.render_image.clone());
        let phys_dims = (
            self.monitor.physical_width(),
            self.monitor.physical_height(),
        );
        let dark_p = Palette::from_dark(true);

        // GPUI anchors the measured toolbar width to the selection's right edge.
        let toolbar_pos = selection
            .filter(|_| {
                self.qr_epoch.is_none()
                    && matches!(self.drag, DragState::None)
                    && self.pending_text.is_none()
            })
            .map(|r| {
                point(
                    px((r.x + r.w).min(vw - OVERLAY_EDGE_PAD)),
                    px(toolbar_top(r.y, r.h, BAR_HEIGHT, vh)),
                )
            });
        let hover_snap = if selection.is_none() && self.qr_epoch.is_none() {
            self.hover_snap
        } else {
            None
        };

        div()
            .id("screenshot-overlay")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_crosshair()
            .capture_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                if this.closing {
                    cx.stop_propagation();
                    return;
                }
                if this.qr_epoch.is_some() {
                    if key == "escape" {
                        this.closing = true;
                        window_manager::close_screenshots_from(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if let Some(pop) = &this.scan_popup {
                    if key == "escape" {
                        this.close_scan_popup(window, cx);
                    } else if key == "enter" {
                        this.copy_scan_result(window, cx);
                    } else if pop
                        .field
                        .as_ref()
                        .is_some_and(|f| f.read(cx).focus_handle(cx).is_focused(window))
                    {
                        // Let the result handle selection and copy without closing the overlay.
                        return;
                    } else if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("c") {
                        this.copy_scan_result(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if let Some(pt) = &this.pending_text {
                    if pt.input.read(cx).is_composing() {
                        return;
                    }
                    if key == "escape" {
                        this.pending_text = None;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    // Allow Ctrl/Cmd+Z/S/T/P/C and regular text keys to reach the inline Input.
                    return;
                }
                let matches_pin_hotkey = cx
                    .global::<crate::state::AppState>()
                    .engine
                    .with_config(|cfg| {
                        crate::hotkeys::keystroke_matches_hotkey(
                            &ev.keystroke,
                            &cfg.pin_clipboard_hotkey,
                        )
                    });
                if key == "space" && matches!(this.drag, DragState::NewSelection { .. }) {
                    this.space_pan_active = true;
                    cx.stop_propagation();
                    return;
                }
                if key.eq_ignore_ascii_case("c")
                    && ev.keystroke.modifiers.shift
                    && !ev.keystroke.modifiers.secondary(cx)
                    && !ev.keystroke.modifiers.alt
                    && this.loupe_sample().is_some()
                {
                    this.copy_loupe_color(cx);
                    cx.stop_propagation();
                    return;
                }
                if this.selection.is_none()
                    && key.eq_ignore_ascii_case("r")
                    && ev.keystroke.modifiers == Modifiers::default()
                    && this.restore_last_selection(cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if key == "escape" {
                    this.closing = true;
                    window_manager::close_screenshots_from(window, cx);
                    cx.stop_propagation();
                } else if key == "enter" {
                    this.finish_copy(window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("s") {
                    this.finish_save(window, cx);
                    cx.stop_propagation();
                } else if (ev.keystroke.modifiers.secondary(cx)
                    && (key.eq_ignore_ascii_case("t") || key.eq_ignore_ascii_case("p")))
                    || (key.eq_ignore_ascii_case("p")
                        && ev.keystroke.modifiers == Modifiers::default())
                    || matches_pin_hotkey
                {
                    this.finish_pin(window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers.secondary(cx)
                    && key.eq_ignore_ascii_case("c")
                    && this.selection.is_some()
                {
                    this.finish_copy(window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("z") {
                    if ev.keystroke.modifiers.shift {
                        this.stack.redo();
                    } else {
                        this.stack.undo();
                    }
                    cx.notify();
                    cx.stop_propagation();
                } else if this.selection.is_some() && !ev.keystroke.modifiers.secondary(cx) {
                    let step = if ev.keystroke.modifiers.shift { 10.0 } else { 1.0 };
                    match key {
                        "left" => {
                            this.nudge_selection(-step, 0.0);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "right" => {
                            this.nudge_selection(step, 0.0);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "up" => {
                            this.nudge_selection(0.0, -step);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "down" => {
                            this.nudge_selection(0.0, step);
                            cx.notify();
                            cx.stop_propagation();
                        }
                        "1" | "v" => this.select_tool(DrawTool::Select, cx),
                        "2" | "r" => this.select_tool(DrawTool::Rect, cx),
                        "3" | "e" => this.select_tool(DrawTool::Ellipse, cx),
                        "4" | "a" => this.select_tool(DrawTool::Arrow, cx),
                        "5" | "b" => this.select_tool(DrawTool::Brush, cx),
                        "6" | "m" => this.select_tool(DrawTool::Mosaic, cx),
                        "7" | "t" => this.select_tool(DrawTool::Text, cx),
                        "8" | "n" => this.select_tool(DrawTool::Badge, cx),
                        _ => {}
                    }
                }
            }))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, _| {
                if ev.keystroke.key.as_str() == "space" {
                    this.space_pan_active = false;
                }
            }))
            // The first click of a double-click can put a text input under the
            // pointer. Intercept the second press before that input consumes it.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if this.qr_epoch.is_none() && this.scan_popup.is_none() && ev.button == MouseButton::Left && ev.click_count >= 2 && this.selection.is_some() {
                    cx.stop_propagation();
                    this.copy_on_double_click(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    // The popup consumes its own clicks before they reach this handler.
                    if this.scan_popup.is_some() && ev.click_count >= 2 && this.selection.is_some() {
                        cx.stop_propagation();
                        this.copy_on_double_click(window, cx);
                        return;
                    }
                    this.sync_view_size(window);
                    this.on_pointer_down(
                        Point2D {
                            x: f32::from(ev.position.x),
                            y: f32::from(ev.position.y),
                        },
                        window,
                        cx,
                    );
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    if !this.closing {
                        this.closing = true;
                        window_manager::close_screenshots_from(window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                this.sync_view_size(window);
                this.on_pointer_move(
                    Point2D {
                        x: f32::from(ev.position.x),
                        y: f32::from(ev.position.y),
                    },
                    cx,
                );
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(Self::on_pointer_up),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(Self::on_pointer_up),
            )
            // Frozen desktop background texture (zero-copy GPU)
            .child(
                img(self.render_image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            // Interactive GPU Canvas (dim mask, selection frame, handles, annotations)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let dim = Hsla::from(rgb(0x000000)).opacity(0.42);

                        if let Some(r) = selection {
                            // 4 dim quads around the clear selection window.
                            window.paint_quad(fill(
                                Bounds::new(point(px(0.), px(0.)), size(px(w), px(r.y.max(0.0)))),
                                dim,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(0.), px(r.y + r.h)),
                                    size(px(w), px((h - r.y - r.h).max(0.0))),
                                ),
                                dim,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(0.), px(r.y)),
                                    size(px(r.x.max(0.0)), px(r.h)),
                                ),
                                dim,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(r.x + r.w), px(r.y)),
                                    size(px((w - r.x - r.w).max(0.0)), px(r.h)),
                                ),
                                dim,
                            ));

                            // Cached committed annotations (zero per-frame re-tessellation) + active stroke
                            for op in cached_ops.iter() {
                                paint_cached_op(op, window);
                            }
                            if let Some(ref ann) = drawing_ann {
                                paint_annotation(ann, window);
                            }

                            // High-contrast neutral selection border (subtle dark halo + crisp white inner rim)
                            let accent: Hsla = rgb(0x0A84FF).into();
                            paint_rect_stroke(r, 2.5, Hsla::from(rgb(0x0F172A)).opacity(0.42), window);
                            paint_rect_stroke(r, 1.5, Hsla::from(rgb(0xFFFFFF)).opacity(0.95), window);

                            // 8 resize handles
                            let pts = [
                                (r.x, r.y),
                                (r.x + r.w * 0.5, r.y),
                                (r.x + r.w, r.y),
                                (r.x + r.w, r.y + r.h * 0.5),
                                (r.x + r.w, r.y + r.h),
                                (r.x + r.w * 0.5, r.y + r.h),
                                (r.x, r.y + r.h),
                                (r.x, r.y + r.h * 0.5),
                            ];
                            for (hx, hy) in pts {
                                window.paint_quad(fill(
                                    Bounds::new(point(px(hx - 3.5), px(hy - 3.5)), size(px(7.), px(7.))),
                                    rgb(0xFFFFFF),
                                ));
                                window.paint_quad(fill(
                                    Bounds::new(point(px(hx - 2.0), px(hy - 2.0)), size(px(4.), px(4.))),
                                    accent,
                                ));
                            }
                        } else {
                            window.paint_quad(fill(
                                Bounds::new(point(px(0.), px(0.)), size(px(w), px(h))),
                                dim,
                            ));
                            // Auto window-snap highlight rectangle (V03-05)
                            if let Some(sr) = hover_snap {
                                let accent: Hsla = rgb(0x38BDF8).into();
                                window.paint_quad(fill(
                                    Bounds::new(point(px(sr.x), px(sr.y)), size(px(sr.w), px(sr.h))),
                                    accent.opacity(0.08),
                                ));
                                paint_rect_stroke(sr, 2.0, accent, window);
                            }
                        }

                        // Zero-allocation pixel loupe drawn directly from the frozen BGRA frame.
                        if let (Some(sample), Some(img)) = (loupe, &render_image_for_loupe)
                            && let Some(bgra) = img.as_bytes(0)
                        {
                            let ox = sample.anchor.x;
                            let oy = sample.anchor.y;
                            let half = (LOUPE_GRID / 2) as i32;
                            let (pw, ph) = phys_dims;
                            // Dark matte backing for out-of-bounds pixels near screen edges.
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(ox), px(oy)),
                                    size(px(LOUPE_SIZE_PX), px(LOUPE_SIZE_PX)),
                                ),
                                rgb(0x111318),
                            ));
                            for gy in 0..LOUPE_GRID {
                                let py = sample.phys_y as i32 + (gy as i32 - half);
                                for gx in 0..LOUPE_GRID {
                                    let px_i = sample.phys_x as i32 + (gx as i32 - half);
                                    if let Some([r, g, b]) = sample_bgra_pixel(bgra, pw, ph, px_i, py) {
                                        let hex = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                                        window.paint_quad(fill(
                                            Bounds::new(
                                                point(
                                                    px(ox + gx as f32 * LOUPE_CELL_PX),
                                                    px(oy + gy as f32 * LOUPE_CELL_PX),
                                                ),
                                                size(px(LOUPE_CELL_PX), px(LOUPE_CELL_PX)),
                                            ),
                                            rgb(hex),
                                        ));
                                    }
                                }
                            }
                            // Center crosshair strips + target pixel outline.
                            let mid_x = ox + half as f32 * LOUPE_CELL_PX;
                            let mid_y = oy + half as f32 * LOUPE_CELL_PX;
                            let guide = Hsla::from(rgb(0x38BDF8)).opacity(0.45);
                            window.paint_quad(fill(
                                Bounds::new(point(px(ox), px(mid_y)), size(px(LOUPE_SIZE_PX), px(1.0))),
                                guide,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(ox), px(mid_y + LOUPE_CELL_PX - 1.0)), size(px(LOUPE_SIZE_PX), px(1.0))),
                                guide,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(mid_x), px(oy)), size(px(1.0), px(LOUPE_SIZE_PX))),
                                guide,
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(mid_x + LOUPE_CELL_PX - 1.0), px(oy)), size(px(1.0), px(LOUPE_SIZE_PX))),
                                guide,
                            ));
                            paint_rect_stroke(
                                Rect2D {
                                    x: mid_x,
                                    y: mid_y,
                                    w: LOUPE_CELL_PX,
                                    h: LOUPE_CELL_PX,
                                },
                                1.5,
                                rgb(0xFFFFFF).into(),
                                window,
                            );
                            paint_rect_stroke(
                                Rect2D {
                                    x: ox,
                                    y: oy,
                                    w: LOUPE_SIZE_PX,
                                    h: LOUPE_SIZE_PX,
                                },
                                1.5,
                                Hsla::from(rgb(0xE2E8F0)).opacity(0.85),
                                window,
                            );
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            // Pixel loupe metadata strip (physical coords + HEX swatch)
            .when_some(loupe, |el, sample| {
                let [r, g, b] = sample.center_rgb;
                let swatch_hex = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                el.child(
                    div()
                        .id("shot-loupe-info")
                        .absolute()
                        .left(px(sample.anchor.x))
                        .top(px(sample.anchor.y + LOUPE_SIZE_PX + 2.0))
                        .min_w(px(LOUPE_SIZE_PX))
                        .px(px(6.0))
                        .py(px(4.0))
                        .rounded(px(RADIUS_CHIP))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .bg(dark_p.surface_raised.opacity(0.94))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .size(px(9.0))
                                        .rounded(px(2.0))
                                        .border_1()
                                        .border_color(Hsla::from(rgb(0xFFFFFF)).opacity(0.6))
                                        .bg(rgb(swatch_hex)),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_XS))
                                        .line_height(px(15.0))
                                        .font_family(font_mono())
                                        .text_color(dark_p.text)
                                        .child(format!("#{r:02X}{g:02X}{b:02X}")),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_XS))
                                .line_height(px(15.0))
                                .font_family(font_mono())
                                .text_color(dark_p.text_muted)
                                .child(format!("{}, {}", sample.phys_x, sample.phys_y)),
                        )
                        .test_support(),
                )
            })
            // Crisp text & badge overlays
            .children(text_nodes)
            // Keep the dimensions clear of the toolbar when it flips above the selection.
            .when_some(selection, |el, r| {
                let pw = (r.w * sx).round() as u32;
                let ph = (r.h * sy).round() as u32;
                let bx = r.x.clamp(OVERLAY_EDGE_PAD, (vw - 108.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD));
                let by = if let Some(pos) = toolbar_pos.filter(|pos| pos.y < px(r.y)) {
                    if r.y + 28. <= vh {
                        r.y + 8.
                    } else {
                        (f32::from(pos.y) - PALETTE_HEIGHT - PALETTE_GAP - 28.).max(OVERLAY_EDGE_PAD)
                    }
                } else if r.y - 28.0 >= OVERLAY_EDGE_PAD {
                    r.y - 28.0
                } else {
                    (r.y + 8.0).min((vh - 28.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD))
                };
                el.child(
                    div()
                        .id("shot-dimensions")
                        .absolute()
                        .left(px(bx))
                        .top(px(by))
                        .px(px(SPACE_2))
                        .py(px(2.))
                        .rounded(px(RADIUS_CHIP))
                        .border_1()
                        .border_color(dark_p.border)
                        .bg(dark_p.surface_raised.opacity(0.92))
                        .text_color(dark_p.text)
                        .text_size(px(TEXT_XS))
                        .font_family(font_mono())
                        .child(format!("{pw} × {ph}"))
                        .test_support(),
                )
            })
            // Inline text annotation editor (clamped within viewport)
            .when_some(self.pending_text.as_ref(), |el, pt| {
                let clamped = self.clamp_pending_text_pos(pt.pos);
                el.child(
                    div()
                        .absolute()
                        .left(px(clamped.x))
                        .top(px(clamped.y))
                        .w(px(208.))
                        .p(px(SPACE_1))
                        .rounded(px(RADIUS_ITEM))
                        .bg(dark_p.surface_raised)
                        .border_1()
                        .border_color(dark_p.brand)
                        .shadow(floating_shadow(&dark_p))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Input::new(&pt.input).small()),
                )
            })
            // Floating action toolbar
            .when_some(toolbar_pos, |el,pos| {
                // Keep all 16 tool icons at 16 px while fitting six separate chevrons.
                let available = (vw - 2. * OVERLAY_EDGE_PAD).max(1.);
                let (button_edge, caret_width, gap, padding) = if available >= 668. {
                    (28., 18., SPACE_1, SPACE_2)
                } else if available >= 608. {
                    (28., 15., 2., SPACE_2)
                } else {
                    (26., 12., 1., SPACE_1)
                };
                // The capture toolbar stays dark even when the application uses its light theme.
                let idle = ButtonCustomVariant::new(cx)
                    .foreground(dark_p.text)
                    .hover(dark_p.fill_secondary_hover)
                    .active(dark_p.surface_active);
                let button = |id: &'static str,
                              icon: LucideIcon,
                              tip: SharedString,
                              active: bool| {
                    let b = Button::new(id).size(px(button_edge)).icon(icon).tooltip(tip);
                    if active { b.primary() } else { b.custom(idle) }
                };
                let pin_tip: SharedString = cx
                    .global::<crate::state::AppState>()
                    .engine
                    .with_config(|cfg| {
                        let hotkey = cfg.pin_clipboard_hotkey.trim();
                        let (local_t, local_p, local_label) = if cfg!(target_os = "macos") {
                            ("Super+KeyT", "Super+KeyP", "Cmd+T / P")
                        } else {
                            ("Control+KeyT", "Control+KeyP", "Ctrl+T / P")
                        };
                        if hotkey.is_empty()
                            || crate::hotkeys::hotkeys_conflict(hotkey, local_t)
                            || crate::hotkeys::hotkeys_conflict(hotkey, local_p)
                        {
                            format!("原地贴图 ({local_label})").into()
                        } else {
                            format!(
                                "原地贴图 ({} / {local_label})",
                                suntools_core::AppConfig::display_hotkey(hotkey)
                            )
                            .into()
                        }
                    });
                let divider = || {
                    Separator::vertical()
                        .w(px(1.))
                        .h(px(22.))
                        .mx(px(gap.min(3.)))
                        .color(dark_p.border)
                };
                let above = selection.is_some_and(|r| pos.y < px(r.y));
                el.child(anchored().anchor(Anchor::TopRight).position(pos)
                    .snap_to_window_with_margin(px(OVERLAY_EDGE_PAD))
                    .child(div()
                        .id("shot-toolbar")
                        .occlude()
                        .max_w(px(available))
                        .overflow_x_scroll()
                        .flex()
                        .items_center()
                        .h(px(BAR_HEIGHT))
                        .gap(px(gap))
                        .px(px(padding))
                        .rounded(px(RADIUS_PANEL))
                        .bg(dark_p.surface_raised.opacity(0.96))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .text_color(dark_p.text)
                        .shadow(floating_shadow(&dark_p))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children([
                            ("t-sel", LucideIcon::MousePointer2, "调整选区", DrawTool::Select),
                            ("t-rect", LucideIcon::Square, "矩形", DrawTool::Rect),
                            ("t-ell", LucideIcon::Circle, "椭圆", DrawTool::Ellipse),
                            ("t-arr", LucideIcon::ArrowUpRight, "箭头", DrawTool::Arrow),
                            ("t-bru", LucideIcon::Pencil, "画笔", DrawTool::Brush),
                            ("t-mos", LucideIcon::Grid3x3, "马赛克打码", DrawTool::Mosaic),
                            ("t-txt", LucideIcon::Type, "文字", DrawTool::Text),
                            ("t-num", LucideIcon::Hash, "序号标注", DrawTool::Badge),
                        ].into_iter().map(|(id, icon, tip, tool)| {
                            let active = self.tool == tool;
                            let has_palette = !matches!(tool, DrawTool::Select | DrawTool::Mosaic);
                            let show_palette = has_palette && active && self.palette_open
                                && self.scan_popup.is_none();
                            let tool_button = button(id, icon, tip.into(), active)
                                // Bring the two glyphs together without shrinking either hit target.
                                .when(has_palette, |b| b.pl(px(6.)))
                                .when(active && has_palette, |b| b.rounded_r(px(0.)))
                                .on_click(cx.listener(move |t, _, _, cx| t.select_tool(tool, cx)));
                            div()
                                .relative()
                                .flex()
                                .flex_shrink_0()
                                .h(px(button_edge))
                                .when(show_palette, |el| {
                                    el.child(self.annotation_palette(button_edge, above, &dark_p, cx))
                                })
                                .child(tool_button)
                                .when(has_palette, |el| {
                                    el.child(self.palette_caret(tool, caret_width, &dark_p, cx))
                                })
                        }))
                        .child(divider())
                        .child(button("t-undo", LucideIcon::Undo2, "撤销".into(), false)
                            .disabled(!self.stack.can_undo())
                            .on_click(cx.listener(|t, _, _, cx| { if t.stack.undo() { cx.notify(); } })))
                        .child(button("t-redo", LucideIcon::Redo2, "重做".into(), false)
                            .disabled(!self.stack.can_redo())
                            .on_click(cx.listener(|t, _, _, cx| { if t.stack.redo() { cx.notify(); } })))
                        .child(divider())
                        .child(button("t-ocr", LucideIcon::ScanText, "离线 OCR 识别文字".into(), false).on_click(cx.listener(|t, _, w, cx| t.run_scan(false,w, cx))))
                        .child(button("t-qr", LucideIcon::ScanQrCode, "识别二维码".into(), false).on_click(cx.listener(|t, _, w, cx| t.run_scan(true,w, cx))))
                        .child(divider())
                        .child(button("t-pin", LucideIcon::Pin, pin_tip, false).on_click(cx.listener(|t, _, w, cx| t.finish_pin(w, cx))))
                        .child(button(
                            "t-save",
                            LucideIcon::Download,
                            if cfg!(target_os = "macos") {
                                "保存图片 (Cmd+S)"
                            } else {
                                "保存图片 (Ctrl+S)"
                            }
                            .into(),
                            false,
                        ).on_click(cx.listener(|t, _, w, cx| t.finish_save(w, cx))))
                        .child(button("t-ok", LucideIcon::Check, "复制并关闭（双击选区或 Enter）".into(), true).on_click(cx.listener(|t, _, w, cx| t.finish_copy(w, cx))))
                        .child(button("t-no", LucideIcon::X, "取消 (Esc)".into(), false).on_click(cx.listener(|t, _, w, cx| {
                            if !t.closing {
                                t.closing = true;
                                window_manager::close_screenshots_from(w, cx);
                            }
                        }))).test_support()
                ))
            })
            // OCR / QR scan result floating card (V03-07, V03-09)
            .when_some(self.scan_popup.as_mut(), |el, pop| {
                let field = pop.field.get_or_insert_with(|| cx.new(|cx| {
                    TextareaState::new(window, cx).auto_grow(1, 10).default_value(pop.content.as_str())
                }));
                let open_url = pop.is_url.then(|| pop.content.trim().to_string());
                let popup_w = (vw - 48.0).clamp(200.0, 380.0);
                let popup_max_h = (vh - 96.0).clamp(160.0, 340.0);
                el.child(
                    div()
                        .absolute()
                        .occlude()
                        .top(px(64.))
                        .right(px(24.))
                        .w(px(popup_w))
                        .max_h(px(popup_max_h))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_2))
                        .p(px(12.))
                        .rounded(px(RADIUS_PANEL))
                        .bg(dark_p.surface_raised.opacity(0.97))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .text_color(dark_p.text)
                        .shadow(floating_shadow(&dark_p))
                        .cursor_default()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|t, _: &gpui_kit::base::input::Escape, w, cx| {
                            t.close_scan_popup(w, cx);
                            cx.stop_propagation();
                        }))
                        .capture_action(cx.listener(|t, _: &gpui_kit::base::input::Enter, w, cx| {
                            t.copy_scan_result(w, cx);
                            cx.stop_propagation();
                        }))
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(TEXT_SM))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(pop.title),
                                )
                                .child(
                                    Button::new("pop-close")
                                        .xsmall()
                                        .ghost()
                                        .icon(LucideIcon::X)
                                        .tooltip("关闭 (Esc)")
                                        .on_click(cx.listener(|t, _, w, cx| t.close_scan_popup(w, cx))),
                                ),
                        )
                        .child(
                            div()
                                .id("pop-text-scroll")
                                .min_h_0()
                                .min_w_0()
                                .p(px(8.))
                                .rounded(px(6.))
                                .bg(dark_p.field_bg)
                                .child(readonly_output(field, "识别结果")
                                    .small()
                                    .font_family(font_mono())
                                    .text_color(dark_p.text))
                                .test_support(),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(6.))
                                .when_some(open_url, |el, url| {
                                    el.child(
                                        Button::new("pop-open")
                                            .xsmall()
                                            .ghost()
                                            .label("打开链接")
                                            .on_click(cx.listener(move |t, _, w, cx| {
                                                t.open_scan_url(url.clone(), w, cx);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new("pop-copy")
                                        .xsmall()
                                        .primary()
                                        .label("复制并关闭")
                                        .tooltip("Enter 复制并关闭")
                                        .on_click(cx.listener(|t,_,w,cx| t.copy_scan_result(w,cx))),
                                ),
                        ),
                )
            })
            // Hint pill when no selection yet
            .when(selection.is_none() || self.toast.is_some(), |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(OVERLAY_EDGE_PAD))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(16.))
                                .py(px(SPACE_2))
                                .rounded_full()
                                .border_1()
                                .border_color(dark_p.border_strong)
                                .bg(dark_p.surface_raised.opacity(0.92))
                                .text_color(dark_p.text)
                                .text_size(px(TEXT_SM))
                                .shadow(floating_shadow(&dark_p))
                                .child(
                                    self.toast
                                        .clone()
                                        .unwrap_or_else(|| if self.qr_epoch.is_some() {
                                            "拖动框选二维码，松开鼠标识别 · Esc 或右键取消".into()
                                        } else if self.has_repeatable_selection(cx) {
                                            "单击吸附窗口或拖拽框选（按住 Space 平移）· Shift+C 取色 · R 复用选区 · Esc 取消".into()
                                        } else {
                                            "单击吸附窗口或拖拽框选（按住 Space 平移）· Shift+C 取色 · Esc 取消".into()
                                        }),
                                ),
                        ),
                )
            })
    }
}

impl Focusable for ScreenshotOverlayView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests;
