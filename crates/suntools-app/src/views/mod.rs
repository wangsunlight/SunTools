pub mod cron;
pub mod crypto;
pub mod curl;
pub mod ip;
pub mod json;
pub mod onboarding;
pub mod password;
pub mod pin;
pub mod plugin_detail;
pub mod qr;
pub mod screenshot;
pub mod settings;
pub mod timestamp;

pub use onboarding::OnboardingView;
pub use pin::PinView;
pub use screenshot::ScreenshotOverlayView;
pub use settings::SettingsView;

use crate::state::ActiveTool;
use gpui_kit::*;

/// Builds an `AnyView` for a built-in full-panel tool.
pub fn build_tool_view(
    tool: &ActiveTool,
    embedded: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    match tool.clone() {
        ActiveTool::Json { initial } => cx
            .new(|cx| json::JsonView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Crypto {
            initial_tab,
            initial,
            initial_enc,
        } => {
            let page = cx.new(|cx| {
                crypto::CryptoView::new(initial_tab, initial, initial_enc, embedded, window, cx)
            });
            crypto::CryptoTabs::wrap(page, cx)
        }
        ActiveTool::Timestamp { initial } => cx
            .new(|cx| timestamp::TimestampView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Cron { initial } => cx
            .new(|cx| cron::CronView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Ip { initial } => cx
            .new(|cx| ip::IpView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Curl { initial } => cx
            .new(|cx| curl::CurlView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Qr { initial, scan } => cx
            .new(|cx| qr::QrView::open(initial, scan, embedded, window, cx))
            .into(),
        ActiveTool::Password => cx
            .new(|cx| password::PasswordView::new(embedded, window, cx))
            .into(),
        ActiveTool::Settings => cx
            .new(|cx| settings::SettingsView::new(embedded, window, cx))
            .into(),
        ActiveTool::PluginDetail {
            title,
            content,
            copy_text,
        } => cx
            .new(|cx| {
                plugin_detail::PluginDetailView::new(
                    title, content, copy_text, embedded, window, cx,
                )
            })
            .into(),
    }
}

/// Capture plain in-memory state and rebuild subscriptions in the destination
/// window. A builder is consumed once and is never serialized or logged.
pub type ToolBuilder = Box<dyn FnOnce(&mut Window, &mut App) -> AnyView>;

/// Wrapper shell for a detached tool window.
///
/// Detached tools run inside a standard native-titlebar window (`embedded = false`),
/// where each tool renders a compact non-draggable toolbar via `apple_tool_header`
/// instead of a second draggable window header. The shell tracks a fallback focus
/// handle and closes the window on `Cmd+W` / `Ctrl+W`.
pub struct DetachedToolShell {
    inner: AnyView,
    focus_handle: FocusHandle,
}

impl DetachedToolShell {
    pub fn new(build: ToolBuilder, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let inner = build(window, cx);
        if window.focused(cx).is_none() {
            window.focus(&focus_handle, cx);
        }
        Self {
            inner,
            focus_handle,
        }
    }
}

impl Focusable for DetachedToolShell {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DetachedToolShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::ui::Palette::of(cx);
        div()
            .id("detached-tool-shell")
            .track_focus(&self.focus_handle)
            .size_full()
            .font_family(crate::ui::font_sans())
            .bg(p.stage)
            .text_color(p.text)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if window.focused(cx).is_none() {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .on_key_down(|ev: &KeyDownEvent, window, cx| {
                let mods = ev.keystroke.modifiers;
                if mods.secondary(cx)
                    && !mods.shift
                    && !mods.alt
                    && ev.keystroke.key.eq_ignore_ascii_case("w")
                {
                    window.remove_window();
                    cx.stop_propagation();
                }
            })
            .child(self.inner.clone())
    }
}

// GPUI cancels a task when its handle is dropped. Keep one handle per operation
// in each view, so replaced jobs cannot publish stale results.
pub(crate) fn background<T: 'static, R: Send + 'static>(
    cx: &mut Context<T>,
    debounce: bool,
    compute: impl FnOnce() -> R + Send + 'static,
    apply: impl FnOnce(&mut T, R, &mut Context<T>) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        if debounce {
            smol::Timer::after(std::time::Duration::from_millis(100)).await;
        }
        let result = cx
            .background_executor()
            .spawn(async move { compute() })
            .await;
        let _ = this.update(cx, |view, cx| apply(view, result, cx));
    })
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{DetachedToolShell, ToolBuilder};
    use crate::ui_tests::{app, render};
    use gpui_kit::{AppContext, Context, IntoElement, Render, Window, div};

    struct EmptyTool;

    impl Render for EmptyTool {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[test]
    fn close_shortcut_closes_detached_window() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            let build: ToolBuilder = Box::new(|_, cx| cx.new(|_| EmptyTool).into());
            DetachedToolShell::new(build, w, cx)
        });
        let (shift_w, alt_w, close_w) = if cfg!(target_os = "macos") {
            ("cmd-shift-w", "cmd-alt-w", "cmd-w")
        } else {
            ("ctrl-shift-w", "ctrl-alt-w", "ctrl-w")
        };
        cx.simulate_keystrokes(shift_w);
        cx.update(|_, cx| assert_eq!(cx.windows().len(), 1));
        cx.simulate_keystrokes(alt_w);
        cx.update(|_, cx| assert_eq!(cx.windows().len(), 1));
        cx.simulate_keystrokes(close_w);
        assert!(app.windows().is_empty());
    }

    #[test]
    fn close_shortcut_bubbles_from_focused_child_tool() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            let build: ToolBuilder = Box::new(|w, cx| {
                cx.new(|cx| super::json::JsonView::new(None, false, w, cx))
                    .into()
            });
            DetachedToolShell::new(build, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-w"
        });
        assert!(app.windows().is_empty());
    }

    #[test]
    fn inputs_and_adjacent_buttons_align_in_height() {
        use crate::ui::{CONTROL_H, INPUT_H};
        use gpui_kit::{Bounds, Pixels, px, size, test::TestWindowExt};

        fn assert_aligned(label: &str, a: Bounds<Pixels>, b: Bounds<Pixels>, expected_h: Pixels) {
            assert_eq!(a.size.height, expected_h, "{label}: lhs height {a:?}");
            assert_eq!(b.size.height, expected_h, "{label}: rhs height {b:?}");
            assert_eq!(a.top(), b.top(), "{label}: top mismatch {a:?} vs {b:?}");
            assert_eq!(
                a.bottom(),
                b.bottom(),
                "{label}: bottom mismatch {a:?} vs {b:?}"
            );
        }

        let mut app = app();

        // 1. IP view (INPUT_H input + INPUT_H submit button)
        let (_, cx) = render(&mut app, |w, cx| {
            super::ip::IpView::new(Some("127.0.0.1".into()), true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_aligned(
                "IP",
                w.find("ip-input").bounds(),
                w.find("ip-submit").bounds(),
                px(INPUT_H),
            );
        });

        // 2. cURL view (INPUT_H URL bar + CONTROL_H KV row)
        let (_, cx) = render(&mut app, |w, cx| {
            super::curl::CurlView::new(
                Some("https://api.example.com/v1/items?a=1".into()),
                true,
                w,
                cx,
            )
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let method = w.find("curl-method-btn").bounds();
            let url = w.find("curl-url-input").bounds();
            let send = w.find("curl-send").bounds();
            assert_aligned("cURL method-url", method, url, px(INPUT_H));
            assert_aligned("cURL url-send", url, send, px(INPUT_H));

            let kv_k = w.find(("curl-kv-key", 1u64)).bounds();
            let kv_v = w.find(("curl-kv-val", 1u64)).bounds();
            let kv_del = w.find(("curl-kv-del", 1u64)).bounds();
            assert_aligned("cURL KV key-val", kv_k, kv_v, px(CONTROL_H));
            assert_aligned("cURL KV val-del", kv_v, kv_del, px(CONTROL_H));
        });

        // 3. Password view (CONTROL_H chips, - / + buttons, and length input)
        let (_, cx) = render(&mut app, |w, cx| {
            super::password::PasswordView::new(true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let chip = w.find(("pw-size", 16usize)).bounds();
            let minus = w.find("pw-minus").bounds();
            let len = w.find("pw-length-input").bounds();
            let plus = w.find("pw-plus").bounds();
            assert_aligned("Password chip-minus", chip, minus, px(CONTROL_H));
            assert_aligned("Password minus-input", minus, len, px(CONTROL_H));
            assert_aligned("Password input-plus", len, plus, px(CONTROL_H));
        });

        // 4. Crypto Cipher (INPUT_H key input + copy/gen buttons) & Hash (INPUT_H expected input)
        let (_, cx) = render(&mut app, |w, cx| {
            super::crypto::CryptoView::new(2, None, None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let key_in = w.find("cipher-key-input").bounds();
            let cp = w.find("copy-key").bounds();
            let gen_btn = w.find("gen-key").bounds();
            assert_aligned("Cipher key-copy", key_in, cp, px(INPUT_H));
            assert_aligned("Cipher copy-gen", cp, gen_btn, px(INPUT_H));
        });
        let (_, cx) = render(&mut app, |w, cx| {
            super::crypto::CryptoView::new(1, None, None, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("hash-expected-input").bounds().size.height,
                px(INPUT_H)
            );
        });

        // 5. Timestamp view (INPUT_H input + 40px hero clock)
        let (_, cx) = render(&mut app, |w, cx| {
            super::timestamp::TimestampView::new(Some("1700000000".into()), true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(640.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("ts-input").bounds().size.height, px(INPUT_H));
            assert_eq!(w.find("ts-clock-text").bounds().size.height, px(40.));
        });

        // 6. Settings view (CONTROL_H hotkey recorder + CONTROL_H clear button)
        let (_, cx) = render(&mut app, |w, cx| {
            super::settings::SettingsView::new(true, w, cx)
        });
        cx.simulate_resize(size(px(700.), px(560.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_aligned(
                "Settings hotkey",
                w.find("hk-launcher").bounds(),
                w.find(("hk-launcher", 2usize)).bounds(),
                px(CONTROL_H),
            );
        });
    }
}
