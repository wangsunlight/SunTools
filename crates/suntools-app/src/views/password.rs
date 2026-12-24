use crate::state::copy_text_to_clipboard;
use crate::ui::{
    CONTROL_H, Palette, TEXT_BASE, TEXT_MD, TEXT_SM, ToastKind, ToastState, apple_ghost_btn,
    apple_icon_btn, apple_input, apple_pill_chip, apple_primary_btn, apple_tool_header, font_mono,
    icon_label_btn, readonly_output, render_toast_overlay, section_label, status_badge,
    surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use suntools_tools::password::{MAX_LENGTH, MIN_LENGTH, PasswordOptions};

pub struct PasswordView {
    embedded: bool,
    focus: FocusHandle,
    options: PasswordOptions,
    length: Entity<InputState>,
    output: Entity<TextareaState>,
    concealed: bool,
    toast: ToastState,
    _subscription: Subscription,
}

impl Focusable for PasswordView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PasswordView {
    pub fn new(embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = PasswordOptions::default();
        let value = options.generate().expect("default alphabet is nonempty");
        Self::with_value(embedded, options, value, false, window, cx)
    }

    fn with_value(
        embedded: bool,
        options: PasswordOptions,
        value: String,
        concealed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let length = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(options.length.to_string())
                .validate(|s, _| s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()))
        });
        let subscription = cx.subscribe_in(
            &length,
            window,
            |v, state, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    if let Some(n) = v.valid_length(cx) {
                        v.change_length(n, w, cx);
                    } else {
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    if v.valid_length(cx).is_none() {
                        v.commit_length_input(w, cx);
                    }
                }
                InputEvent::PressEnter { .. } if !state.read(cx).is_composing() => {
                    v.commit_length_input(w, cx);
                    w.focus(&v.focus, cx);
                }
                _ => {}
            },
        );
        Self {
            embedded,
            focus,
            options,
            length,
            concealed,
            output: Self::result_field(value, window, cx),
            toast: ToastState::default(),
            _subscription: subscription,
        }
    }

    // Replace the entire read-only field so undo cannot recover earlier passwords.
    fn result_field(value: String, w: &mut Window, cx: &mut App) -> Entity<TextareaState> {
        cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, 6)
                .default_value(value)
        })
    }

    pub fn is_composing(&self, cx: &App) -> bool {
        self.length.read(cx).is_composing()
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let value = self.output.read(cx).value().to_string();
        let (options, concealed) = (self.options, self.concealed);
        Box::new(move |w, cx| {
            cx.new(|cx| Self::with_value(false, options, value, concealed, w, cx))
                .into()
        })
    }

    fn valid_length(&self, cx: &App) -> Option<usize> {
        self.length
            .read(cx)
            .value()
            .parse::<usize>()
            .ok()
            .filter(|n| (MIN_LENGTH..=MAX_LENGTH).contains(n))
    }

    fn commit_length_input(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .length
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .map(|n| n.clamp(MIN_LENGTH, MAX_LENGTH))
            .unwrap_or(self.options.length);
        self.change_length(target, w, cx);
    }

    fn change_length(&mut self, n: usize, w: &mut Window, cx: &mut Context<Self>) {
        let n = n.clamp(MIN_LENGTH, MAX_LENGTH);
        if self.valid_length(cx) != Some(n) {
            self.length
                .update(cx, |s, cx| s.set_value(n.to_string(), w, cx));
        }
        if self.options.length != n {
            self.regenerate(
                PasswordOptions {
                    length: n,
                    ..self.options
                },
                w,
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn regenerate(&mut self, options: PasswordOptions, w: &mut Window, cx: &mut Context<Self>) {
        let Some(value) = options.generate() else {
            self.notice(ToastKind::Info, "请至少保留一种字符类型", cx);
            return;
        };
        self.toast.clear();
        self.options = options;
        self.output = Self::result_field(value, w, cx);
        cx.notify();
    }

    fn notice(&mut self, kind: ToastKind, message: &'static str, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, message, cx, |v| &mut v.toast);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if self.valid_length(cx).is_none() {
            return;
        }
        if copy_text_to_clipboard(&self.output.read(cx).value()).is_ok() {
            self.notice(ToastKind::Success, "已复制密码", cx);
        } else {
            self.notice(ToastKind::Error, "复制失败，请重试", cx);
        }
    }

    fn length_row(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let length = self.options.length;
        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .text_color(p.text)
                    .child("密码长度"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_wrap()
                    .children([8, 12, 16, 20, 24, 32, 64].map(|n: usize| {
                        apple_pill_chip(
                            ("pw-size", n),
                            n.to_string(),
                            self.valid_length(cx) == Some(n),
                            p,
                        )
                        .h(px(CONTROL_H))
                        .on_click(cx.listener(move |v, _, w, cx| v.change_length(n, w, cx)))
                    }))
                    .child(
                        apple_icon_btn("pw-minus", LucideIcon::Minus)
                            .tooltip("减少长度")
                            .disabled(length == MIN_LENGTH)
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.change_length(v.options.length.saturating_sub(1), w, cx)
                            })),
                    )
                    .child(
                        apple_input("pw-length-input", &self.length, CONTROL_H, p)
                            .aria_label("密码长度")
                            .w(px(64.))
                            .font_family(font_mono()),
                    )
                    .child(
                        apple_icon_btn("pw-plus", LucideIcon::Plus)
                            .tooltip("增加长度")
                            .disabled(length == MAX_LENGTH)
                            .on_click(cx.listener(|v, _, w, cx| {
                                v.change_length(v.options.length + 1, w, cx)
                            })),
                    ),
            )
    }

    fn option_row(
        &self,
        id: &'static str,
        label: &'static str,
        example: &'static str,
        field: fn(&mut PasswordOptions) -> &mut bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut options = self.options;
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(44.))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .text_color(p.text)
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_muted)
                            .child(example),
                    )
                    .child(
                        Switch::new(id)
                            .accessibility_label(label)
                            .small()
                            .checked(*field(&mut options))
                            .on_click(cx.listener(move |v, checked: &bool, w, cx| {
                                let mut next = v.options;
                                *field(&mut next) = *checked;
                                v.regenerate(next, w, cx);
                            })),
                    ),
            )
    }
}

impl Render for PasswordView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let valid = self.valid_length(cx).is_some();
        let is_default = self.options == PasswordOptions::default() && valid;
        let mod_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let entropy = self.options.entropy_bits().round() as u32;
        let (strength_lbl, strength_fg, strength_bg) = if entropy < 40 {
            ("弱", p.danger, p.danger_soft)
        } else if entropy < 64 {
            ("中", p.warning, p.warning_soft)
        } else if entropy < 96 {
            ("强", p.brand_text, p.brand_soft)
        } else {
            ("极强", p.success, p.success_soft)
        };
        let result = surface_card(&p)
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(section_label("随机密码", &p))
                            .when(valid && entropy > 0, |el| {
                                el.child(status_badge(
                                    format!("{strength_lbl} · {entropy} bit"),
                                    strength_fg,
                                    strength_bg,
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                apple_icon_btn(
                                    "pw-conceal",
                                    if self.concealed {
                                        LucideIcon::Eye
                                    } else {
                                        LucideIcon::EyeOff
                                    },
                                )
                                .tooltip(if self.concealed {
                                    "显示密码"
                                } else {
                                    "隐藏密码"
                                })
                                .on_click(cx.listener(
                                    |v, _, w, cx| {
                                        w.focus(&v.focus, cx);
                                        v.concealed = !v.concealed;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                icon_label_btn("pw-refresh", LucideIcon::RotateCw, "重新生成")
                                    .disabled(!valid)
                                    .tooltip(format!("重新生成 ({mod_key}+R)"))
                                    .on_click(
                                        cx.listener(|v, _, w, cx| v.regenerate(v.options, w, cx)),
                                    ),
                            )
                            .child(
                                apple_primary_btn("pw-copy", "复制密码")
                                    .disabled(!valid)
                                    .tooltip(format!("复制密码 ({mod_key}+C)"))
                                    .on_click(cx.listener(|v, _, _, cx| v.copy(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .rounded(px(6.))
                    .bg(p.field_bg)
                    .border_1()
                    .border_color(p.border)
                    .min_h(px(56.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .px(px(8.))
                    .py(px(6.))
                    .when(!valid, |el| {
                        el.child(
                            div()
                                .pl(px(8.))
                                .text_color(p.danger)
                                .text_size(px(TEXT_BASE))
                                .child(format!("请输入 {MIN_LENGTH} 到 {MAX_LENGTH} 之间的长度")),
                        )
                    })
                    .when(valid && self.concealed, |el| {
                        el.child(
                            div()
                                .pl(px(8.))
                                .text_color(p.text_muted)
                                .child("••••••••••••"),
                        )
                    })
                    .when(valid && !self.concealed, |el| {
                        el.child(
                            div().id("pw-output").test_support().child(
                                readonly_output(&self.output, "随机密码")
                                    .font_family(font_mono())
                                    .text_size(px(18.)),
                            ),
                        )
                    }),
            );
        let options = surface_card(&p)
            .pt(px(12.))
            .pb(px(4.))
            .child(div().pb(px(12.)).child(self.length_row(&p, cx)))
            .child(self.option_row(
                "pw-upper",
                "大写字母",
                "A – Z",
                |o| &mut o.uppercase,
                &p,
                cx,
            ))
            .child(self.option_row(
                "pw-lower",
                "小写字母",
                "a – z",
                |o| &mut o.lowercase,
                &p,
                cx,
            ))
            .child(self.option_row("pw-digits", "数字", "0 – 9", |o| &mut o.digits, &p, cx))
            .child(self.option_row(
                "pw-symbols",
                "特殊符号",
                "! @ # $ % …",
                |o| &mut o.symbols,
                &p,
                cx,
            ))
            .child(self.option_row(
                "pw-similar",
                "排除易混淆字符",
                "0 O o 1 I l",
                |o| &mut o.exclude_similar,
                &p,
                cx,
            ));
        div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, w, cx| {
                if v.is_composing(cx)
                    || v.length.read(cx).focus_handle(cx).is_focused(w)
                    || v.output.read(cx).focus_handle(cx).is_focused(w)
                {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                let mods = ev.keystroke.modifiers;
                if mods.secondary(cx) && !mods.shift && !mods.alt {
                    if key.eq_ignore_ascii_case("c") {
                        v.copy(cx);
                        cx.stop_propagation();
                    } else if key.eq_ignore_ascii_case("r") {
                        v.regenerate(v.options, w, cx);
                        cx.stop_propagation();
                    }
                } else if key == "enter" && mods == Modifiers::default() {
                    v.regenerate(v.options, w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("密码生成"),
                    )
                    .child(
                        apple_ghost_btn("pw-reset", "恢复默认")
                            .disabled(is_default)
                            .occlude()
                            .on_click(cx.listener(|v, _, w, cx| {
                                let options = PasswordOptions::default();
                                v.length.update(cx, |s, cx| {
                                    s.set_value(options.length.to_string(), w, cx)
                                });
                                v.regenerate(options, w, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("pw-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(20.))
                    .child(
                        div()
                            .mx_auto()
                            .max_w(px(700.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(result)
                            .child(options),
                    ),
            )
            .when_some(self.toast.active(), |v, t| {
                v.child(render_toast_overlay(t, 60., &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::PasswordView;
    use crate::ui_tests::{app, render};
    use gpui_kit::{px, size, test::TestWindowExt};
    use suntools_tools::password::SIMILAR;

    #[test]
    fn generated_password_is_readonly_and_selectable() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| PasswordView::new(true, w, cx));
        cx.simulate_resize(size(px(752.), px(540.)));
        let (bounds, value) = cx.update(|w, cx| {
            w.render_frame(cx);
            (
                w.find("pw-output").bounds(),
                view.read(cx).output.read(cx).value(),
            )
        });
        crate::ui_tests::check_readonly_result(cx, bounds, &value);
    }

    #[test]
    fn password_switches_keep_one_class_and_refresh_the_value() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| PasswordView::new(true, w, cx));
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).output.read(cx).value().len(), 16);
            w.click(("pw-size", 24usize), cx);
            for toggle in [
                "pw-upper",
                "pw-lower",
                "pw-symbols",
                "pw-similar",
                "pw-digits",
            ] {
                w.render_frame(cx);
                w.click(toggle, cx);
            }
            let value = view.read(cx).output.read(cx).value();
            assert_eq!(value.len(), 24);
            assert!(
                value
                    .chars()
                    .all(|c| c.is_ascii_digit() && !SIMILAR.contains(c))
            );
            assert!(view.read(cx).options.digits);
            let before = view.read(cx).output.entity_id();
            w.render_frame(cx);
            w.click("pw-refresh", cx);
            assert_ne!(view.read(cx).output.entity_id(), before);
            w.render_frame(cx);
            w.click("pw-reset", cx);
            assert_eq!(view.read(cx).output.read(cx).value().len(), 16);
            assert!(view.read(cx).options == Default::default());
        });
    }

    #[test]
    fn password_length_input_and_detached_window_preserve_current_selection() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| PasswordView::new(true, w, cx));
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            view.read(cx).length.clone().update(cx, |s, cx| {
                s.focus(w, cx);
                s.set_selected_range(0..2, cx);
            });
        });
        cx.simulate_input("1");
        cx.update(|_, cx| assert!(view.read(cx).valid_length(cx).is_none()));
        cx.simulate_input("28");
        let (build, value) = cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert_eq!(v.options.length, 128);
            assert_eq!(v.output.read(cx).value().len(), 128);
            w.click("pw-conceal", cx);
            let v = view.read(cx);
            assert!(v.concealed);
            (v.detach(cx), v.output.read(cx).value())
        });
        let (shell, cx) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx.update(|_, cx| {
            let entity = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<PasswordView>()
                .ok()
                .unwrap();
            let v = entity.read(cx);
            assert!(v.concealed && !v.embedded);
            assert_eq!(v.options.length, 128);
            assert!(v.output.read(cx).value() == value);
        });
    }

    #[test]
    fn length_enter_clamps_invalid_input_and_shortcut_regenerates() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| PasswordView::new(true, w, cx));
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            view.read(cx).length.clone().update(cx, |s, cx| {
                s.focus(w, cx);
                s.set_selected_range(0..2, cx);
            });
        });
        cx.simulate_input("2");
        cx.update(|_, cx| assert!(view.read(cx).valid_length(cx).is_none()));
        cx.simulate_keystrokes("enter");
        let before = cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert_eq!(v.options.length, suntools_tools::password::MIN_LENGTH);
            assert_eq!(
                v.length.read(cx).value().as_str(),
                suntools_tools::password::MIN_LENGTH.to_string()
            );
            v.output.entity_id()
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-r"
        } else {
            "ctrl-r"
        });
        cx.update(|_, cx| assert_ne!(view.read(cx).output.entity_id(), before));
    }
}
