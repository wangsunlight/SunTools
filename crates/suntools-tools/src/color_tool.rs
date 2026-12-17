use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_plugin::{
    CmdMatcher, FeatureDef, ItemKind, Permission, PluginManifest, SearchItem, ToolProvider,
};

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

    pub fn to_rgb(self) -> String {
        if self.a == 255 {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        } else {
            let af = (self.a as f32 / 255.0 * 100.0).round() / 100.0;
            format!("rgba({}, {}, {}, {af})", self.r, self.g, self.b)
        }
    }

    pub fn to_hsl(self) -> String {
        let (h, s, l) = rgb_to_hsl(self.r, self.g, self.b);
        if self.a == 255 {
            format!("hsl({h}, {s}%, {l}%)")
        } else {
            let af = (self.a as f32 / 255.0 * 100.0).round() / 100.0;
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

pub fn parse_color(input: &str) -> Option<ParsedColor> {
    let s = input.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let expand = |i: usize| u8::from_str_radix(&hex[i..=i].repeat(2), 16).ok();
        let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return match hex.len() {
            3 => Some(ParsedColor {
                r: expand(0)?,
                g: expand(1)?,
                b: expand(2)?,
                a: 255,
            }),
            4 => Some(ParsedColor {
                r: expand(0)?,
                g: expand(1)?,
                b: expand(2)?,
                a: expand(3)?,
            }),
            6 => Some(ParsedColor {
                r: pair(0)?,
                g: pair(2)?,
                b: pair(4)?,
                a: 255,
            }),
            8 => Some(ParsedColor {
                r: pair(0)?,
                g: pair(2)?,
                b: pair(4)?,
                a: pair(6)?,
            }),
            _ => None,
        };
    }

    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() == 3 || parts.len() == 4 {
            let r: u8 = parts[0].parse().ok()?;
            let g: u8 = parts[1].parse().ok()?;
            let b: u8 = parts[2].parse().ok()?;
            let a = if let Some(ap) = parts.get(3) {
                parse_alpha(ap)?
            } else {
                255
            };
            return Some(ParsedColor { r, g, b, a });
        }
    }

    if let Some(inner) = lower
        .strip_prefix("hsl(")
        .or_else(|| lower.strip_prefix("hsla("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split([',', '/'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() == 3 || parts.len() == 4 {
            let h: f32 = parts[0].trim_end_matches("deg").parse().ok()?;
            let sat: f32 = parts[1].trim_end_matches('%').parse().ok()?;
            let lit: f32 = parts[2].trim_end_matches('%').parse().ok()?;
            if !(0.0..=100.0).contains(&sat) || !(0.0..=100.0).contains(&lit) {
                return None;
            }
            let (r, g, b) = hsl_to_rgb(h, sat / 100.0, lit / 100.0);
            let a = if let Some(ap) = parts.get(3) {
                parse_alpha(ap)?
            } else {
                255
            };
            return Some(ParsedColor { r, g, b, a });
        }
    }

    None
}

fn parse_alpha(s: &str) -> Option<u8> {
    if let Some(pct) = s.strip_suffix('%') {
        let v: f32 = pct.trim().parse().ok()?;
        Some(((v.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8)
    } else {
        let v: f32 = s.trim().parse().ok()?;
        if v <= 1.0 {
            Some((v.clamp(0.0, 1.0) * 255.0).round() as u8)
        } else {
            Some(v.clamp(0.0, 255.0).round() as u8)
        }
    }
}

fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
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
    (
        (h.round() as u16) % 360,
        (s * 100.0).round() as u8,
        (l * 100.0).round() as u8,
    )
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
            manifest: PluginManifest {
                id: "builtin.color".into(),
                name: "颜色转换器".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "HEX / RGB / HSL 互转与 Tailwind 最接近色名".into(),
                icon: "palette".into(),
                permissions: vec![Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "color.convert".into(),
                    title: "颜色转换".into(),
                    explain: "输入 #3B82F6、rgb(...) 或 hsl(...) 即时互转".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "color".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "颜色".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for ColorToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let Some(c) = parse_color(input) else {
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
            title: val.clone(),
            subtitle: Some(sub),
            icon: Some("palette".into()),
            icon_path: None,
            score,
            inline_result: Some(val),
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
                c.to_hex(),
                "HEX 色值 · 回车复制".into(),
                2460.0,
            ),
            row(
                "color:rgb",
                c.to_rgb(),
                "RGB 色值 · 回车复制".into(),
                2440.0,
            ),
            row(
                "color:hsl",
                c.to_hsl(),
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
    fn parses_hex_rgb_hsl_and_matches_tailwind() {
        let c1 = parse_color("#2563EB").unwrap();
        assert_eq!(c1.to_rgb(), "rgb(37, 99, 235)");
        assert_eq!(c1.nearest_tailwind().0, "blue-600");

        let c2 = parse_color("rgb(37, 99, 235)").unwrap();
        assert_eq!(c2.to_hex(), "#2563EB");

        let c3 = parse_color("hsl(217, 91%, 60%)").unwrap();
        assert_eq!(c3.nearest_tailwind().0, "blue-500");
    }
}
