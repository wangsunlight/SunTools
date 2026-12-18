use super::*;

impl CryptoView {
    pub(super) fn select_cipher(
        &mut self,
        kind: CipherKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cipher_kind != kind {
            self.cipher_kind = kind;
            self.output.clear();
            self.inline_err = None;
            cx.notify();
        }
    }

    fn generate_key(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.cipher_key.read(cx).value().is_empty()
            && self
                .overwrite_key_until
                .is_none_or(|until| until <= std::time::Instant::now())
        {
            self.overwrite_key_until = Some(std::time::Instant::now() + Duration::from_secs(4));
            self.show_toast(
                ToastKind::Info,
                "将覆盖当前密钥，请先保存。4 秒内再点一次确认",
                cx,
            );
            return;
        }
        self.overwrite_key_until = None;
        let rk = random_hex(cipher_key_len(self.cipher_kind));
        self.output.clear();
        self.cipher_key.update(cx, |s, cx| s.set_value(rk, w, cx));

        self.inline_err = None;
        self.show_toast(ToastKind::Info, "已生成密钥，请单独保存", cx);
    }

    #[inline(never)]
    pub(super) fn render_cipher_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let fmt_idx = match self.cipher_fmt {
            BinaryFormat::Base64 => 0,
            BinaryFormat::Hex => 1,
        };
        let out_cp = self.output.clone();
        let klen = cipher_key_len(self.cipher_kind);
        let ivlen = cipher_iv_len(self.cipher_kind);
        let algos: [(&'static str, &'static str, CipherKind); 4] = [
            ("c-a128g", "AES-128-GCM", CipherKind::Aes128Gcm),
            ("c-a256g", "AES-256-GCM", CipherKind::Aes256Gcm),
            ("c-a128c", "AES-128-CBC", CipherKind::Aes128Cbc),
            ("c-sm4", "SM4-CBC", CipherKind::Sm4Cbc),
        ];

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .text_size(px(TEXT_MD + 0.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("对称加密"),
                            )
                            .child(
                                TabBar::new("fmt-seg")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(fmt_idx)
                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                        t.output.clear();
                                        t.inline_err=None;
                                        t.cipher_fmt = if *idx == 1 {
                                            BinaryFormat::Hex
                                        } else {
                                            BinaryFormat::Base64
                                        };
                                        cx.notify();
                                    }))
                                    .child(Tab::new().label("Base64"))
                                    .child(Tab::new().label("Hex")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(with_tip(apple_primary_btn("do-c-enc","加密",&p),if cfg!(target_os="macos"){"加密  ⌘Enter"}else{"加密  Ctrl+Enter"})
                                .on_click(cx.listener(|t,_,_,cx|t.transform(false,cx))))
                            .child(with_tip(apple_filled_btn("do-c-dec","解密",&p),if cfg!(target_os="macos"){"解密  ⌘Shift+Enter"}else{"解密  Ctrl+Shift+Enter"})
                                .on_click(cx.listener(|t,_,_,cx|t.transform(true,cx))))
                            .child(
                                with_tip(
                                    apple_icon_btn("swap-c", LucideIcon::ArrowUpDown, &p),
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
                    .gap(px(SPACE_3))
                    // Algorithm soft pill row
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(6.))
                            .children(algos.into_iter().map(|(id, label, kind)| {
                                apple_pill_chip(id, label, self.cipher_kind == kind, &p).on_click(
                                    cx.listener(move |t, _, w, cx| {
                                        t.select_cipher(kind, w, cx);
                                    }),
                                )
                            })),
                    )
                    // Grouped Key / IV bar
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .child(section_label(
                                        format!("密钥 Key（{klen}B · 文本或 Hex）"),
                                        &p,
                                    ))
                                    .child(
                                        apple_field_shell(&p)
                                            .h(px(32.))
                                            .px(px(10.))
                                            .flex()
                                            .items_center()
                                            .child(
                                                div().flex_1().child(
                                                    Input::new(&self.cipher_key).mask_toggle()
                                                        .small()
                                                        .appearance(false),
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w(px(220.))
                                    .gap(px(4.))
                                    .child(section_label(format!("旧版 IV（{ivlen}B）"), &p))
                                    .child(
                                        apple_field_shell(&p)
                                            .h(px(32.))
                                            .px(px(10.))
                                            .flex()
                                            .items_center()
                                            .child(
                                                div().flex_1().child(
                                                    Input::new(&self.cipher_iv)
                                                        .small()
                                                        .appearance(false),
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                with_tip(
                                    apple_filled_btn("gen-key", "随机生成", &p).h(px(32.)),
                                    format!("生成 {klen}B 随机密钥 (Hex)"),
                                )
                                .on_click(cx.listener(|t, _, w, cx| {
                                    t.generate_key(w,cx);
                                })),
                            ),
                    )
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, &p))
                    })
                    .child(self.render_input_card("明文 / 密文", p, cx))
                    .child(self.render_output_card("输出 · 加密时自动附带随机 IV（st1:IV:密文）", out_cp, p, cx)),
            )
    }
}
