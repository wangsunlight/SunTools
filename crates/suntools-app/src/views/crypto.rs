use crate::state::{
    copy_text_to_clipboard, read_text_from_clipboard, set_native_topmost, spawn_native_dialog,
};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3,
    SPACE_4, SPACE_5, TEXT_2XS, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState,
    apple_field_shell, apple_filled_btn, apple_ghost_btn, apple_icon_btn, apple_pill_chip,
    apple_primary_btn, apple_tool_header, font_mono, inline_error, render_toast_overlay,
    section_label, status_badge, surface_card, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::crypto_tool::{
    BinaryFormat, CipherKind, EncodingKind, JwtDecoded, cipher_iv_len, cipher_key_len, decode_jwt,
    decode_text, decrypt_symmetric, encode_text, encrypt_symmetric, hash_all_bytes, hash_all_file,
    is_valid_key_or_iv, random_hex,
};

pub struct CryptoView {
    embedded: bool,
    tab: usize, // 0=Encoding, 1=Hash, 2=Cipher, 3=JWT
    input: Entity<TextareaState>,
    output: String,
    inline_err: Option<String>,
    enc_kind: EncodingKind,
    digests: Vec<(&'static str, String)>,
    expected_hash: Entity<InputState>,
    file_hash_name: Option<String>,
    file_hashing: bool,
    cipher_kind: CipherKind,
    cipher_fmt: BinaryFormat,
    cipher_key: Entity<InputState>,
    cipher_iv: Entity<InputState>,
    jwt_decoded: Option<Result<JwtDecoded, String>>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl CryptoView {
    pub fn new(
        initial_tab: usize,
        initial: Option<String>,
        initial_enc: Option<EncodingKind>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let init_text = initial.unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入或粘贴待处理文本…")
                .default_value(init_text.clone())
        });
        let expected_hash =
            cx.new(|cx| InputState::new(window, cx).placeholder("粘贴期望哈希值自动比对…"));
        let cipher_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("密钥 Key")
                .default_value("0123456789abcdef")
        });
        let cipher_iv = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("IV / Nonce")
                .default_value("123456789012")
        });

        let sub_in = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.inline_err = None;
                if this.tab == 1 || this.tab == 3 {
                    this.recompute_auto(cx);
                }
            }
        });
        let sub_exp = cx.subscribe_in(&expected_hash, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });

        let mut view = Self {
            embedded,
            tab: initial_tab.min(3),
            input,
            output: String::new(),
            inline_err: None,
            enc_kind: initial_enc.unwrap_or(EncodingKind::Base64),
            digests: Vec::new(),
            expected_hash,
            file_hash_name: None,
            file_hashing: false,
            cipher_kind: CipherKind::Aes128Gcm,
            cipher_fmt: BinaryFormat::Base64,
            cipher_key,
            cipher_iv,
            jwt_decoded: None,
            toast: ToastState::default(),
            _subs: vec![sub_in, sub_exp],
        };
        view.recompute_auto(cx);
        view
    }

    pub fn snapshot(&self, cx: &App) -> (usize, String, EncodingKind) {
        (
            self.tab,
            self.input.read(cx).value().to_string(),
            self.enc_kind,
        )
    }

    pub fn activate_tab(
        &mut self,
        tab: usize,
        initial: Option<String>,
        initial_enc: Option<EncodingKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab = tab.min(3);
        self.inline_err = None;
        if let Some(enc) = initial_enc {
            self.enc_kind = enc;
        }
        if let Some(txt) = initial
            && !txt.is_empty()
        {
            self.file_hash_name = None;
            self.input.update(cx, |s, cx| s.set_value(txt, window, cx));
        }
        self.recompute_auto(cx);
    }

    fn paste_into_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match read_text_from_clipboard() {
            Ok(txt) if !txt.is_empty() => {
                self.file_hash_name = None;
                self.inline_err = None;
                self.input.update(cx, |s, cx| s.set_value(txt, window, cx));
                if self.tab == 1 || self.tab == 3 {
                    self.recompute_auto(cx);
                } else {
                    cx.notify();
                }
            }
            _ => self.show_toast(ToastKind::Info, "剪贴板中没有文本", cx),
        }
    }

    fn clear_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.output.clear();
        self.inline_err = None;
        if self.tab == 1 || self.tab == 3 {
            self.recompute_auto(cx);
        } else {
            cx.notify();
        }
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2800)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn recompute_auto(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        if self.tab == 1 && self.file_hash_name.is_none() {
            if raw.is_empty() {
                self.digests.clear();
            } else {
                self.digests = hash_all_bytes(raw.as_bytes());
            }
        } else if self.tab == 3 {
            if raw.trim().is_empty() {
                self.jwt_decoded = None;
            } else {
                self.jwt_decoded = Some(decode_jwt(&raw).map_err(|e| e.to_string()));
            }
        }
        cx.notify();
    }

    fn select_cipher(&mut self, kind: CipherKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.cipher_kind == kind {
            return;
        }
        self.cipher_kind = kind;
        self.inline_err = None;
        let klen = cipher_key_len(kind);
        let ivlen = cipher_iv_len(kind);
        let cur_k = self.cipher_key.read(cx).value().to_string();
        let cur_iv = self.cipher_iv.read(cx).value().to_string();
        let mut adjusted = false;
        if !is_valid_key_or_iv(&cur_k, klen) {
            let rk = random_hex(klen);
            self.cipher_key
                .update(cx, |s, cx| s.set_value(rk, window, cx));
            adjusted = true;
        }
        if !is_valid_key_or_iv(&cur_iv, ivlen) {
            let riv = random_hex(ivlen);
            self.cipher_iv
                .update(cx, |s, cx| s.set_value(riv, window, cx));
            adjusted = true;
        }
        if adjusted {
            self.show_toast(
                ToastKind::Info,
                format!("已自动匹配 {klen}B Key / {ivlen}B IV"),
                cx,
            );
        } else {
            cx.notify();
        }
    }

    fn swap_io(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.output.is_empty() {
            return;
        }
        let next_in = std::mem::take(&mut self.output);
        let prev_in = self.input.read(cx).value().to_string();
        self.input
            .update(cx, |s, cx| s.set_value(next_in, window, cx));
        self.output = prev_in;
        self.inline_err = None;
        cx.notify();
    }

    fn pick_and_hash_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_embedded = self.embedded;
        if was_embedded {
            set_native_topmost(window, false);
        }
        let rx = spawn_native_dialog(|| rfd::FileDialog::new().pick_file());
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.recv().await.ok().flatten();
            if was_embedded {
                let _ = cx.update(|window, _| {
                    set_native_topmost(window, true);
                });
            }
            let Some(path) = picked else {
                return;
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string());
            let _ = this.update(cx, |this, cx| {
                this.file_hash_name = Some(name.clone());
                this.file_hashing = true;
                this.inline_err = None;
                cx.notify();
            });
            let res = cx
                .background_executor()
                .spawn(async move { hash_all_file(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.file_hashing = false;
                match res {
                    Ok(digests) => {
                        this.digests = digests;
                        this.show_toast(ToastKind::Success, format!("已计算 {name}"), cx);
                    }
                    Err(err) => {
                        this.inline_err = Some(err.to_string());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn copy_with_toast(&mut self, label: &str, value: &str, cx: &mut Context<Self>) {
        if value.is_empty() {
            return;
        }
        let _ = copy_text_to_clipboard(value);
        self.show_toast(ToastKind::Success, format!("已复制 {label}"), cx);
    }

    fn render_input_card(&self, title: &'static str, p: Palette, cx: &mut Context<Self>) -> Div {
        surface_card(&p)
            .p_0()
            .flex_1()
            .min_h(px(110.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(34.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(section_label(title, &p))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                apple_ghost_btn("paste-in", "粘贴", &p)
                                    .h(px(24.))
                                    .px(px(8.))
                                    .text_size(px(TEXT_XS))
                                    .on_click(cx.listener(|t, _, w, cx| {
                                        t.paste_into_input(w, cx);
                                    })),
                            )
                            .child(
                                apple_ghost_btn("clr-in", "清空", &p)
                                    .h(px(24.))
                                    .px(px(8.))
                                    .text_size(px(TEXT_XS))
                                    .on_click(cx.listener(|t, _, w, cx| {
                                        t.clear_input(w, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div().flex_1().min_h_0().px(px(10.)).py(px(6.)).child(
                    Textarea::new(&self.input)
                        .appearance(false)
                        .bordered(false)
                        .h_full(),
                ),
            )
    }

    fn render_output_card(
        &self,
        title: &'static str,
        value: String,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_empty = value.is_empty();
        let val_cp = value.clone();
        surface_card(&p)
            .p_0()
            .flex_1()
            .min_h(px(110.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(34.))
                    .pl(px(14.))
                    .pr(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(section_label(title, &p))
                    .child(
                        apple_ghost_btn("cp-out", "复制", &p)
                            .h(px(24.))
                            .px(px(8.))
                            .text_size(px(TEXT_XS))
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.copy_with_toast("结果", &val_cp, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("crypto-out-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(14.))
                    .py(px(10.))
                    .font_family(font_mono())
                    .text_size(px(TEXT_SM + 0.5))
                    .text_color(if is_empty { p.text_placeholder } else { p.text })
                    .child(if is_empty {
                        "结果将显示在这里".to_string()
                    } else {
                        value
                    }),
            )
    }

    #[inline(never)]
    fn render_encoding_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let enc_idx = match self.enc_kind {
            EncodingKind::Base64 => 0,
            EncodingKind::Url => 1,
            EncodingKind::Unicode => 2,
            EncodingKind::Hex => 3,
            EncodingKind::Html => 4,
        };
        let out_cp = self.output.clone();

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
                                    .child("编解码"),
                            )
                            .child(
                                TabBar::new("enc-seg")
                                    .segmented()
                                    .xsmall()
                                    .selected_index(enc_idx)
                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                apple_primary_btn("do-enc", "编码", &p).on_click(cx.listener(
                                    |t, _, _, cx| {
                                        let raw = t.input.read(cx).value().to_string();
                                        t.output = encode_text(t.enc_kind, &raw);
                                        t.inline_err = None;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(apple_filled_btn("do-dec", "解码", &p).on_click(cx.listener(
                                |t, _, _, cx| {
                                    let raw = t.input.read(cx).value().to_string();
                                    match decode_text(t.enc_kind, &raw) {
                                        Ok(v) => {
                                            t.output = v;
                                            t.inline_err = None;
                                        }
                                        Err(e) => t.inline_err = Some(e.to_string()),
                                    }
                                    cx.notify();
                                },
                            )))
                            .child(
                                with_tip(
                                    apple_icon_btn("swap-enc", LucideIcon::ArrowUpDown, &p),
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
                        el.child(inline_error(e, &p))
                    })
                    .child(self.render_input_card("输入内容", p, cx))
                    .child(self.render_output_card("输出结果", out_cp, p, cx)),
            )
    }

    #[inline(never)]
    fn render_hash_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let expected = self
            .expected_hash
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let rows = self.digests.clone();
        let has_expected = !expected.is_empty();
        let any_match = has_expected && rows.iter().any(|(_, v)| v.eq_ignore_ascii_case(&expected));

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
                            .gap(px(12.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .text_size(px(TEXT_MD + 0.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("哈希校验"),
                            )
                            .child(
                                apple_filled_btn("pick-file", "选择文件", &p).on_click(
                                    cx.listener(|t, _, w, cx| t.pick_and_hash_file(w, cx)),
                                ),
                            )
                            .when_some(self.file_hash_name.clone(), |el, name| {
                                el.child(status_badge(
                                    format!("文件：{name}"),
                                    p.text_secondary,
                                    p.fill_secondary,
                                ))
                                .child(
                                    apple_ghost_btn("clr-file", "切回文本", &p)
                                        .h(px(24.))
                                        .text_size(px(TEXT_XS))
                                        .on_click(cx.listener(|t, _, _, cx| {
                                            t.file_hash_name = None;
                                            t.recompute_auto(cx);
                                        })),
                                )
                            }),
                    )
                    .child(div().flex().items_center().when(
                        has_expected && !rows.is_empty(),
                        |el| {
                            el.child(if any_match {
                                status_badge("校验匹配", p.success, p.success_soft)
                            } else {
                                status_badge("校验不匹配", p.danger, p.danger_soft)
                            })
                        },
                    )),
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
                        apple_field_shell(&p)
                            .w_full()
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.expected_hash)
                                        .small()
                                        .appearance(false)
                                        .cleanable(true),
                                ),
                            ),
                    )
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, &p))
                    })
                    .when(self.file_hash_name.is_none(), |el| {
                        el.child(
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
                                        .child(section_label("待计算文本", &p))
                                        .child(
                                            apple_ghost_btn("clr-h-in", "清空", &p)
                                                .h(px(22.))
                                                .px(px(7.))
                                                .text_size(px(TEXT_XS))
                                                .on_click(cx.listener(|t, _, w, cx| {
                                                    t.clear_input(w, cx);
                                                })),
                                        ),
                                )
                                .child(
                                    div().flex_1().min_h_0().px(px(10.)).py(px(4.)).child(
                                        Textarea::new(&self.input)
                                            .appearance(false)
                                            .bordered(false)
                                            .h_full(),
                                    ),
                                ),
                        )
                    })
                    .child(
                        surface_card(&p).p_0().flex_1().min_h_0().child(
                            div()
                                .id("hash-rows-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .when(self.file_hashing, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(SPACE_2))
                                            .size_full()
                                            .text_size(px(TEXT_SM))
                                            .text_color(p.text_muted)
                                            .child(Spinner::new().small())
                                            .child("正在流式计算摘要…"),
                                    )
                                })
                                .when(!self.file_hashing && rows.is_empty(), |el| {
                                    el.child(
                                        EmptyState::new(
                                            EmptyStateKind::FirstUse,
                                            EmptyStateSize::Page,
                                            LucideIcon::Hash,
                                            "等待输入或选择文件",
                                        )
                                        .description(
                                            "单次计算 MD5、SHA-1、SHA-256、SHA-512、SM3 与 CRC32。",
                                        )
                                        .action(
                                            apple_filled_btn("empty-pick", "选择文件", &p)
                                                .on_click(cx.listener(|t, _, w, cx| {
                                                    t.pick_and_hash_file(w, cx);
                                                })),
                                        )
                                        .render(&p),
                                    )
                                })
                                .when(!self.file_hashing && !rows.is_empty(), |el| {
                                    el.child(div().flex().flex_col().children(
                                        rows.into_iter().enumerate().map(|(i, (algo, digest))| {
                                            let matched = has_expected
                                                && digest.eq_ignore_ascii_case(&expected);
                                            let d_cp = digest.clone();
                                            let d_row = digest.clone();
                                            let hover_bg = p.surface_hover;
                                            div()
                                                .id(("h-row", i))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(SPACE_3))
                                                .h(px(40.))
                                                .px(px(14.))
                                                .when(i > 0, |d| {
                                                    d.border_t_1().border_color(p.border_subtle)
                                                })
                                                .when(matched, |d| d.bg(p.success_soft))
                                                .when(!matched, |d| {
                                                    d.hover(move |s| s.bg(hover_bg))
                                                })
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |t, _, _, cx| {
                                                    t.copy_with_toast(algo, &d_row, cx);
                                                }))
                                                .child(
                                                    div()
                                                        .w(px(108.))
                                                        .flex_shrink_0()
                                                        .text_size(px(TEXT_SM))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if matched {
                                                            p.success
                                                        } else {
                                                            p.text_muted
                                                        })
                                                        .child(algo),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .font_family(font_mono())
                                                        .text_size(px(TEXT_SM))
                                                        .text_color(p.text)
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .child(digest),
                                                )
                                                .child(
                                                    with_tip(
                                                        apple_icon_btn(
                                                            ("cp-h", i),
                                                            LucideIcon::Copy,
                                                            &p,
                                                        ),
                                                        format!("复制 {algo}"),
                                                    )
                                                    .on_click(cx.listener(move |t, _, _, cx| {
                                                        t.copy_with_toast(algo, &d_cp, cx);
                                                    })),
                                                )
                                        }),
                                    ))
                                }),
                        ),
                    ),
            )
    }

    #[inline(never)]
    fn render_cipher_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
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
                            .child(
                                apple_primary_btn("do-c-enc", "加密", &p).on_click(cx.listener(
                                    |t, _, _, cx| {
                                        let pt = t.input.read(cx).value().to_string();
                                        let k = t.cipher_key.read(cx).value().to_string();
                                        let iv = t.cipher_iv.read(cx).value().to_string();
                                        match encrypt_symmetric(
                                            t.cipher_kind,
                                            &pt,
                                            &k,
                                            &iv,
                                            t.cipher_fmt,
                                        ) {
                                            Ok(ct) => {
                                                t.output = ct;
                                                t.inline_err = None;
                                            }
                                            Err(e) => t.inline_err = Some(e.to_string()),
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                apple_filled_btn("do-c-dec", "解密", &p).on_click(cx.listener(
                                    |t, _, _, cx| {
                                        let ct = t.input.read(cx).value().to_string();
                                        let k = t.cipher_key.read(cx).value().to_string();
                                        let iv = t.cipher_iv.read(cx).value().to_string();
                                        match decrypt_symmetric(
                                            t.cipher_kind,
                                            &ct,
                                            &k,
                                            &iv,
                                            t.cipher_fmt,
                                        ) {
                                            Ok(pt) => {
                                                t.output = pt;
                                                t.inline_err = None;
                                            }
                                            Err(e) => t.inline_err = Some(e.to_string()),
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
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
                                                    Input::new(&self.cipher_key)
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
                                    .child(section_label(format!("IV / Nonce（{ivlen}B）"), &p))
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
                                    format!("生成 {klen}B Key 与 {ivlen}B IV (Hex)"),
                                )
                                .on_click(cx.listener(|t, _, w, cx| {
                                    let rk = random_hex(cipher_key_len(t.cipher_kind));
                                    let riv = random_hex(cipher_iv_len(t.cipher_kind));
                                    t.cipher_key.update(cx, |s, cx| s.set_value(rk, w, cx));
                                    t.cipher_iv.update(cx, |s, cx| s.set_value(riv, w, cx));
                                    t.inline_err = None;
                                    t.show_toast(ToastKind::Info, "已生成随机 Key 与 IV", cx);
                                })),
                            ),
                    )
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, &p))
                    })
                    .child(self.render_input_card("明文 / 密文", p, cx))
                    .child(self.render_output_card("输出结果", out_cp, p, cx)),
            )
    }

    #[inline(never)]
    fn render_jwt_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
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

impl Render for CryptoView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = match self.tab {
            0 => self.render_encoding_view(p, cx),
            1 => self.render_hash_view(p, cx),
            2 => self.render_cipher_view(p, cx),
            _ => self.render_jwt_view(p, cx),
        };
        let _ = SPACE_1;

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .when(!self.embedded, |el| {
                el.child(
                    div()
                        .flex()
                        .justify_center()
                        .py(px(8.))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(
                            TabBar::new("crypto-det-tabs")
                                .segmented()
                                .small()
                                .selected_index(self.tab)
                                .on_click(cx.listener(|this, idx: &usize, _, cx| {
                                    this.tab = *idx;
                                    this.inline_err = None;
                                    this.recompute_auto(cx);
                                }))
                                .child(Tab::new().label("编解码"))
                                .child(Tab::new().label("哈希校验"))
                                .child(Tab::new().label("对称加密"))
                                .child(Tab::new().label("JWT 解析")),
                        ),
                )
            })
            .child(div().flex_1().min_h_0().child(body))
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 62.0, &p))
            })
    }
}
