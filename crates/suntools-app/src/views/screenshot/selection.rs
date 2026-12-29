use super::*;

impl ScreenshotOverlayView {
    pub(super) fn find_snap_rect(&self, p: Point2D) -> Option<Rect2D> {
        let (vw, vh) = self.view_size;
        if vw <= 1.0 || vh <= 1.0 {
            return None;
        }
        let nx = p.x / vw;
        let ny = p.y / vh;
        for r in &self.monitor.snap_rects {
            if nx >= r.x && nx <= r.x + r.w && ny >= r.y && ny <= r.y + r.h {
                return Some(Rect2D {
                    x: r.x * vw,
                    y: r.y * vh,
                    w: r.w * vw,
                    h: r.h * vh,
                });
            }
        }
        None
    }

    pub(super) fn hit_test_handle(&self, p: Point2D) -> Option<ResizeHandle> {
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

    pub(super) fn copy_on_double_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        // A badge appears on the first press. Remove only that provisional
        // number, leaving earlier annotations and any pending text intact.
        if let Some(first) = self.last_click_badge.take()
            && let Some(AnnotationKind::Badge { number, .. }) =
                self.stack.items().last().map(|a| &a.kind)
            && *number == first
        {
            self.stack.undo();
        }
        self.drag = DragState::None;
        self.finish_copy(window, cx);
    }

    pub(super) fn on_pointer_down(
        &mut self,
        p: Point2D,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_click_badge = None;
        self.space_pan_active = false;
        self.snap_defer_task = None;
        if self.scan_popup.is_some() || self.closing {
            return;
        }
        self.scan_task = None;
        self.toast = None;
        self.commit_pending_text(window, cx);

        if self.tool == DrawTool::Select {
            if let (Some(sel), Some(handle)) = (self.selection, self.hit_test_handle(p)) {
                self.drag = DragState::AdjustSelection {
                    handle,
                    start: p,
                    origin: sel.normalized(),
                };
            } else {
                let (vw, vh) = self.view_size;
                let clamped_p = Point2D {
                    x: p.x.clamp(0.0, vw),
                    y: p.y.clamp(0.0, vh),
                };
                self.selection = Some(Rect2D {
                    x: clamped_p.x,
                    y: clamped_p.y,
                    w: 0.0,
                    h: 0.0,
                });
                self.drag = DragState::NewSelection {
                    start: clamped_p,
                    corner_offset: Point2D { x: 0.0, y: 0.0 },
                };
            }
            cx.notify();
            return;
        }

        match self.tool {
            DrawTool::Badge => {
                let number = self.stack.next_badge_number();
                self.last_click_badge = Some(number);
                self.stack.push(Annotation {
                    kind: AnnotationKind::Badge {
                        pos: p,
                        number,
                        radius: self.mark_size.badge_radius,
                    },
                    color: self.color,
                    stroke_width: self.mark_size.stroke_width,
                });
                cx.notify();
            }
            DrawTool::Text => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入文字…"));
                let sub = cx.subscribe_in(
                    &input,
                    window,
                    |this, state, ev: &InputEvent, window, cx| {
                        if matches!(ev, InputEvent::PressEnter { .. })
                            && !state.read(cx).is_composing()
                        {
                            this.commit_pending_text(window, cx);
                        }
                    },
                );
                // Keep the overlay's default mouse-down focus from replacing
                // the editor focus later in this same event.
                window.prevent_default();
                input.update(cx, |s, cx| s.focus(window, cx));
                let pos = self.clamp_pending_text_pos(p);
                self.pending_text = Some(PendingText {
                    pos,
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
                        stroke_width: self.mark_size.stroke_width,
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
                        stroke_width: self.mark_size.stroke_width,
                    },
                };
            }
            DrawTool::Arrow => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Arrow { start: p, end: p },
                        color: self.color,
                        stroke_width: self.mark_size.stroke_width,
                    },
                };
            }
            DrawTool::Brush => {
                self.drag = DragState::Drawing {
                    start: p,
                    current: Annotation {
                        kind: AnnotationKind::Brush { points: vec![p] },
                        color: self.color,
                        stroke_width: self.mark_size.stroke_width,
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
                        stroke_width: self.mark_size.stroke_width,
                    },
                };
            }
            DrawTool::Select => {}
        }
    }

    pub(super) fn on_pointer_move(&mut self, p: Point2D, cx: &mut Context<Self>) {
        let (vw, vh) = self.view_size;
        let px_c = p.x.clamp(0.0, vw);
        let py_c = p.y.clamp(0.0, vh);
        let clamped = Point2D { x: px_c, y: py_c };
        let prev_pointer = self.last_pointer.replace(clamped);

        let next_loupe_key = self.loupe_key();
        let mut dirty = next_loupe_key != self.last_loupe_key;
        self.last_loupe_key = next_loupe_key;
        match &mut self.drag {
            DragState::None => {
                if self.selection.is_none() {
                    let next_snap = if self.qr_epoch.is_none() {
                        self.find_snap_rect(clamped)
                    } else {
                        None
                    };
                    if self.hover_snap != next_snap {
                        let defer_expansion = match (self.hover_snap, next_snap) {
                            (Some(cur), Some(nxt)) => {
                                suntools_capture::should_defer_snap_expansion(cur, nxt)
                            }
                            _ => false,
                        };
                        if defer_expansion {
                            self.snap_defer_gen = self.snap_defer_gen.wrapping_add(1);
                            let generation = self.snap_defer_gen;
                            self.snap_defer_task = Some(cx.spawn(async move |this, cx| {
                                smol::Timer::after(std::time::Duration::from_millis(45)).await;
                                let _ = this.update(cx, |this, cx| {
                                    if this.snap_defer_gen == generation
                                        && this.selection.is_none()
                                        && matches!(this.drag, DragState::None)
                                        && this.hover_snap != next_snap
                                    {
                                        this.hover_snap = next_snap;
                                        cx.notify();
                                    }
                                });
                            }));
                        } else {
                            self.snap_defer_task = None;
                            self.hover_snap = next_snap;
                            dirty = true;
                        }
                    } else {
                        self.snap_defer_task = None;
                    }
                } else {
                    self.snap_defer_task = None;
                    if self.hover_snap.take().is_some() {
                        dirty = true;
                    }
                }
            }
            DragState::NewSelection {
                start,
                corner_offset,
            } => {
                if self.space_pan_active
                    && let (Some(prev), Some(cur)) = (prev_pointer, self.selection)
                {
                    let n = cur.normalized();
                    let dx = clamped.x - prev.x;
                    let dy = clamped.y - prev.y;
                    let nx = (n.x + dx).clamp(0.0, (vw - n.w).max(0.0));
                    let ny = (n.y + dy).clamp(0.0, (vh - n.h).max(0.0));
                    let shift_x = nx - n.x;
                    let shift_y = ny - n.y;
                    start.x = (start.x + shift_x).clamp(0.0, vw);
                    start.y = (start.y + shift_y).clamp(0.0, vh);
                    corner_offset.x += shift_x - dx;
                    corner_offset.y += shift_y - dy;
                    let next = Some(Rect2D {
                        x: nx,
                        y: ny,
                        w: n.w,
                        h: n.h,
                    });
                    if self.selection != next {
                        self.selection = next;
                        dirty = true;
                    }
                } else {
                    let end_x = (clamped.x + corner_offset.x).clamp(0.0, vw);
                    let end_y = (clamped.y + corner_offset.y).clamp(0.0, vh);
                    let next = Some(
                        Rect2D {
                            x: start.x,
                            y: start.y,
                            w: end_x - start.x,
                            h: end_y - start.y,
                        }
                        .clamped_to(vw, vh),
                    );
                    if self.selection != next {
                        self.selection = next;
                        dirty = true;
                    }
                }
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
                let next = Some(r.clamped_to(vw, vh));
                if self.selection != next {
                    self.selection = next;
                    dirty = true;
                }
            }
            DragState::Drawing { start, current } => match &mut current.kind {
                AnnotationKind::Rect { rect }
                | AnnotationKind::Ellipse { rect }
                | AnnotationKind::Mosaic { rect, .. } => {
                    let next = Rect2D {
                        x: start.x,
                        y: start.y,
                        w: clamped.x - start.x,
                        h: clamped.y - start.y,
                    }
                    .normalized();
                    if *rect != next {
                        *rect = next;
                        dirty = true;
                    }
                }
                AnnotationKind::Arrow { end, .. } => {
                    if *end != clamped {
                        *end = clamped;
                        dirty = true;
                    }
                }
                AnnotationKind::Brush { points }
                    if points.last().is_none_or(|last| {
                        (last.x - clamped.x).hypot(last.y - clamped.y) >= 2.0
                    }) =>
                {
                    points.push(clamped);
                    dirty = true;
                }
                _ => {}
            },
        }
        if dirty {
            cx.notify();
        }
    }

    pub(super) fn on_pointer_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_view_size(window);
        if self.qr_epoch.is_some() {
            if self.closing || !matches!(self.drag, DragState::NewSelection { .. }) {
                return;
            }
            // The release can arrive before a final move event on a fast drag.
            self.on_pointer_move(
                Point2D {
                    x: event.position.x.into(),
                    y: event.position.y.into(),
                },
                cx,
            );
            self.drag = DragState::None;
            if self.selection.is_some_and(|r| r.w >= 4. && r.h >= 4.) {
                self.finish_region(window, cx);
            } else {
                // Never turn a stray click into a full-screen scan.
                self.selection = None;
                self.toast = Some("请拖动鼠标框选完整的二维码 · Esc 取消".into());
                cx.notify();
            }
            return;
        }
        let prev = std::mem::replace(&mut self.drag, DragState::None);
        self.space_pan_active = false;
        self.snap_defer_task = None;
        match prev {
            DragState::None => return,
            DragState::NewSelection { start, .. } => {
                if let Some(sel) = self.selection
                    && (sel.w < 4.0 || sel.h < 4.0)
                {
                    // Single click snaps to the visually highlighted window first (WYSIWYG even
                    // during gap-bridge hysteresis), then falls back to lookup or full monitor.
                    self.selection =
                        self.hover_snap
                            .or_else(|| self.find_snap_rect(start))
                            .or(Some(Rect2D {
                                x: 0.0,
                                y: 0.0,
                                w: self.view_size.0,
                                h: self.view_size.1,
                            }));
                }
                self.hover_snap = None;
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

    pub(super) fn nudge_selection(&mut self, dx: f32, dy: f32) {
        // The exported crop floors its physical origin. Avoid losing a pixel
        // when dividing by a fractional scale and multiplying back to export.
        let shift = |pos: f32, step: f32, scale: f32| {
            if step == 0. || scale <= 0. {
                return pos;
            }
            let physical = (pos * scale).floor() + step;
            let logical = physical / scale;
            if logical * scale < physical {
                logical.next_up()
            } else {
                logical
            }
        };
        let (sx, sy) = self.scales();
        let (vw, vh) = self.view_size;
        if let Some(ref mut r) = self.selection {
            let mut n = r.normalized();
            n.x = shift(n.x, dx, sx).clamp(0.0, (vw - n.w).max(0.0));
            n.y = shift(n.y, dy, sy).clamp(0.0, (vh - n.h).max(0.0));
            *r = n;
        }
        self.scan_popup = None;
        self.scan_task = None;
    }
}
