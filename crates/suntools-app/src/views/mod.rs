pub mod crypto;
pub mod files;
pub mod json;
pub mod pin;
pub mod screenshot;
pub mod settings;
pub mod timestamp;

pub use pin::PinView;
pub use screenshot::ScreenshotOverlayView;
pub use settings::SettingsView;

use crate::state::ActiveTool;
use gpui_kit::*;

/// Builds an `AnyView` for a built-in full-panel tool.
pub fn build_tool_view(tool: &ActiveTool, window: &mut Window, cx: &mut App) -> AnyView {
    match tool.clone() {
        ActiveTool::Json { initial } => {
            cx.new(|cx| json::JsonView::new(initial, window, cx)).into()
        }
        ActiveTool::Crypto {
            initial_tab,
            initial,
        } => cx
            .new(|cx| crypto::CryptoView::new(initial_tab, initial, window, cx))
            .into(),
        ActiveTool::Files { initial_query } => cx
            .new(|cx| files::FileSearchView::new(initial_query, window, cx))
            .into(),
        ActiveTool::Timestamp => cx
            .new(|cx| timestamp::TimestampView::new(window, cx))
            .into(),
    }
}

/// Wrapper shell for a detached tool window.
pub struct DetachedToolShell {
    inner: AnyView,
}

impl DetachedToolShell {
    pub fn new(tool: ActiveTool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inner = build_tool_view(&tool, window, cx);
        Self { inner }
    }
}

impl Render for DetachedToolShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = crate::ui::Palette::of(cx);
        div()
            .size_full()
            .bg(p.canvas)
            .text_color(p.text)
            .child(self.inner.clone())
    }
}
