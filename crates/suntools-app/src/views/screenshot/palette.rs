use super::*;
use crate::ui::with_tip;
use gpui_kit::component::Icon;
use gpui_kit::component::theme::ActiveTheme as _;

pub(super) const RED: ColorRgba = ColorRgba::from_rgb(0xfa5151);
const COLORS: [(&str, &str, ColorRgba); 6] = [
    ("c-b", "蓝色", ColorRgba::from_rgb(0x10aeff)),
    ("c-g", "绿色", ColorRgba::from_rgb(0x91d000)),
    ("c-y", "黄色", ColorRgba::from_rgb(0xffc300)),
    ("c-gray", "深灰色", ColorRgba::from_rgb(0x4c4c4c)),
    ("c-w", "白色", ColorRgba::WHITE),
    ("c-r", "红色", RED),
];

#[derive(Clone, Copy, PartialEq)]
pub(super) struct MarkSize {
    pub(super) stroke_width: f32,
    pub(super) font_size: f32,
    pub(super) badge_radius: f32,
}

impl MarkSize {
    const SMALL: Self = Self {
        stroke_width: 1.5,
        font_size: 12.,
        badge_radius: 10.,
    };
    pub(super) const MEDIUM: Self = Self {
        stroke_width: 3.,
        font_size: 16.,
        badge_radius: 12.,
    };
    const LARGE: Self = Self {
        stroke_width: 6.,
        font_size: 24.,
        badge_radius: 16.,
    };
}

impl ScreenshotOverlayView {
    pub(super) fn palette_caret(
        &self,
        tool: DrawTool,
        width: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.tool == tool;
        let expanded = selected && self.palette_open;
        let theme = cx.theme();
        let icon_size = (width - 2.).min(12.);
        // Keep the original hit area, but center the chevron between the divider and the right edge.
        let face = div()
            .id(("shot-caret-face", tool as usize))
            .w(px(icon_size + 2.))
            .pr(px(1.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.text_secondary)
            .when(selected, |s| {
                s.bg(theme.button_primary)
                    .text_color(theme.button_primary_foreground)
                    .rounded_r(theme.radius)
                    .border_l_1()
                    .border_color(theme.button_primary_foreground.opacity(0.25))
                    .group_hover("shot-caret", |s| s.bg(theme.button_primary_hover))
            })
            .when(!selected, |s| {
                s.group_hover("shot-caret", |s| s.text_color(p.text))
            })
            .child(Icon::new(LucideIcon::ChevronDown).size(px(icon_size)))
            .test_support();
        with_tip(
            div()
                .id(("shot-caret", tool as usize))
                .group("shot-caret")
                .w(px(width))
                .h_full()
                .flex_shrink_0()
                .flex()
                .cursor_pointer()
                .child(face)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.palette_open = view.tool != tool || !view.palette_open;
                    view.tool = tool;
                    cx.notify();
                })),
            if expanded {
                "收起颜色和大小"
            } else {
                "选择颜色和大小"
            },
        )
        .test_support()
        .into_any_element()
    }

    pub(super) fn annotation_palette(
        &self,
        edge: f32,
        above: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sizes = [
            ("size-s", "小", 5., MarkSize::SMALL),
            ("size-m", "中", 9., MarkSize::MEDIUM),
            ("size-l", "大", 13., MarkSize::LARGE),
        ];
        let control = |id: &'static str, tip: &'static str| {
            with_tip(
                div()
                    .id(id)
                    .size(px(28.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.surface_active)),
                tip,
            )
        };
        let palette = div()
            .id("shot-palette")
            .occlude()
            .flex()
            .items_center()
            .h(px(PALETTE_HEIGHT))
            .max_w(px((self.view_size.0 - 2. * OVERLAY_EDGE_PAD).max(1.)))
            .overflow_x_scroll()
            .px(px(7.))
            .gap(px(2.))
            .rounded(px(7.))
            .bg(p.surface_raised)
            .border_1()
            .border_color(p.border_strong)
            .shadow(floating_shadow(p))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(sizes.into_iter().map(|(id, tip, diameter, size)| {
                let selected = self.mark_size == size;
                control(id, tip)
                    .child(div().size(px(diameter)).rounded_full().bg(if selected {
                        rgb(0x07c160)
                    } else {
                        rgb(0x74777d)
                    }))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.mark_size = size;
                        cx.notify();
                    }))
                    .test_support()
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(px(18.))
                    .mx(px(6.))
                    .bg(p.border_strong),
            )
            .children(COLORS.into_iter().map(|(id, tip, color)| {
                control(id, tip)
                    .when(self.color == color, |el| {
                        el.bg(rgb(0x41444b)).border_1().border_color(rgb(0x61656c))
                    })
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(2.))
                            .bg(rgb(color.to_u32_rgb())),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.color = color;
                        cx.notify();
                    }))
                    .test_support()
            }))
            .test_support();

        // Anchor to the active tool, including the toolbar's vertical padding.
        // Deferred painting lets the panel extend outside its scrollable parent.
        let target = Bounds::new(
            point(px(0.), px((edge - BAR_HEIGHT) * 0.5)),
            size(px(edge), px(BAR_HEIGHT)),
        );
        let (near, far, gap) = if above {
            (Anchor::BottomCenter, Anchor::TopCenter, -PALETTE_GAP)
        } else {
            (Anchor::TopCenter, Anchor::BottomCenter, PALETTE_GAP)
        };
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Local)
                .anchor(near)
                .attach(target, far)
                .offset(point(px(0.), px(gap)))
                .snap_to_window_with_margin(px(OVERLAY_EDGE_PAD))
                .child(palette),
        )
        .into_any_element()
    }
}
