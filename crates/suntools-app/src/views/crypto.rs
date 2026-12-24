mod cipher;
mod encoding;
mod hash;
mod jwt;
mod tabs;

pub(crate) use tabs::CryptoTabs;

mod hash_state;
use crate::state::{
    copy_text_to_clipboard, read_text_from_clipboard, run_embedded_dialog, spawn_shell_action,
};
use crate::ui::{
    EmptyState, EmptyStateSize, INPUT_H, Palette, RADIUS_PANEL, SPACE_2, SPACE_3, SPACE_4, SPACE_5,
    TEXT_2XS, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState, apple_filled_btn, apple_ghost_btn,
    apple_icon_btn, apple_input, apple_pill_chip, apple_primary_btn, apple_tool_header, font_mono,
    inline_error, readonly_output, render_toast_overlay, section_label, status_badge, surface_card,
    with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::theme::Theme;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use hash_state::HashState;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use suntools_tools::crypto_tool::{
    BinaryFormat, CipherKind, EncodingKind, JwtDecoded, KeyEncoding, cipher_key_len, decode_jwt,
    decode_text, decrypt_symmetric, encode_text, encrypt_with_fresh_iv, hash_all_bytes,
    hash_all_file, random_hex, validate_key, wipe_string,
};

pub struct CryptoView {
    embedded: bool,
    tab: usize, // 0=Encoding, 1=Hash, 2=Cipher, 3=JWT
    input: Entity<TextareaState>,
    output: String,
    output_field: Option<Entity<TextareaState>>,
    inline_err: Option<String>,
    enc_kind: EncodingKind,
    hash: HashState,
    hash_task: Option<Task<()>>,
    hash_cancel: Option<Arc<AtomicBool>>,
    transform_task: Option<Task<()>>,
    transforming: bool,
    transform_reverse: bool,
    picking_file: bool,
    expected_hash: Entity<InputState>,
    cipher_kind: CipherKind,
    cipher_fmt: BinaryFormat,
    cipher_key_enc: KeyEncoding,
    cipher_key: Entity<InputState>,
    overwrite_key_until: Option<std::time::Instant>,
    jwt_decoded: Option<Result<jwt::JwtOutput, String>>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl Drop for CryptoView {
    fn drop(&mut self) {
        if let Some(flag) = self.hash_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        wipe_string(&mut self.output);
    }
}

impl CryptoView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
            || self.cipher_key.read(cx).is_composing()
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
        Self::new_with_fields(
            initial_tab,
            initial.unwrap_or_default(),
            initial_enc,
            embedded,
            String::new(),
            String::new(),
            true,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_fields(
        initial_tab: usize,
        init_text: String,
        initial_enc: Option<EncodingKind>,
        embedded: bool,
        init_key: String,
        init_expected: String,
        auto_recompute: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入或粘贴待处理文本…")
                .default_value(init_text)
        });
        let expected_hash = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("粘贴期望哈希值自动比对…")
                .default_value(init_expected)
        });
        let cipher_key = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("请输入或随机生成密钥")
                .masked(true)
                .default_value(init_key)
        });
        let sub_in = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                this.cancel_transform_task();
                this.inline_err = None;
                this.clear_output();
                this.recompute_auto(window, cx);
            }
        });
        let sub_exp = cx.subscribe_in(&expected_hash, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });

        let mut subscriptions = vec![sub_in, sub_exp];
        if initial_tab == 3 {
            subscriptions.push(cx.observe_global::<Theme>(|view, cx| {
                if let Some(Ok(output)) = &view.jwt_decoded {
                    output.highlight_json(cx);
                }
            }));
        }
        subscriptions.push(cx.subscribe_in(
            &cipher_key,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.cancel_transform_task();
                    this.inline_err = None;
                    this.clear_output();
                    this.overwrite_key_until = None;
                    cx.notify();
                }
            },
        ));
        let mut view = Self {
            embedded,
            tab: initial_tab.min(3),
            input,
            output: String::new(),
            output_field: None,
            inline_err: None,
            enc_kind: initial_enc.unwrap_or(EncodingKind::Base64),
            hash: HashState::default(),
            hash_task: None,
            hash_cancel: None,
            transform_task: None,
            transforming: false,
            transform_reverse: false,
            picking_file: false,
            expected_hash,
            cipher_kind: CipherKind::Aes128Gcm,
            cipher_fmt: BinaryFormat::Base64,
            cipher_key_enc: KeyEncoding::Hex,
            cipher_key,
            overwrite_key_until: None,
            jwt_decoded: None,
            toast: ToastState::default(),
            _subs: subscriptions,
        };
        if auto_recompute {
            view.recompute_auto(window, cx);
        }
        view.focus_input(window, cx);
        view
    }

    pub(crate) fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == 1 && self.hash.path().is_some() {
            self.expected_hash.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn set_output(&mut self, value: String) {
        self.output_field = None;
        wipe_string(&mut self.output);
        self.output = value;
    }

    fn clear_output(&mut self) {
        // Typing into an input with no result should not recreate its empty output editor.
        if !self.output.is_empty() {
            self.set_output(String::new());
        }
    }

    pub(super) fn cancel_hash_task(&mut self) {
        if let Some(flag) = self.hash_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.hash_task = None;
    }

    pub(super) fn cancel_transform_task(&mut self) {
        self.transform_task = None;
        self.transforming = false;
        self.transform_reverse = false;
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let (tab, enc) = (self.tab, self.enc_kind);
        let input = self.input.read(cx).value().to_string();
        let output = self.output.clone();
        let error = self.inline_err.clone();
        let hash = self.hash.clone();
        let expected = self.expected_hash.read(cx).value().to_string();
        let (cipher, fmt, key_enc) = (self.cipher_kind, self.cipher_fmt, self.cipher_key_enc);
        let key = self.cipher_key.read(cx).value().to_string();
        Box::new(move |window, cx| {
            let page = cx.new(|cx| {
                // Populate inputs via `default_value` before subscribing so no queued
                // `InputEvent::Change` can clear the detached output or error.
                // Skip `recompute_auto` here so file-hash detach never wastes work hashing stale text.
                let mut view = Self::new_with_fields(
                    tab,
                    input,
                    Some(enc),
                    false,
                    key,
                    expected,
                    false,
                    window,
                    cx,
                );
                view.cipher_kind = cipher;
                view.cipher_fmt = fmt;
                view.cipher_key_enc = key_enc;
                view.set_output(output);
                view.inline_err = error;
                if tab == 1 {
                    view.cancel_hash_task();
                    if let Some(path) = hash.path() {
                        if hash.pending {
                            view.hash_file(path.to_owned(), cx);
                        } else {
                            view.hash = hash;
                        }
                    } else if hash.pending {
                        view.recompute_auto(window, cx);
                    } else {
                        view.hash = hash;
                    }
                } else if tab == 3 {
                    view.recompute_auto(window, cx);
                }
                view.focus_input(window, cx);
                view
            });
            CryptoTabs::wrap(page, cx)
        })
    }

    fn activate(
        &mut self,
        initial: Option<String>,
        initial_enc: Option<EncodingKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if initial.is_some() || initial_enc.is_some_and(|enc| enc != self.enc_kind) {
            self.clear_output();
            self.inline_err = None;
        }
        if let Some(enc) = initial_enc {
            self.enc_kind = enc;
        }
        if let Some(txt) = initial
            && !txt.is_empty()
        {
            self.cancel_hash_task();
            self.hash.reset();
            self.input.update(cx, |s, cx| s.set_value(txt, window, cx));
            self.recompute_auto(window, cx);
        } else if self.tab == 3 {
            self.recompute_auto(window, cx);
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    fn paste_into_input(window: &mut Window, cx: &mut Context<Self>) {
        let pending = spawn_shell_action(read_text_from_clipboard);
        cx.spawn_in(window, async move |this, cx| {
            let res = pending.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(txt) if !txt.is_empty() => {
                    this.cancel_hash_task();
                    this.cancel_transform_task();
                    this.hash.reset();
                    this.inline_err = None;
                    this.clear_output();
                    this.input.update(cx, |s, cx| s.set_value(txt, window, cx));
                    if this.tab == 1 || this.tab == 3 {
                        this.recompute_auto(window, cx);
                    } else {
                        cx.notify();
                    }
                }
                _ => this.show_toast(ToastKind::Info, "剪贴板中没有文本", cx),
            });
        })
        .detach();
    }

    fn clear_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.clear_output();
        self.inline_err = None;
        if self.tab == 1 || self.tab == 3 {
            self.recompute_auto(window, cx);
        } else {
            cx.notify();
        }
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn recompute_auto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab == 1 && self.hash.path().is_none() {
            self.cancel_hash_task();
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
                self.jwt_decoded = Some(
                    decode_jwt(&raw)
                        .map(|decoded| jwt::JwtOutput::new(decoded, window, cx))
                        .map_err(|e| e.to_string()),
                );
            }
        }
        cx.notify();
    }

    fn transform(&mut self, reverse: bool, cx: &mut Context<Self>) {
        const ASYNC_CRYPTO_BYTES: usize = 32 * 1024;
        if !matches!(self.tab, 0 | 2) {
            return;
        }
        self.cancel_transform_task();
        let tab = self.tab;
        let enc_kind = self.enc_kind;
        let cipher_kind = self.cipher_kind;
        let cipher_key_enc = self.cipher_key_enc;
        let cipher_fmt = self.cipher_fmt;
        let input = self.input.read(cx).value().to_string();
        let key = if tab == 2 {
            self.cipher_key.read(cx).value().to_string()
        } else {
            String::new()
        };
        let run = move || match tab {
            0 if reverse => decode_text(enc_kind, &input),
            0 => Ok(encode_text(enc_kind, &input)),
            2 => {
                let mut key = key;
                let res = if reverse {
                    decrypt_symmetric(cipher_kind, &input, &key, cipher_key_enc, cipher_fmt)
                } else {
                    encrypt_with_fresh_iv(cipher_kind, &input, &key, cipher_key_enc, cipher_fmt)
                };
                wipe_string(&mut key);
                res
            }
            _ => unreachable!(),
        };
        if self.input.read(cx).value().len() > ASYNC_CRYPTO_BYTES {
            self.inline_err = None;
            self.transforming = true;
            self.transform_reverse = reverse;
            self.transform_task = Some(crate::views::background(
                cx,
                false,
                run,
                |this, result, cx| {
                    this.transform_task = None;
                    this.transforming = false;
                    this.transform_reverse = false;
                    this.apply_transform_result(result, cx);
                },
            ));
            cx.notify();
        } else {
            let result = run();
            self.apply_transform_result(result, cx);
        }
    }

    fn apply_transform_result(&mut self, result: anyhow::Result<String>, cx: &mut Context<Self>) {
        self.inline_err = None;
        match result {
            Ok(output) => self.set_output(output),
            Err(error) => {
                self.clear_output();
                self.inline_err = Some(error.to_string());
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
        self.set_output(prev_in);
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

    fn render_input_card(&self, title: &'static str, p: &Palette, cx: &mut Context<Self>) -> Div {
        let char_count = self.input.read(cx).value().chars().count();
        let input_empty = char_count == 0;
        surface_card(p)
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(section_label(title, p))
                            .when(!input_empty, |el| {
                                el.child(
                                    div()
                                        .font_family(font_mono())
                                        .text_size(px(TEXT_2XS))
                                        .text_color(p.text_placeholder)
                                        .child(format!("{char_count} 字符")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(
                                apple_ghost_btn("paste-in", "粘贴")
                                    .h(px(24.))
                                    .px(px(8.))
                                    .text_size(px(TEXT_XS))
                                    .on_click(cx.listener(|_, _, w, cx| {
                                        Self::paste_into_input(w, cx);
                                    })),
                            )
                            .child(
                                apple_ghost_btn("clr-in", "清空")
                                    .h(px(24.))
                                    .px(px(8.))
                                    .text_size(px(TEXT_XS))
                                    .disabled(input_empty)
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
        &mut self,
        title: &'static str,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let out_chars = self.output.chars().count();
        let output_empty = self.output.is_empty();
        // Keep the selection across redraws, but never reuse a previous result's editor history.
        let field = self.output_field.get_or_insert_with(|| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .placeholder("结果将显示在这里")
                    .default_value(self.output.as_str())
            })
        });
        surface_card(p)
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(section_label(title, p))
                            .when(!output_empty, |el| {
                                el.child(
                                    div()
                                        .font_family(font_mono())
                                        .text_size(px(TEXT_2XS))
                                        .text_color(p.text_placeholder)
                                        .whitespace_nowrap()
                                        .child(format!("{out_chars} 字符")),
                                )
                            }),
                    )
                    .child(
                        apple_ghost_btn("cp-out", "复制")
                            .h(px(24.))
                            .px(px(8.))
                            .text_size(px(TEXT_XS))
                            .disabled(output_empty)
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.copy_with_toast("结果", &t.output.clone(), cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("crypto-output")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .px(px(10.))
                    .py(px(6.))
                    .font_family(font_mono())
                    .text_size(px(TEXT_SM + 0.5))
                    .text_color(p.text)
                    .child(readonly_output(field, title).h_full())
                    .test_support(),
            )
    }
}

impl Render for CryptoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let body = match self.tab {
            0 => self.render_encoding_view(&p, window, cx),
            1 => self.render_hash_view(&p, window, cx),
            2 => self.render_cipher_view(&p, window, cx),
            _ => self.render_jwt_view(&p, window, cx),
        };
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
                let mods = ev.keystroke.modifiers;
                if !mods.secondary(cx) || t.is_composing(cx) {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if matches!(t.tab, 0 | 2) && key == "enter" {
                    t.transform(mods.shift, cx);
                } else if t.tab == 1 && !mods.shift && !mods.alt && key.eq_ignore_ascii_case("o") {
                    t.pick_and_hash_file(w, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }))
            .child(div().flex_1().min_h_0().child(body))
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 62.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, check_readonly_result, render};
    use gpui_kit::{px, size, test::TestWindowExt};

    #[test]
    fn transform_outputs_are_selectable_readonly_and_refresh_on_swap() {
        for tab in [0, 2] {
            let mut app = app();
            let input = "SunTools · 示例输入";
            let (view, cx) = render(&mut app, |w, cx| {
                let mut v = super::CryptoView::new(tab, Some(input.into()), None, true, w, cx);
                if tab == 0 {
                    v.transform(false, cx);
                } else {
                    v.set_output("sample output\n只读结果".into());
                }
                v
            });
            cx.simulate_resize(size(px(752.), px(590.)));
            let (bounds, expected) = cx.update(|w, cx| {
                w.render_frame(cx);
                (
                    w.find("crypto-output").bounds(),
                    view.read(cx).output.clone(),
                )
            });
            check_readonly_result(cx, bounds, &expected);
            cx.update(|w, cx| {
                view.update(cx, |v, cx| v.swap_io(w, cx));
                w.render_frame(cx);
                let v = view.read(cx);
                assert_eq!(v.input.read(cx).value().as_str(), expected);
                assert_eq!(
                    v.output_field.as_ref().unwrap().read(cx).value().as_str(),
                    input
                );
                v.input.clone().update(cx, |s, cx| s.focus(w, cx));
            });
            cx.simulate_input("!");
            cx.update(|w, cx| {
                w.render_frame(cx);
                let v = view.read(cx);
                assert!(v.input.read(cx).value().contains('!'));
                assert!(v.output_field.as_ref().unwrap().read(cx).value().is_empty());
            });
        }
    }

    #[test]
    fn each_hash_digest_supports_partial_and_full_copy_and_updates_with_input() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(1, Some("SunTools".into()), None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(740.)));
        let digests = cx.update(|_, cx| view.read(cx).hash.digests.clone());
        assert_eq!(digests.len(), 6);
        for (i, (_, digest)) in digests.iter().enumerate() {
            let bounds = cx.update(|w, cx| {
                w.render_frame(cx);
                w.find(("hash-output", i)).bounds()
            });
            check_readonly_result(cx, bounds, digest);
        }
        cx.update(|w, cx| {
            view.read(cx)
                .input
                .clone()
                .update(cx, |s, cx| s.focus(w, cx))
        });
        cx.simulate_input("!");
        let (bounds, updated) = cx.update(|w, cx| {
            w.render_frame(cx);
            (
                w.find(("hash-output", 0usize)).bounds(),
                view.read(cx).hash.digests[0].1.clone(),
            )
        });
        assert_ne!(digests[0].1, updated);
        check_readonly_result(cx, bounds, &updated);
    }

    #[test]
    fn detaching_one_crypto_page_preserves_the_other_drafts() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let mut cache = super::CryptoTabs::default();
            cache
                .activate(0, Some("abc".into()), None, true, w, cx)
                .update(cx, |page, cx| page.transform(false, cx));
            cache.activate(3, Some("jwt-draft".into()), None, true, w, cx);
            cache
        });
        let build = cx.update(|_, cx| {
            view.update(cx, |cache, cx| {
                let page = cache.get(3).unwrap();
                let build = page.read(cx).detach(cx);
                cache.release(page.entity_id());
                assert!(cache.get(3).is_none());
                assert_eq!(cache.get(0).unwrap().read(cx).output, "YWJj");
                build
            })
        });
        let (shell, cx) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx.update(|w, cx| {
            let detached = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<super::CryptoTabs>()
                .ok()
                .unwrap();
            detached.update(cx, |tabs, cx| {
                assert_eq!(tabs.current(), 3);
                assert!(tabs.get(0).is_none());
                let encoding = tabs.activate(0, None, None, false, w, cx);
                assert!(encoding.read(cx).input.read(cx).value().is_empty());
                let jwt = tabs.activate(3, None, None, false, w, cx);
                assert_eq!(jwt.read(cx).input.read(cx).value().as_str(), "jwt-draft");
            });
        });
    }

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
                t.cipher_key_enc = super::KeyEncoding::Utf8;
                t.set_output("result".into());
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
                .downcast::<super::CryptoTabs>()
                .ok()
                .unwrap();
            let tabs = entity.read(cx);
            assert!(tabs.get(3).is_none());
            let t = tabs.get(2).unwrap().read(cx);
            assert_eq!(t.cipher_kind, super::CipherKind::Aes256Gcm);
            assert_eq!(t.cipher_key_enc, super::KeyEncoding::Utf8);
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

    #[test]
    fn ctrl_shift_o_ignores_file_picker_and_large_transform_runs_async() {
        let mut app = app();
        let (hash_view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(1, None, None, true, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-shift-o cmd-alt-o"
        } else {
            "ctrl-shift-o ctrl-alt-o"
        });
        cx.update(|_, cx| assert!(!hash_view.read(cx).picking_file));

        let large = "a".repeat(40_000);
        let expected = super::encode_text(super::EncodingKind::Base64, &large);
        let (enc_view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(0, Some(large), None, true, w, cx)
        });
        cx.update(|_, cx| {
            enc_view.update(cx, |v, cx| {
                v.transform(false, cx);
                assert!(v.transforming);
                assert!(v.transform_task.is_some());
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = enc_view.read(cx);
            assert!(!v.transforming);
            assert!(v.transform_task.is_none());
            assert_eq!(v.output, expected);
        });
    }

    #[test]
    fn cipher_ui_copy_and_notice_match_st2_authenticated_envelope() {
        use super::CipherKind;
        use super::cipher::{cipher_cbc_notice, cipher_output_title};

        for kind in [
            CipherKind::Aes128Gcm,
            CipherKind::Aes256Gcm,
            CipherKind::Aes128Cbc,
            CipherKind::Sm4Cbc,
        ] {
            let title = cipher_output_title(kind);
            assert!(
                title.contains("st2:"),
                "expected st2 envelope title: {title}"
            );
            assert!(!title.contains("无认证校验"), "stale copy: {title}");
        }
        assert!(cipher_output_title(CipherKind::Aes128Cbc).contains("HMAC-SHA256"));
        assert!(cipher_output_title(CipherKind::Sm4Cbc).contains("HMAC-SM3"));

        assert!(cipher_cbc_notice(CipherKind::Aes128Gcm).is_none());
        assert!(cipher_cbc_notice(CipherKind::Aes256Gcm).is_none());
        let aes_cbc = cipher_cbc_notice(CipherKind::Aes128Cbc).unwrap();
        assert!(
            aes_cbc.contains("st2") && aes_cbc.contains("HMAC-SHA256") && aes_cbc.contains("st1")
        );
        let sm4_cbc = cipher_cbc_notice(CipherKind::Sm4Cbc).unwrap();
        assert!(sm4_cbc.contains("st2") && sm4_cbc.contains("HMAC-SM3") && sm4_cbc.contains("st1"));

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::CryptoView::new(2, None, None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("cipher-cbc-notice").is_none());

            view.update(cx, |v, cx| v.select_cipher(CipherKind::Aes128Cbc, w, cx));
            w.render_frame(cx);
            assert!(w.find("cipher-cbc-notice").visible());

            view.update(cx, |v, cx| v.select_cipher(CipherKind::Sm4Cbc, w, cx));
            w.render_frame(cx);
            assert!(w.find("cipher-cbc-notice").visible());

            view.update(cx, |v, cx| v.select_cipher(CipherKind::Aes256Gcm, w, cx));
            w.render_frame(cx);
            assert!(w.try_find("cipher-cbc-notice").is_none());
        });
    }
}
