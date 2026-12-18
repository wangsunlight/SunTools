pub mod crypto;
pub mod diff;
pub mod files;
pub mod json;
pub mod onboarding;
pub mod pin;
pub mod regex;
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
        } => cx
            .new(|cx| {
                crypto::CryptoView::new(initial_tab, initial, initial_enc, embedded, window, cx)
            })
            .into(),
        ActiveTool::Files { initial_query } => cx
            .new(|cx| files::FileSearchView::new(initial_query, embedded, window, cx))
            .into(),
        ActiveTool::Timestamp { initial } => cx
            .new(|cx| timestamp::TimestampView::new(initial, embedded, window, cx))
            .into(),
        ActiveTool::Regex { pattern, text } => cx
            .new(|cx| regex::RegexView::new(pattern, text, embedded, window, cx))
            .into(),
        ActiveTool::Diff {
            left,
            right,
            json_mode,
        } => cx
            .new(|cx| diff::DiffView::new(left, right, json_mode, embedded, window, cx))
            .into(),
        ActiveTool::Settings => cx
            .new(|cx| settings::SettingsView::new(embedded, window, cx))
            .into(),
    }
}

/// Capture plain in-memory state and rebuild subscriptions in the destination
/// window. A builder is consumed once and is never serialized or logged.
pub type ToolBuilder = Box<dyn FnOnce(&mut Window, &mut App) -> AnyView>;

/// Wrapper shell for a detached tool window.
pub struct DetachedToolShell {
    inner: AnyView,
}

impl DetachedToolShell {
    pub fn new(build: ToolBuilder, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inner = build(window, cx);
        Self { inner }
    }
}

impl Render for DetachedToolShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::ui::Palette::of(cx);
        div()
            .size_full()
            .font_family(crate::ui::font_sans())
            .bg(p.stage_opaque)
            .text_color(p.text)
            .child(self.inner.clone())
    }
}

// GPUI cancels a task when its handle is dropped. Keep one handle per operation
// in each view, so replaced jobs cannot publish stale results.
fn background<T: 'static, R: Send + 'static>(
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
