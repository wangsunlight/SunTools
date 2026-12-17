use crate::ui::{
    Palette, RADIUS_ITEM, RADIUS_PANEL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_MD,
    TEXT_SM,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmptyStateKind {
    FirstUse,
    NoResults,
    #[allow(dead_code)]
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmptyStateSize {
    Page,
    #[allow(dead_code)]
    Card,
    Row,
    #[allow(dead_code)]
    Menu,
}

/// Shared empty state following Kubai Tip 022:
/// - Quiet muted-slate icon tile (never bright accent or emoji)
/// - State-based title, optional 1-line description (Page only), up to 2 verb buttons
/// - Structure: icon -> title -> description -> actions
pub struct EmptyState {
    kind: EmptyStateKind,
    size: EmptyStateSize,
    icon: LucideIcon,
    title: SharedString,
    description: Option<SharedString>,
    actions: Vec<AnyElement>,
}

impl EmptyState {
    pub fn new(
        kind: EmptyStateKind,
        size: EmptyStateSize,
        icon: LucideIcon,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            kind,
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

    pub fn render(self, p: &Palette) -> Div {
        let (icon_fg, icon_bg) = match self.kind {
            EmptyStateKind::Failed => (p.danger, p.danger_soft),
            EmptyStateKind::FirstUse | EmptyStateKind::NoResults => {
                (p.quiet_slate, p.quiet_slate_soft)
            }
        };

        match self.size {
            EmptyStateSize::Menu => div()
                .flex()
                .items_center()
                .px(px(SPACE_3))
                .py(px(SPACE_2))
                .text_size(px(TEXT_SM))
                .text_color(p.text_muted)
                .child(self.title),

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
                }),

            EmptyStateSize::Card => div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_3))
                .p(px(SPACE_3))
                .rounded(px(RADIUS_PANEL))
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_3))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(40.))
                                .rounded(px(RADIUS_ITEM))
                                .bg(icon_bg)
                                .border_1()
                                .border_color(icon_fg.opacity(0.18))
                                .child(Icon::new(self.icon).size(px(20.)).text_color(icon_fg)),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_BASE))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(self.title),
                        ),
                )
                .when(!self.actions.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .children(self.actions),
                    )
                }),

            EmptyStateSize::Page => div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .size_full()
                .px(px(SPACE_4))
                .pb(px(32.))
                .gap(px(SPACE_3))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(48.))
                        .rounded(px(RADIUS_PANEL))
                        .bg(icon_bg)
                        .border_1()
                        .border_color(icon_fg.opacity(0.20))
                        .child(Icon::new(self.icon).size(px(22.)).text_color(icon_fg)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(SPACE_1))
                        .max_w(px(300.))
                        .child(
                            div()
                                .text_size(px(TEXT_MD))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .text_center()
                                .child(self.title),
                        )
                        .when_some(self.description, |el, desc| {
                            el.child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.text_muted)
                                    .text_center()
                                    .child(desc),
                            )
                        }),
                )
                .when(!self.actions.is_empty(), |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .mt(px(SPACE_1))
                            .children(self.actions),
                    )
                }),
        }
    }
}
