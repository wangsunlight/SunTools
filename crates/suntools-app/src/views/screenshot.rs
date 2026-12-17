use crate::state::{copy_image_to_clipboard, copy_text_to_clipboard, rgba_to_render_image};
use crate::ui::{
    FONT_MONO, OVERLAY_EDGE_PAD, Palette, RADIUS_CHIP, RADIUS_ITEM, RADIUS_PANEL, SPACE_1, SPACE_2,
    TEXT_SM, TEXT_XS, floating_shadow, place_below_or_flip, place_following_cursor,
};
use crate::window_manager;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use suntools_capture::{
    Annotation, AnnotationKind, AnnotationStack, CapturedMonitor, ColorRgba, Point2D, Rect2D,
    render_annotated_crop, save_rgba,
};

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

pub struct ScreenshotOverlayView {
    monitor: CapturedMonitor,
    render_image: Arc<RenderImage>,
    focus_handle: FocusHandle,
    view_size: (f32, f32),
    cursor: Point2D,
    selection: Option<Rect2D>,
    tool: DrawTool,
    color: ColorRgba,
    stroke_width: f32,
    stack: AnnotationStack,
    drag: DragState,
    pending_text: Option<PendingText>,
    toast: Option<String>,
    loupe_flip_x: bool,
    loupe_flip_y: bool,
}

impl ScreenshotOverlayView {
    pub fn new(monitor: CapturedMonitor, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let render_image = rgba_to_render_image(&monitor.rgba);
        let focus_handle = cx.focus_handle();
        let vb = window.viewport_size();
        let view_size = (
            f32::from(vb.width).max(monitor.logical_width as f32),
            f32::from(vb.height).max(monitor.logical_height as f32),
        );
        window.focus(&focus_handle, cx);

        Self {
            monitor,
            render_image,
            focus_handle,
            view_size,
            cursor: Point2D {
                x: view_size.0 * 0.5,
                y: view_size.1 * 0.5,
            },
            selection: None,
            tool: DrawTool::Select,
            color: ColorRgba::RED,
            stroke_width: 3.0,
            stack: AnnotationStack::new(),
            drag: DragState::None,
            pending_text: None,
            toast: None,
            loupe_flip_x: false,
            loupe_flip_y: false,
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

    fn hit_test_handle(&self, p: Point2D) -> Option<ResizeHandle> {
        let r = self.selection?.normalized();
        let pad = 8.0;
        let near = |a: f32, b: f32| (a - b).abs() <= pad;
        let mx = r.x + r.w * 0.5;
        let my = r.y + r.h * 0.5;
        let rx = r.x + r.w;
        let by = r.y + r.h;

        if near(p.x, r.x) && near(p.y, r.y) {
            return Some(ResizeHandle::Nw);
        }
        if near(p.x, mx) && near(p.y, r.y) {
            return Some(ResizeHandle::N);
        }
        if near(p.x, rx) && near(p.y, r.y) {
            return Some(ResizeHandle::Ne);
        }
        if near(p.x, rx) && near(p.y, my) {
            return Some(ResizeHandle::E);
        }
        if near(p.x, rx) && near(p.y, by) {
            return Some(ResizeHandle::Se);
        }
        if near(p.x, mx) && near(p.y, by) {
            return Some(ResizeHandle::S);
        }
        if near(p.x, r.x) && near(p.y, by) {
            return Some(ResizeHandle::Sw);
        }
        if near(p.x, r.x) && near(p.y, my) {
            return Some(ResizeHandle::W);
        }
        if p.x >= r.x && p.x <= rx && p.y >= r.y && p.y <= by {
            return Some(ResizeHandle::Move);
        }
        None
    }

    fn on_pointer_down(
        &mut self,
        p: Point2D,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_pending_text(cx);
        self.cursor = p;

        if self.tool == DrawTool::Select {
            if click_count >= 2 && self.selection.is_some() {
                self.finish_copy(cx);
                return;
            }
            if let (Some(sel), Some(handle)) = (self.selection, self.hit_test_handle(p)) {
                self.drag = DragState::AdjustSelection {
                    handle,
                    start: p,
                    origin: sel.normalized(),
                };
            } else {
                self.selection = Some(Rect2D {
                    x: p.x,
                    y: p.y,
                    w: 0.0,
                    h: 0.0,
                });
                self.drag = DragState::NewSelection { start: p };
            }
            cx.notify();
            return;
        }

        match self.tool {
            DrawTool::Badge => {
                let number = self.stack.next_badge_number();
                self.stack.push(Annotation {
                    kind: AnnotationKind::Badge {
                        pos: p,
                        number,
                        radius: 12.0,
                    },
                    color: self.color,
                    stroke_width: self.stroke_width,
                });
                cx.notify();
            }
            DrawTool::Text => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入文字…"));
                let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.commit_pending_text(cx);
                    }
                });
                input.update(cx, |s, cx| s.focus(window, cx));
                self.pending_text = Some(PendingText {
                    pos: p,
                    input,
                    _sub: sub,
                });
                cx.notify();
            }
            DrawTool::Rect => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Rect {
                            rect: Rect2D {
                                x: p.x,
                                y: p.y,
                                w: 0.0,
                                h: 0.0,
                            },
                        },
                        color: self.color,
                        stroke_width: self.stroke_width,
                    },
                };
            }
            DrawTool::Ellipse => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Ellipse {
                            rect: Rect2D {
                                x: p.x,
                                y: p.y,
                                w: 0.0,
                                h: 0.0,
                            },
                        },
                        color: self.color,
                        stroke_width: self.stroke_width,
                    },
                };
            }
            DrawTool::Arrow => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Arrow { start: p, end: p },
                        color: self.color,
                        stroke_width: self.stroke_width,
                    },
                };
            }
            DrawTool::Brush => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Brush { points: vec![p] },
                        color: self.color,
                        stroke_width: self.stroke_width,
                    },
                };
            }
            DrawTool::Mosaic => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Mosaic {
                            rect: Rect2D {
                                x: p.x,
                                y: p.y,
                                w: 0.0,
                                h: 0.0,
                            },
                            block_size: 10,
                        },
                        color: self.color,
                        stroke_width: self.stroke_width,
                    },
                };
            }
            DrawTool::Select => {}
        }
    }

    fn on_pointer_move(&mut self, p: Point2D, cx: &mut Context<Self>) {
        self.cursor = p;
        let (vw, vh) = self.view_size;
        let px_c = p.x.clamp(0.0, vw);
        let py_c = p.y.clamp(0.0, vh);
        let clamped = Point2D { x: px_c, y: py_c };

        match &mut self.drag {
            DragState::None => {}
            DragState::NewSelection { start } => {
                self.selection = Some(
                    Rect2D {
                        x: start.x,
                        y: start.y,
                        w: clamped.x - start.x,
                        h: clamped.y - start.y,
                    }
                    .normalized(),
                );
            }
            DragState::AdjustSelection {
                handle,
                start,
                origin,
            } => {
                let dx = clamped.x - start.x;
                let dy = clamped.y - start.y;
                let mut r = *origin;
                match handle {
                    ResizeHandle::Move => {
                        r.x = (origin.x + dx).clamp(0.0, (vw - origin.w).max(0.0));
                        r.y = (origin.y + dy).clamp(0.0, (vh - origin.h).max(0.0));
                    }
                    ResizeHandle::Nw => {
                        r.x = origin.x + dx;
                        r.y = origin.y + dy;
                        r.w = origin.w - dx;
                        r.h = origin.h - dy;
                    }
                    ResizeHandle::N => {
                        r.y = origin.y + dy;
                        r.h = origin.h - dy;
                    }
                    ResizeHandle::Ne => {
                        r.y = origin.y + dy;
                        r.w = origin.w + dx;
                        r.h = origin.h - dy;
                    }
                    ResizeHandle::E => {
                        r.w = origin.w + dx;
                    }
                    ResizeHandle::Se => {
                        r.w = origin.w + dx;
                        r.h = origin.h + dy;
                    }
                    ResizeHandle::S => {
                        r.h = origin.h + dy;
                    }
                    ResizeHandle::Sw => {
                        r.x = origin.x + dx;
                        r.w = origin.w - dx;
                        r.h = origin.h + dy;
                    }
                    ResizeHandle::W => {
                        r.x = origin.x + dx;
                        r.w = origin.w - dx;
                    }
                }
                self.selection = Some(r.normalized());
            }
            DragState::Drawing { start, current } => match &mut current.kind {
                AnnotationKind::Rect { rect } | AnnotationKind::Ellipse { rect } => {
                    *rect = Rect2D {
                        x: start.x,
                        y: start.y,
                        w: clamped.x - start.x,
                        h: clamped.y - start.y,
                    }
                    .normalized();
                }
                AnnotationKind::Mosaic { rect, .. } => {
                    *rect = Rect2D {
                        x: start.x,
                        y: start.y,
                        w: clamped.x - start.x,
                        h: clamped.y - start.y,
                    }
                    .normalized();
                }
                AnnotationKind::Arrow { end, .. } => {
                    *end = clamped;
                }
                AnnotationKind::Brush { points }
                    if points.last().is_none_or(|last| {
                        (last.x - clamped.x).hypot(last.y - clamped.y) >= 2.0
                    }) =>
                {
                    points.push(clamped);
                }
                _ => {}
            },
        }
        cx.notify();
    }

    fn on_pointer_up(&mut self, cx: &mut Context<Self>) {
        let prev = std::mem::replace(&mut self.drag, DragState::None);
        match prev {
            DragState::NewSelection { .. } => {
                if let Some(sel) = self.selection
                    && (sel.w < 4.0 || sel.h < 4.0)
                {
                    // Tiny click selects full monitor for convenience.
                    self.selection = Some(Rect2D {
                        x: 0.0,
                        y: 0.0,
                        w: self.view_size.0,
                        h: self.view_size.1,
                    });
                }
            }
            DragState::Drawing { current, .. } => {
                let keep = match &current.kind {
                    AnnotationKind::Rect { rect }
                    | AnnotationKind::Ellipse { rect }
                    | AnnotationKind::Mosaic { rect, .. } => rect.w >= 3.0 && rect.h >= 3.0,
                    AnnotationKind::Arrow { start, end } => {
                        (start.x - end.x).hypot(start.y - end.y) >= 5.0
                    }
                    AnnotationKind::Brush { points } => points.len() >= 2,
                    _ => true,
                };
                if keep {
                    self.stack.push(current);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn commit_pending_text(&mut self, cx: &mut Context<Self>) {
        if let Some(pt) = self.pending_text.take() {
            let content = pt.input.read(cx).value().trim().to_string();
            if !content.is_empty() {
                self.stack.push(Annotation {
                    kind: AnnotationKind::Text {
                        pos: pt.pos,
                        content,
                        font_size: 16.0,
                    },
                    color: self.color,
                    stroke_width: self.stroke_width,
                });
            }
            cx.notify();
        }
    }

    fn render_final_crop(&self) -> Option<(image::RgbaImage, Rect2D)> {
        let sel = self.selection.unwrap_or(Rect2D {
            x: 0.0,
            y: 0.0,
            w: self.view_size.0,
            h: self.view_size.1,
        });
        let (sx, sy) = self.scales();
        let img =
            render_annotated_crop(&self.monitor.rgba, sel, sx, sy, self.stack.items()).ok()?;
        Some((img, sel.normalized()))
    }

    fn finish_copy(&mut self, cx: &mut Context<Self>) {
        self.commit_pending_text(cx);
        if let Some((img, _)) = self.render_final_crop()
            && let Err(err) = copy_image_to_clipboard(&img)
        {
            tracing::error!("copy screenshot failed: {err:#}");
        }
        window_manager::close_all_screenshots(cx);
    }

    fn finish_pin(&mut self, cx: &mut Context<Self>) {
        self.commit_pending_text(cx);
        if let Some((img, sel)) = self.render_final_crop() {
            window_manager::close_all_screenshots(cx);
            window_manager::open_pin_window(img, sel.w, sel.h, cx);
        } else {
            window_manager::close_all_screenshots(cx);
        }
    }

    fn finish_save(&mut self, cx: &mut Context<Self>) {
        self.commit_pending_text(cx);
        let Some((img, _)) = self.render_final_crop() else {
            window_manager::close_all_screenshots(cx);
            return;
        };
        window_manager::close_all_screenshots(cx);
        let default_name = format!(
            "SunTools_{}.png",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        );
        std::thread::spawn(move || {
            let path = rfd::FileDialog::new()
                .set_file_name(&default_name)
                .add_filter("PNG Image", &["png"])
                .add_filter("JPEG Image", &["jpg", "jpeg"])
                .add_filter("WebP Image", &["webp"])
                .save_file();
            if let Some(p) = path
                && let Err(err) = save_rgba(&img, &p)
            {
                tracing::error!("save screenshot failed: {err:#}");
            }
        });
    }

    fn tool_btn(id: &'static str, icon: LucideIcon, tip: &'static str, active: bool) -> Button {
        let b = Button::new(id).xsmall().icon(icon).tooltip(tip);
        if active { b.primary() } else { b.ghost() }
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
            // Crisp translucent checkered preview; exact averaged mosaic is baked on export.
            let cell: f32 = 8.0;
            let mut y = r.y;
            let mut row = 0;
            while y < r.y + r.h {
                let mut x = r.x;
                let mut col = 0;
                let ch = cell.min(r.y + r.h - y);
                while x < r.x + r.w {
                    let cw = cell.min(r.x + r.w - x);
                    let shade = if (row + col) % 2 == 0 {
                        Hsla::from(rgb(0x18181B)).opacity(0.68)
                    } else {
                        Hsla::from(rgb(0x52525B)).opacity(0.62)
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
        let vb = window.viewport_size();
        self.view_size = (f32::from(vb.width).max(1.0), f32::from(vb.height).max(1.0));
        let (vw, vh) = self.view_size;
        let selection = self.selection.map(Rect2D::normalized);
        let (sx, sy) = self.scales();

        let mut all_annotations: Vec<Annotation> = self.stack.items().to_vec();
        if let DragState::Drawing { current, .. } = &self.drag {
            all_annotations.push(current.clone());
        }
        let annotations_for_canvas = all_annotations.clone();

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
            Some(self.monitor.sample_patch(phys_x as i32, phys_y as i32, 4))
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

        // Floating toolbar coordinates with 16px edge avoidance & flip (Tip 026).
        let show_toolbar = selection.is_some()
            && matches!(self.drag, DragState::None)
            && self.pending_text.is_none();
        let toolbar_pos =
            selection.map(|r| place_below_or_flip((r.x, r.y, r.w, r.h), (584.0, 40.0), (vw, vh)));

        // Text and badge overlays.
        let text_nodes: Vec<AnyElement> = all_annotations
            .iter()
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
                        .text_size(px(12.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xFFFFFF))
                        .child(number.to_string())
                        .into_any_element(),
                ),
                _ => None,
            })
            .collect();

        let hex_for_key = sample_hex.clone();

        div()
            .id("screenshot-overlay")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_crosshair()
            .capture_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    if this.pending_text.is_some() {
                        this.pending_text = None;
                        cx.notify();
                    } else {
                        window_manager::close_all_screenshots(cx);
                    }
                    cx.stop_propagation();
                } else if key == "enter" && this.pending_text.is_none() {
                    this.finish_copy(cx);
                    cx.stop_propagation();
                } else if key.eq_ignore_ascii_case("c") && this.pending_text.is_none() {
                    if ev.keystroke.modifiers.secondary(cx) && this.selection.is_some() {
                        this.finish_copy(cx);
                    } else {
                        let _ = copy_text_to_clipboard(&hex_for_key);
                        this.toast = Some(format!("已复制色值 {hex_for_key}"));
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
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    this.on_pointer_down(
                        Point2D {
                            x: f32::from(ev.position.x),
                            y: f32::from(ev.position.y),
                        },
                        ev.click_count,
                        window,
                        cx,
                    );
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| {
                    window_manager::close_all_screenshots(cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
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
                cx.listener(|this, _, _, cx| {
                    this.on_pointer_up(cx);
                }),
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
                                Bounds::new(point(px(0.), px(0.)), size(px(w), px(r.y))),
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
                                Bounds::new(point(px(0.), px(r.y)), size(px(r.x), px(r.h))),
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
                            for ann in &annotations_for_canvas {
                                paint_annotation(ann, window);
                            }

                            // Crisp amber-gold selection border
                            let accent: Hsla = rgb(0xF59E0B).into();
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
                                window.paint_path(path, rgb(0xF59E0B));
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
                        .font_family(FONT_MONO)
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
            // Selection physical dimension badge (clamped inside 16px margin, flips above -> inside)
            .when_some(selection, |el, r| {
                let pw = (r.w * sx).round() as u32;
                let ph = (r.h * sy).round() as u32;
                let bx = r.x.clamp(OVERLAY_EDGE_PAD, (vw - 108.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD));
                let by = if r.y - 28.0 >= OVERLAY_EDGE_PAD {
                    r.y - 28.0
                } else {
                    (r.y + 8.0).min((vh - 28.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD))
                };
                el.child(
                    div()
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
                        .font_family(FONT_MONO)
                        .child(format!("{pw} × {ph}")),
                )
            })
            // Inline text annotation editor (clamped within viewport)
            .when_some(self.pending_text.as_ref(), |el, pt| {
                let ix = pt
                    .pos
                    .x
                    .clamp(OVERLAY_EDGE_PAD, (vw - 208.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD));
                let iy = pt
                    .pos
                    .y
                    .clamp(OVERLAY_EDGE_PAD, (vh - 44.0 - OVERLAY_EDGE_PAD).max(OVERLAY_EDGE_PAD));
                el.child(
                    div()
                        .absolute()
                        .left(px(ix))
                        .top(px(iy))
                        .w(px(208.))
                        .p(px(SPACE_1))
                        .rounded(px(RADIUS_ITEM))
                        .bg(dark_p.surface_raised)
                        .border_1()
                        .border_color(dark_p.brand)
                        .shadow(floating_shadow(&dark_p))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Input::new(&pt.input).small()),
                )
            })
            // Floating action toolbar
            .when(show_toolbar, |el| {
                let (tx, ty) = toolbar_pos.unwrap_or((20.0, 20.0));
                let colors = [
                    ("c-r", ColorRgba::RED),
                    ("c-a", ColorRgba::AMBER),
                    ("c-g", ColorRgba::GREEN),
                    ("c-b", ColorRgba::BLUE),
                    ("c-w", ColorRgba::WHITE),
                ];
                el.child(
                    div()
                        .absolute()
                        .left(px(tx))
                        .top(px(ty))
                        .flex()
                        .items_center()
                        .h(px(40.))
                        .gap(px(SPACE_1))
                        .px(px(SPACE_2))
                        .rounded(px(RADIUS_PANEL))
                        .bg(dark_p.surface_raised.opacity(0.96))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .text_color(dark_p.text)
                        .shadow(floating_shadow(&dark_p))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Self::tool_btn("t-sel", LucideIcon::MousePointer2, "调整选区", self.tool == DrawTool::Select).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Select; cx.notify(); })))
                        .child(Self::tool_btn("t-rect", LucideIcon::Square, "矩形", self.tool == DrawTool::Rect).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Rect; cx.notify(); })))
                        .child(Self::tool_btn("t-ell", LucideIcon::Circle, "椭圆", self.tool == DrawTool::Ellipse).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Ellipse; cx.notify(); })))
                        .child(Self::tool_btn("t-arr", LucideIcon::ArrowUpRight, "箭头", self.tool == DrawTool::Arrow).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Arrow; cx.notify(); })))
                        .child(Self::tool_btn("t-bru", LucideIcon::Pencil, "画笔", self.tool == DrawTool::Brush).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Brush; cx.notify(); })))
                        .child(Self::tool_btn("t-mos", LucideIcon::Grid3x3, "马赛克打码", self.tool == DrawTool::Mosaic).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Mosaic; cx.notify(); })))
                        .child(Self::tool_btn("t-txt", LucideIcon::Type, "文字", self.tool == DrawTool::Text).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Text; cx.notify(); })))
                        .child(Self::tool_btn("t-num", LucideIcon::Hash, "序号标注", self.tool == DrawTool::Badge).on_click(cx.listener(|t, _, _, cx| { t.tool = DrawTool::Badge; cx.notify(); })))
                        .child(div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(rgb(0x3F3F46)))
                        .children(colors.into_iter().map(|(cid, col)| {
                            let active = self.color == col;
                            div()
                                .id(cid)
                                .size(px(14.))
                                .rounded_full()
                                .bg(rgb(col.to_u32_rgb()))
                                .border_2()
                                .border_color(if active {
                                    rgb(0xF59E0B)
                                } else {
                                    rgb(0x27272A)
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(move |t, _, _, cx| {
                                    t.color = col;
                                    cx.notify();
                                }))
                        }))
                        .child(div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(rgb(0x3F3F46)))
                        .child(Button::new("t-undo").xsmall().ghost().icon(LucideIcon::Undo2).tooltip("撤销").on_click(cx.listener(|t, _, _, cx| { t.stack.undo(); cx.notify(); })))
                        .child(Button::new("t-redo").xsmall().ghost().icon(LucideIcon::Redo2).tooltip("重做").on_click(cx.listener(|t, _, _, cx| { t.stack.redo(); cx.notify(); })))
                        .child(div().w(px(1.)).h(px(18.)).mx(px(3.)).bg(rgb(0x3F3F46)))
                        .child(Button::new("t-pin").xsmall().ghost().icon(LucideIcon::Pin).tooltip("贴图到屏幕").on_click(cx.listener(|t, _, _, cx| t.finish_pin(cx))))
                        .child(Button::new("t-save").xsmall().ghost().icon(LucideIcon::Download).tooltip("保存图片").on_click(cx.listener(|t, _, _, cx| t.finish_save(cx))))
                        .child(Button::new("t-ok").xsmall().primary().icon(LucideIcon::Check).tooltip("复制 (Enter)").on_click(cx.listener(|t, _, _, cx| t.finish_copy(cx))))
                        .child(Button::new("t-no").xsmall().ghost().icon(LucideIcon::X).tooltip("取消 (Esc)").on_click(|_, _, cx| window_manager::close_all_screenshots(cx))),
                )
            })
            // Hint pill when no selection yet
            .when(selection.is_none(), |el| {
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
                                        .unwrap_or_else(|| "拖拽框选 · C 复制色值 · Esc 取消".into()),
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
