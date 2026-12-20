mod export;
mod palette;
mod selection;

use crate::state::rgba_to_render_image;
#[cfg(not(all(test, feature = "ui-tests")))]
use crate::state::{copy_image_to_clipboard, copy_text_to_clipboard};
use crate::ui::{
    OVERLAY_EDGE_PAD, Palette, RADIUS_CHIP, RADIUS_ITEM, RADIUS_PANEL, SPACE_1, SPACE_2, TEXT_SM,
    TEXT_XS, floating_shadow, font_mono, place_following_cursor, readonly_output, toolbar_top,
};
use crate::window_manager;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(all(test, feature = "ui-tests"))]
use interaction_tests::{copy_image_to_clipboard, copy_text_to_clipboard};
use std::sync::Arc;
use suntools_capture::{
    Annotation, AnnotationKind, AnnotationStack, CapturedMonitor, ColorRgba, Point2D, Rect2D,
    render_annotated_crop, save_rgba,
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
    pub monitor: CapturedMonitor,
    render_image: Arc<RenderImage>,
}

impl From<CapturedMonitor> for OverlayFrame {
    fn from(monitor: CapturedMonitor) -> Self {
        let render_image = rgba_to_render_image(&monitor.rgba);
        Self {
            monitor,
            render_image,
        }
    }
}

pub struct ScreenshotOverlayView {
    monitor: CapturedMonitor,
    qr_epoch: Option<u64>,
    display_id: Option<DisplayId>,
    display_origin: (f32, f32),
    render_image: Arc<RenderImage>,
    focus_handle: FocusHandle,
    view_size: (f32, f32),
    cursor: Point2D,
    hover_snap: Option<Rect2D>,
    selection: Option<Rect2D>,
    tool: DrawTool,
    palette_open: bool,
    color: ColorRgba,
    mark_size: palette::MarkSize,
    stack: AnnotationStack,
    last_click_badge: Option<u32>,
    drag: DragState,
    pending_text: Option<PendingText>,
    scan_popup: Option<ScanPopup>,
    scan_task: Option<Task<()>>,
    toast: Option<String>,
    loupe_flip_x: bool,
    loupe_flip_y: bool,
    closing: bool,
}

impl ScreenshotOverlayView {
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

        Self {
            monitor,
            qr_epoch,
            display_id,
            display_origin,
            render_image,
            focus_handle,
            view_size,
            cursor: Point2D {
                x: view_size.0 * 0.5,
                y: view_size.1 * 0.5,
            },
            hover_snap: None,
            selection: None,
            tool: DrawTool::Select,
            palette_open: false,
            color: palette::RED,
            mark_size: palette::MarkSize::MEDIUM,
            stack: AnnotationStack::new(),
            last_click_badge: None,
            drag: DragState::None,
            pending_text: None,
            scan_popup: None,
            scan_task: None,
            toast: None,
            loupe_flip_x: false,
            loupe_flip_y: false,
            closing: false,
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

fn paint_annotation(ann: &Annotation, window: &mut Window) {
    let color: Hsla = rgb(ann.color.to_u32_rgb()).into();
    match &ann.kind {
        AnnotationKind::Rect { rect } => {
            let r = rect.normalized();
            let mut pb = PathBuilder::stroke(px(ann.stroke_width));
            pb.move_to(point(px(r.x), px(r.y)));
            pb.line_to(point(px(r.x + r.w), px(r.y)));
            pb.line_to(point(px(r.x + r.w), px(r.y + r.h)));
            pb.line_to(point(px(r.x), px(r.y + r.h)));
            pb.close();
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        }
        AnnotationKind::Ellipse { rect } => {
            let r = rect.normalized();
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            let rx = (r.w * 0.5).max(1.0);
            let ry = (r.h * 0.5).max(1.0);
            let mut pb = PathBuilder::stroke(px(ann.stroke_width));
            let steps = 40;
            for i in 0..=steps {
                let a = (i as f32 / steps as f32) * std::f32::consts::TAU;
                let pt = point(px(cx + rx * a.cos()), px(cy + ry * a.sin()));
                if i == 0 {
                    pb.move_to(pt);
                } else {
                    pb.line_to(pt);
                }
            }
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
            }
        }
        AnnotationKind::Arrow { start, end } => {
            let mut pb = PathBuilder::stroke(px(ann.stroke_width));
            pb.move_to(point(px(start.x), px(start.y)));
            pb.line_to(point(px(end.x), px(end.y)));
            if let Ok(path) = pb.build() {
                window.paint_path(path, color);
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
                window.paint_path(path, color);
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
                    window.paint_path(path, color);
                }
            }
        }
        AnnotationKind::Mosaic { rect, .. } => {
            let r = rect.normalized();
            if r.w <= 0.0 || r.h <= 0.0 {
                return;
            }
            // Crisp translucent checkered preview; exact averaged mosaic is baked on export.
            // Scale grid step with region area so quads per frame stay bounded (<= ~2000).
            const MAX_PREVIEW_QUADS: f32 = 1800.0;
            let cell = (r.w * r.h / MAX_PREVIEW_QUADS)
                .sqrt()
                .max(r.w / MAX_PREVIEW_QUADS)
                .max(r.h / MAX_PREVIEW_QUADS)
                .ceil()
                .max(8.0);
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
                    window.paint_quad(fill(
                        Bounds::new(point(px(x), px(y)), size(px(cw), px(ch))),
                        shade,
                    ));
                    x += cell;
                    col += 1;
                }
                y += cell;
                row += 1;
            }
        }
        AnnotationKind::Text { .. } | AnnotationKind::Badge { .. } => {
            // Rendered as crisp GPUI text elements above the canvas.
        }
    }
}

impl Render for ScreenshotOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_view_size(window);
        let (vw, vh) = self.view_size;
        let selection = self.selection.map(Rect2D::normalized);
        let (sx, sy) = self.scales();

        let drawing_ann = match &self.drag {
            DragState::Drawing { current, .. } => Some(current),
            _ => None,
        };
        // Text and badge overlays built directly from borrows (avoid double-cloning annotations).
        let text_nodes: Vec<AnyElement> = self
            .stack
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
            .collect();
        let completed = self.stack.snapshot();
        let drawing_ann = drawing_ann.cloned();

        // Live color sample under cursor for magnifier & C shortcut.
        let (phys_x, phys_y) =
            self.monitor
                .logical_to_physical(self.cursor.x, self.cursor.y, vw, vh);
        let (sample_rgba, sample_hex) = self.monitor.sample_pixel(phys_x, phys_y);
        let show_magnifier = selection.is_none()
            || matches!(
                self.drag,
                DragState::NewSelection { .. } | DragState::AdjustSelection { .. }
            );
        let patch = if show_magnifier {
            Some(self.monitor.sample_patch(phys_x, phys_y))
        } else {
            None
        };
        let cursor = self.cursor;

        let loupe_w = 115.0_f32;
        let loupe_h = 138.0_f32;
        let (loupe_x, loupe_y) = place_following_cursor(
            cursor.x,
            cursor.y,
            loupe_w,
            loupe_h,
            vw,
            vh,
            &mut self.loupe_flip_x,
            &mut self.loupe_flip_y,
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

        let hex_for_key = sample_hex.clone();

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
                {
                    this.finish_pin(window, cx);
                    cx.stop_propagation();
                } else if key.eq_ignore_ascii_case("c") {
                    if ev.keystroke.modifiers.secondary(cx) && this.selection.is_some() {
                        this.finish_copy(window, cx);
                    } else {
                        this.toast = Some(if copy_text_to_clipboard(&hex_for_key).is_ok() {
                            format!("已复制色值 {hex_for_key}")
                        } else {
                            "色值复制失败，请按 C 重试".into()
                        });
                        cx.notify();
                    }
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

                            // Annotations
                            for ann in completed.iter().chain(drawing_ann.as_ref()) {
                                paint_annotation(ann, window);
                            }

                            // Crisp Apple System Blue selection border
                            let accent: Hsla = rgb(0x0A84FF).into();
                            let mut pb = PathBuilder::stroke(px(1.5));
                            pb.move_to(point(px(r.x), px(r.y)));
                            pb.line_to(point(px(r.x + r.w), px(r.y)));
                            pb.line_to(point(px(r.x + r.w), px(r.y + r.h)));
                            pb.line_to(point(px(r.x), px(r.y + r.h)));
                            pb.close();
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, accent);
                            }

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
                                let mut pb = PathBuilder::stroke(px(2.0));
                                pb.move_to(point(px(sr.x), px(sr.y)));
                                pb.line_to(point(px(sr.x + sr.w), px(sr.y)));
                                pb.line_to(point(px(sr.x + sr.w), px(sr.y + sr.h)));
                                pb.line_to(point(px(sr.x), px(sr.y + sr.h)));
                                pb.close();
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, accent);
                                }
                            }
                        }

                        // Pixel magnifier loupe positioned with 24px hysteresis (Tip 026)
                        if let Some(grid) = &patch {
                            let cell = 11.0;
                            let gw = grid.len() as f32 * cell;
                            let lx = loupe_x + 8.0;
                            let ly = loupe_y + 8.0;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(loupe_x), px(loupe_y)),
                                    size(px(loupe_w), px(loupe_h)),
                                ),
                                dark_p.surface_raised.opacity(0.95),
                            ));
                            window.paint_quad(fill(
                                Bounds::new(point(px(lx - 1.), px(ly - 1.)), size(px(gw + 2.), px(gw + 2.))),
                                dark_p.border_strong,
                            ));
                            for (ry, row) in grid.iter().enumerate() {
                                for (rx, px_rgba) in row.iter().enumerate() {
                                    let c = ((px_rgba[0] as u32) << 16)
                                        | ((px_rgba[1] as u32) << 8)
                                        | (px_rgba[2] as u32);
                                    window.paint_quad(fill(
                                        Bounds::new(
                                            point(px(lx + rx as f32 * cell), px(ly + ry as f32 * cell)),
                                            size(px(cell), px(cell)),
                                        ),
                                        rgb(c),
                                    ));
                                }
                            }
                            let mid = grid.len() / 2;
                            let cxp = lx + mid as f32 * cell;
                            let cyp = ly + mid as f32 * cell;
                            let mut cb = PathBuilder::stroke(px(1.5));
                            cb.move_to(point(px(cxp), px(cyp)));
                            cb.line_to(point(px(cxp + cell), px(cyp)));
                            cb.line_to(point(px(cxp + cell), px(cyp + cell)));
                            cb.line_to(point(px(cxp), px(cyp + cell)));
                            cb.close();
                            if let Ok(path) = cb.build() {
                                window.paint_path(path, rgb(0x0A84FF));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            // Crisp text & badge overlays
            .children(text_nodes)
            // Magnifier info caption inside unified loupe card
            .when(show_magnifier, |el| {
                let swatch = ((sample_rgba[0] as u32) << 16)
                    | ((sample_rgba[1] as u32) << 8)
                    | (sample_rgba[2] as u32);
                el.child(
                    div()
                        .absolute()
                        .left(px(loupe_x))
                        .top(px(loupe_y + 111.0))
                        .w(px(loupe_w))
                        .px(px(SPACE_2))
                        .py(px(2.))
                        .text_color(dark_p.text)
                        .text_size(px(TEXT_XS))
                        .font_family(font_mono())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_1))
                                .child(
                                    div()
                                        .size(px(10.))
                                        .rounded(px(2.))
                                        .border_1()
                                        .border_color(dark_p.border_strong)
                                        .bg(rgb(swatch)),
                                )
                                .child(sample_hex.clone()),
                        )
                        .child(div().text_color(dark_p.text_muted).child("C")),
                )
            })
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
                let button = |id: &'static str, icon: LucideIcon, tip: &'static str, active: bool| {
                    let b = Button::new(id).size(px(button_edge)).icon(icon).tooltip(tip);
                    if active { b.primary() } else { b.custom(idle) }
                };
                let divider = || div().flex_shrink_0().w(px(1.)).h(px(22.))
                    .mx(px(gap.min(3.))).bg(dark_p.border);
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
                            let tool_button = button(id, icon, tip, active)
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
                        .child(button("t-undo", LucideIcon::Undo2, "撤销", false)
                            .disabled(!self.stack.can_undo())
                            .on_click(cx.listener(|t, _, _, cx| { if t.stack.undo() { cx.notify(); } })))
                        .child(button("t-redo", LucideIcon::Redo2, "重做", false)
                            .disabled(!self.stack.can_redo())
                            .on_click(cx.listener(|t, _, _, cx| { if t.stack.redo() { cx.notify(); } })))
                        .child(divider())
                        .child(button("t-ocr", LucideIcon::ScanText, "离线 OCR 识别文字", false).on_click(cx.listener(|t, _, w, cx| t.run_scan(false,w, cx))))
                        .child(button("t-qr", LucideIcon::ScanQrCode, "识别二维码", false).on_click(cx.listener(|t, _, w, cx| t.run_scan(true,w, cx))))
                        .child(divider())
                        .child(button("t-pin", LucideIcon::Pin, "原地贴图 (Ctrl+T / P)", false).on_click(cx.listener(|t, _, w, cx| t.finish_pin(w, cx))))
                        .child(button("t-save", LucideIcon::Download, "保存图片 (Ctrl+S)", false).on_click(cx.listener(|t, _, w, cx| t.finish_save(w, cx))))
                        .child(button("t-ok", LucideIcon::Check, "复制并关闭（双击选区或 Enter）", true).on_click(cx.listener(|t, _, w, cx| t.finish_copy(w, cx))))
                        .child(button("t-no", LucideIcon::X, "取消 (Esc)", false).on_click(cx.listener(|t, _, w, cx| {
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
                el.child(
                    div()
                        .absolute()
                        .occlude()
                        .top(px(64.))
                        .right(px(24.))
                        .w(px(380.))
                        .max_h(px(340.))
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
                                            .on_click(cx.listener(move |t,_,w,cx| {
                                                t.complete_export(suntools_platform::open_target(&url),"打开链接",w,cx);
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
                                        } else {
                                            "单击吸附窗口或拖拽框选 · C 取色 · 1–8 切工具 · Esc 取消".into()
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
mod interaction_tests {
    use crate::ui_tests::{app, render};
    use gpui_kit::Focusable as _;
    use gpui_kit::{
        Modifiers, MouseButton, MouseDownEvent, Pixels, Point, VisualTestContext, point, px, size,
    };
    use image::RgbaImage;
    use std::cell::RefCell;
    use suntools_capture::{CapturedMonitor, Rect2D};

    thread_local! {
        static COPIES: RefCell<Vec<RgbaImage>> = const { RefCell::new(Vec::new()) };
        static TEXT_COPIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    // Holding a read borrow simulates the OS clipboard being busy during a copy.
    pub(super) fn copy_text_to_clipboard(value: &str) -> anyhow::Result<()> {
        TEXT_COPIES.with(|values| {
            values.try_borrow_mut()?.push(value.to_owned());
            Ok(())
        })
    }

    pub(super) fn copy_image_to_clipboard(image: &RgbaImage) -> anyhow::Result<()> {
        COPIES.with(|images| {
            images.try_borrow_mut()?.push(image.clone());
            Ok(())
        })
    }

    fn monitor() -> CapturedMonitor {
        CapturedMonitor {
            x: 0,
            y: 0,
            logical_width: 640,
            logical_height: 480,
            scale_factor: 1.,
            is_primary: true,
            rgba: RgbaImage::new(640, 480).into(),
            snap_rects: Vec::new(),
        }
    }

    #[test]
    fn magnifier_repeats_the_edge_and_keeps_the_center() {
        let mut display = monitor();
        display.rgba =
            RgbaImage::from_fn(6, 6, |x, y| image::Rgba([x as u8, y as u8, 7, 255])).into();
        let patch = display.sample_patch(0, 5);
        assert_eq!(patch[4][4], [0, 5, 7, 255]);
        assert_eq!(patch[8][0], patch[4][4]);
        assert_eq!(patch[0][8], [4, 1, 7, 255]);
    }

    fn double_click(cx: &mut VisualTestContext, position: Point<Pixels>) {
        cx.simulate_click(position, Modifiers::default());
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            click_count: 2,
            ..Default::default()
        });
    }

    #[test]
    fn qr_region_returns_only_the_high_dpi_crop_without_copying() {
        use crate::state::AppState;
        let mut app = app();
        let (tx, rx) = async_channel::bounded(1);
        let mut frame = monitor();
        frame.scale_factor = 2.;
        let mut screen = RgbaImage::from_pixel(1280, 960, image::Rgba([255; 4]));
        let code = suntools_tools::qr_tool::qr_image("selected").unwrap();
        image::imageops::replace(&mut screen, &code, 260, 200);
        image::imageops::replace(
            &mut screen,
            &suntools_tools::qr_tool::qr_image("outside").unwrap(),
            830,
            250,
        );
        frame.rgba = screen.into();
        let (view, cx) = render(&mut app, |w, cx| {
            cx.global::<AppState>().windows.lock().unwrap().qr_capture = Some(tx);
            super::ScreenshotOverlayView::new(frame.into(), None, (0., 0.), Some(0), w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        let start = point(px(330.), px(300.));
        cx.simulate_keystrokes("3 enter");
        cx.simulate_click(start, Modifiers::default());
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.tool == super::DrawTool::Select);
            assert!(v.selection.is_none() && !v.closing);
        });
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(
            point(px(130.), px(90.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(px(110.), px(80.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();
        let result = rx.try_recv().unwrap().unwrap();
        assert_eq!(result.dimensions(), (440, 440));
        assert_eq!(suntools_capture::decode_qr_codes(&result), ["selected"]);
        assert!(cx.windows().is_empty());
        assert!(COPIES.take().is_empty());
    }

    #[test]
    fn qr_escape_and_right_click_cancel_without_export() {
        use crate::state::AppState;
        for right_click in [false, true] {
            let mut app = app();
            let (tx, rx) = async_channel::bounded(1);
            let (_, cx) = render(&mut app, |w, cx| {
                cx.global::<AppState>().windows.lock().unwrap().qr_capture = Some(tx);
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), Some(0), w, cx)
            });
            cx.simulate_resize(size(px(640.), px(480.)));
            if right_click {
                cx.simulate_mouse_down(
                    point(px(30.), px(60.)),
                    MouseButton::Right,
                    Modifiers::default(),
                );
            } else {
                cx.simulate_keystrokes("escape");
            }
            cx.run_until_parked();
            assert!(cx.windows().is_empty());
            assert!(rx.is_closed() && rx.is_empty());
            assert!(COPIES.take().is_empty());
        }
    }

    #[test]
    fn scan_popup_is_readonly_and_keeps_text_selection_inside_the_overlay() {
        use gpui_kit::test::TestWindowExt;
        for (text, is_url) in [
            ("SunTools OCR\n第二行", false),
            ("https://example.org/qr", true),
        ] {
            let mut app = app();
            let (view, cx) = render(&mut app, |w, cx| {
                let mut view = super::ScreenshotOverlayView::new(
                    monitor().into(),
                    None,
                    (0., 0.),
                    None,
                    w,
                    cx,
                );
                view.selection = Some(Rect2D {
                    x: 20.,
                    y: 24.,
                    w: 590.,
                    h: 300.,
                });
                view.scan_popup = Some(super::ScanPopup {
                    title: "识别结果",
                    content: text.into(),
                    field: None,
                    is_url,
                });
                view
            });
            cx.simulate_resize(size(px(640.), px(480.)));
            let bounds = cx.update(|w, cx| {
                w.render_frame(cx);
                w.find("pop-text-scroll").bounds()
            });
            crate::ui_tests::check_readonly_result(cx, bounds, text);
            double_click(cx, bounds.origin + point(px(30.), px(15.)));
            assert!(COPIES.take().is_empty());
            assert!(TEXT_COPIES.take().is_empty());
            cx.update(|_, cx| assert!(view.read(cx).scan_popup.is_some()));
            if is_url {
                TEXT_COPIES.with_borrow(|_| cx.simulate_keystrokes("enter"));
                cx.update(|_, cx| {
                    let popup = view.read(cx).scan_popup.as_ref().unwrap();
                    assert_eq!(popup.content, text);
                    assert_eq!(popup.title, "复制失败，请重试");
                });
                cx.simulate_keystrokes("enter");
                assert_eq!(TEXT_COPIES.take(), [text]);
                assert!(cx.windows().is_empty());
                continue;
            }
            cx.simulate_keystrokes("escape");
            cx.update(|w, cx| {
                assert!(view.read(cx).scan_popup.is_none());
                assert!(view.read(cx).focus_handle.is_focused(w));
            });
        }
    }

    #[test]
    fn double_click_copies_once_and_closes_with_every_tool() {
        for key in ["1", "2", "3", "4", "5", "6", "7", "8"] {
            let mut app = app();
            let (view, cx) = render(&mut app, |w, cx| {
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
            });
            cx.simulate_resize(size(px(640.), px(480.)));
            let rect = Rect2D {
                x: 40.,
                y: 50.,
                w: 450.,
                h: 260.,
            };
            cx.update(|_, cx| {
                view.update(cx, |t, cx| {
                    t.selection = Some(rect);
                    cx.notify();
                })
            });
            // Preserve a real, previously placed badge. The double-click must
            // not add a second badge or leave an empty text editor open.
            cx.simulate_keystrokes("8");
            cx.simulate_click(point(px(95.), px(105.)), Modifiers::default());
            let expected = cx.update(|_, cx| {
                let t = view.read(cx);
                assert_eq!(t.stack.items().len(), 1);
                super::render_annotated_crop(&t.monitor.rgba, rect, 1., 1., t.stack.items())
                    .unwrap()
            });
            cx.simulate_keystrokes(key);
            double_click(cx, point(px(200.), px(150.)));
            assert!(cx.windows().is_empty(), "tool {key} did not close");
            let copies = COPIES.take();
            assert_eq!(copies.len(), 1, "tool {key}");
            assert!(copies[0] == expected, "tool {key} changed the screenshot");
        }
    }

    #[test]
    fn toolbar_buttons_fit_regular_and_compact_displays() {
        use gpui_kit::test::TestWindowExt;

        for (width, edge, caret_width) in [(700., 28., 18.), (640., 28., 15.), (560., 26., 12.)] {
            let mut app = app();
            let (view, cx) = render(&mut app, |w, cx| {
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
            });
            cx.simulate_resize(size(px(width), px(480.)));
            cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
            let caret_id = ("shot-caret", super::DrawTool::Arrow as usize);
            let face_id = ("shot-caret-face", super::DrawTool::Arrow as usize);
            let (arrow, caret) = cx.update(|w, cx| {
                w.render_frame(cx);
                let caret = w.find(caret_id).bounds();
                assert_eq!(caret.size, size(px(caret_width), px(edge)));
                (w.find("t-arr").bounds().center(), caret)
            });
            cx.simulate_click(arrow, Modifiers::default());
            let (green, cancel) = cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("shot-palette").is_none());
                assert_eq!(w.find(caret_id).bounds(), caret);
                let face = w.find(face_id).bounds();
                assert_eq!(face.origin, caret.origin);
                assert_eq!(face.size, size(px(caret_width.min(14.)), px(edge)));
                w.click_at(caret_id, point(px(caret_width - 1.), px(edge / 2.)), cx);
                w.render_frame(cx);
                assert_eq!(w.find(caret_id).bounds(), caret);
                assert_eq!(w.find(face_id).bounds(), face);
                let bar = w.find("shot-toolbar").bounds();
                let palette = w.find("shot-palette").bounds();
                let swatch = w.find("c-g").bounds();
                let cancel = w.find("t-no").bounds();
                let pad = px(super::OVERLAY_EDGE_PAD);
                assert_eq!(bar.size.height, px(48.));
                assert!(bar.left() >= pad && bar.right() <= px(width) - pad);
                assert!(bar.bottom() <= px(480.) - pad);
                assert!(
                    palette.bottom() < bar.top()
                        && palette.left() >= px(0.)
                        && palette.right() <= px(width),
                    "{palette:?} / {bar:?}"
                );
                assert_eq!(swatch.size, size(px(28.), px(28.)));
                assert_eq!(cancel.size, size(px(edge), px(edge)));
                assert!(cancel.right() <= bar.right());
                (swatch.center(), cancel.center())
            });
            cx.simulate_click(green, Modifiers::default());
            cx.update(|_, cx| assert_eq!(view.read(cx).color.to_u32_rgb(), 0x91d000));
            cx.simulate_click(cancel, Modifiers::default());
            assert!(cx.windows().is_empty(), "cancel out of reach at {width}");
            assert!(COPIES.take().is_empty());
        }
    }

    #[test]
    fn palette_carets_toggle_without_changing_the_style_or_drawing() {
        use super::DrawTool;
        use gpui_kit::test::TestWindowExt;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(560.), px(480.)));
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.selection = Some(Rect2D {
                    x: 16.,
                    y: 438.,
                    w: 528.,
                    h: 42.,
                });
                cx.notify();
            });
            w.render_frame(cx);
            for tool in [DrawTool::Select, DrawTool::Mosaic] {
                assert!(w.try_find(("shot-caret", tool as usize)).is_none());
            }
        });
        for (tool, id) in [
            (DrawTool::Rect, "t-rect"),
            (DrawTool::Ellipse, "t-ell"),
            (DrawTool::Arrow, "t-arr"),
            (DrawTool::Brush, "t-bru"),
            (DrawTool::Text, "t-txt"),
            (DrawTool::Badge, "t-num"),
        ] {
            let caret = cx.update(|w, cx| {
                w.render_frame(cx);
                let caret = w.find(("shot-caret", tool as usize)).bounds();
                let button = w.find(id).bounds();
                assert_eq!(caret.left(), button.right());
                assert_eq!(caret.center().y, button.center().y);
                caret.center()
            });
            cx.simulate_click(caret, Modifiers::default());
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(view.read(cx).tool == tool);
                let bar = w.find("shot-toolbar").bounds();
                assert!(w.find("shot-palette").bounds().bottom() < bar.top());
                assert!(w.find("shot-dimensions").bounds().top() > bar.bottom());
                w.click("size-l", cx);
                w.click("c-b", cx);
            });
            cx.simulate_click(caret, Modifiers::default());
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("shot-palette").is_none());
                let v = view.read(cx);
                assert!(v.tool == tool && v.stack.items().is_empty());
                assert_eq!(v.color.to_u32_rgb(), 0x10aeff);
                assert_eq!(v.mark_size.stroke_width, 6.);
            });
        }
        assert!(COPIES.take().is_empty());
    }

    #[test]
    fn only_the_caret_opens_the_palette() {
        use super::DrawTool;
        use gpui_kit::test::TestWindowExt;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            for (tool, id) in [
                (DrawTool::Rect, "t-rect"),
                (DrawTool::Ellipse, "t-ell"),
                (DrawTool::Arrow, "t-arr"),
                (DrawTool::Brush, "t-bru"),
                (DrawTool::Text, "t-txt"),
                (DrawTool::Badge, "t-num"),
            ] {
                w.click(id, cx);
                assert!(view.read(cx).tool == tool);
                assert!(w.try_find("shot-palette").is_none(), "{id}");
                w.click(("shot-caret", tool as usize), cx);
                assert!(w.try_find("shot-palette").is_some());
            }
            // A different caret moves the panel. Clicking its tool hides it.
            w.click(("shot-caret", DrawTool::Rect as usize), cx);
            assert!(view.read(cx).tool == DrawTool::Rect);
            assert!(w.try_find("shot-palette").is_some());
            w.click("t-rect", cx);
            assert!(w.try_find("shot-palette").is_none());
            assert!(view.read(cx).stack.items().is_empty());
        });
        assert!(COPIES.take().is_empty());
    }

    #[test]
    fn palette_follows_the_tool_and_preserves_the_style_of_finished_marks() {
        use gpui_kit::test::TestWindowExt;
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        cx.update(|_, cx| {
            view.update(cx, |t, cx| {
                t.selection = Some(Rect2D {
                    x: 0.,
                    y: 0.,
                    w: 600.,
                    h: 240.,
                });
                cx.notify();
            })
        });
        for key in ["1", "6", "2", "3", "4", "7", "8", "5"] {
            cx.simulate_keystrokes(key);
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.try_find("shot-palette").is_none(), "shortcut {key}");
                if !matches!(key, "1" | "6") {
                    let tool = view.read(cx).tool;
                    w.click(("shot-caret", tool as usize), cx);
                    let panel = w.find("shot-palette").bounds();
                    assert!(panel.top() > w.find("shot-toolbar").bounds().bottom());
                    assert!(panel.left() >= px(0.) && panel.right() <= px(640.));
                }
            });
        }
        let control = |cx: &mut VisualTestContext, id: &'static str| {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.find(id).bounds().center()
            })
        };
        let large = control(cx, "size-l");
        double_click(cx, large);
        cx.simulate_mouse_up(large, MouseButton::Left, Modifiers::default());
        assert!(COPIES.take().is_empty());
        let blue = control(cx, "c-b");
        cx.simulate_click(blue, Modifiers::default());
        let start = point(px(40.), px(80.));
        let end = point(px(140.), px(80.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());

        cx.simulate_keystrokes("8");
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("shot-palette").is_none());
            w.click(("shot-caret", super::DrawTool::Badge as usize), cx);
        });
        for id in ["size-s", "c-y"] {
            let pos = control(cx, id);
            cx.simulate_click(pos, Modifiers::default());
        }
        cx.simulate_click(point(px(200.), px(90.)), Modifiers::default());
        cx.simulate_keystrokes("7");
        cx.simulate_click(point(px(250.), px(100.)), Modifiers::default());
        cx.simulate_input("Hello");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let marks = view.read(cx).stack.items();
            assert_eq!(marks.len(), 3);
            assert_eq!(marks[0].stroke_width, 6.);
            assert_eq!(marks[0].color.to_u32_rgb(), 0x10aeff);
            assert_eq!(marks[1].color.to_u32_rgb(), 0xffc300);
            assert!(matches!(
                marks[1].kind,
                super::AnnotationKind::Badge { radius: 10., .. }
            ));
            assert!(matches!(
                marks[2].kind,
                super::AnnotationKind::Text { font_size: 12., .. }
            ));
        });
        cx.simulate_keystrokes("enter");
        let copies = COPIES.take();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].get_pixel(80, 82).0, [0x10, 0xae, 0xff, 255]);
        assert_eq!(copies[0].get_pixel(80, 84).0[3], 0);
    }

    #[test]
    fn toolbar_clicks_stay_local_and_double_clicking_the_editor_keeps_typed_text() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
        // With a full-screen selection the toolbar sits inside the crop.
        use gpui_kit::test::TestWindowExt;
        let first_tool = cx.update(|w, cx| {
            w.render_frame(cx);
            let bar = w.find("shot-toolbar").bounds();
            assert!(
                (f32::from(bar.right()) - 624.).abs() <= 1.,
                "toolbar bounds {bar:?}"
            );
            point(bar.left() + px(20.), bar.center().y)
        });
        double_click(cx, first_tool);
        assert!(!cx.windows().is_empty());
        assert!(COPIES.take().is_empty());
        cx.simulate_mouse_up(first_tool, MouseButton::Left, Modifiers::default());
        cx.simulate_keystrokes("7");
        cx.simulate_click(point(px(100.), px(100.)), Modifiers::default());
        cx.update(|w, cx| {
            let editor = view.read(cx).pending_text.as_ref().unwrap();
            assert!(editor.input.read(cx).focus_handle(cx).is_focused(w));
        });
        cx.simulate_input("suntools");
        cx.update(|_, cx| {
            let editor = view.read(cx).pending_text.as_ref().unwrap();
            assert_eq!(editor.input.read(cx).value().as_ref(), "suntools");
        });
        double_click(cx, point(px(130.), px(115.)));
        assert!(cx.windows().is_empty());
        let copies = COPIES.take();
        assert_eq!(copies.len(), 1);
        assert!(copies[0].pixels().any(|pixel| pixel[3] > 0));
    }

    #[test]
    fn failed_export_keeps_selection_available_for_retry() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        let rect = Rect2D {
            x: 5.,
            y: 10.,
            w: 100.,
            h: 100.,
        };
        cx.update(|w, cx| {
            view.update(cx, |t, cx| {
                t.selection = Some(rect);
                t.closing = true;
                t.complete_export(Err(anyhow::anyhow!("read-only")), "保存", w, cx);
                assert!(!t.closing);
                assert_eq!(t.selection, Some(rect));
                assert!(t.toast.as_deref().unwrap().contains("重试"));
            })
        });
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)));
        cx.simulate_keystrokes("right");
        cx.update(|_, cx| assert_eq!(view.read(cx).selection.unwrap().x, 6.));
        cx.update(|_, cx| {
            view.update(cx, |t, _| {
                for scale in [1., 1.25, 1.5, 2.] {
                    t.view_size = (640. / scale, 480. / scale);
                    t.selection = Some(rect);
                    let origin = |r: Rect2D| ((r.x * scale).floor(), (r.y * scale).floor());
                    let (x, y) = origin(rect);
                    t.nudge_selection(1., 10.);
                    assert_eq!(origin(t.selection.unwrap()), (x + 1., y + 10.));
                    t.nudge_selection(-1., -10.);
                    assert_eq!(origin(t.selection.unwrap()), (x, y));
                }
            })
        });
        // Invalidate the fixture session before the worker can open a native pin.
        cx.update(|w, cx| {
            use gpui_kit::{KeyDownEvent, Keystroke, PlatformInput};
            w.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("p").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            assert!(view.read(cx).closing);
            cx.global::<crate::state::AppState>()
                .windows
                .lock()
                .unwrap()
                .invalidate_screenshots();
        });
    }
}
