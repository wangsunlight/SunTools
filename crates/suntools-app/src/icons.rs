use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::*;
use suntools_plugin::ItemKind;

pub fn resolve_icon(name: Option<&str>) -> LucideIcon {
    match name.unwrap_or("sparkles") {
        "braces" => LucideIcon::Braces,
        "scissors" => LucideIcon::Scissors,
        "key-round" => LucideIcon::KeyRound,
        "folder-search" => LucideIcon::FolderSearch,
        "calculator" => LucideIcon::Calculator,
        "clock" => LucideIcon::Clock,
        "terminal" => LucideIcon::Terminal,
        "app-window" => LucideIcon::AppWindow,
        "folder" => LucideIcon::Folder,
        "file" => LucideIcon::File,
        "lock" => LucideIcon::Lock,
        "moon" => LucideIcon::Moon,
        "trash-2" => LucideIcon::Trash,
        "sun-moon" => LucideIcon::SunMoon,
        "eye" => LucideIcon::Eye,
        "rotate-cw" => LucideIcon::RotateCw,
        "power" => LucideIcon::Power,
        "globe" => LucideIcon::Globe,
        "palette" => LucideIcon::Palette,
        "search" => LucideIcon::Search,
        "settings" => LucideIcon::Settings,
        "dices" => LucideIcon::Dices,
        "regex" => LucideIcon::Regex,
        "file-diff" => LucideIcon::FileDiff,
        "qr-code" => LucideIcon::QrCode,
        "scan-text" => LucideIcon::ScanText,
        "pin" => LucideIcon::Pin,
        "shield" => LucideIcon::Shield,
        _ => LucideIcon::Sparkles,
    }
}

/// Returns restrained semantic accent hex `(dark_fg, light_fg)` for flat-tinted precision icons.
pub fn icon_accent(kind: ItemKind, icon_name: Option<&str>) -> (u32, u32) {
    match (kind, icon_name.unwrap_or("")) {
        (_, "braces") => (0xF59E0B, 0xD97706),    // amber
        (_, "scissors") => (0xF43F5E, 0xE11D48),  // rose
        (_, "key-round") => (0x10B981, 0x059669), // emerald
        (_, "folder-search") | (_, "folder") => (0x3B82F6, 0x2563EB), // blue
        (_, "clock") => (0xA855F7, 0x7C3AED),     // violet
        (_, "calculator") => (0xF59E0B, 0xD97706), // amber
        (_, "globe") => (0x06B6D4, 0x0891B2),     // cyan
        (_, "palette") => (0xEC4899, 0xDB2777),   // pink
        (_, "dices") => (0xF97316, 0xEA580C),     // orange
        (_, "regex") => (0x8B5CF6, 0x7C3AED),     // violet
        (_, "file-diff") => (0x0EA5E9, 0x0284C7), // sky
        (_, "qr-code") => (0x14B8A6, 0x0D9488),   // teal
        (_, "settings") => (0x9CA3AF, 0x4B5563),  // slate
        (ItemKind::App, _) => (0x6366F1, 0x4F46E5), // indigo
        (ItemKind::File, _) => (0x9CA3AF, 0x6B7280), // slate
        (ItemKind::System, _) => (0x9CA3AF, 0x4B5563), // slate
        _ => (0x3B82F6, 0x2563EB),                // blue
    }
}

/// Renders a crisp flat-tinted icon badge (no glossy gradients or muddy drop shadows).
pub fn render_tinted_badge(size_px: f32, accent_hex: u32, icon: LucideIcon, is_dark: bool) -> Div {
    let radius = (size_px * 0.24).clamp(5.0, 10.0).round();
    let icon_sz = (size_px * 0.50).round();
    let tint: Hsla = rgb(accent_hex).into();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(px(radius))
        .bg(tint.opacity(if is_dark { 0.14 } else { 0.10 }))
        .border_1()
        .border_color(tint.opacity(if is_dark { 0.24 } else { 0.18 }))
        .flex_shrink_0()
        .child(Icon::new(icon).size(px(icon_sz)).text_color(tint))
}

/// Crisp SunTools brand mark tile.
pub fn render_app_logo_tile(size_px: f32) -> Div {
    let radius = (size_px * 0.26).clamp(4.0, 7.0).round();
    let icon_sz = (size_px * 0.56).round();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size_px))
        .rounded(px(radius))
        .bg(rgb(0x2563EB))
        .flex_shrink_0()
        .child(
            Icon::new(LucideIcon::Sun)
                .size(px(icon_sz))
                .text_color(rgb(0xFFFFFF)),
        )
}

/// Renders a sized badge for a search item or clipboard banner (solid swatch for HEX colors).
pub fn render_item_badge_sized(
    size_px: f32,
    kind: ItemKind,
    icon_name: Option<&str>,
    hex_swatch: Option<&str>,
    is_dark: bool,
) -> Div {
    render_item_badge_with_path(size_px, kind, icon_name, None, hex_swatch, is_dark)
}

/// Renders a sized badge, preferring an extracted native PNG icon on disk when available (V02-06).
pub fn render_item_badge_with_path(
    size_px: f32,
    kind: ItemKind,
    icon_name: Option<&str>,
    icon_path: Option<&str>,
    hex_swatch: Option<&str>,
    is_dark: bool,
) -> Div {
    let radius = (size_px * 0.24).clamp(5.0, 10.0).round();
    if let Some(hex) = hex_swatch.and_then(parse_hex_rgb) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size_px))
            .rounded(px(radius))
            .bg(rgb(hex))
            .border_1()
            .border_color(if is_dark {
                Hsla::from(rgb(0xFFFFFF)).opacity(0.24)
            } else {
                Hsla::from(rgb(0x000000)).opacity(0.16)
            })
            .flex_shrink_0();
    }
    if let Some(raw_path) = icon_path
        && !raw_path.is_empty()
    {
        let p = std::path::PathBuf::from(raw_path);
        return div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size_px))
            .rounded(px(radius))
            .overflow_hidden()
            .flex_shrink_0()
            .child(
                img(p)
                    .size(px((size_px - 2.0).max(16.0)))
                    .object_fit(ObjectFit::Contain)
                    .with_fallback({
                        let icon = resolve_icon(icon_name);
                        let (dark_fg, light_fg) = icon_accent(kind, icon_name);
                        let accent = if is_dark { dark_fg } else { light_fg };
                        move || {
                            render_tinted_badge(size_px, accent, icon, is_dark).into_any_element()
                        }
                    }),
            );
    }
    let (dark_fg, light_fg) = icon_accent(kind, icon_name);
    let accent = if is_dark { dark_fg } else { light_fg };
    render_tinted_badge(size_px, accent, resolve_icon(icon_name), is_dark)
}

/// Renders a subtle 24×24 neutral-tinted icon badge for settings rows.
pub fn render_setting_icon(icon: LucideIcon, is_dark: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(6.))
        .bg(if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.06)
        } else {
            Hsla::from(rgb(0x000000)).opacity(0.045)
        })
        .border_1()
        .border_color(if is_dark {
            Hsla::from(rgb(0xFFFFFF)).opacity(0.07)
        } else {
            Hsla::from(rgb(0x000000)).opacity(0.06)
        })
        .flex_shrink_0()
        .child(Icon::new(icon).size(px(13.5)).text_color(if is_dark {
            rgb(0xB4BAC4)
        } else {
            rgb(0x4B5563)
        }))
}

fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let s = raw.trim().strip_prefix('#')?;
    match s.len() {
        3 | 4 => {
            let b = s.as_bytes();
            let expand = |c: u8| -> Option<u32> {
                let v = (c as char).to_digit(16)?;
                Some(v * 17)
            };
            Some((expand(b[0])? << 16) | (expand(b[1])? << 8) | (expand(b[2])?))
        }
        6 | 8 => u32::from_str_radix(&s[..6], 16).ok(),
        _ => None,
    }
}

pub fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Inline => "即时结果",
        ItemKind::SmartTool => "智能推荐",
        ItemKind::Tool => "工具",
        ItemKind::App => "应用",
        ItemKind::File => "文件",
        ItemKind::System => "系统命令",
    }
}
