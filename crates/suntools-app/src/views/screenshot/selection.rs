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

    pub(super) fn on_pointer_down(
        &mut self,
        p: Point2D,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.scan_popup.is_some() || self.closing {
            return;
        }
        self.scan_task = None;
        self.toast = None;
        self.commit_pending_text(window, cx);
        self.cursor = p;

        if self.tool == DrawTool::Select {
            if click_count >= 2 && self.selection.is_some() {
                self.finish_copy(window, cx);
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
                let sub =
                    cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
                        if matches!(ev, InputEvent::PressEnter { .. }) {
                            this.commit_pending_text(window, cx);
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

    pub(super) fn on_pointer_move(&mut self, p: Point2D, cx: &mut Context<Self>) {
        self.cursor = p;
        let (vw, vh) = self.view_size;
        let px_c = p.x.clamp(0.0, vw);
        let py_c = p.y.clamp(0.0, vh);
        let clamped = Point2D { x: px_c, y: py_c };

        match &mut self.drag {
            DragState::None => {
                if self.selection.is_none() {
                    self.hover_snap = self.find_snap_rect(clamped);
                } else {
                    self.hover_snap = None;
                }
            }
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

    pub(super) fn on_pointer_up(&mut self, cx: &mut Context<Self>) {
        let prev = std::mem::replace(&mut self.drag, DragState::None);
        match prev {
            DragState::NewSelection { start } => {
                if let Some(sel) = self.selection
                    && (sel.w < 4.0 || sel.h < 4.0)
                {
                    // Single click snaps to the hovered window if available, else selects full monitor (V03-05).
                    self.selection = self.find_snap_rect(start).or(Some(Rect2D {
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
        let (vw, vh) = self.view_size;
        if let Some(ref mut r) = self.selection {
            let mut n = r.normalized();
            n.x = (n.x + dx).clamp(0.0, (vw - n.w).max(0.0));
            n.y = (n.y + dy).clamp(0.0, (vh - n.h).max(0.0));
            *r = n;
        }
    }
}
