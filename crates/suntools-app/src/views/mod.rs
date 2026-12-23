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
            .bg(p.stage_opaque)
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
}
