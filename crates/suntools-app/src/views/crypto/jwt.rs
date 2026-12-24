use super::*;
use crate::ui::readonly_line;
use gpui_kit::component::{
    highlighter::SyntaxHighlighter, input::TextDecoration, theme::ActiveTheme as _,
};

/// Each decoded token owns its read-only fields and selections.
pub(super) struct JwtOutput {
    header: Entity<TextareaState>,
    payload: Entity<TextareaState>,
    signature: Option<Entity<TextareaState>>,
    times: Vec<(&'static str, Entity<InputState>)>,
    is_expired: Option<bool>,
    is_not_yet_valid: Option<bool>,
}

impl JwtOutput {
    pub(super) fn new(decoded: JwtDecoded, window: &mut Window, cx: &mut App) -> Self {
        let mut field = |value: String| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 18)
                    .default_value(value)
            })
        };
        let output = Self {
            header: field(decoded.header_pretty),
            payload: field(decoded.payload_pretty),
            signature: (!decoded.signature.is_empty()).then(|| field(decoded.signature)),
            times: [
                ("签发 (iat)", decoded.issued_at),
                ("生效 (nbf)", decoded.not_before),
                ("过期 (exp)", decoded.expires_at),
            ]
            .into_iter()
            .filter_map(|(label, at)| {
                let value = at?;
                Some((
                    label,
                    cx.new(|cx| InputState::new(window, cx).default_value(value)),
                ))
            })
            .collect(),
            is_expired: decoded.is_expired,
            is_not_yet_valid: decoded.is_not_yet_valid,
        };
        output.highlight_json(cx);
        output
    }

    // Decorate the existing read-only fields so selection and wrapping stay intact.
    pub(super) fn highlight_json(&self, cx: &mut App) {
        let mut highlighter = SyntaxHighlighter::new("json");
        for field in [&self.header, &self.payload] {
            field.update(cx, |state, cx| {
                let text = state.text();
                highlighter.update(None, text, None);
                let colors = highlighter
                    .styles(&(0..text.len()), cx.theme().highlight_theme.as_ref())
                    .into_iter()
                    .filter(|(_, style)| style.color.is_some())
                    .map(|(range, style)| TextDecoration::new(range, style))
                    .collect();
                state.set_decorations(colors, cx);
            });
        }
    }
}

impl CryptoView {
    fn jwt_section(
        id: &'static str,
        title: &'static str,
        field: Option<&Entity<TextareaState>>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let label = if title == "SIGNATURE" {
            "SIGNATURE · 仅解码，未验证签名"
        } else {
            title
        };
        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_label(label, p))
            .when_some(field.cloned(), |bar, source| {
                bar.child(
                    apple_icon_btn(id, LucideIcon::Copy)
                        .tooltip("复制整段")
                        .on_click(cx.listener(move |t, _, _, cx| {
                            let text = source.read(cx).value();
                            t.copy_with_toast(title, &text, cx);
                        })),
                )
            });
        let content = div()
            .id(title)
            .test_support()
            .min_w_0()
            .w_full()
            .font_family(font_mono())
            .text_size(px(TEXT_SM))
            .text_color(p.text);
        surface_card(p)
            .min_w_0()
            .rounded(px(RADIUS_PANEL))
            .gap(px(SPACE_2))
            .child(toolbar)
            .child(if let Some(field) = field {
                content.child(readonly_output(field, label).small())
            } else {
                content.text_color(p.warning).child("（空签名段）")
            })
    }

    #[inline(never)]
    pub(super) fn render_jwt_view(
        &self,
        p: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let narrow = window.viewport_size().width < px(640.);
        let input_empty = self.input.read(cx).value().is_empty();
        let status_info = self.jwt_decoded.as_ref().and_then(|r| {
            let j = r.as_ref().ok()?;
            Some((j.is_expired, j.is_not_yet_valid))
        });

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, p)
                    .child(
                        div()
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("JWT 解析"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .occlude()
                            .when_some(status_info, |el, (is_exp, is_nbf)| {
                                el.child(status_badge(
                                    "仅解码 · 未验证签名",
                                    p.warning,
                                    p.warning_soft,
                                ))
                                .when(is_exp == Some(true), |e| {
                                    e.child(status_badge("已过期", p.danger, p.danger_soft))
                                })
                                .when(is_exp != Some(true) && is_nbf == Some(true), |e| {
                                    e.child(status_badge("尚未生效", p.warning, p.warning_soft))
                                })
                                .when(is_exp == Some(false) && is_nbf != Some(true), |e| {
                                    e.child(status_badge(
                                        "时间未过期",
                                        p.text_secondary,
                                        p.fill_secondary,
                                    ))
                                })
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_5))
                    .gap(px(SPACE_4))
                    .child(
                        surface_card(p)
                            .p_0()
                            .h(px(110.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .h(px(30.))
                                    .pl(px(14.))
                                    .pr(px(8.))
                                    .border_b_1()
                                    .border_color(p.border_subtle)
                                    .child(section_label("JWT Token", p))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .child(
                                                apple_ghost_btn("paste-jwt-in", "粘贴")
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .text_size(px(TEXT_XS))
                                                    .on_click(cx.listener(|_, _, w, cx| {
                                                        Self::paste_into_input(w, cx);
                                                    })),
                                            )
                                            .child(
                                                apple_ghost_btn("clr-jwt-in", "清空")
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .text_size(px(TEXT_XS))
                                                    .disabled(input_empty)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        t.clear_input(w, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .child(
                                        Textarea::new(&self.input)
                                            .appearance(false)
                                            .bordered(false)
                                            .h_full(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("jwt-out-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(match self.jwt_decoded.as_ref() {
                                None => EmptyState::new(
                                    EmptyStateSize::Page,
                                    LucideIcon::KeyRound,
                                    "等待输入 JWT",
                                )
                                .description(
                                    "在上方粘贴 header.payload.signature（支持 Bearer 前缀），离线解码内容与时间声明，不验证签名。",
                                )
                                .render(p),
                                Some(Err(err)) => inline_error(err.clone(), p).into_any_element(),
                                Some(Ok(j)) => {
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_3))
                                        .when(!j.times.is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_wrap()
                                                    .gap(px(SPACE_3))
                                                    .px(px(2.))
                                                    .children(j.times.iter().map(|(label, field)| {
                                                        div().flex().items_center().gap(px(4.))
                                                            .text_size(px(TEXT_2XS + 0.5))
                                                            .text_color(p.text_muted)
                                                            .child(*label)
                                                            .child(div().id(*label).test_support().w(px(186.))
                                                                .child(Styled::h(
                                                                    readonly_line(field, label)
                                                                        .text_size(px(TEXT_2XS))
                                                                        .text_color(p.text_muted),
                                                                    px(20.),
                                                                )))
                                                    })),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .when(narrow, |el| el.flex_col())
                                                .gap(px(SPACE_4))
                                                .child(
                                                    Self::jwt_section("cp-jh", "HEADER", Some(&j.header), p, cx)
                                                        .when(!narrow, |el| el.w(px(240.))),
                                                )
                                                .child(
                                                    Self::jwt_section("cp-jp", "PAYLOAD", Some(&j.payload), p, cx)
                                                        .flex_1(),
                                                ),
                                        )
                                        .child(Self::jwt_section(
                                            "cp-js", "SIGNATURE", j.signature.as_ref(), p, cx,
                                        ))
                                        .into_any_element()
                                }
                            }),
                    ),
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use super::CryptoView;
    use crate::ui_tests::{app, render};
    use gpui_kit::{MouseButton, point, px, size, test::TestWindowExt};

    const TOKEN: &str = concat!(
        "eyJhbGciOiJleGFtcGxlIn0.",
        "eyJsYWJlbCI6IuekuuS-i-eUqOaItyIsImNvdW50IjoxMjM0LCJhY3RpdmUiOnRydWUs",
        "Im5vdGUiOm51bGwsInJvbGVzIjpbInJlYWRlciJdfQ.",
        "ZGVtbw"
    );
    const COPY: &str = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };

    #[test]
    fn decoded_times_are_readonly_and_selectable() {
        let sample = concat!(
            "eyJhbGciOiJleGFtcGxlIn0.",
            "eyJpYXQiOjE3MDAwMDAwMDAsIm5iZiI6MTcwMDAwMDA2MCwiZXhwIjoxNzMwMDAwMDAwfQ.",
            "ZGVtbw"
        );
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            CryptoView::new(3, Some(sample.into()), None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        let times = cx.update(|w, cx| {
            w.render_frame(cx);
            let decoded = view
                .read(cx)
                .jwt_decoded
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            decoded.times.clone()
        });
        assert_eq!(times.len(), 3);
        for (label, field) in times {
            let (bounds, value) =
                cx.update(|w, cx| (w.find(label).bounds(), field.read(cx).value()));
            crate::ui_tests::check_readonly_result(cx, bounds, &value);
        }
    }

    #[test]
    fn jwt_json_colors_follow_the_theme_without_losing_selection() {
        fn ink(field: &super::TextareaState, part: &str) -> gpui_kit::Hsla {
            let start = field.value().find(part).unwrap();
            field
                .decorations()
                .iter()
                .find(|span| span.range.contains(&start))
                .and_then(|span| span.style.color)
                .unwrap_or_else(|| panic!("missing JSON color for {part}"))
        }

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            CryptoView::new(3, Some(TOKEN.into()), None, true, w, cx)
        });
        let (payload, dark_key) = cx.update(|w, cx| {
            w.render_frame(cx);
            let output = view
                .read(cx)
                .jwt_decoded
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            let header = output.header.read(cx);
            let payload = output.payload.read(cx);
            let key = ink(payload, "label");
            let value = ink(payload, "示例用户");
            assert_eq!(ink(header, "alg"), key);
            assert_eq!(ink(header, "example"), value);
            assert_ne!(key, value);
            assert_eq!(ink(payload, "reader"), value);
            assert_ne!(ink(payload, "1234"), value);
            assert_ne!(ink(payload, "true"), ink(payload, "1234"));
            assert_ne!(ink(payload, "null"), value);
            assert!(
                output
                    .signature
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .decorations()
                    .is_empty()
            );
            (output.payload.clone(), key)
        });
        cx.update(|w, cx| {
            payload.update(cx, |field, cx| {
                let start = field.value().find("示例用户").unwrap();
                field.focus(w, cx);
                field.set_selected_range(start..start + "示例用户".len(), cx);
            });
            crate::ui::apply_suntools_theme(suntools_core::ThemeMode::Light, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(COPY);
        cx.update(|_, cx| {
            assert_ne!(ink(payload.read(cx), "label"), dark_key);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some("示例用户")
            );
        });
    }

    #[test]
    fn jwt_sections_copy_only_selected_text_and_reject_edits() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            CryptoView::new(3, Some(TOKEN.into()), None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        let fields = cx.update(|w, cx| {
            w.render_frame(cx);
            let output = view
                .read(cx)
                .jwt_decoded
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            [
                output.header.clone(),
                output.payload.clone(),
                output.signature.clone().unwrap(),
            ]
        });
        for (field, part) in fields.iter().zip(["example", "示例用户", "GVt"]) {
            let original = cx.update(|w, cx| {
                let original = field.read(cx).value().to_string();
                let start = original.find(part).unwrap();
                field.update(cx, |s, cx| {
                    s.focus(w, cx);
                    s.set_selected_range(start..start + part.len(), cx);
                });
                w.render_frame(cx);
                original
            });
            cx.simulate_keystrokes(COPY);
            cx.update(|_, cx| {
                assert_eq!(
                    cx.read_from_clipboard()
                        .and_then(|item| item.text())
                        .as_deref(),
                    Some(part)
                );
            });
            cx.simulate_keystrokes("backspace");
            cx.update(|_, cx| assert_eq!(field.read(cx).value().as_str(), original));
        }
    }

    #[test]
    fn jwt_payload_supports_mouse_drag_selection() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            CryptoView::new(3, Some(TOKEN.into()), None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        let bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("PAYLOAD").bounds()
        });
        let start = bounds.origin + point(px(10.), px(12.));
        let end = bounds.origin + point(px(88.), px(36.));
        cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        cx.simulate_keystrokes(COPY);
        cx.update(|_, cx| {
            let output = view
                .read(cx)
                .jwt_decoded
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap();
            let payload = output.payload.read(cx);
            let text = payload.value();
            let selected = &text[payload.selected_range()];
            assert!(!selected.is_empty() && selected.len() < text.len());
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(selected)
            );
        });
    }
}
