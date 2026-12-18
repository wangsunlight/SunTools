use super::*;

impl CryptoView {
    #[inline(never)]
    pub(super) fn render_jwt_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let expiry_badge = self.jwt_decoded.as_ref().and_then(|r| {
            let j = r.as_ref().ok()?;
            Some((j.is_expired, j.issued_at.clone(), j.expires_at.clone()))
        });

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, &p)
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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when_some(expiry_badge, |el, (is_exp, iat, exp_at)| {
                                el.when_some(iat, |e, at| {
                                    e.child(
                                        div()
                                            .text_size(px(TEXT_2XS + 0.5))
                                            .text_color(p.text_muted)
                                            .child(format!("签发 {at}")),
                                    )
                                })
                                .when_some(exp_at, |e, at| {
                                    e.child(
                                        div()
                                            .text_size(px(TEXT_2XS + 0.5))
                                            .text_color(p.text_muted)
                                            .child(format!("过期 {at}")),
                                    )
                                })
                                .when_some(is_exp, |e, exp| {
                                    e.child(if exp {
                                        status_badge("已过期", p.danger, p.danger_soft)
                                    } else {
                                        status_badge("有效期内", p.success, p.success_soft)
                                    })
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
                        surface_card(&p)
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
                                    .child(section_label("JWT Token", &p))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.))
                                            .child(
                                                apple_ghost_btn("paste-jwt-in", "粘贴", &p)
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .text_size(px(TEXT_XS))
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        t.paste_into_input(w, cx);
                                                    })),
                                            )
                                            .child(
                                                apple_ghost_btn("clr-jwt-in", "清空", &p)
                                                    .h(px(22.))
                                                    .px(px(7.))
                                                    .text_size(px(TEXT_XS))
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
                            .child(match self.jwt_decoded.clone() {
                                None => EmptyState::new(
                                    EmptyStateKind::FirstUse,
                                    EmptyStateSize::Page,
                                    LucideIcon::KeyRound,
                                    "等待输入 JWT",
                                )
                                .description(
                                    "在上方粘贴 header.payload.signature，将离线解析内容与过期时间。",
                                )
                                .render(&p),
                                Some(Err(err)) => div().child(inline_error(err, &p)),
                                Some(Ok(j)) => {
                                    let h_cp = j.header_pretty.clone();
                                    let p_cp = j.payload_pretty.clone();
                                    div()
                                        .flex()
                                        .gap(px(SPACE_4))
                                        .child(
                                            surface_card(&p)
                                                .w(px(240.))
                                                .rounded(px(RADIUS_PANEL))
                                                .gap(px(SPACE_2))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(section_label("HEADER", &p))
                                                        .child(
                                                            apple_icon_btn(
                                                                "cp-jh",
                                                                LucideIcon::Copy,
                                                                &p,
                                                            )
                                                            .on_click(cx.listener(
                                                                move |t, _, _, cx| {
                                                                    t.copy_with_toast(
                                                                        "Header", &h_cp, cx,
                                                                    );
                                                                },
                                                            )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(font_mono())
                                                        .text_size(px(TEXT_SM))
                                                        .text_color(p.text)
                                                        .child(j.header_pretty),
                                                ),
                                        )
                                        .child(
                                            surface_card(&p)
                                                .flex_1()
                                                .min_w_0()
                                                .rounded(px(RADIUS_PANEL))
                                                .gap(px(SPACE_2))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .child(section_label("PAYLOAD", &p))
                                                        .child(
                                                            apple_icon_btn(
                                                                "cp-jp",
                                                                LucideIcon::Copy,
                                                                &p,
                                                            )
                                                            .on_click(cx.listener(
                                                                move |t, _, _, cx| {
                                                                    t.copy_with_toast(
                                                                        "Payload", &p_cp, cx,
                                                                    );
                                                                },
                                                            )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(font_mono())
                                                        .text_size(px(TEXT_SM))
                                                        .text_color(p.text)
                                                        .child(j.payload_pretty),
                                                ),
                                        )
                                }
                            }),
                    ),
            )
    }
}
