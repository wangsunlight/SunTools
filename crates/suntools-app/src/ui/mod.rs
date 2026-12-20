pub mod empty_state;
mod output;
pub mod toast;

pub use empty_state::{EmptyState, EmptyStateKind, EmptyStateSize};
pub use output::{preview_line, preview_text, readonly_line, readonly_output};
pub use toast::{ToastKind, ToastState, render_toast_overlay};

use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::theme::{ActiveTheme as _, Theme, ThemeMode as GpuiThemeMode};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;
use std::sync::{Arc, OnceLock};
use suntools_core::ThemeMode;

// --- 4px Spacing Scale ---
pub const SPACE_1: f32 = 4.0;
pub const SPACE_2: f32 = 8.0;
pub const SPACE_3: f32 = 12.0;
pub const SPACE_4: f32 = 16.0;
pub const SPACE_5: f32 = 20.0;

// --- Apple Continuous-Feel Radii ---
pub const RADIUS_SHELL: f32 = 18.0;
pub const RADIUS_PANEL: f32 = 12.0;
pub const RADIUS_ITEM: f32 = 9.0;
pub const RADIUS_CONTROL: f32 = 7.0;
pub const RADIUS_CHIP: f32 = 5.0;

// --- Overlay Edge Margin ---
pub const OVERLAY_EDGE_PAD: f32 = 16.0;
pub const OVERLAY_GAP: f32 = 8.0;

// --- Unified Single-Bar Tool Header Height ---
/// Height of the draggable header of a tool embedded in the frameless launcher window.
pub const TOOL_HEADER_H: f32 = 52.0;
/// Height of the compact, non-draggable toolbar used when a tool lives in its own
/// native-titlebar window (detached tools, standalone Settings window).
pub const DETACHED_TOOL_HEADER_H: f32 = 44.0;
/// Right padding reserved inside embedded tool headers for the floating detach + close buttons.
pub const EMBEDDED_HEADER_PR: f32 = 84.0;
/// Right padding for embedded tool headers that only float a close button (no detach button).
pub const EMBEDDED_HEADER_PR_NO_DETACH: f32 = 48.0;

// --- Typography (runtime selection of the cleanest installed native UI font) ---
static FONT_SANS_RESOLVED: OnceLock<SharedString> = OnceLock::new();
static FONT_MONO_RESOLVED: OnceLock<SharedString> = OnceLock::new();

/// Per-OS fonts that always exist; used as the `init_fonts` fallback and before it runs
/// (e.g. headless UI tests), so no platform ever requests a missing family.
#[cfg(target_os = "macos")]
const SANS_DEFAULT: &str = ".AppleSystemUIFont";
#[cfg(target_os = "windows")]
const SANS_DEFAULT: &str = "Segoe UI";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const SANS_DEFAULT: &str = "Noto Sans";

#[cfg(target_os = "macos")]
const MONO_DEFAULT: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO_DEFAULT: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO_DEFAULT: &str = "DejaVu Sans Mono";

pub fn init_fonts(cx: &App) {
    let available = cx.text_system().all_font_names();
    let pick = |candidates: &[&str], fallback: &'static str| -> SharedString {
        for &name in candidates {
            if available.iter().any(|f| f.eq_ignore_ascii_case(name)) {
                return SharedString::from(name);
            }
        }
        SharedString::from(fallback)
    };

    #[cfg(target_os = "macos")]
    let (sans_list, mono_list): (&[&str], &[&str]) = (
        &["PingFang SC", "SF Pro Text", "SF Pro", ".AppleSystemUIFont"],
        &["SF Mono", "Menlo", "Monaco"],
    );

    // Native Windows UI faces first; CJK glyphs fall back through DirectWrite.
    #[cfg(target_os = "windows")]
    let (sans_list, mono_list): (&[&str], &[&str]) = (
        &[
            "Segoe UI Variable Text",
            "Microsoft YaHei UI",
            "Segoe UI",
            "PingFang SC",
            "MiSans",
            "HarmonyOS Sans SC",
            "Noto Sans SC",
        ],
        &["Cascadia Mono", "JetBrains Mono", "SF Mono", "Consolas"],
    );

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let (sans_list, mono_list): (&[&str], &[&str]) = (
        &[
            "Noto Sans SC",
            "Noto Sans CJK SC",
            "PingFang SC",
            "MiSans",
            "HarmonyOS Sans SC",
            "Noto Sans",
        ],
        &[
            "JetBrains Mono",
            "Cascadia Mono",
            "SF Mono",
            "DejaVu Sans Mono",
        ],
    );

    let sans = pick(sans_list, SANS_DEFAULT);
    let mono = pick(mono_list, MONO_DEFAULT);
    tracing::info!("resolved UI font: sans='{sans}', mono='{mono}'");
    let _ = FONT_SANS_RESOLVED.set(sans);
    let _ = FONT_MONO_RESOLVED.set(mono);
}

pub fn font_sans() -> SharedString {
    FONT_SANS_RESOLVED
        .get()
        .cloned()
        .unwrap_or_else(|| SharedString::from(SANS_DEFAULT))
}

pub fn font_mono() -> SharedString {
    FONT_MONO_RESOLVED
        .get()
        .cloned()
        .unwrap_or_else(|| SharedString::from(MONO_DEFAULT))
}

pub const TEXT_2XS: f32 = 10.5;
pub const TEXT_XS: f32 = 11.5;
pub const TEXT_SM: f32 = 12.0;
pub const TEXT_BASE: f32 = 13.0;
pub const TEXT_MD: f32 = 14.0;

/// Single source of truth for SunTools' Apple macOS Sequoia/Tahoe design tokens
/// in both Dark and Light appearances.
#[derive(Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    // Solid neutral shell surface
    pub shell_top: Hsla,
    // Translucent sidebar & main content stage
    pub sidebar: Hsla,
    pub sidebar_active: Hsla,
    pub stage: Hsla,
    pub stage_opaque: Hsla,
    // Surfaces & cards
    pub surface: Hsla,
    pub surface_raised: Hsla,
    pub surface_hover: Hsla,
    pub surface_active: Hsla,
    pub field_bg: Hsla,
    // Subtle Apple borderless filled controls
    pub fill_secondary: Hsla,
    pub fill_secondary_hover: Hsla,
    pub fill_tertiary: Hsla,
    // Refined modern Apple selection pill (elevated frosted glass / crisp white card)
    pub row_selected_bg: Hsla,
    pub row_selected_border: Hsla,
    // Borders & hairlines
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub border_strong: Hsla,
    // Ink hierarchy
    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_placeholder: Hsla,
    // Accents & semantics (`brand*` is the single primary-blue source for buttons and theme)
    pub brand: Hsla,
    pub brand_hover: Hsla,
    pub brand_active: Hsla,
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
    // Quiet keycap chip tokens
    pub keycap_bg: Hsla,
    pub keycap_border: Hsla,
    // Segmented control tokens
    pub seg_track: Hsla,
    pub seg_thumb: Hsla,
}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::from_dark(cx.theme().is_dark())
    }

    pub fn from_dark(is_dark: bool) -> Self {
        if is_dark {
            let brand: Hsla = rgb(0x3B82F6).into();
            let slate: Hsla = rgb(0x8B949E).into();
            let success: Hsla = rgb(0x22C55E).into();
            let warning: Hsla = rgb(0xF59E0B).into();
            let danger: Hsla = rgb(0xEF4444).into();
            Self {
                is_dark: true,
                shell_top: rgb(0x141518).into(),
                sidebar: rgb(0x101114).into(),
                sidebar_active: rgb(0x1E2128).into(),
                stage: rgb(0x141518).into(),
                stage_opaque: rgb(0x141518).into(),
                surface: rgb(0x1B1D22).into(),
                surface_raised: rgb(0x22252C).into(),
                surface_hover: Hsla::from(rgb(0xFFFFFF)).opacity(0.045),
                surface_active: Hsla::from(rgb(0xFFFFFF)).opacity(0.08),
                field_bg: rgb(0x101114).into(),
                fill_secondary: rgb(0x23262D).into(),
                fill_secondary_hover: rgb(0x2D313A).into(),
                fill_tertiary: rgb(0x1B1D22).into(),
                row_selected_bg: rgb(0x1E222B).into(),
                row_selected_border: rgb(0x2E3545).into(),
                border: rgb(0x262930).into(),
                border_subtle: rgb(0x202228).into(),
                border_strong: rgb(0x323640).into(),
                text: rgb(0xF1F3F5).into(),
                text_secondary: rgb(0xB4BAC4).into(),
                text_muted: rgb(0x7D8590).into(),
                text_placeholder: rgb(0x8993A1).into(),
                brand,
                brand_hover: rgb(0x2563EB).into(),
                brand_active: rgb(0x1D4ED8).into(),
                brand_text: rgb(0x60A5FA).into(),
                brand_soft: brand.opacity(0.14),
                brand_border: brand.opacity(0.45),
                quiet_slate: slate,
                quiet_slate_soft: Hsla::from(rgb(0xFFFFFF)).opacity(0.06),
                success,
                success_soft: success.opacity(0.14),
                warning,
                warning_soft: warning.opacity(0.14),
                danger,
                danger_soft: danger.opacity(0.14),
                keycap_bg: rgb(0x1E2026).into(),
                keycap_border: rgb(0x2E323B).into(),
                seg_track: rgb(0x101114).into(),
                seg_thumb: rgb(0x2A2E37).into(),
            }
        } else {
            let brand: Hsla = rgb(0x2563EB).into();
            let slate: Hsla = rgb(0x6B7280).into();
            let success: Hsla = rgb(0x16A34A).into();
            let warning: Hsla = rgb(0xD97706).into();
            let danger: Hsla = rgb(0xDC2626).into();
            Self {
                is_dark: false,
                shell_top: rgb(0xFFFFFF).into(),
                sidebar: rgb(0xF6F7F9).into(),
                sidebar_active: rgb(0xE8EBF0).into(),
                stage: rgb(0xF9FAFB).into(),
                stage_opaque: rgb(0xF9FAFB).into(),
                surface: rgb(0xFFFFFF).into(),
                surface_raised: rgb(0xFFFFFF).into(),
                surface_hover: Hsla::from(rgb(0x000000)).opacity(0.035),
                surface_active: Hsla::from(rgb(0x000000)).opacity(0.065),
                field_bg: rgb(0xF3F4F6).into(),
                fill_secondary: rgb(0xEFF1F4).into(),
                fill_secondary_hover: rgb(0xE3E6EB).into(),
                fill_tertiary: rgb(0xF3F4F6).into(),
                row_selected_bg: rgb(0xEFF6FF).into(),
                row_selected_border: rgb(0xBFDBFE).into(),
                border: rgb(0xE2E5EA).into(),
                border_subtle: rgb(0xEAECEF).into(),
                border_strong: rgb(0xD1D5DB).into(),
                text: rgb(0x111827).into(),
                text_secondary: rgb(0x374151).into(),
                text_muted: rgb(0x6B7280).into(),
                text_placeholder: rgb(0x636C7A).into(),
                brand,
                brand_hover: rgb(0x1D4ED8).into(),
                brand_active: rgb(0x1E40AF).into(),
                brand_text: rgb(0x1D4ED8).into(),
                brand_soft: brand.opacity(0.09),
                brand_border: rgb(0x93C5FD).into(),
                quiet_slate: slate,
                quiet_slate_soft: Hsla::from(rgb(0x000000)).opacity(0.045),
                success,
                success_soft: success.opacity(0.10),
                warning,
                warning_soft: warning.opacity(0.10),
                danger,
                danger_soft: danger.opacity(0.10),
                keycap_bg: rgb(0xF3F4F6).into(),
                keycap_border: rgb(0xDCDFE5).into(),
                seg_track: rgb(0xECEEF2).into(),
                seg_thumb: rgb(0xFFFFFF).into(),
            }
        }
    }
}

/// Applies the Apple macOS Sequoia palette and Xcode syntax colors onto `gpui-component`'s
/// global `Theme` via `Theme::update` so `Theme::tokens` and the Base layer stay reconciled.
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
    let sans = font_sans();
    let mono = font_mono();

    Theme::update(cx, |theme| {
        theme.font_family = sans;
        theme.mono_font_family = mono;
        theme.radius = px(RADIUS_CONTROL);
        theme.radius_lg = px(RADIUS_PANEL);
        theme.shadow = true;

        theme.colors.background = p.seg_thumb;
        theme.colors.foreground = p.text;
        theme.colors.muted = p.surface_raised;
        theme.colors.muted_foreground = p.text_placeholder;
        theme.colors.secondary = p.fill_secondary;
        theme.colors.secondary_hover = p.fill_secondary_hover;
        theme.colors.secondary_foreground = p.text;
        theme.colors.border = p.border;
        theme.colors.input = p.border;
        theme.colors.ring = p.brand.opacity(0.50);
        theme.colors.accent = p.surface_active;
        theme.colors.accent_foreground = p.text;
        theme.colors.list = Hsla::transparent_black();
        theme.colors.list_hover = p.surface_hover;
        theme.colors.list_active = p.surface_active;
        theme.colors.list_active_border = p.brand_border;
        theme.colors.popover = p.surface_raised;
        theme.colors.title_bar = p.stage_opaque;
        theme.colors.tab_bar = Hsla::transparent_black();
        theme.colors.tab_bar_segmented = p.seg_track;
        theme.colors.tab_active = p.seg_thumb;
        theme.colors.tab_active_foreground = p.text;
        theme.colors.tab_foreground = p.text_muted;
        theme.colors.success = p.success;
        theme.colors.warning = p.warning;
        theme.colors.danger = p.danger;
        theme.colors.info = p.brand;
        theme.colors.caret = p.brand;
        theme.colors.drag_border = p.brand;
        theme.colors.selection = p.brand.opacity(if is_dark { 0.30 } else { 0.20 });
        theme.colors.link = p.brand_text;
        theme.colors.link_hover = p.brand;
        theme.colors.link_active = p.brand;
        theme.colors.scrollbar = Hsla::transparent_black();
        theme.colors.scrollbar_thumb = if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.20)
        } else {
            Hsla::from(rgb(0x000000)).opacity(0.18)
        };
        theme.colors.scrollbar_thumb_hover = if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.36)
        } else {
            Hsla::from(rgb(0x000000)).opacity(0.34)
        };

        let pri = p.brand;
        let pri_hover = p.brand_hover;
        let pri_active = p.brand_active;
        let pri_fg: Hsla = rgb(0xFFFFFF).into();
        theme.colors.primary = pri;
        theme.colors.primary_hover = pri_hover;
        theme.colors.primary_active = pri_active;
        theme.colors.primary_foreground = pri_fg;
        theme.colors.button_primary = pri;
        theme.colors.button_primary_hover = pri_hover;
        theme.colors.button_primary_active = pri_active;
        theme.colors.button_primary_foreground = pri_fg;
        theme.colors.button_hover = p.fill_secondary;
        theme.colors.button_active = p.fill_secondary_hover;
        theme.colors.button_foreground = p.text;
        theme.colors.switch = if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.18)
        } else {
            Hsla::from(rgb(0x000000)).opacity(0.14)
        };
        theme.colors.switch_thumb = rgb(0xFFFFFF).into();

        // Crisp GitHub-inspired Dark / Light editor & syntax colors.
        let hl = Arc::make_mut(&mut theme.highlight_theme);
        hl.style.editor_background = Some(if is_dark {
            rgb(0x111215).into()
        } else {
            rgb(0xFFFFFF).into()
        });
        hl.style.editor_foreground = Some(p.text);
        hl.style.editor_gutter_background = Some(if is_dark {
            rgb(0x111215).into()
        } else {
            rgb(0xFFFFFF).into()
        });
        hl.style.editor_active_line = Some(if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.03)
        } else {
            p.brand.opacity(0.035)
        });
        hl.style.editor_line_number = Some(p.text_placeholder);
        hl.style.editor_active_line_number = Some(p.text_secondary);

        let syn = |hex: &str| serde_json::from_value(serde_json::json!({ "color": hex })).ok();
        if is_dark {
            hl.style.syntax.string = syn("#A5D6FF");
            hl.style.syntax.string_special = syn("#A5D6FF");
            hl.style.syntax.string_escape = syn("#79C0FF");
            hl.style.syntax.property = syn("#7EE787");
            hl.style.syntax.number = syn("#F2CC60");
            hl.style.syntax.boolean = syn("#FF7B72");
            hl.style.syntax.constant = syn("#FF7B72");
            hl.style.syntax.keyword = syn("#FF7B72");
            hl.style.syntax.comment = syn("#6E7681");
            hl.style.syntax.punctuation = syn("#8B949E");
            hl.style.syntax.punctuation_bracket = syn("#8B949E");
            hl.style.syntax.punctuation_delimiter = syn("#8B949E");
        } else {
            hl.style.syntax.string = syn("#0A3069");
            hl.style.syntax.string_special = syn("#0A3069");
            hl.style.syntax.string_escape = syn("#0550AE");
            hl.style.syntax.property = syn("#116329");
            hl.style.syntax.number = syn("#953800");
            hl.style.syntax.boolean = syn("#CF222E");
            hl.style.syntax.constant = syn("#CF222E");
            hl.style.syntax.keyword = syn("#CF222E");
            hl.style.syntax.comment = syn("#6E7781");
            hl.style.syntax.punctuation = syn("#6B7280");
            hl.style.syntax.punctuation_bracket = syn("#6B7280");
            hl.style.syntax.punctuation_delimiter = syn("#6B7280");
        }
    });
    is_dark
}

// ============================================================================
// Tactile Apple macOS Sequoia UI Primitives (borderless filled, pill, glass)
// ============================================================================

/// Clean, flat, tactile primary CTA button.
pub fn apple_primary_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    let bg = p.brand;
    let hover = p.brand_hover;
    let active = p.brand_active;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(12.))
        .rounded(px(6.))
        .bg(bg)
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(active))
        .cursor_pointer()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xFFFFFF))
        .whitespace_nowrap()
        .child(label.into())
}

/// Crisp bordered secondary button.
pub fn apple_filled_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    let hover = p.fill_secondary_hover;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(6.))
        .bg(p.fill_secondary)
        .border_1()
        .border_color(p.border)
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text)
        .whitespace_nowrap()
        .child(label.into())
}

/// Compact ghost button with leading icon + short label (clearer than bare ambiguous icons).
pub fn icon_label_btn(
    id: impl Into<ElementId>,
    icon: LucideIcon,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    ghost_button(id, p)
        .child(Icon::new(icon).size(px(13.5)).text_color(p.text_muted))
        .child(label.into())
}

/// Quiet borderless ghost toolbar button.
pub fn apple_ghost_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    ghost_button(id, p).child(label.into())
}

fn ghost_button(id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
    let hover = p.fill_secondary;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(28.))
        .px(px(9.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .whitespace_nowrap()
}

/// Attaches a `gpui-component` tooltip to any `Stateful<Div>`.
pub fn with_tip(el: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    let tip: SharedString = text.into();
    el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

/// Compact 28×28 borderless icon button for headers and toolbars.
pub fn apple_icon_btn(id: impl Into<ElementId>, icon: LucideIcon, p: &Palette) -> Stateful<Div> {
    let hover = p.fill_secondary;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .flex_shrink_0()
        .child(Icon::new(icon).size(px(15.)).text_color(p.text_secondary))
}

/// Crisp flat filter / algorithm toggle chip.
pub fn apple_pill_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    p: &Palette,
) -> Stateful<Div> {
    let hover = if active {
        p.brand_soft
    } else {
        p.fill_secondary_hover
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(25.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(if active { p.brand_border } else { p.border })
        .bg(if active {
            p.brand_soft
        } else {
            p.fill_tertiary
        })
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .text_size(px(TEXT_XS))
        .font_weight(if active {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        })
        .text_color(if active {
            p.brand_text
        } else {
            p.text_secondary
        })
        .whitespace_nowrap()
        .child(label.into())
}

/// Clean recessed field wrapper (hosts a borderless `appearance(false)` `Input` or `Textarea`).
pub fn apple_field_shell(p: &Palette) -> Div {
    div()
        .rounded(px(6.))
        .bg(p.field_bg)
        .border_1()
        .border_color(p.border)
}

/// A drag surface for a frameless window. Windows asks for the non-client hit
/// before dispatching mouse events, so interactive children must use `.occlude()`.
pub(crate) fn window_drag_region() -> Div {
    #[cfg(target_os = "windows")]
    {
        div().window_control_area(WindowControlArea::Drag)
    }
    #[cfg(not(target_os = "windows"))]
    {
        div().on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
    }
}

/// Tool header height for the given hosting mode (see [`apple_tool_header_pr`]).
pub fn tool_header_h(embedded: bool) -> f32 {
    if embedded {
        TOOL_HEADER_H
    } else {
        DETACHED_TOOL_HEADER_H
    }
}

/// Unified tool header reserving [`EMBEDDED_HEADER_PR`] for the launcher's detach + close buttons.
pub fn apple_tool_header(embedded: bool, p: &Palette) -> Div {
    apple_tool_header_pr(embedded, EMBEDDED_HEADER_PR, p)
}

/// Unified tool header with an explicit right padding for the embedded case.
///
/// - `embedded == true`: `52px` bar inside the frameless launcher; it doubles as the window drag
///   region and reserves `right_pad` for the launcher's floating buttons (use
///   [`EMBEDDED_HEADER_PR`] or [`EMBEDDED_HEADER_PR_NO_DETACH`]).
/// - `embedded == false`: the tool sits in its own window with a native titlebar, so this is a
///   compact `44px` toolbar that is not draggable and ignores `right_pad` (no floating buttons).
pub fn apple_tool_header_pr(embedded: bool, right_pad: f32, p: &Palette) -> Div {
    let bar = if embedded {
        window_drag_region()
    } else {
        div()
    };
    bar.flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(SPACE_3))
        .h(px(tool_header_h(embedded)))
        .pl(px(SPACE_5))
        .border_b_1()
        .border_color(p.border_subtle)
        .pr(px(if embedded { right_pad } else { SPACE_4 }))
}

/// Quiet minimalist macOS keycap badge (soft translucent tint, never bulky).
pub fn kbd_chip(label: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(19.))
        .h(px(19.))
        .px(px(5.5))
        .rounded(px(RADIUS_CHIP))
        .bg(p.keycap_bg)
        .border_1()
        .border_color(p.keycap_border)
        .text_color(p.text_muted)
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .font_family(font_mono())
        .child(label.into())
}

/// Soft ambient shadow for floating HUD cards (toast, screenshot toolbar, magnifier).
pub fn floating_shadow(p: &Palette) -> Vec<BoxShadow> {
    let alpha = if p.is_dark { 0.44 } else { 0.09 };
    let tight = if p.is_dark { 0.28 } else { 0.05 };
    vec![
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
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_muted)
        .child(text.into())
}

/// Crisp flat card surface with sharp 1px hairline border (no muddy multi-layer drop shadows).
pub fn surface_card(p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(SPACE_4))
        .rounded(px(10.))
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
}

/// Persistent inline error notice placed beside the failing field or panel.
pub fn inline_error(msg: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .px(px(SPACE_3))
        .py(px(SPACE_2))
        .rounded(px(RADIUS_ITEM))
        .bg(p.danger_soft)
        .text_color(p.danger)
        .text_size(px(TEXT_SM))
        .child(
            Icon::new(LucideIcon::CircleAlert)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(p.danger),
        )
        .child(div().flex_1().min_w_0().child(msg.into()))
}

/// Compact semantic status badge.
pub fn status_badge(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(5.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(TEXT_2XS + 0.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(label.into())
}

/// Prefer the space below a selection. If neither side fits, stay inside the crop.
pub fn toolbar_top(y: f32, height: f32, bar_height: f32, viewport_height: f32) -> f32 {
    let pad = OVERLAY_EDGE_PAD;
    let max_y = (viewport_height - bar_height - pad).max(pad);
    let below = y + height + OVERLAY_GAP;
    let above = y - bar_height - OVERLAY_GAP;
    if below <= max_y {
        below
    } else if above >= pad {
        above
    } else {
        (y + height - bar_height - OVERLAY_GAP).clamp(pad, max_y)
    }
}

/// Places a pointer-following floating box with 24px flip hysteresis so it never jitters near edges.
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

/// Arrow keys wrap, whereas paging stops at the first or last result.
pub(crate) fn result_index(current: usize, len: usize, key: &str, rows: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let i = current.min(len - 1);
    let page = rows.saturating_sub(1).max(1);
    Some(match key {
        "up" => {
            if i == 0 {
                len - 1
            } else {
                i - 1
            }
        }
        "down" => (i + 1) % len,
        "pageup" => i.saturating_sub(page),
        "pagedown" => i.saturating_add(page).min(len - 1),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        DETACHED_TOOL_HEADER_H, Palette, TOOL_HEADER_H, font_mono, font_sans, result_index,
        tool_header_h,
    };

    #[test]
    fn paging_keeps_one_row_of_context_and_does_not_wrap() {
        assert_eq!(result_index(0, 0, "down", 5), None);
        assert_eq!(result_index(0, 10, "up", 5), Some(9));
        assert_eq!(result_index(9, 10, "down", 5), Some(0));
        assert_eq!(result_index(2, 10, "pagedown", 5), Some(6));
        assert_eq!(result_index(9, 10, "pagedown", 5), Some(9));
        assert_eq!(result_index(1, 10, "pageup", 5), Some(0));
        assert_eq!(result_index(1, 10, "left", 5), None);
    }

    #[test]
    fn fallback_fonts_and_header_metrics_are_valid_without_init() {
        let sans = font_sans();
        let mono = font_mono();
        assert!(!sans.is_empty());
        assert!(!mono.is_empty());
        assert_ne!(sans.as_ref(), ".SystemUIFont");
        assert_eq!(tool_header_h(true), TOOL_HEADER_H);
        assert_eq!(tool_header_h(false), DETACHED_TOOL_HEADER_H);
        for dark in [false, true] {
            let p = Palette::from_dark(dark);
            assert_ne!(p.brand, p.brand_hover);
            assert_ne!(p.brand_hover, p.brand_active);
        }
    }
}
