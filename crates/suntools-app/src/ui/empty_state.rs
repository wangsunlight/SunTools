use crate::ui::{
    Palette, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_MD, TEXT_SM,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmptyStateSize {
    /// Centered full-panel state: icon tile, title, optional description, actions.
    Page,
    /// Single `48px` list row: inline icon + title, trailing actions.
    Row,
}

/// Shared empty state following Kubai Tip 022:
/// - Quiet muted-slate icon tile (never bright accent or emoji)
/// - State-based title, optional 1-line description (Page only), up to 2 verb buttons
/// - Structure: icon -> title -> description -> actions
pub struct EmptyState {
    size: EmptyStateSize,
    icon: LucideIcon,
    title: SharedString,
    description: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl EmptyState {
    pub fn new(size: EmptyStateSize, icon: LucideIcon, title: impl Into<SharedString>) -> Self {
        Self {
            size,
            icon,
            title: title.into(),
            description: None,
            actions: Vec::new(),
        }
    }

    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = Some(text.into());
        self
    }

    pub fn action(mut self, el: impl IntoElement) -> Self {
        if self.actions.len() < 2 {
            self.actions.push(el.into_any_element());
        }
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        // Empty states are never alarming: always use the quiet slate tile (Tip 022).
        let (icon_fg, icon_bg) = (p.quiet_slate, p.quiet_slate_soft);

        match self.size {
            EmptyStateSize::Row => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_3))
                .h(px(48.))
                .px(px(SPACE_4))
                .text_size(px(TEXT_BASE))
                .text_color(p.text_muted)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(Icon::new(self.icon).size(px(16.)).text_color(icon_fg))
                        .child(self.title),
                )
                .when(!self.actions.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .children(self.actions),
                    )
                })
                .into_any_element(),

            EmptyStateSize::Page => {
                let mut header = EmptyHeader::new()
                    .max_w(px(300.))
                    .gap(px(SPACE_1))
                    .media(
                        EmptyMedia::new()
                            .with_variant(EmptyMediaVariant::Icon)
                            .size(px(48.))
                            .rounded(px(RADIUS_PANEL))
                            .bg(icon_bg)
                            .border_1()
                            .border_color(icon_fg.opacity(0.20))
                            .child(Icon::new(self.icon).size(px(22.)).text_color(icon_fg)),
                    )
                    .title(
                        EmptyTitle::new()
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(self.title),
                    );
                if let Some(desc) = self.description {
                    header = header.description(
                        EmptyDescription::new()
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_muted)
                            .child(desc),
                    );
                }
                Empty::new()
                    .size_full()
                    .px(px(SPACE_4))
                    .pb(px(32.))
                    .gap(px(SPACE_3))
                    .header(header)
                    .when(!self.actions.is_empty(), |el| {
                        el.content(
                            EmptyContent::new()
                                .flex_row()
                                .justify_center()
                                .gap(px(SPACE_2))
                                .mt(px(SPACE_1))
                                .children(self.actions),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}
