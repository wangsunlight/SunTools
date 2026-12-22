use super::*;

impl CryptoView {
    #[inline(never)]
    pub(super) fn render_encoding_view(
        &mut self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let enc_idx = match self.enc_kind {
            EncodingKind::Base64 => 0,
            EncodingKind::Url => 1,
            EncodingKind::Unicode => 2,
            EncodingKind::Hex => 3,
            EncodingKind::Html => 4,
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .occlude()
                            .child(
                                div()
                                    .text_size(px(TEXT_MD + 0.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("编解码"),
                            )
                            .child(
                                TabBar::new("enc-seg")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(enc_idx)
                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                        t.cancel_transform_task();
                                        t.clear_output();
                                        t.enc_kind = match *idx {
                                            1 => EncodingKind::Url,
                                            2 => EncodingKind::Unicode,
                                            3 => EncodingKind::Hex,
                                            4 => EncodingKind::Html,
                                            _ => EncodingKind::Base64,
                                        };
                                        t.inline_err = None;
                                        cx.notify();
                                    }))
                                    .child(Tab::new().label("Base64"))
                                    .child(Tab::new().label("URL"))
                                    .child(Tab::new().label("Unicode"))
                                    .child(Tab::new().label("Hex"))
                                    .child(Tab::new().label("HTML")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .occlude()
                            .child(
                                with_tip(
                                    apple_primary_btn(
                                        "do-enc",
                                        if self.transforming {
                                            "处理中…"
                                        } else {
                                            "编码"
                                        },
                                        p,
                                    )
                                    .when(self.transforming, |b| b.opacity(0.6).cursor_default()),
                                    if cfg!(target_os = "macos") {
                                        "编码  ⌘Enter"
                                    } else {
                                        "编码  Ctrl+Enter"
                                    },
                                )
                                .on_click(cx.listener(|t, _, _, cx| t.transform(false, cx))),
                            )
                            .child(
                                with_tip(
                                    apple_filled_btn("do-dec", "解码", p),
                                    if cfg!(target_os = "macos") {
                                        "解码  ⌘Shift+Enter"
                                    } else {
                                        "解码  Ctrl+Shift+Enter"
                                    },
                                )
                                .on_click(cx.listener(|t, _, _, cx| t.transform(true, cx))),
                            )
                            .child(
                                with_tip(
                                    apple_icon_btn("swap-enc", LucideIcon::ArrowUpDown, p),
                                    "互换输入与输出",
                                )
                                .on_click(cx.listener(|t, _, w, cx| t.swap_io(w, cx))),
                            ),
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
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, p))
                    })
                    .child(self.render_input_card("输入内容", p, cx))
                    .child(self.render_output_card("输出结果", p, window, cx)),
            )
    }
}
