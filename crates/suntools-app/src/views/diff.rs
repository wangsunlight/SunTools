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
    DiffLine, DiffStats, DiffTag, compute_json_semantic_diff, compute_line_diff,
    format_unified_diff,
};

const SAMPLE_LEFT: &str = "{\n  \"name\": \"SunTools\",\n  \"version\": \"0.1.0\",\n  \"features\": [\"json\", \"screenshot\"]\n}";
const SAMPLE_RIGHT: &str = "{\n  \"version\": \"0.2.0\",\n  \"name\": \"SunTools\",\n  \"features\": [\"json\", \"screenshot\", \"regex\", \"diff\"]\n}";

pub struct DiffView {
    embedded: bool,
    left: Entity<TextareaState>,
    right: Entity<TextareaState>,
    json_mode: bool,
    lines: Vec<DiffLine>,
    stats: DiffStats,
    error: Option<String>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl DiffView {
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
            stats: DiffStats::default(),
            error: None,
            toast: ToastState::default(),
            _subs: vec![sub_l, sub_r],
        };
        view.recompute(cx);
        view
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
        if l.is_empty() && r.is_empty() {
            self.lines.clear();
            self.stats = DiffStats::default();
            self.error = None;
            cx.notify();
            return;
        }
        if self.json_mode {
            match compute_json_semantic_diff(&l, &r) {
                Ok((lines, stats)) => {
                    self.lines = lines;
                    self.stats = stats;
                    self.error = None;
                }
                Err(err) => {
                    self.lines.clear();
                    self.stats = DiffStats::default();
                    self.error = Some(err);
                }
            }
        } else {
            let (lines, stats) = compute_line_diff(&l, &r);
            self.lines = lines;
            self.stats = stats;
            self.error = None;
        }
        cx.notify();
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
                                    let l = t.left.read(cx).value().to_string();
                                    let r = t.right.read(cx).value().to_string();
                                    let out = format_unified_diff(&l, &r);
                                    if copy_text_to_clipboard(&out).is_ok() {
                                        t.show_toast(ToastKind::Success, "已复制 Unified Diff", cx);
                                    }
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
                                    .child(section_label("差异结果", &p))
                                    .child(
                                        div()
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_2XS))
                                            .text_color(p.text_muted)
                                            .child(format!(
                                                "共 {} 行（未变 {} / 新增 {} / 删除 {}）",
                                                self.lines.len(),
                                                stats.unchanged,
                                                stats.added,
                                                stats.removed
                                            )),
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
                                            "在上方输入左右两段文本即可实时对比",
                                        )
                                        .render(&p),
                                    )
                                    .into_any_element()
                            } else {
                                div()
                                    .id("diff-lines-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .py(px(4.))
                                    .font_family(font_mono())
                                    .text_size(px(TEXT_SM))
                                    .children(self.lines.iter().enumerate().map(|(i, line)| {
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
                                            .flex()
                                            .items_start()
                                            .gap(px(8.))
                                            .px(px(10.))
                                            .py(px(1.5))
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
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 60.0, &p))
            })
    }
}
