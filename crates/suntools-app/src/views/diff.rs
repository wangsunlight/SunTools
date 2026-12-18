use crate::state::copy_text_to_clipboard;
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, SPACE_2, SPACE_3, TEXT_2XS, TEXT_MD,
    TEXT_SM, ToastKind, ToastState, apple_ghost_btn, apple_pill_chip, apple_tool_header, font_mono,
    inline_error, render_toast_overlay, section_label, status_badge, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::diff_tool::{
    DiffLine, DiffStats, DiffTag, compute_json_semantic_diff, compute_line_diff, export_diff,
};

const SAMPLE_LEFT: &str = "{\n  \"name\": \"SunTools\",\n  \"version\": \"0.1.0\",\n  \"features\": [\"json\", \"screenshot\"]\n}";
const SAMPLE_RIGHT: &str = "{\n  \"version\": \"0.2.0\",\n  \"name\": \"SunTools\",\n  \"features\": [\"json\", \"screenshot\", \"regex\", \"diff\"]\n}";

fn change_starts(lines: &[DiffLine]) -> Vec<usize> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            (line.tag != DiffTag::Equal && (i == 0 || lines[i - 1].tag == DiffTag::Equal))
                .then_some(i)
        })
        .collect()
}

pub struct DiffView {
    scroll: UniformListScrollHandle,
    changes: Vec<usize>,
    active_change: usize,
    embedded: bool,
    left: Entity<TextareaState>,
    right: Entity<TextareaState>,
    json_mode: bool,
    lines: Vec<DiffLine>,
    pending: bool,
    compute: Option<Task<()>>,
    export: Option<Task<()>>,
    stats: DiffStats,
    error: Option<String>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl DiffView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.left.read(cx).is_composing() || self.right.read(cx).is_composing()
    }

    pub fn new(
        initial_left: Option<String>,
        initial_right: Option<String>,
        json_mode: bool,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let left = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("原始文本 / 左侧 JSON…")
                .default_value(initial_left.unwrap_or_default())
        });
        let right = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("对比文本 / 右侧 JSON…")
                .default_value(initial_right.unwrap_or_default())
        });

        let sub_l = cx.subscribe_in(&left, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute(cx);
            }
        });
        let sub_r = cx.subscribe_in(&right, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute(cx);
            }
        });

        let mut view = Self {
            embedded,
            left,
            right,
            json_mode,
            lines: Vec::new(),
            scroll: UniformListScrollHandle::default(),
            changes: Vec::new(),
            active_change: 0,
            pending: false,
            compute: None,
            export: None,
            stats: DiffStats::default(),
            error: None,
            toast: ToastState::default(),
            _subs: vec![sub_l, sub_r],
        };
        view.recompute(cx);
        view.focus_input(window, cx);
        view
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.left.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let (left, right, json) = self.snapshot(cx);
        Box::new(move |window, cx| {
            cx.new(|cx| Self::new(Some(left), Some(right), json, false, window, cx))
                .into()
        })
    }

    pub fn load(
        &mut self,
        left: Option<String>,
        right: Option<String>,
        json_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.json_mode = json_mode;
        if let Some(l) = left {
            self.left.update(cx, |s, cx| s.set_value(l, window, cx));
        }
        if let Some(r) = right {
            self.right.update(cx, |s, cx| s.set_value(r, window, cx));
        }
        self.recompute(cx);
    }

    pub fn snapshot(&self, cx: &App) -> (String, String, bool) {
        (
            self.left.read(cx).value().to_string(),
            self.right.read(cx).value().to_string(),
            self.json_mode,
        )
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let l = self.left.read(cx).value().to_string();
        let r = self.right.read(cx).value().to_string();
        self.compute = None;
        self.export = None;
        self.lines.clear();
        self.changes.clear();
        self.active_change = 0;
        self.stats = DiffStats::default();
        self.error = None;
        self.pending = false;
        if l.is_empty() && r.is_empty() {
            cx.notify();
            return;
        }
        let json = self.json_mode;
        // Unrelated short lines can also make a Myers diff expensive.
        let large = l.len() + r.len() > 8192
            || l.lines().nth(256).is_some()
            || r.lines().nth(256).is_some();
        let calculate = move || {
            if json {
                compute_json_semantic_diff(&l, &r)
            } else {
                Ok(compute_line_diff(&l, &r))
            }
        };
        if large {
            self.pending = true;
            self.compute = Some(super::background(cx, true, calculate, Self::set_result));
            cx.notify();
        } else {
            self.set_result(calculate(), cx);
        }
    }

    fn set_result(
        &mut self,
        result: Result<(Vec<DiffLine>, DiffStats), String>,
        cx: &mut Context<Self>,
    ) {
        self.pending = false;
        match result {
            Ok((lines, stats)) => {
                self.changes = change_starts(&lines);
                self.scroll.scroll_to_item_strict(
                    self.changes.first().copied().unwrap_or_default(),
                    ScrollStrategy::Center,
                );
                self.lines = lines;
                self.stats = stats;
            }
            Err(err) => self.error = Some(err),
        }
        cx.notify();
    }

    fn jump(&mut self, previous: bool, cx: &mut Context<Self>) {
        let count = self.changes.len();
        if count == 0 {
            return;
        }
        self.active_change = if previous {
            (self.active_change + count - 1) % count
        } else {
            (self.active_change + 1) % count
        };
        self.scroll
            .scroll_to_item_strict(self.changes[self.active_change], ScrollStrategy::Center);
        cx.notify();
    }

    fn copy_diff(&mut self, cx: &mut Context<Self>) {
        let (l, r, json) = self.snapshot(cx);
        self.export = Some(super::background(
            cx,
            false,
            move || export_diff(&l, &r, json),
            |this, result, cx| match result {
                Ok(text) if text.is_empty() => {
                    this.show_toast(ToastKind::Info, "没有可复制的差异", cx)
                }
                Ok(text) => match copy_text_to_clipboard(&text) {
                    Ok(()) => this.show_toast(ToastKind::Success, "已复制 Unified Diff", cx),
                    Err(err) => this.show_toast(ToastKind::Error, err.to_string(), cx),
                },
                Err(err) => this.show_toast(ToastKind::Error, err, cx),
            },
        ));
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let stats = self.stats;

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .capture_key_down(cx.listener(|this,ev:&KeyDownEvent,_,cx|{
                if ev.keystroke.key.eq_ignore_ascii_case("f3") && !this.changes.is_empty() {
                    this.jump(ev.keystroke.modifiers.shift,cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("文本 / JSON 对比"),
                            )
                            .when(stats.added > 0, |el| {
                                el.child(status_badge(
                                    format!("+{}", stats.added),
                                    p.success,
                                    p.success_soft,
                                ))
                            })
                            .when(stats.removed > 0, |el| {
                                el.child(status_badge(
                                    format!("-{}", stats.removed),
                                    p.danger,
                                    p.danger_soft,
                                ))
                            })
                            .when(
                                !self.lines.is_empty() && stats.added == 0 && stats.removed == 0,
                                |el| el.child(status_badge("完全一致", p.success, p.success_soft)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                apple_pill_chip("diff-text", "文本行级", !self.json_mode, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.json_mode = false;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(
                                apple_pill_chip("diff-json", "JSON 语义", self.json_mode, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.json_mode = true;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(
                                apple_ghost_btn("diff-swap", "交换", &p).on_click(cx.listener(
                                    |t, _, w, cx| {
                                        let l = t.left.read(cx).value().to_string();
                                        let r = t.right.read(cx).value().to_string();
                                        t.load(Some(r), Some(l), t.json_mode, w, cx);
                                    },
                                )),
                            )
                            .child(apple_ghost_btn("diff-copy", "复制 Diff", &p).on_click(
                                cx.listener(|t, _, _, cx| {
                                    t.copy_diff(cx);
                                }),
                            ))
                            .child(apple_ghost_btn("diff-sample", "示例", &p).on_click(
                                cx.listener(|t, _, w, cx| {
                                    t.load(
                                        Some(SAMPLE_LEFT.into()),
                                        Some(SAMPLE_RIGHT.into()),
                                        true,
                                        w,
                                        cx,
                                    );
                                }),
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_3 + 2.))
                    .gap(px(SPACE_2 + 2.))
                    // Top two-column inputs
                    .child(
                        div()
                            .flex()
                            .h(px(176.))
                            .flex_shrink_0()
                            .gap(px(SPACE_3))
                            .child(
                                surface_card(&p)
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .px(px(10.))
                                            .py(px(5.))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(section_label("原始（左）", &p)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .p(px(4.))
                                            .font_family(font_mono())
                                            .child(
                                                Textarea::new(&self.left)
                                                    .appearance(false)
                                                    .h_full(),
                                            ),
                                    ),
                            )
                            .child(
                                surface_card(&p)
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .px(px(10.))
                                            .py(px(5.))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(section_label("修改后（右）", &p)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .p(px(4.))
                                            .font_family(font_mono())
                                            .child(
                                                Textarea::new(&self.right)
                                                    .appearance(false)
                                                    .h_full(),
                                            ),
                                    ),
                            ),
                    )
                    .when_some(self.error.as_ref(), |el, err| {
                        el.child(inline_error(err.clone(), &p))
                    })
                    // Bottom diff output
                    .child(
                        surface_card(&p)
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(12.))
                                    .py(px(6.))
                                    .border_b_1()
                                    .border_color(p.border_subtle)
                                    .child(div().flex().items_center().gap(px(SPACE_2))
                                        .child(section_label("差异结果", &p))
                                        .when(!self.changes.is_empty(),|el|el
                                            .child(crate::ui::with_tip(apple_ghost_btn("prev-change","↑",&p),"上一处差异  Shift+F3")
                                                .on_click(cx.listener(|this,_,_,cx|this.jump(true,cx))))
                                            .child(div().font_family(font_mono()).text_size(px(TEXT_SM)).text_color(p.text)
                                                .child(format!("{} / {}",self.active_change+1,self.changes.len())))
                                            .child(crate::ui::with_tip(apple_ghost_btn("next-change","↓",&p),"下一处差异  F3")
                                                .on_click(cx.listener(|this,_,_,cx|this.jump(false,cx))))))
                                    .child(
                                        div()
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_2XS))
                                            .text_color(p.text_muted)
                                            .child(if self.pending {"正在对比…".to_string()} else {
                                                let note=if self.lines.len()<stats.total() {
                                                    format!(" · 仅预览 {} 行",self.lines.len())
                                                } else {String::new()};
                                                format!("共 {} 行  +{}  −{}{note}",stats.total(),stats.added,stats.removed)
                                            }
                                    ),
                                    ),
                            )
                            .child(if self.lines.is_empty() {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        EmptyState::new(
                                            EmptyStateKind::NoResults,
                                            EmptyStateSize::Row,
                                            LucideIcon::FileDiff,
                                            if self.pending {"正在计算差异…"} else {"在上方输入左右两段文本即可实时对比"},
                                        )
                                        .render(&p),
                                    )
                                    .into_any_element()
                            } else {
                                uniform_list("diff-lines-scroll",self.lines.len(),cx.processor(move |this,range:std::ops::Range<usize>,_,_|{
                                    range.filter_map(|i|this.lines.get(i).map(|line|(i,line))).map(|(i,line)|{
                                        let (bg, marker, marker_color) = match line.tag {
                                            DiffTag::Equal => (
                                                Hsla::transparent_black(),
                                                " ",
                                                p.text_placeholder,
                                            ),
                                            DiffTag::Insert => (p.success_soft, "+", p.success),
                                            DiffTag::Delete => (p.danger_soft, "-", p.danger),
                                        };
                                        let old_s = line
                                            .old_line
                                            .map(|n| format!("{n:>4}"))
                                            .unwrap_or_else(|| "    ".into());
                                        let new_s = line
                                            .new_line
                                            .map(|n| format!("{n:>4}"))
                                            .unwrap_or_else(|| "    ".into());
                                        div()
                                            .id(("dl", i))
                                            .h(px(22.)).font_family(font_mono()).text_size(px(TEXT_SM)).overflow_hidden().whitespace_nowrap()
                                            .flex()
                                            .items_start()
                                            .gap(px(8.))
                                            .px(px(10.))
                                            .py(px(1.5))
                                            .border_l_2()
                                            .border_color(if this.changes.get(this.active_change)==Some(&i){p.brand_text}else{Hsla::transparent_black()})
                                            .bg(bg)
                                            .child(
                                                div()
                                                    .w(px(32.))
                                                    .flex_shrink_0()
                                                    .text_size(px(TEXT_2XS))
                                                    .text_color(p.text_placeholder)
                                                    .child(old_s),
                                            )
                                            .child(
                                                div()
                                                    .w(px(32.))
                                                    .flex_shrink_0()
                                                    .text_size(px(TEXT_2XS))
                                                    .text_color(p.text_placeholder)
                                                    .child(new_s),
                                            )
                                            .child(
                                                div()
                                                    .w(px(10.))
                                                    .flex_shrink_0()
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(marker_color)
                                                    .child(marker),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_color(p.text)
                                                    .child(if line.text.is_empty() {
                                                        " ".to_string()
                                                    } else {
                                                        line.text.clone()
                                                    }),
                                            )
                                    }).collect::<Vec<_>>()
                                    })).track_scroll(&self.scroll).flex_1().min_h_0().w_full()
                                    .into_any_element()
                            }),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 60.0, &p))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{change_starts, compute_line_diff};
    #[test]
    fn navigate_replacements_as_a_single_change() {
        let (lines, _) = compute_line_diff("a\nb\nc\nd\n", "x\ny\nc\nz\n");
        assert_eq!(change_starts(&lines), [0, 5]);
        assert!(change_starts(&compute_line_diff("a", "a").0).is_empty());
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    #[test]
    fn f3_and_shift_f3_move_between_change_groups() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::DiffView::new(
                Some("a\nb\nc".into()),
                Some("A\nb\nC".into()),
                false,
                false,
                w,
                cx,
            )
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).changes.len(), 2));
        cx.simulate_keystrokes("f3");
        cx.update(|_, cx| assert_eq!(view.read(cx).active_change, 1));
        cx.simulate_keystrokes("shift-f3");
        cx.update(|_, cx| assert_eq!(view.read(cx).active_change, 0));
    }
}
