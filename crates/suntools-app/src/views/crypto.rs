use crate::state::copy_text_to_clipboard;
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, FONT_MONO, Palette, RADIUS_ITEM, SPACE_1, SPACE_2,
    SPACE_3, SPACE_4, TEXT_SM, TEXT_XS, ToastKind, ToastState, inline_error, render_toast_overlay,
    section_label, status_badge, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::crypto_tool::{
    BinaryFormat, CipherKind, EncodingKind, HashKind, JwtDecoded, cipher_iv_len, cipher_key_len,
    decode_jwt, decode_text, decrypt_symmetric, encode_text, encrypt_symmetric, hash_all_bytes,
    hash_all_file, hash_bytes, random_hex,
};

pub struct CryptoView {
    tab: usize, // 0=Encoding, 1=Hash, 2=Cipher, 3=JWT
    input: Entity<TextareaState>,
    output: String,
    inline_err: Option<String>,
    // Encoding
    enc_kind: EncodingKind,
    // Hash
    digests: Vec<(&'static str, String)>,
    hmac_key: Entity<InputState>,
    hmac_output: String,
    expected_hash: Entity<InputState>,
    file_hash_name: Option<String>,
    file_hashing: bool,
    // Cipher
    cipher_kind: CipherKind,
    cipher_fmt: BinaryFormat,
    cipher_key: Entity<InputState>,
    cipher_iv: Entity<InputState>,
    // JWT
    jwt_decoded: Option<Result<JwtDecoded, String>>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl CryptoView {
    pub fn new(
        initial_tab: usize,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let init_text = initial.unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入或粘贴待处理文本")
                .default_value(init_text.clone())
        });
        let hmac_key = cx.new(|cx| InputState::new(window, cx).placeholder("HMAC-SHA256 密钥"));
        let expected_hash =
            cx.new(|cx| InputState::new(window, cx).placeholder("粘贴期望哈希值以自动高亮比对"));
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
        let sub_hmac = cx.subscribe_in(&hmac_key, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) && this.tab == 1 {
                this.recompute_auto(cx);
            }
        });
        let sub_exp = cx.subscribe_in(&expected_hash, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });

        let mut view = Self {
            tab: initial_tab.min(3),
            input,
            output: String::new(),
            inline_err: None,
            enc_kind: EncodingKind::Base64,
            digests: Vec::new(),
            hmac_key,
            hmac_output: String::new(),
            expected_hash,
            file_hash_name: None,
            file_hashing: false,
            cipher_kind: CipherKind::Aes128Gcm,
            cipher_fmt: BinaryFormat::Base64,
            cipher_key,
            cipher_iv,
            jwt_decoded: None,
            toast: ToastState::default(),
            _subs: vec![sub_in, sub_hmac, sub_exp],
        };
        view.recompute_auto(cx);
        view
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(3000)).await;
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
                self.hmac_output.clear();
            } else {
                self.digests = hash_all_bytes(raw.as_bytes());
                let key = self.hmac_key.read(cx).value().to_string();
                if key.is_empty() {
                    self.hmac_output.clear();
                } else {
                    self.hmac_output =
                        hash_bytes(HashKind::HmacSha256, raw.as_bytes(), &key).unwrap_or_default();
                }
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

    fn pick_and_hash_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async { rfd::FileDialog::new().pick_file() })
                .await;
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
                        this.hmac_output.clear();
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

    fn algo_chip(id: &'static str, label: &'static str, active: bool) -> Button {
        let b = Button::new(id).xsmall();
        if active {
            b.primary().label(label)
        } else {
            b.outline().label(label)
        }
    }
}

impl Render for CryptoView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let expected = self
            .expected_hash
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let enc_idx = match self.enc_kind {
            EncodingKind::Base64 => 0,
            EncodingKind::Url => 1,
            EncodingKind::Unicode => 2,
            EncodingKind::Html => 3,
            EncodingKind::Hex => 4,
        };
        let fmt_idx = match self.cipher_fmt {
            BinaryFormat::Base64 => 0,
            BinaryFormat::Hex => 1,
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.canvas)
            // Underline TabBar for page switching (Tip 020)
            .child(
                div()
                    .px(px(SPACE_3))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface)
                    .child(
                        TabBar::new("crypto-tabs")
                            .underline()
                            .small()
                            .selected_index(self.tab)
                            .on_click(cx.listener(|this, idx: &usize, _, cx| {
                                this.tab = *idx;
                                this.inline_err = None;
                                this.recompute_auto(cx);
                            }))
                            .child(Tab::new().label("编解码"))
                            .child(Tab::new().label("哈希与文件校验"))
                            .child(Tab::new().label("对称加密"))
                            .child(Tab::new().label("JWT")),
                    ),
            )
            // Body per tab
            .child(match self.tab {
                // 0: Encoding
                0 => {
                    let out_cp = self.output.clone();
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(SPACE_3))
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_2))
                                .child(
                                    TabBar::new("enc-seg")
                                        .segmented()
                                        .xsmall()
                                        .selected_index(enc_idx)
                                        .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                            t.enc_kind = match *idx {
                                                1 => EncodingKind::Url,
                                                2 => EncodingKind::Unicode,
                                                3 => EncodingKind::Html,
                                                4 => EncodingKind::Hex,
                                                _ => EncodingKind::Base64,
                                            };
                                            t.inline_err = None;
                                            cx.notify();
                                        }))
                                        .child(Tab::new().label("Base64"))
                                        .child(Tab::new().label("URL"))
                                        .child(Tab::new().label("Unicode"))
                                        .child(Tab::new().label("HTML"))
                                        .child(Tab::new().label("Hex")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_1))
                                        .child(
                                            Button::new("do-enc")
                                                .small()
                                                .primary()
                                                .label("编码")
                                                .on_click(cx.listener(|t, _, _, cx| {
                                                    let raw = t.input.read(cx).value().to_string();
                                                    t.output = encode_text(t.enc_kind, &raw);
                                                    t.inline_err = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("do-dec")
                                                .small()
                                                .outline()
                                                .label("解码")
                                                .on_click(cx.listener(|t, _, _, cx| {
                                                    let raw = t.input.read(cx).value().to_string();
                                                    match decode_text(t.enc_kind, &raw) {
                                                        Ok(v) => {
                                                            t.output = v;
                                                            t.inline_err = None;
                                                        }
                                                        Err(e) => t.inline_err = Some(e.to_string()),
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("swap-enc")
                                                .small()
                                                .ghost()
                                                .icon(LucideIcon::ArrowUpDown)
                                                .tooltip("互换输入与输出")
                                                .on_click(cx.listener(|t, _, w, cx| {
                                                    t.swap_io(w, cx);
                                                })),
                                        ),
                                ),
                        )
                        .when_some(self.inline_err.clone(), |el, e| el.child(inline_error(e, &p)))
                        .child(div().flex_1().min_h(px(120.)).child(Textarea::new(&self.input)))
                        .child(self.render_output_box("输出结果", out_cp, &p, cx))
                }
                // 1: All-at-once Hash & File Checksum
                1 => {
                    let mut rows = self.digests.clone();
                    if !self.hmac_output.is_empty() {
                        rows.push(("HMAC-SHA256", self.hmac_output.clone()));
                    }
                    let has_expected = !expected.is_empty();
                    let any_match =
                        has_expected && rows.iter().any(|(_, v)| v.eq_ignore_ascii_case(&expected));

                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(SPACE_3))
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(
                                    Button::new("pick-file")
                                        .small()
                                        .outline()
                                        .icon(LucideIcon::FileSearch)
                                        .label("选择文件校验")
                                        .on_click(cx.listener(|t, _, _, cx| {
                                            t.pick_and_hash_file(cx);
                                        })),
                                )
                                .when_some(self.file_hash_name.clone(), |el, name| {
                                    el.child(status_badge(
                                        format!("文件：{name}"),
                                        p.text_secondary,
                                        p.surface_active,
                                    ))
                                    .child(
                                        Button::new("clr-file")
                                            .xsmall()
                                            .ghost()
                                            .label("切回文本")
                                            .on_click(cx.listener(|t, _, _, cx| {
                                                t.file_hash_name = None;
                                                t.recompute_auto(cx);
                                            })),
                                    )
                                })
                                .when(self.file_hash_name.is_none(), |el| {
                                    el.child(div().w(px(200.)).child(Input::new(&self.hmac_key).small()))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.expected_hash).small().cleanable(true)),
                                )
                                .when(has_expected && !rows.is_empty(), |el| {
                                    el.child(if any_match {
                                        status_badge("已匹配", p.success, p.success_soft)
                                    } else {
                                        status_badge("未匹配", p.danger, p.danger_soft)
                                    })
                                }),
                        )
                        .when_some(self.inline_err.clone(), |el, e| el.child(inline_error(e, &p)))
                        .when(self.file_hash_name.is_none(), |el| {
                            el.child(div().h(px(88.)).child(Textarea::new(&self.input)))
                        })
                        .child(
                            div()
                                .id("hash-rows-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .rounded(px(RADIUS_ITEM))
                                .border_1()
                                .border_color(p.border)
                                .bg(p.surface)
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
                                        .description("单次计算 MD5、SHA-1、SHA-256、SHA-512、SM3 与 CRC32。")
                                        .action(
                                            Button::new("empty-pick")
                                                .small()
                                                .outline()
                                                .label("选择文件")
                                                .on_click(cx.listener(|t, _, _, cx| {
                                                    t.pick_and_hash_file(cx);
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
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(SPACE_3))
                                                .px(px(SPACE_3))
                                                .py(px(10.))
                                                .when(i > 0, |d| {
                                                    d.border_t_1().border_color(p.border_subtle)
                                                })
                                                .when(matched, |d| d.bg(p.success_soft))
                                                .child(
                                                    div()
                                                        .w(px(104.))
                                                        .flex_shrink_0()
                                                        .text_size(px(TEXT_SM))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if matched {
                                                            p.success
                                                        } else {
                                                            p.text_secondary
                                                        })
                                                        .child(algo),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .font_family(FONT_MONO)
                                                        .text_size(px(TEXT_SM))
                                                        .text_color(p.text)
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .child(digest),
                                                )
                                                .child(
                                                    Button::new(("cp-h", i))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(LucideIcon::Copy)
                                                        .tooltip(format!("复制 {algo}"))
                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                            t.copy_with_toast(algo, &d_cp, cx);
                                                        })),
                                                )
                                        }),
                                    ))
                                }),
                        )
                }
                // 2: Symmetric Cipher
                2 => {
                    let out_cp = self.output.clone();
                    let klen = cipher_key_len(self.cipher_kind);
                    let ivlen = cipher_iv_len(self.cipher_kind);
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .p(px(SPACE_3))
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .gap(px(SPACE_2))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(SPACE_1))
                                        .flex_wrap()
                                        .child(Self::algo_chip("c-a128g", "AES-128-GCM", self.cipher_kind == CipherKind::Aes128Gcm).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::Aes128Gcm; cx.notify(); })))
                                        .child(Self::algo_chip("c-a256g", "AES-256-GCM", self.cipher_kind == CipherKind::Aes256Gcm).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::Aes256Gcm; cx.notify(); })))
                                        .child(Self::algo_chip("c-a128c", "AES-128-CBC", self.cipher_kind == CipherKind::Aes128Cbc).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::Aes128Cbc; cx.notify(); })))
                                        .child(Self::algo_chip("c-a256c", "AES-256-CBC", self.cipher_kind == CipherKind::Aes256Cbc).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::Aes256Cbc; cx.notify(); })))
                                        .child(Self::algo_chip("c-cha", "ChaCha20", self.cipher_kind == CipherKind::ChaCha20Poly1305).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::ChaCha20Poly1305; cx.notify(); })))
                                        .child(Self::algo_chip("c-sm4", "SM4-CBC", self.cipher_kind == CipherKind::Sm4Cbc).on_click(cx.listener(|t, _, _, cx| { t.cipher_kind = CipherKind::Sm4Cbc; cx.notify(); }))),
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
                                .gap(px(SPACE_2))
                                .child(
                                    div()
                                        .flex_1()
                                        .child(Input::new(&self.cipher_key).small()),
                                )
                                .child(
                                    div()
                                        .w(px(220.))
                                        .child(Input::new(&self.cipher_iv).small()),
                                )
                                .child(
                                    Button::new("gen-key")
                                        .small()
                                        .ghost()
                                        .icon(LucideIcon::Dices)
                                        .tooltip(format!(
                                            "随机生成 {klen}B Key 与 {ivlen}B IV (Hex)"
                                        ))
                                        .on_click(cx.listener(|t, _, w, cx| {
                                            let rk = random_hex(cipher_key_len(t.cipher_kind));
                                            let riv = random_hex(cipher_iv_len(t.cipher_kind));
                                            t.cipher_key.update(cx, |s, cx| s.set_value(rk, w, cx));
                                            t.cipher_iv.update(cx, |s, cx| s.set_value(riv, w, cx));
                                            t.inline_err = None;
                                            t.show_toast(
                                                ToastKind::Info,
                                                "已生成随机 Key 与 IV",
                                                cx,
                                            );
                                        })),
                                )
                                .child(Button::new("do-c-enc").small().primary().label("加密").on_click(cx.listener(|t, _, _, cx| {
                                    let pt = t.input.read(cx).value().to_string();
                                    let k = t.cipher_key.read(cx).value().to_string();
                                    let iv = t.cipher_iv.read(cx).value().to_string();
                                    match encrypt_symmetric(t.cipher_kind, &pt, &k, &iv, t.cipher_fmt) {
                                        Ok(ct) => { t.output = ct; t.inline_err = None; }
                                        Err(e) => t.inline_err = Some(e.to_string()),
                                    }
                                    cx.notify();
                                })))
                                .child(Button::new("do-c-dec").small().outline().label("解密").on_click(cx.listener(|t, _, _, cx| {
                                    let ct = t.input.read(cx).value().to_string();
                                    let k = t.cipher_key.read(cx).value().to_string();
                                    let iv = t.cipher_iv.read(cx).value().to_string();
                                    match decrypt_symmetric(t.cipher_kind, &ct, &k, &iv, t.cipher_fmt) {
                                        Ok(pt) => { t.output = pt; t.inline_err = None; }
                                        Err(e) => t.inline_err = Some(e.to_string()),
                                    }
                                    cx.notify();
                                })))
                                .child(
                                    Button::new("swap-c")
                                        .small()
                                        .ghost()
                                        .icon(LucideIcon::ArrowUpDown)
                                        .tooltip("互换输入与输出")
                                        .on_click(cx.listener(|t, _, w, cx| t.swap_io(w, cx))),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted)
                                .child(format!(
                                    "Key：{klen} 字节 · IV / Nonce：{ivlen} 字节（支持纯文本或 Hex）"
                                )),
                        )
                        .when_some(self.inline_err.clone(), |el, e| el.child(inline_error(e, &p)))
                        .child(div().flex_1().min_h(px(100.)).child(Textarea::new(&self.input)))
                        .child(self.render_output_box("输出结果", out_cp, &p, cx))
                }
                // 3: JWT
                _ => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_3))
                    .gap(px(SPACE_3))
                    .child(div().h(px(88.)).child(Textarea::new(&self.input)))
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
                                .description("在上方粘贴 header.payload.signature，将离线解析内容与过期时间。")
                                .render(&p),
                                Some(Err(err)) => div().child(inline_error(err, &p)),
                                Some(Ok(j)) => {
                                    let h_cp = j.header_pretty.clone();
                                    let p_cp = j.payload_pretty.clone();
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_3))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_2))
                                                .when_some(j.is_expired, |el, exp| {
                                                    el.child(if exp {
                                                        status_badge("已过期", p.danger, p.danger_soft)
                                                    } else {
                                                        status_badge(
                                                            "有效期内",
                                                            p.success,
                                                            p.success_soft,
                                                        )
                                                    })
                                                })
                                                .when_some(j.expires_at, |el, e| {
                                                    el.child(
                                                        div()
                                                            .text_size(px(TEXT_XS))
                                                            .text_color(p.text_muted)
                                                            .child(format!("过期：{e}")),
                                                    )
                                                })
                                                .when_some(j.issued_at, |el, iat| {
                                                    el.child(
                                                        div()
                                                            .text_size(px(TEXT_XS))
                                                            .text_color(p.text_muted)
                                                            .child(format!("签发：{iat}")),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(SPACE_3))
                                                .child(
                                                    surface_card(&p)
                                                        .w(px(260.))
                                                        .gap(px(SPACE_2))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(section_label("HEADER", &p))
                                                                .child(
                                                                    Button::new("cp-jh")
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .icon(LucideIcon::Copy)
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
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(TEXT_SM))
                                                                .child(j.header_pretty),
                                                        ),
                                                )
                                                .child(
                                                    surface_card(&p)
                                                        .flex_1()
                                                        .min_w_0()
                                                        .gap(px(SPACE_2))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(section_label("PAYLOAD", &p))
                                                                .child(
                                                                    Button::new("cp-jp")
                                                                        .ghost()
                                                                        .xsmall()
                                                                        .icon(LucideIcon::Copy)
                                                                        .on_click(cx.listener(
                                                                            move |t, _, _, cx| {
                                                                                t.copy_with_toast(
                                                                                    "Payload", &p_cp,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        )),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_family(FONT_MONO)
                                                                .text_size(px(TEXT_SM))
                                                                .child(j.payload_pretty),
                                                        ),
                                                ),
                                        )
                                }
                            }),
                    ),
            })
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 48.0, &p))
            })
    }
}

impl CryptoView {
    fn render_output_box(
        &self,
        label: &'static str,
        value: String,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_empty = value.is_empty();
        let val_cp = value.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(100.))
            .rounded(px(RADIUS_ITEM))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(32.))
                    .px(px(SPACE_3))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(section_label(label, p))
                    .child(
                        Button::new("cp-out")
                            .ghost()
                            .xsmall()
                            .icon(LucideIcon::Copy)
                            .label("复制")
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
                    .p(px(SPACE_3))
                    .font_family(FONT_MONO)
                    .text_size(px(TEXT_SM + 0.5))
                    .text_color(if is_empty { p.text_muted } else { p.text })
                    .child(if is_empty {
                        "等待执行".to_string()
                    } else {
                        value
                    }),
            )
    }
}

// Keep SPACE_4 used cleanly if needed.
const _: f32 = SPACE_4;
