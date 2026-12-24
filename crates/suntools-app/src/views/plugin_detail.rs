//! Generic detail surface rendered for external marketplace plugins returning
//! `ExecuteResult::ShowDetail`, supporting both embedded launcher and detached windows.

use crate::state::copy_text_to_clipboard;
use crate::ui::{
    Palette, RADIUS_ITEM, SPACE_3, SPACE_4, TEXT_MD, TEXT_SM, ToastKind, ToastState,
    apple_tool_header, font_mono, icon_label_btn, readonly_output, render_toast_overlay,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::TextareaState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub struct PluginDetailView {
    title: String,
    content: String,
    copy_text: Option<String>,
    output: Entity<TextareaState>,
    embedded: bool,
    focus_handle: FocusHandle,
    toast: ToastState,
}

impl PluginDetailView {
    pub fn new(
        title: String,
        content: String,
        copy_text: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let initial = content.clone();
        let output = cx.new(|cx| TextareaState::new(window, cx).default_value(initial));
        window.focus(&focus_handle, cx);
        Self {
            title,
            content,
            copy_text,
            output,
            embedded,
            focus_handle,
            toast: ToastState::default(),
        }
    }

    pub fn detach(&self) -> crate::views::ToolBuilder {
        let title = self.title.clone();
        let content = self.content.clone();
        let copy_text = self.copy_text.clone();
        Box::new(move |window, cx| {
            cx.new(|cx| Self::new(title, content, copy_text, false, window, cx))
                .into()
        })
    }
}

impl Focusable for PluginDetailView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PluginDetailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let copy_payload = self
            .copy_text
            .clone()
            .unwrap_or_else(|| self.content.clone());
        let copy_empty = copy_payload.is_empty();
        div()
            .id("plugin-detail-view")
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .truncate()
                            .child(self.title.clone()),
                    )
                    .child(
                        icon_label_btn("plugin-detail-copy", LucideIcon::Copy, "复制结果")
                            .disabled(copy_empty)
                            .occlude()
                            .on_click(cx.listener(
                                move |this, _, _, cx| match copy_text_to_clipboard(&copy_payload) {
                                    Ok(()) => this.toast.show_timed(
                                        ToastKind::Success,
                                        "已复制插件结果",
                                        cx,
                                        |v| &mut v.toast,
                                    ),
                                    Err(err) => this.toast.show_timed(
                                        ToastKind::Error,
                                        format!("复制失败：{err}"),
                                        cx,
                                        |v| &mut v.toast,
                                    ),
                                },
                            )),
                    ),
            )
            .child(
                div().flex_1().min_h_0().p(px(SPACE_4)).child(
                    div()
                        .size_full()
                        .p(px(SPACE_3))
                        .rounded(px(RADIUS_ITEM))
                        .bg(p.field_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            readonly_output(&self.output, "插件输出结果")
                                .size_full()
                                .font_family(font_mono())
                                .text_size(px(TEXT_SM))
                                .text_color(p.text),
                        ),
                ),
            )
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 56., &p))
            })
    }
}
