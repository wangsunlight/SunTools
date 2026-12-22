use super::*;
use gpui_kit::base::TestSupportExt as _;

pub(super) fn cipher_output_title(kind: CipherKind) -> &'static str {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes256Gcm => {
            "输出 · 认证信封 st2:算法:Nonce:密文（兼容解密 st1）"
        }
        CipherKind::Aes128Cbc => "输出 · 认证信封 st2:算法:IV:密文+HMAC-SHA256（兼容解密 st1）",
        CipherKind::Sm4Cbc => "输出 · 认证信封 st2:算法:IV:密文+HMAC-SM3（兼容解密 st1）",
    }
}

pub(super) fn cipher_cbc_notice(kind: CipherKind) -> Option<&'static str> {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes256Gcm => None,
        CipherKind::Aes128Cbc => Some(
            "CBC 加密已采用 st2 Encrypt-then-MAC（HMAC-SHA256）认证防篡改；兼容解密的旧版 st1 密文无认证校验。无兼容需求时建议优先选用 AES-GCM。",
        ),
        CipherKind::Sm4Cbc => Some(
            "SM4-CBC 加密已采用 st2 Encrypt-then-MAC（HMAC-SM3）认证防篡改；兼容解密的旧版 st1 密文无认证校验。无兼容需求时建议优先选用 AES-GCM。",
        ),
    }
}

impl CryptoView {
    fn cipher_validation_hint(&self, cx: &App) -> Option<String> {
        let key = self.cipher_key.read(cx).value();
        if key.is_empty() {
            return None;
        }
        validate_key(&key, cipher_key_len(self.cipher_kind), self.cipher_key_enc)
            .err()
            .map(|err| err.to_string())
    }

    pub(super) fn select_cipher(
        &mut self,
        kind: CipherKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cipher_kind != kind {
            self.cancel_transform_task();
            self.cipher_kind = kind;
            self.clear_output();
            self.inline_err = self.cipher_validation_hint(cx);
            cx.notify();
        }
    }

    fn select_key_encoding(&mut self, enc: KeyEncoding, cx: &mut Context<Self>) {
        if self.cipher_key_enc != enc {
            self.cancel_transform_task();
            self.cipher_key_enc = enc;
            self.clear_output();
            self.inline_err = self.cipher_validation_hint(cx);
            cx.notify();
        }
    }

    fn copy_key(&mut self, cx: &mut Context<Self>) {
        let key = self.cipher_key.read(cx).value();
        if key.is_empty() {
            self.show_toast(ToastKind::Info, "当前没有可复制的密钥", cx);
        } else {
            self.copy_with_toast("密钥", &key, cx);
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
        self.cipher_key_enc = KeyEncoding::Hex;
        let rk = random_hex(cipher_key_len(self.cipher_kind));
        self.clear_output();
        self.cipher_key.update(cx, |s, cx| s.set_value(rk, w, cx));

        self.inline_err = self.cipher_validation_hint(cx);
        self.show_toast(ToastKind::Info, "已生成 Hex 密钥，请单独保存", cx);
    }

    #[inline(never)]
    pub(super) fn render_cipher_view(
        &mut self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let fmt_idx = match self.cipher_fmt {
            BinaryFormat::Base64 => 0,
            BinaryFormat::Hex => 1,
        };
        let key_enc_idx = match self.cipher_key_enc {
            KeyEncoding::Hex => 0,
            KeyEncoding::Utf8 => 1,
        };
        let klen = cipher_key_len(self.cipher_kind);
        let key_label = match self.cipher_key_enc {
            KeyEncoding::Hex => format!("密钥 Key（{klen}B · {} 位 Hex）", klen * 2),
            KeyEncoding::Utf8 => format!("密钥 Key（{klen}B · UTF-8）"),
        };
        let out_title = cipher_output_title(self.cipher_kind);
        let cbc_notice = cipher_cbc_notice(self.cipher_kind);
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
                                    .child("对称加密"),
                            )
                            .child(
                                TabBar::new("fmt-seg")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(fmt_idx)
                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                        t.cancel_transform_task();
                                        t.clear_output();
                                        t.inline_err = None;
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
                            .occlude()
                            .child(
                                with_tip(
                                    apple_primary_btn(
                                        "do-c-enc",
                                        if self.transforming {
                                            "处理中…"
                                        } else {
                                            "加密"
                                        },
                                        p,
                                    )
                                    .when(self.transforming, |b| b.opacity(0.6).cursor_default()),
                                    if cfg!(target_os = "macos") {
                                        "加密  ⌘Enter"
                                    } else {
                                        "加密  Ctrl+Enter"
                                    },
                                )
                                .on_click(cx.listener(|t, _, _, cx| t.transform(false, cx))),
                            )
                            .child(
                                with_tip(
                                    apple_filled_btn("do-c-dec", "解密", p),
                                    if cfg!(target_os = "macos") {
                                        "解密  ⌘Shift+Enter"
                                    } else {
                                        "解密  Ctrl+Shift+Enter"
                                    },
                                )
                                .on_click(cx.listener(|t, _, _, cx| t.transform(true, cx))),
                            )
                            .child(
                                with_tip(
                                    apple_icon_btn("swap-c", LucideIcon::ArrowUpDown, p),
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
                    // Algorithm soft pill row + explicit key encoding selector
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
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .children(algos.into_iter().map(|(id, label, kind)| {
                                        apple_pill_chip(id, label, self.cipher_kind == kind, p)
                                            .on_click(cx.listener(move |t, _, w, cx| {
                                                t.select_cipher(kind, w, cx);
                                            }))
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(section_label("密钥编码", p))
                                    .child(
                                        TabBar::new("key-enc-seg")
                                            .segmented()
                                            .xsmall()
                                            .selected_index(key_enc_idx)
                                            .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                                let enc = if *idx == 1 {
                                                    KeyEncoding::Utf8
                                                } else {
                                                    KeyEncoding::Hex
                                                };
                                                t.select_key_encoding(enc, cx);
                                            }))
                                            .child(Tab::new().label("Hex"))
                                            .child(Tab::new().label("UTF-8")),
                                    ),
                            ),
                    )
                    // CBC Encrypt-then-MAC & legacy st1 compatibility notice
                    .when_some(cbc_notice, |el, notice| {
                        el.child(
                            div()
                                .id("cipher-cbc-notice")
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .px(px(SPACE_3))
                                .py(px(SPACE_2))
                                .rounded(px(7.))
                                .bg(p.brand_soft)
                                .text_color(p.brand_text)
                                .text_size(px(TEXT_XS))
                                .child(
                                    Icon::new(LucideIcon::Info)
                                        .size(px(13.))
                                        .text_color(p.brand_text),
                                )
                                .child(div().flex_1().child(notice))
                                .test_support(),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .child(section_label(key_label, p))
                                    .child(
                                        apple_field_shell(p)
                                            .h(px(32.))
                                            .px(px(10.))
                                            .flex()
                                            .items_center()
                                            .child(
                                                div().flex_1().min_w_0().child(
                                                    Input::new(&self.cipher_key)
                                                        .mask_toggle()
                                                        .small()
                                                        .appearance(false),
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                with_tip(
                                    apple_filled_btn("copy-key", "复制密钥", p).h(px(32.)),
                                    "一键复制当前密钥（无需取消掩码）",
                                )
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.copy_key(cx);
                                })),
                            )
                            .child(
                                with_tip(
                                    apple_filled_btn("gen-key", "随机生成", p).h(px(32.)),
                                    format!("生成 {klen}B 随机密钥 (Hex)"),
                                )
                                .on_click(cx.listener(|t, _, w, cx| {
                                    t.generate_key(w, cx);
                                })),
                            ),
                    )
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, p))
                    })
                    .child(self.render_input_card("明文 / 密文", p, cx))
                    .child(self.render_output_card(out_title, p, window, cx)),
            )
    }
}
