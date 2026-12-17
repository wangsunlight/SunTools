use crate::ui::RADIUS_ITEM;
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
        _ => LucideIcon::Sparkles,
    }
}

pub fn badge_colors(kind: ItemKind, icon_name: Option<&str>) -> (Hsla, Hsla, Hsla) {
    let hex_fg = match (kind, icon_name.unwrap_or("")) {
        (_, "braces") => 0xEAB308u32,                        // warm amber
        (_, "scissors") => 0xF43F5Eu32,                      // refined rose
        (_, "key-round") => 0x10B981u32,                     // emerald
        (_, "folder-search") | (_, "folder") => 0x0EA5E9u32, // sky
        (_, "clock") => 0x8B5CF6u32,                         // violet
        (_, "calculator") => 0xF97316u32,                    // orange
        (_, "globe") => 0x3B82F6u32,                         // blue
        (ItemKind::App, _) => 0x6366F1u32,                   // indigo
        (ItemKind::File, _) => 0x64748Bu32,                  // slate
        (ItemKind::System, _) => 0x71717Au32,
        _ => 0xF59E0Bu32,
    };
    let fg: Hsla = rgb(hex_fg).into();
    let top = fg.opacity(0.18);
    let bot = fg.opacity(0.09);
    (top, bot, fg)
}

/// Tactile tinted 32×32 icon tile on the 4px grid (`RADIUS_ITEM = 8`) with subtle gradient & border.
pub fn render_item_badge(kind: ItemKind, icon_name: Option<&str>, hex_swatch: Option<&str>) -> Div {
    if let Some(hex) = hex_swatch.and_then(parse_hex_rgb) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(px(RADIUS_ITEM))
            .bg(rgb(hex))
            .border_1()
            .border_color(Hsla::from(rgb(0xFFFFFF)).opacity(0.24))
            .flex_shrink_0();
    }

    let (top, bot, fg) = badge_colors(kind, icon_name);
    let icon = resolve_icon(icon_name);
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(32.))
        .rounded(px(RADIUS_ITEM))
        .bg(linear_gradient(
            180.,
            linear_color_stop(top, 0.),
            linear_color_stop(bot, 1.),
        ))
        .border_1()
        .border_color(fg.opacity(0.22))
        .text_color(fg)
        .flex_shrink_0()
        .child(Icon::new(icon).size(px(16.)).text_color(fg))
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
            Some((expand(b[0])? << 16) | (expand(b[1])? << 8) | expand(b[2])?)
        }
        6 | 8 => u32::from_str_radix(&s[..6], 16).ok(),
        _ => None,
    }
}

pub fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Inline => "即时",
        ItemKind::SmartTool => "智能推荐",
        ItemKind::Tool => "工具",
        ItemKind::App => "应用",
        ItemKind::File => "文件",
        ItemKind::System => "系统",
    }
}
