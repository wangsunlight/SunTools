pub mod empty_state;
pub mod loading;
pub mod toast;

pub use empty_state::{EmptyState, EmptyStateKind, EmptyStateSize};
pub use loading::{DelayedLoader, file_list_skeleton, preview_skeleton};
pub use toast::{ToastKind, ToastState, render_toast_overlay};

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::theme::{ActiveTheme as _, Theme, ThemeMode as GpuiThemeMode};
use gpui_kit::*;
use suntools_core::ThemeMode;

// --- 4px Spacing Scale (Note: Design system pass) ---
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;

// --- Concentric Radius Scale: r_inner = R_outer - padding, min 4px (Tip 004) ---
// Shell (16) - list pad (8) = Item (8); Panel (12) - pad (8) = Control (4/8); Toast (12) - pad (8) = tile (4).
pub const RADIUS_SHELL: f32 = 16.0;
pub const RADIUS_PANEL: f32 = 12.0;
pub const RADIUS_ITEM: f32 = 8.0;
pub const RADIUS_CONTROL: f32 = 8.0;
pub const RADIUS_CHIP: f32 = 4.0;

// --- Viewport / Overlay Edge Margin (Tip 026) ---
pub const OVERLAY_EDGE_PAD: f32 = 16.0;
pub const OVERLAY_GAP: f32 = 8.0;

// --- Typography ---
pub const FONT_MONO: &str = "Cascadia Code, JetBrains Mono, Consolas, Menlo, monospace";
pub const TEXT_XS: f32 = 11.0;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT_BASE: f32 = 13.0;
pub const TEXT_MD: f32 = 14.0;
pub const TEXT_LG: f32 = 16.0;

/// Single source of truth for SunTools semantic colors in both Light and Dark mode.
#[derive(Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub canvas: Hsla,
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    pub specular_top: Hsla,
    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub brand: Hsla,
    pub brand_text: Hsla,
    pub brand_soft: Hsla,
    pub brand_border: Hsla,
    pub quiet_slate: Hsla,
    pub quiet_slate_soft: Hsla,
    pub success: Hsla,
    pub success_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub keycap_top: Hsla,
    pub keycap_bottom: Hsla,
    pub keycap_border: Hsla,
    pub keycap_highlight: Hsla,
    pub keycap_shadow: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::from_dark(cx.theme().is_dark())
    }

    pub fn from_dark(is_dark: bool) -> Self {
        if is_dark {
            let brand: Hsla = rgb(0xF59E0B).into();
            let slate: Hsla = rgb(0x9AA4B8).into();
            let success: Hsla = rgb(0x34D399).into();
            let warning: Hsla = rgb(0xFBBF24).into();
            let danger: Hsla = rgb(0xF87171).into();
            Self {
                is_dark: true,
                canvas: rgb(0x131418).into(),
                surface: rgb(0x191B21).into(),
                surface_raised: rgb(0x20232B).into(),
                surface_hover: Hsla::from(rgb(0xFFFFFF)).opacity(0.05),
                surface_active: rgb(0x242832).into(),
                border: Hsla::from(rgb(0xFFFFFF)).opacity(0.09),
                border_subtle: Hsla::from(rgb(0xFFFFFF)).opacity(0.06),
                border_strong: Hsla::from(rgb(0xFFFFFF)).opacity(0.16),
                specular_top: Hsla::from(rgb(0xFFFFFF)).opacity(0.08),
                text: rgb(0xF3F4F6).into(),
                text_secondary: rgb(0xC5CAD3).into(),
                text_muted: rgb(0x8890A0).into(),
                brand,
                brand_text: rgb(0xFBBF24).into(),
                brand_soft: brand.opacity(0.14),
                brand_border: brand.opacity(0.32),
                quiet_slate: slate,
                quiet_slate_soft: slate.opacity(0.14),
                success,
                success_soft: success.opacity(0.14),
                warning,
                warning_soft: warning.opacity(0.14),
                danger,
                danger_soft: danger.opacity(0.14),
                keycap_top: rgb(0x282C36).into(),
                keycap_bottom: rgb(0x1E2129).into(),
                keycap_border: Hsla::from(rgb(0xFFFFFF)).opacity(0.12),
                keycap_highlight: Hsla::from(rgb(0xFFFFFF)).opacity(0.14),
                keycap_shadow: Hsla::from(rgb(0x000000)).opacity(0.45),
            }
        } else {
            let brand: Hsla = rgb(0xF59E0B).into();
            let slate: Hsla = rgb(0x7A869D).into();
            let success: Hsla = rgb(0x059669).into();
            let warning: Hsla = rgb(0xD97706).into();
            let danger: Hsla = rgb(0xDC2626).into();
            Self {
                is_dark: false,
                canvas: rgb(0xFFFFFF).into(),
                surface: rgb(0xF6F7F9).into(),
                surface_raised: rgb(0xFFFFFF).into(),
                surface_hover: Hsla::from(rgb(0x0F172A)).opacity(0.04),
                surface_active: rgb(0xECEFF4).into(),
                border: Hsla::from(rgb(0x0F172A)).opacity(0.09),
                border_subtle: Hsla::from(rgb(0x0F172A)).opacity(0.06),
                border_strong: Hsla::from(rgb(0x0F172A)).opacity(0.16),
                specular_top: Hsla::from(rgb(0xFFFFFF)).opacity(0.9),
                text: rgb(0x111827).into(),
                text_secondary: rgb(0x374151).into(),
                text_muted: rgb(0x6B7280).into(),
                brand,
                brand_text: rgb(0xB45309).into(),
                brand_soft: brand.opacity(0.12),
                brand_border: brand.opacity(0.32),
                quiet_slate: slate,
                quiet_slate_soft: slate.opacity(0.14),
                success,
                success_soft: success.opacity(0.11),
                warning,
                warning_soft: warning.opacity(0.12),
                danger,
                danger_soft: danger.opacity(0.10),
                keycap_top: rgb(0xFFFFFF).into(),
                keycap_bottom: rgb(0xF1F3F6).into(),
                keycap_border: Hsla::from(rgb(0x0F172A)).opacity(0.14),
                keycap_highlight: Hsla::from(rgb(0xFFFFFF)).opacity(0.95),
                keycap_shadow: Hsla::from(rgb(0x0F172A)).opacity(0.10),
            }
        }
    }
}

/// Applies the SunTools tinted neutral palette onto `gpui-component`'s global `Theme`
/// so built-in `Input`, `Button`, `Switch`, `TabBar`, and `Editor` match seamlessly.
pub fn apply_suntools_theme(mode: ThemeMode, cx: &mut App) -> bool {
    let is_dark = match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
    let target = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
    };
    Theme::change(target, None, cx);

    let p = Palette::from_dark(is_dark);
    let theme = Theme::global_mut(cx);
    theme.radius = px(RADIUS_CONTROL);
    theme.radius_lg = px(RADIUS_PANEL);
    theme.shadow = true;
    theme.colors.background = p.canvas;
    theme.colors.foreground = p.text;
    theme.colors.muted = p.surface;
    theme.colors.muted_foreground = p.text_muted;
    theme.colors.secondary = p.surface;
    theme.colors.secondary_hover = p.surface_active;
    theme.colors.secondary_foreground = p.text_secondary;
    theme.colors.border = p.border;
    theme.colors.input = p.border_strong;
    theme.colors.ring = p.brand.opacity(0.55);
    theme.colors.accent = p.surface_active;
    theme.colors.accent_foreground = p.text;
    theme.colors.list = p.canvas;
    theme.colors.list_hover = p.surface_hover;
    theme.colors.list_active = p.surface_active;
    theme.colors.list_active_border = p.brand_border;
    theme.colors.popover = p.surface_raised;
    theme.colors.title_bar = p.surface;
    theme.colors.tab_bar = p.surface;
    theme.colors.tab_active = p.surface_raised;
    theme.colors.tab_foreground = p.text_muted;
    theme.colors.success = p.success;
    theme.colors.warning = p.warning;
    theme.colors.danger = p.danger;
    // Calm tactile primary accent (Tip 001 slate in light, warm amber/crisp slate in dark).
    if is_dark {
        theme.colors.primary = rgb(0xF59E0B).into();
        theme.colors.primary_foreground = rgb(0x111318).into();
        theme.colors.switch = Hsla::from(rgb(0xFFFFFF)).opacity(0.16);
        theme.colors.switch_thumb = rgb(0xF9FAFB).into();
    } else {
        theme.colors.primary = rgb(0x273042).into();
        theme.colors.primary_foreground = rgb(0xFFFFFF).into();
        theme.colors.switch = Hsla::from(rgb(0x0F172A)).opacity(0.16);
        theme.colors.switch_thumb = rgb(0xFFFFFF).into();
    }
    is_dark
}

/// Subtle sculpted keyboard keycap inspired by Tip 001 (top-lit face, 1px specular inset, bottom lip).
pub fn kbd_chip(label: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .rounded(px(RADIUS_CHIP))
        .border_1()
        .border_color(p.keycap_border)
        .bg(linear_gradient(
            180.,
            linear_color_stop(p.keycap_top, 0.),
            linear_color_stop(p.keycap_bottom, 1.),
        ))
        .shadow(vec![
            BoxShadow {
                color: p.keycap_highlight,
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: true,
            },
            BoxShadow {
                color: p.keycap_shadow,
                offset: point(px(0.), px(1.)),
                blur_radius: px(0.),
                spread_radius: px(0.),
                inset: false,
            },
        ])
        .text_color(p.text_secondary)
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .font_family(FONT_MONO)
        .child(label.into())
}

/// Elevated subtle tactile shadow for selected launcher rows & popovers.
pub fn active_row_shadow(p: &Palette) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: p.specular_top,
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }]
}

/// Soft two-layer shadow for floating cards (toast, screenshot toolbar, magnifier).
pub fn floating_shadow(p: &Palette) -> Vec<BoxShadow> {
    let alpha = if p.is_dark { 0.45 } else { 0.08 };
    let tight = if p.is_dark { 0.30 } else { 0.05 };
    vec![
        BoxShadow {
            color: p.specular_top,
            offset: point(px(0.), px(1.)),
            blur_radius: px(0.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: Hsla::from(rgb(0x000000)).opacity(tight),
            offset: point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: Hsla::from(rgb(0x000000)).opacity(alpha),
            offset: point(px(0.), px(12.)),
            blur_radius: px(28.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}

/// Quiet uppercase-style section heading on a 4px grid.
pub fn section_label(text: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(text.into())
}

/// Standard grouped card surface (`RADIUS_PANEL = 12`, `SPACE_4 = 16` padding).
pub fn surface_card(p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(SPACE_4))
        .rounded(px(RADIUS_PANEL))
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
}

/// Persistent inline error notice placed beside the failing field or panel (Tip 016).
pub fn inline_error(msg: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .px(px(SPACE_3))
        .py(px(SPACE_2))
        .rounded(px(RADIUS_ITEM))
        .border_1()
        .border_color(p.danger.opacity(0.28))
        .bg(p.danger_soft)
        .text_color(p.danger)
        .text_size(px(TEXT_SM))
        .child(
            Icon::new(LucideIcon::CircleAlert)
                .size(px(14.))
                .text_color(p.danger),
        )
        .child(div().flex_1().child(msg.into()))
}

/// Compact semantic badge pill (`RADIUS_CHIP = 4`).
pub fn status_badge(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(RADIUS_CHIP))
        .bg(bg)
        .text_color(fg)
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

/// Consistent horizontal toolbar container for tool views.
pub fn tool_toolbar(p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(SPACE_2))
        .px(px(SPACE_3))
        .py(px(SPACE_2))
        .border_b_1()
        .border_color(p.border_subtle)
        .bg(p.surface)
}

/// Computes a viewport-safe `(x, y)` for a floating box anchored around `anchor` `(x, y, w, h)`.
/// Prefers below -> above -> inside bottom-right, always shifted inside `[pad, viewport - box - pad]` (Tip 026).
pub fn place_below_or_flip(
    anchor: (f32, f32, f32, f32),
    box_size: (f32, f32),
    viewport: (f32, f32),
) -> (f32, f32) {
    let (anchor_x, anchor_y, anchor_w, anchor_h) = anchor;
    let (box_w, box_h) = box_size;
    let (vw, vh) = viewport;
    let pad = OVERLAY_EDGE_PAD;
    let gap = OVERLAY_GAP;
    let max_x = (vw - box_w - pad).max(pad);
    let max_y = (vh - box_h - pad).max(pad);

    let x = (anchor_x + anchor_w - box_w).clamp(pad, max_x);
    let below_y = anchor_y + anchor_h + gap;
    let above_y = anchor_y - box_h - gap;

    let y = if below_y <= max_y {
        below_y
    } else if above_y >= pad {
        above_y
    } else {
        (anchor_y + anchor_h - box_h - gap).clamp(pad, max_y)
    };
    (x, y)
}

/// Places a pointer-following floating box with 24px flip hysteresis so it never jitters near edges (Tip 026).
#[allow(clippy::too_many_arguments)]
pub fn place_following_cursor(
    cx: f32,
    cy: f32,
    box_w: f32,
    box_h: f32,
    vw: f32,
    vh: f32,
    flipped_x: &mut bool,
    flipped_y: &mut bool,
) -> (f32, f32) {
    let pad = OVERLAY_EDGE_PAD;
    let offset = 18.0;
    let hysteresis = 24.0;

    if !*flipped_x && cx + offset + box_w + pad > vw {
        *flipped_x = true;
    } else if *flipped_x && cx + offset + box_w + pad + hysteresis < vw {
        *flipped_x = false;
    }

    if !*flipped_y && cy + offset + box_h + pad > vh {
        *flipped_y = true;
    } else if *flipped_y && cy + offset + box_h + pad + hysteresis < vh {
        *flipped_y = false;
    }

    let raw_x = if *flipped_x {
        cx - offset - box_w
    } else {
        cx + offset
    };
    let raw_y = if *flipped_y {
        cy - offset - box_h
    } else {
        cy + offset
    };

    (
        raw_x.clamp(pad, (vw - box_w - pad).max(pad)),
        raw_y.clamp(pad, (vh - box_h - pad).max(pad)),
    )
}
