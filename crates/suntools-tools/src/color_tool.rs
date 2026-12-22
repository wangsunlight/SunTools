use serde_json::json;
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ParsedColor {
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn to_hex_rgb(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    // Three decimals keep the rounding error below half an 8-bit alpha step.
    fn css_alpha(self) -> f32 {
        (self.a as f32 / 255.0 * 1000.0).round() / 1000.0
    }

    pub fn to_rgb(self) -> String {
        if self.a == 255 {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        } else {
            let af = self.css_alpha();
            format!("rgba({}, {}, {}, {af})", self.r, self.g, self.b)
        }
    }

    pub fn to_hsl(self) -> String {
        let (h, s, l) = rgb_to_hsl(self.r, self.g, self.b);
        if self.a == 255 {
            format!("hsl({h}, {s}%, {l}%)")
        } else {
            let af = self.css_alpha();
            format!("hsla({h}, {s}%, {l}%, {af})")
        }
    }

    pub fn nearest_tailwind(self) -> (&'static str, &'static str) {
        let mut best = TAILWIND_PALETTE[0];
        let mut best_dist = u64::MAX;
        for entry in TAILWIND_PALETTE {
            let (tr, tg, tb) = entry.2;
            // Redmean perceptual approximation.
            let rmean = (self.r as i64 + tr as i64) / 2;
            let dr = self.r as i64 - tr as i64;
            let dg = self.g as i64 - tg as i64;
            let db = self.b as i64 - tb as i64;
            let dist = ((((512 + rmean) * dr * dr) >> 8)
                + 4 * dg * dg
                + (((767 - rmean) * db * db) >> 8)) as u64;
            if dist < best_dist {
                best_dist = dist;
                best = *entry;
            }
        }
        (best.0, best.1)
    }
}

pub fn parse_hex_color(input: &str) -> Option<ParsedColor> {
    let hex = input.trim().strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let step = if hex.len() <= 4 { 1 } else { 2 };
    let channel = |i: usize| {
        let offset = i * step;
        let v = u8::from_str_radix(&hex[offset..offset + step], 16).ok()?;
        Some(if step == 1 { v * 17 } else { v })
    };
    Some(ParsedColor {
        r: channel(0)?,
        g: channel(1)?,
        b: channel(2)?,
        a: if hex.len() == 4 * step {
            channel(3)?
        } else {
            255
        },
    })
}

pub fn parse_color(input: &str) -> Option<ParsedColor> {
    let s = input.trim();
    if s.len() > 64 {
        return None;
    }
    if s.starts_with('#') {
        return parse_hex_color(s);
    }
    // Check the function name before splitting or allocating for potentially large pastes.
    let name = s.get(..3)?;
    let rgb = name.eq_ignore_ascii_case("rgb");
    if !rgb && !name.eq_ignore_ascii_case("hsl") {
        return None;
    }
    let rest = &s[3..];
    let inner = rest
        .strip_prefix(['a', 'A'])
        .unwrap_or(rest)
        .strip_prefix('(')?
        .strip_suffix(')')?;
    let (parts, alpha) = split_color_components(inner)?;
    let a = match alpha {
        Some(value) => parse_alpha(value)?,
        None => 255,
    };
    let (r, g, b) = if rgb {
        (
            parts[0].parse().ok()?,
            parts[1].parse().ok()?,
            parts[2].parse().ok()?,
        )
    } else {
        let hue = parts[0];
        let h: f32 = match hue.split_at_checked(hue.len().saturating_sub(3)) {
            Some((value, unit)) if unit.eq_ignore_ascii_case("deg") => value,
            _ => hue,
        }
        .parse()
        .ok()?;
        let percent = |text: &str| text.strip_suffix('%').unwrap_or(text).parse::<f32>().ok();
        let sat = percent(parts[1])?;
        let lit = percent(parts[2])?;
        if !h.is_finite() || !(0.0..=100.0).contains(&sat) || !(0.0..=100.0).contains(&lit) {
            return None;
        }
        hsl_to_rgb(h, sat / 100.0, lit / 100.0)
    };
    Some(ParsedColor { r, g, b, a })
}

/// Splits CSS comma syntax and space-separated syntax with an optional alpha channel.
fn split_color_components(inner: &str) -> Option<([&str; 3], Option<&str>)> {
    if inner.contains(',') {
        let mut parts = inner.split(',').map(str::trim);
        let channels = [parts.next()?, parts.next()?, parts.next()?];
        let alpha = parts.next();
        return parts.next().is_none().then_some((channels, alpha));
    }
    let (channels, alpha) = match inner.split_once('/') {
        Some((channels, alpha)) => (channels, Some(alpha.trim())),
        None => (inner, None),
    };
    let mut parts = channels.split_whitespace();
    let channels = [parts.next()?, parts.next()?, parts.next()?];
    parts.next().is_none().then_some((channels, alpha))
}

fn parse_alpha(s: &str) -> Option<u8> {
    if let Some(pct) = s.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        if !v.is_finite() || !(0.0..=100.0).contains(&v) {
            return None;
        }
        Some(((v / 100.0) * 255.0).round() as u8)
    } else {
        let v: f32 = s.trim().parse().ok()?;
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return None;
        }
        Some((v * 255.0).round() as u8)
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let l = (max + min) * 0.5;
    let s = if d == 0.0 {
        0.0
    } else {
        d / (1.0 - (2.0 * l - 1.0).abs())
    };
    let h = if d == 0.0 {
        0.0
    } else if (max - rf).abs() < f32::EPSILON {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if (max - gf).abs() < f32::EPSILON {
        60.0 * ((bf - rf) / d + 2.0)
    } else {
        60.0 * ((rf - gf) / d + 4.0)
    };
    let round = |v: f32| (v * 100.0).round() / 100.0;
    (round(h), round(s * 100.0), round(l * 100.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Core Tailwind CSS palette subset for perceptual nearest-color matching.
const TAILWIND_PALETTE: &[(&str, &str, (u8, u8, u8))] = &[
    ("black", "#000000", (0, 0, 0)),
    ("white", "#FFFFFF", (255, 255, 255)),
    ("slate-100", "#F1F5F9", (241, 245, 249)),
    ("slate-300", "#CBD5E1", (203, 213, 225)),
    ("slate-500", "#64748B", (100, 116, 139)),
    ("slate-700", "#334155", (51, 65, 85)),
    ("slate-900", "#0F172A", (15, 23, 42)),
    ("gray-100", "#F3F4F6", (243, 244, 246)),
    ("gray-300", "#D1D5DB", (209, 213, 219)),
    ("gray-500", "#6B7280", (107, 114, 128)),
    ("gray-700", "#374151", (55, 65, 81)),
    ("gray-900", "#111827", (17, 24, 39)),
    ("zinc-200", "#E4E4E7", (228, 228, 231)),
    ("zinc-500", "#71717A", (113, 113, 122)),
    ("zinc-800", "#27272A", (39, 39, 42)),
    ("zinc-950", "#09090B", (9, 9, 11)),
    ("red-300", "#FCA5A5", (252, 165, 165)),
    ("red-500", "#EF4444", (239, 68, 68)),
    ("red-600", "#DC2626", (220, 38, 38)),
    ("red-800", "#991B1B", (153, 27, 27)),
    ("orange-400", "#FB923C", (251, 146, 60)),
    ("orange-500", "#F97316", (249, 115, 22)),
    ("orange-600", "#EA580C", (234, 88, 12)),
    ("amber-400", "#FBBF24", (251, 191, 36)),
    ("amber-500", "#F59E0B", (245, 158, 11)),
    ("amber-600", "#D97706", (217, 119, 6)),
    ("yellow-300", "#FDE047", (253, 224, 71)),
    ("yellow-400", "#FACC15", (250, 204, 21)),
    ("yellow-500", "#EAB308", (234, 179, 8)),
    ("lime-500", "#84CC16", (132, 204, 22)),
    ("green-400", "#4ADE80", (74, 222, 128)),
    ("green-500", "#22C55E", (34, 197, 94)),
    ("green-600", "#16A34A", (22, 163, 74)),
    ("green-800", "#166534", (22, 101, 52)),
    ("emerald-500", "#10B981", (16, 185, 129)),
    ("emerald-600", "#059669", (5, 150, 105)),
    ("teal-500", "#14B8A6", (20, 184, 166)),
    ("teal-600", "#0D9488", (13, 148, 136)),
    ("cyan-400", "#22D3EE", (34, 211, 238)),
    ("cyan-500", "#06B6D4", (6, 182, 212)),
    ("cyan-600", "#0891B2", (8, 145, 178)),
    ("sky-400", "#38BDF8", (56, 189, 248)),
    ("sky-500", "#0EA5E9", (14, 165, 233)),
    ("sky-600", "#0284C7", (2, 132, 199)),
    ("blue-300", "#93C5FD", (147, 197, 253)),
    ("blue-400", "#60A5FA", (96, 165, 250)),
    ("blue-500", "#3B82F6", (59, 130, 246)),
    ("blue-600", "#2563EB", (37, 99, 235)),
    ("blue-700", "#1D4ED8", (29, 78, 216)),
    ("blue-900", "#1E3A8A", (30, 58, 138)),
    ("indigo-400", "#818CF8", (129, 140, 248)),
    ("indigo-500", "#6366F1", (99, 102, 241)),
    ("indigo-600", "#4F46E5", (79, 70, 229)),
    ("violet-500", "#8B5CF6", (139, 92, 246)),
    ("violet-600", "#7C3AED", (124, 58, 237)),
    ("purple-500", "#A855F7", (168, 85, 247)),
    ("purple-600", "#9333EA", (147, 51, 234)),
    ("fuchsia-500", "#D946EF", (217, 70, 239)),
    ("pink-400", "#F472B6", (244, 114, 182)),
    ("pink-500", "#EC4899", (236, 72, 153)),
    ("pink-600", "#DB2777", (219, 39, 119)),
    ("rose-500", "#F43F5E", (244, 63, 94)),
    ("rose-600", "#E11D48", (225, 29, 72)),
];

pub struct ColorToolProvider {
    manifest: PluginManifest,
}

impl Default for ColorToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ColorToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builtin(
                "builtin.color",
                "palette",
                suntools_plugin::builtin::features("builtin.color"),
            ),
        }
    }
}

impl ToolProvider for ColorToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let input = query.text;
        let Some(c) =
            parse_color(crate::command_argument(input, &["color", "颜色"]).unwrap_or(input))
        else {
            return Vec::new();
        };
        let swatch = c.to_hex_rgb();
        let hex = c.to_hex();
        let rgb = c.to_rgb();
        let hsl = c.to_hsl();
        let (tw_name, tw_hex) = c.nearest_tailwind();
        let row = |id: &str, val: String, sub: String, score: f64| SearchItem {
            id: id.into(),
            plugin_id: "builtin.color".into(),
            feature_code: "color.convert".into(),
            kind: ItemKind::Inline,
            title: val,
            subtitle: Some(sub),
            icon: Some("palette".into()),
            icon_path: None,
            score,
            payload: json!({
                "color": swatch,
                "hex": hex,
                "rgb": rgb,
                "hsl": hsl,
                "tailwind": tw_name,
            }),
        };
        vec![
            row(
                "color:hex",
                hex.clone(),
                "HEX 色值 · 回车复制".into(),
                2460.0,
            ),
            row(
                "color:rgb",
                rgb.clone(),
                "RGB 色值 · 回车复制".into(),
                2440.0,
            ),
            row(
                "color:hsl",
                hsl.clone(),
                "HSL 色值 · 回车复制".into(),
                2420.0,
            ),
            row(
                "color:tw",
                tw_name.to_string(),
                format!("最接近 Tailwind 色（{tw_hex}）· 回车复制"),
                2400.0,
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_shorthand_and_alpha_are_shared_with_ui_swatches() {
        for (input, expected) in [
            ("#AbC", "#AABBCC"),
            ("#cB37", "#CCBB3377"),
            ("#abcdef", "#ABCDEF"),
            (" #12ab3400 ", "#12AB3400"),
        ] {
            let parsed = parse_hex_color(input).unwrap();
            assert_eq!(parsed.to_hex(), expected);
            assert_eq!(parse_color(input), Some(parsed));
        }
        for invalid in [
            "#12",
            "aabbcc",
            "#g00",
            "#FF0000ZZ",
            "#12é",
            "#+00000",
            "#aabbccddd",
        ] {
            assert!(parse_hex_color(invalid).is_none(), "{invalid}");
        }
        assert_eq!(
            parse_color("HsLa(120DEG 100% 50% / 50%)"),
            parse_color("#00ff0080")
        );
    }

    #[test]
    fn css_colors_round_trip_all_alpha_values_and_non_integral_hsl_channels() {
        for a in 0..=255 {
            for (r, g, b) in [(37, 99, 235), (0, 0, 0), (254, 255, 255), (a, 5, 99)] {
                let c = ParsedColor { r, g, b, a };
                assert_eq!(parse_color(&c.to_rgb()), Some(c));
                assert_eq!(parse_color(&c.to_hsl()), Some(c), "{}", c.to_hsl());
            }
        }
    }

    #[test]
    fn parses_hex_rgb_hsl_and_matches_tailwind() {
        let c1 = parse_color("#2563EB").unwrap();
        assert_eq!(c1.to_rgb(), "rgb(37, 99, 235)");
        assert_eq!(c1.nearest_tailwind().0, "blue-600");

        let c2 = parse_color("rgb(37, 99, 235)").unwrap();
        assert_eq!(c2.to_hex(), "#2563EB");

        let c3 = parse_color("hsl(217, 91%, 60%)").unwrap();
        assert_eq!(c3.nearest_tailwind().0, "blue-500");
    }

    #[test]
    fn supports_css_color4_space_syntax_and_rejects_non_finite_or_negative_alpha() {
        let c = parse_color("rgb(37 99 235 / 50%)").unwrap();
        assert_eq!((c.r, c.g, c.b, c.a), (37, 99, 235, 128));
        let c_opaque = parse_color("rgb(37 99 235)").unwrap();
        assert_eq!(
            (c_opaque.r, c_opaque.g, c_opaque.b, c_opaque.a),
            (37, 99, 235, 255)
        );
        let h = parse_color("hsl(217 91% 60% / 0.5)").unwrap();
        assert_eq!(h.a, 128);
        assert_eq!(h.nearest_tailwind().0, "blue-500");

        for bad in [
            "rgb(1,2/3)",
            "rgb(1/2,3,1)",
            "rgb(1,2,3 / .5)",
            "rgb(1,2,3,4,5)",
            "hsl(120 50%% 60%%)",
            "hsl(120 50% 60%%)",
            "rgb(1 2 3 /)",
            "hsl(NaN, 50%, 50%)",
            "hsl(inf, 50%, 50%)",
            "hsl(-inf, 50%, 50%)",
            "rgba(255, 0, 0, NaN)",
            "rgba(255, 0, 0, inf)",
            "rgba(255, 0, 0, -0.5)",
            "rgba(255, 0, 0, 1.01)",
            "rgba(255, 0, 0, 2)",
            "rgba(255, 0, 0, 128)",
            "rgba(255, 0, 0, 255)",
            "rgb(255 0 0 / -10%)",
            "rgb(255 0 0 / 101%)",
            "rgb(255 0 0 / NaN%)",
            "rgb(255 0 0 / 50% / 10%)",
        ] {
            assert!(parse_color(bad).is_none(), "{bad} should be rejected");
        }
        // Oversized input is rejected immediately before scanning.
        let huge = format!("rgb(255, 0, 0{})", " ".repeat(100));
        assert!(parse_color(&huge).is_none());
    }

    #[test]
    fn query_accepts_color_keyword_prefixes() {
        let p = ColorToolProvider::new();
        // Bare `color` / `颜色` opens the catalog entry via manifest search.
        assert!(p.match_manifest_in_search());
        for q in [
            "color #2563EB",
            "COLOR rgb(37 99 235 / 50%)",
            "颜色 #2563EB",
        ] {
            let rows = p.query(&SearchQuery::new(q));
            assert_eq!(rows.len(), 4, "{q}");
        }
        assert!(p.query(&SearchQuery::new("color")).is_empty());
        assert!(p.query(&SearchQuery::new("颜色")).is_empty());
    }
}
