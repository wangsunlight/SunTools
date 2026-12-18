use crate::state::copy_text_to_clipboard;
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3,
    TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState, apple_field_shell,
    apple_filled_btn, apple_ghost_btn, apple_pill_chip, apple_tool_header, font_mono, inline_error,
    render_toast_overlay, section_label, status_badge, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::regex_tool::{
    REGEX_TEMPLATES, RegexFlags, RegexMatch, RegexReport, all_matches, evaluate,
};

const SAMPLE_PATTERN: &str = r"(?P<user>[a-zA-Z0-9._%+-]+)@(?P<host>[a-zA-Z0-9.-]+\.[a-zA-Z]{2,})";
const SAMPLE_TEXT: &str = "联系邮箱：alice@suntools.dev，技术支持 support@example.org。\n无效示例：not-an-email@ 或 @domain.com";

pub struct RegexView {
    embedded: bool,
    pattern: Entity<InputState>,
    replacement: Entity<InputState>,
    sample: Entity<TextareaState>,
    flags: RegexFlags,
    show_replace: bool,
    matches: Vec<RegexMatch>,
    replaced: String,
    total: usize,
    pending: bool,
    compute: Option<Task<()>>,
    export: Option<Task<()>>,
    error: Option<String>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl RegexView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.pattern.read(cx).is_composing()
            || self.sample.read(cx).is_composing()
            || self.replacement.read(cx).is_composing()
    }

    pub fn new(
        initial_pattern: Option<String>,
        initial_text: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pat_str = initial_pattern.unwrap_or_default();
        let txt_str = initial_text.unwrap_or_default();
        let pattern = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入正则表达式，例如 \\b\\d{4}-\\d{2}-\\d{2}\\b…")
                .default_value(pat_str)
        });
        let replacement = cx.new(|cx| {
            InputState::new(window, cx).placeholder("替换为（支持 $1、$name 捕获组引用）…")
        });
        let sample = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("在此输入或粘贴待匹配文本…")
                .default_value(txt_str)
        });

        let sub_p = cx.subscribe_in(&pattern, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute(cx);
            }
        });
        let sub_r = cx.subscribe_in(&replacement, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute(cx);
            }
        });
        let sub_s = cx.subscribe_in(&sample, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.recompute(cx);
            }
        });

        let mut view = Self {
            embedded,
            pattern,
            replacement,
            sample,
            flags: RegexFlags {
                multi_line: true,
                ..Default::default()
            },
            show_replace: false,
            matches: Vec::new(),
            replaced: String::new(),
            total: 0,
            pending: false,
            compute: None,
            export: None,
            error: None,
            toast: ToastState::default(),
            _subs: vec![sub_p, sub_r, sub_s],
        };
        view.recompute(cx);
        view.pattern.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    pub fn load(
        &mut self,
        pattern: Option<String>,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = pattern.is_some() || text.is_some();
        if let Some(p) = pattern {
            self.pattern.update(cx, |s, cx| s.set_value(p, window, cx));
        }
        if let Some(t) = text {
            self.sample.update(cx, |s, cx| s.set_value(t, window, cx));
        }
        if changed {
            self.recompute(cx);
        }
        self.pattern.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let (pattern, text) = self.snapshot(cx);
        let (flags, show_replace) = (self.flags, self.show_replace);
        let replacement = self.replacement.read(cx).value().to_string();
        Box::new(move |window, cx| {
            cx.new(|cx| {
                let mut view = Self::new(Some(pattern), Some(text), false, window, cx);
                view.flags = flags;
                view.show_replace = show_replace;
                view.replacement
                    .update(cx, |s, cx| s.set_value(replacement, window, cx));
                view.recompute(cx);
                view
            })
            .into()
        })
    }

    fn snapshot(&self, cx: &App) -> (String, String) {
        (
            self.pattern.read(cx).value().to_string(),
            self.sample.read(cx).value().to_string(),
        )
    }

    fn recompute(&mut self, cx: &mut Context<Self>) {
        let pat = self.pattern.read(cx).value().to_string();
        let txt = self.sample.read(cx).value().to_string();
        self.compute = None;
        self.export = None;
        let flags = self.flags;
        let replacement = self
            .show_replace
            .then(|| self.replacement.read(cx).value().to_string());
        let large = pat.len() > 128 || txt.len() > 4096 || replacement.is_some();
        let calculate = move || evaluate(&pat, &txt, flags, replacement.as_deref());
        if large {
            self.matches.clear();
            self.replaced.clear();
            self.total = 0;
            self.error = None;
            self.pending = true;
            self.compute = Some(super::background(cx, true, calculate, Self::set_result));
            cx.notify();
        } else {
            self.set_result(calculate(), cx);
        }
    }

    fn set_result(&mut self, result: Result<RegexReport, String>, cx: &mut Context<Self>) {
        self.pending = false;
        let report = match result {
            Ok(report) => {
                self.error = None;
                report
            }
            Err(err) => {
                self.error = Some(err);
                RegexReport::default()
            }
        };
        self.matches = report.matches;
        self.total = report.total;
        self.replaced = report.replaced;
        cx.notify();
    }

    fn copy_matches(&mut self, cx: &mut Context<Self>) {
        let (pattern, text) = self.snapshot(cx);
        let flags = self.flags;
        self.export = Some(super::background(
            cx,
            false,
            move || all_matches(&pattern, &text, flags),
            |this, result, cx| match result
                .and_then(|s| copy_text_to_clipboard(&s).map_err(|e| e.to_string()))
            {
                Ok(()) => this.show_toast(ToastKind::Success, "已复制全部匹配", cx),
                Err(e) => this.show_toast(ToastKind::Error, e, cx),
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

impl Render for RegexView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let match_count = self.total;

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
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("正则测试"),
                            )
                            .when(self.error.is_none() && match_count > 0, |el| {
                                el.child(status_badge(
                                    if !self.show_replace && match_count>self.matches.len() {format!("{match_count} 处 · 预览前 {}",self.matches.len())} else {format!("{match_count} 处匹配")},
                                    p.success,
                                    p.success_soft,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                apple_pill_chip("re-flag-i", "i 忽略大小写", self.flags.case_insensitive, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.flags.case_insensitive = !t.flags.case_insensitive;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(
                                apple_pill_chip("re-flag-m", "m 多行", self.flags.multi_line, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.flags.multi_line = !t.flags.multi_line;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(
                                apple_pill_chip("re-flag-s", "s 点含换行", self.flags.dot_matches_new_line, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.flags.dot_matches_new_line = !t.flags.dot_matches_new_line;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(
                                apple_pill_chip("re-rep-toggle", "替换模式", self.show_replace, &p)
                                    .on_click(cx.listener(|t, _, _, cx| {
                                        t.show_replace = !t.show_replace;
                                        t.recompute(cx);
                                    })),
                            )
                            .child(apple_ghost_btn("re-sample", "示例", &p).on_click(cx.listener(
                                |t, _, w, cx| {
                                    t.load(Some(SAMPLE_PATTERN.into()), Some(SAMPLE_TEXT.into()), w, cx);
                                },
                            ))),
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
                    // Pattern row
                    .child(
                        apple_field_shell(&p)
                            .flex()
                            .items_center()
                            .h(px(36.))
                            .px(px(10.))
                            .gap(px(6.))
                            .child(
                                div()
                                    .font_family(font_mono())
                                    .text_color(p.text_muted)
                                    .child("/"),
                            )
                            .child(
                                div().flex_1().min_w_0().font_family(font_mono()).child(
                                    Input::new(&self.pattern).small().appearance(false),
                                ),
                            )
                            .child(
                                div()
                                    .font_family(font_mono())
                                    .text_color(p.text_muted)
                                    .child(format!(
                                        "/{}{}{}",
                                        if self.flags.case_insensitive { "i" } else { "" },
                                        if self.flags.multi_line { "m" } else { "" },
                                        if self.flags.dot_matches_new_line { "s" } else { "" }
                                    )),
                            ),
                    )
                    // Templates strip
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(5.))
                            .children(REGEX_TEMPLATES.iter().enumerate().map(|(i, (lbl, pat))| {
                                let pat_s = (*pat).to_string();
                                apple_pill_chip(("re-tpl", i), *lbl, false, &p).on_click(
                                    cx.listener(move |t, _, w, cx| {
                                        t.pattern.update(cx, |s, cx| {
                                            s.set_value(pat_s.clone(), w, cx);
                                        });
                                        t.recompute(cx);
                                    }),
                                )
                            })),
                    )
                    // Replacement row
                    .when(self.show_replace, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    apple_field_shell(&p)
                                        .flex_1()
                                        .h(px(32.))
                                        .px(px(10.))
                                        .flex()
                                        .items_center()
                                        .child(
                                            div().flex_1().font_family(font_mono()).child(
                                                Input::new(&self.replacement)
                                                    .small()
                                                    .appearance(false),
                                            ),
                                        ),
                                )
                                .child(
                                    apple_filled_btn("re-copy-rep", "复制替换结果", &p).on_click(
                                        cx.listener(|t, _, _, cx| {
                                            if t.pending || t.error.is_some() {return;}
                                            if copy_text_to_clipboard(&t.replaced).is_ok() {
                                                t.show_toast(
                                                    ToastKind::Success,
                                                    "已复制替换结果",
                                                    cx,
                                                );
                                            } else {t.show_toast(ToastKind::Error,"复制失败，请重试",cx);}
                                        }),
                                    ),
                                ),
                        )
                    })
                    .when_some(self.error.as_ref(), |el, err| {
                        el.child(inline_error(err.clone(), &p))
                    })
                    // Main split: test input (left) + matches / replace preview (right)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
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
                                            .px(px(12.))
                                            .py(px(7.))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(section_label("测试文本", &p)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .p(px(6.))
                                            .font_family(font_mono())
                                            .child(
                                                Textarea::new(&self.sample)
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
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(12.))
                                            .py(px(7.))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(section_label(
                                                if self.show_replace {
                                                    "替换预览"
                                                } else {
                                                    "匹配结果与捕获组"
                                                },
                                                &p,
                                            ))
                                            .when(!self.show_replace && !self.matches.is_empty(), |el| {
                                                el.child(
                                                    apple_ghost_btn("re-copy-all", "复制全部", &p)
                                                        .h(px(22.))
                                                        .text_size(px(TEXT_2XS))
                                                        .on_click(cx.listener(|t, _, _, cx| {
                                                            t.copy_matches(cx);
                                                        })),
                                                )
                                            }),
                                    )
                                    .child(if self.pending { div().p(px(12.)).child("正在匹配…").into_any_element() } else if self.show_replace {
                                        div()
                                            .id("re-rep-scroll")
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .p(px(12.))
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_SM))
                                            .text_color(p.text)
                                            .child(self.replaced.clone())
                                            .into_any_element()
                                    } else if self.matches.is_empty() {
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .child(
                                                EmptyState::new(
                                                    EmptyStateKind::NoResults,
                                                    EmptyStateSize::Row,
                                                    LucideIcon::Regex,
                                                    "暂无匹配结果",
                                                )
                                                .render(&p),
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id("re-hits-scroll")
                                            .flex_1()
                                            .min_h_0()
                                            .overflow_y_scroll()
                                            .p(px(8.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .children(self.matches.iter().map(|m| {
                                                let txt_cp = m.text.clone();
                                                div()
                                                    .id(("re-m", m.index))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_1))
                                                    .px(px(10.))
                                                    .py(px(7.))
                                                    .rounded(px(RADIUS_ITEM - 2.))
                                                    .bg(p.field_bg)
                                                    .border_1()
                                                    .border_color(p.border_subtle)
                                                    .cursor_pointer()
                                                    .hover({
                                                        let h = p.surface_hover;
                                                        move |s| s.bg(h)
                                                    })
                                                    .on_click(cx.listener(move |t, _, _, cx| {
                                                        if copy_text_to_clipboard(&txt_cp).is_ok() {
                                                            t.show_toast(
                                                                ToastKind::Success,
                                                                "已复制匹配项",
                                                                cx,
                                                            );
                                                        } else {t.show_toast(ToastKind::Error,"复制失败，请重试",cx);}
                                                    }))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap(px(8.))
                                                            .child(
                                                                div()
                                                                    .font_family(font_mono())
                                                                    .text_size(px(TEXT_BASE))
                                                                    .text_color(p.brand_text)
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .child(m.text.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .font_family(font_mono())
                                                                    .text_size(px(TEXT_2XS))
                                                                    .text_color(p.text_muted)
                                                                    .child(format!(
                                                                        "#{} [{}..{}]",
                                                                        m.index, m.start, m.end
                                                                    )),
                                                            ),
                                                    )
                                                    .when(!m.groups.is_empty(), |el| {
                                                        el.child(
                                                            div()
                                                                .flex()
                                                                .flex_wrap()
                                                                .gap(px(4.))
                                                                .children(m.groups.iter().map(
                                                                    |(k, v)| {
                                                                        div()
                                                                            .px(px(6.))
                                                                            .py(px(1.5))
                                                                            .rounded(px(4.))
                                                                            .bg(p.fill_secondary)
                                                                            .font_family(
                                                                                font_mono(),
                                                                            )
                                                                            .text_size(px(TEXT_XS))
                                                                            .text_color(
                                                                                p.text_secondary,
                                                                            )
                                                                            .child(format!(
                                                                                "{k}={}",
                                                                                v.as_deref()
                                                                                    .unwrap_or(
                                                                                        "∅"
                                                                                    )
                                                                            ))
                                                                    },
                                                                )),
                                                        )
                                                    })
                                            }))
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 60.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    #[test]
    fn detach_preserves_flags_replacement_and_cleared_text() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::RegexView::new(Some("a".into()), Some("example".into()), true, w, cx)
        });
        let build = cx.update(|w, cx| {
            view.update(cx, |t, cx| {
                t.flags.case_insensitive = true;
                t.show_replace = true;
                t.replacement.update(cx, |s, cx| s.set_value("abc", w, cx));
                t.sample.update(cx, |s, cx| s.set_value("", w, cx));
                t.detach(cx)
            })
        });
        let (shell, cx) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx.update(|_, cx| {
            let entity = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<super::RegexView>()
                .ok()
                .unwrap();
            let t = entity.read(cx);
            assert!(t.flags.case_insensitive && t.show_replace);
            assert_eq!(t.replacement.read(cx).value().to_string(), "abc");
            assert_eq!(t.snapshot(cx), ("a".into(), String::new()));
        });
    }
}
