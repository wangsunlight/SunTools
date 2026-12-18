mod cipher;
mod encoding;
mod hash;
mod jwt;

mod hash_state;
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
use hash_state::HashState;
use std::time::Duration;
use suntools_tools::crypto_tool::{
    BinaryFormat, CipherKind, EncodingKind, JwtDecoded, cipher_iv_len, cipher_key_len, decode_jwt,
    decode_text, decrypt_symmetric, encode_text, encrypt_with_fresh_iv, hash_all_bytes,
    hash_all_file, random_hex,
};

pub struct CryptoView {
    embedded: bool,
    tab: usize, // 0=Encoding, 1=Hash, 2=Cipher, 3=JWT
    input: Entity<TextareaState>,
    output: String,
    inline_err: Option<String>,
    enc_kind: EncodingKind,
    hash: HashState,
    hash_task: Option<Task<()>>,
    expected_hash: Entity<InputState>,
    cipher_kind: CipherKind,
    cipher_fmt: BinaryFormat,
    cipher_key: Entity<InputState>,
    cipher_iv: Entity<InputState>,
    overwrite_key_until: Option<std::time::Instant>,
    jwt_decoded: Option<Result<JwtDecoded, String>>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl CryptoView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
            || self.cipher_key.read(cx).is_composing()
            || self.cipher_iv.read(cx).is_composing()
            || self.expected_hash.read(cx).is_composing()
    }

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
                .placeholder("请输入或随机生成密钥")
                .masked(true)
        });
        let cipher_iv = cx.new(|cx| InputState::new(window, cx).placeholder("仅解密旧密文时填写"));

        let sub_in = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.inline_err = None;
                this.output.clear();
                this.recompute_auto(cx);
            }
        });
        let sub_exp = cx.subscribe_in(&expected_hash, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });

        let mut subscriptions = vec![sub_in, sub_exp];
        for field in [&cipher_key, &cipher_iv] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.inline_err = None;
                        this.output.clear();
                        this.overwrite_key_until = None;
                        cx.notify();
                    }
                },
            ));
        }
        let mut view = Self {
            embedded,
            tab: initial_tab.min(3),
            input,
            output: String::new(),
            inline_err: None,
            enc_kind: initial_enc.unwrap_or(EncodingKind::Base64),
            hash: HashState::default(),
            hash_task: None,
            expected_hash,
            cipher_kind: CipherKind::Aes128Gcm,
            cipher_fmt: BinaryFormat::Base64,
            cipher_key,
            cipher_iv,
            overwrite_key_until: None,
            jwt_decoded: None,
            toast: ToastState::default(),
            _subs: subscriptions,
        };
        view.recompute_auto(cx);
        view.focus_input(window, cx);
        view
    }

    fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == 1 && self.hash.path().is_some() {
            self.expected_hash.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let (tab, enc) = (self.tab, self.enc_kind);
        let input = self.input.read(cx).value().to_string();
        let output = self.output.clone();
        let error = self.inline_err.clone();
        let hash = self.hash.clone();
        let expected = self.expected_hash.read(cx).value().to_string();
        let (cipher, fmt) = (self.cipher_kind, self.cipher_fmt);
        let key = self.cipher_key.read(cx).value().to_string();
        let iv = self.cipher_iv.read(cx).value().to_string();
        Box::new(move |window, cx| {
            cx.new(|cx| {
                let mut view = Self::new(tab, Some(input), Some(enc), false, window, cx);
                view.output = output;
                view.inline_err = error;
                view.cipher_kind = cipher;
                view.cipher_fmt = fmt;
                view.cipher_key
                    .update(cx, |s, cx| s.set_value(key, window, cx));
                view.cipher_iv
                    .update(cx, |s, cx| s.set_value(iv, window, cx));
                view.expected_hash
                    .update(cx, |s, cx| s.set_value(expected, window, cx));
                if let Some(path) = hash.path() {
                    if hash.pending {
                        view.hash_file(path.to_owned(), cx);
                    } else {
                        view.hash = hash;
                    }
                }
                view.focus_input(window, cx);
                view
            })
            .into()
        })
    }

    pub fn activate_tab(
        &mut self,
        tab: usize,
        initial: Option<String>,
        initial_enc: Option<EncodingKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab != tab
            || initial.is_some()
            || initial_enc.is_some_and(|enc| enc != self.enc_kind)
        {
            self.output.clear();
        }
        self.tab = tab.min(3);
        self.inline_err = None;
        if let Some(enc) = initial_enc {
            self.enc_kind = enc;
        }
        if let Some(txt) = initial
            && !txt.is_empty()
        {
            self.hash_task = None;
            self.hash.reset();
            self.input.update(cx, |s, cx| s.set_value(txt, window, cx));
        }
        self.recompute_auto(cx);
        self.focus_input(window, cx);
    }

    fn paste_into_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match read_text_from_clipboard() {
            Ok(txt) if !txt.is_empty() => {
                self.hash_task = None;
                self.hash.reset();
                self.inline_err = None;
                self.output.clear();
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
        if self.tab == 1 && self.hash.path().is_none() {
            self.hash_task = None;
            self.hash.reset();
            let raw = self.input.read(cx).value().to_string();
            if raw.len() > 32 * 1024 {
                self.hash.pending = true;
                self.hash_task = Some(crate::views::background(
                    cx,
                    true,
                    move || hash_all_bytes(raw.as_bytes()),
                    |t, digests, cx| {
                        if t.hash.path().is_none() {
                            t.hash.pending = false;
                            t.hash.digests = digests;
                            cx.notify();
                        }
                    },
                ));
            } else if !raw.is_empty() {
                self.hash.digests = hash_all_bytes(raw.as_bytes());
            }
        } else if self.tab == 3 {
            let raw = self.input.read(cx).value().to_string();
            if raw.trim().is_empty() {
                self.jwt_decoded = None;
            } else {
                self.jwt_decoded = Some(decode_jwt(&raw).map_err(|e| e.to_string()));
            }
        }
        cx.notify();
    }

    fn transform(&mut self, reverse: bool, cx: &mut Context<Self>) {
        let input = self.input.read(cx).value();
        let result = match self.tab {
            0 if reverse => decode_text(self.enc_kind, &input),
            0 => Ok(encode_text(self.enc_kind, &input)),
            2 => {
                let key = self.cipher_key.read(cx).value();
                if reverse {
                    let iv = self.cipher_iv.read(cx).value();
                    decrypt_symmetric(self.cipher_kind, &input, &key, &iv, self.cipher_fmt)
                } else {
                    encrypt_with_fresh_iv(self.cipher_kind, &input, &key, self.cipher_fmt)
                }
            }
            _ => return,
        };
        self.output.clear();
        self.inline_err = None;
        match result {
            Ok(output) => self.output = output,
            Err(error) => self.inline_err = Some(error.to_string()),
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

    fn copy_with_toast(&mut self, label: &str, value: &str, cx: &mut Context<Self>) {
        if value.is_empty() {
            return;
        }
        match copy_text_to_clipboard(value) {
            Ok(()) => self.show_toast(ToastKind::Success, format!("已复制 {label}"), cx),
            Err(_) => self.show_toast(ToastKind::Error, "复制失败，请重试", cx),
        }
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
            .capture_action(
                cx.listener(|t, action: &gpui_kit::base::input::Enter, _, cx| {
                    if action.secondary && matches!(t.tab, 0 | 2) && !t.is_composing(cx) {
                        t.transform(action.shift, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_key_down(cx.listener(|t, ev: &KeyDownEvent, w, cx| {
                if !ev.keystroke.modifiers.secondary(cx) || t.is_composing(cx) {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if matches!(t.tab, 0 | 2) && key == "enter" {
                    t.transform(ev.keystroke.modifiers.shift, cx);
                } else if t.tab == 1 && key.eq_ignore_ascii_case("o") {
                    t.pick_and_hash_file(w, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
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
                                .on_click(cx.listener(|this, idx: &usize, w, cx| {
                                    this.activate_tab(*idx, None, None, w, cx);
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

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    #[test]
    fn detach_keeps_key_and_cipher_output_in_memory() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(2, Some("input".into()), None, true, w, cx)
        });
        let build = cx.update(|w, cx| {
            view.update(cx, |t, cx| {
                assert!(t.cipher_key.read(cx).value().is_empty());
                t.cipher_key
                    .update(cx, |s, cx| s.set_value("example", w, cx));
                t.cipher_kind = super::CipherKind::Aes256Gcm;
                t.output = "result".into();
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
                .downcast::<super::CryptoView>()
                .ok()
                .unwrap();
            let t = entity.read(cx);
            assert_eq!(t.cipher_kind, super::CipherKind::Aes256Gcm);
            assert_eq!(t.cipher_key.read(cx).value().to_string(), "example");
            assert_eq!(t.output, "result");
        });
    }

    #[test]
    fn encoding_shortcut_and_stale_output() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(0, Some("abc".into()), None, true, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).output, "YWJj"));
        cx.simulate_input("d");
        cx.update(|_, cx| assert!(view.read(cx).output.is_empty()));
    }

    #[test]
    fn reverse_shortcut_decodes_current_input() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(0, Some("YWJj".into()), None, true, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-shift-enter"
        } else {
            "ctrl-shift-enter"
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).output, "abc"));
    }
}
