use anyhow::Result;
use image::{Rgba, RgbaImage};
use qrcode::{Color, QrCode};
use serde_json::json;
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};

/// Renders a QR code with a four-module white margin for scanning.
pub fn qr_image(text: &str) -> Result<RgbaImage> {
    generate_qr_rgba(text, 8, 4)
}

pub fn generate_qr_rgba(text: &str, module_px: u32, quiet_zone: u32) -> Result<RgbaImage> {
    if text.trim().is_empty() {
        anyhow::bail!("二维码内容不能为空");
    }
    // Bound the work for large pastes before the encoder examines the payload.
    anyhow::ensure!(text.len() <= 8192, "内容过长，请缩短文本后重试");
    let code =
        QrCode::new(text.as_bytes()).map_err(|_| anyhow::anyhow!("内容过长，请缩短文本后重试"))?;
    let modules = code.width() as u32;
    let scale = module_px.clamp(2, 16);
    let qz = quiet_zone.min(8);
    let size = (modules + qz * 2) * scale;
    let mut img = RgbaImage::from_pixel(size, size, Rgba([255, 255, 255, 255]));
    for my in 0..modules {
        for mx in 0..modules {
            if code[(mx as usize, my as usize)] == Color::Dark {
                let bx = (mx + qz) * scale;
                let by = (my + qz) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        img.put_pixel(bx + dx, by + dy, Rgba([18, 18, 22, 255]));
                    }
                }
            }
        }
    }
    Ok(img)
}

pub struct QrToolProvider {
    manifest: PluginManifest,
}

impl Default for QrToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl QrToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builtin(
                "builtin.qr",
                "qr-code",
                suntools_plugin::builtin::features("builtin.qr"),
            ),
        }
    }
}

fn preview_text(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_chars * 4));
    let mut truncated = false;
    for (count, ch) in s.chars().enumerate() {
        if count >= max_chars {
            truncated = true;
            break;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

impl ToolProvider for QrToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let trimmed = query.text;
        let rest = if let Some(r) =
            crate::command_argument(trimmed, &["qrcode", "qr", "ewm", "二维码"])
        {
            r
        } else if trimmed.len() <= 1024 && query.is_url() {
            // Also offer QR preview as secondary item for URLs.
            return vec![SearchItem {
                id: "qr:url".into(),
                plugin_id: "builtin.qr".into(),
                feature_code: "qr.generate".into(),
                kind: ItemKind::Inline,
                title: "生成此链接的二维码".into(),
                subtitle: Some("右侧实时预览 · 回车复制二维码图片".into()),
                icon: Some("qr-code".into()),
                icon_path: None,
                score: 1950.0,
                payload: json!({ "qr_text": trimmed }),
            }];
        } else {
            return Vec::new();
        };

        if rest.is_empty() || rest.len() > 2048 {
            return Vec::new();
        }
        vec![SearchItem {
            id: "qr:text".into(),
            plugin_id: "builtin.qr".into(),
            feature_code: "qr.generate".into(),
            kind: ItemKind::Inline,
            title: "生成二维码".into(),
            subtitle: Some(format!("{} · 回车复制二维码图片", preview_text(rest, 60))),
            icon: Some("qr-code".into()),
            icon_path: None,
            score: 2520.0,
            payload: json!({ "qr_text": rest }),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_qr_requires_a_valid_url() {
        let p = QrToolProvider::new();
        assert_eq!(p.query(&SearchQuery::new("http://wiki/docs")).len(), 1);
        assert!(p.query(&SearchQuery::new("http://[:::]")).is_empty());
        assert_eq!(p.query(&SearchQuery::new("qr http://[:::]")).len(), 1);
    }

    #[test]
    fn generates_non_empty_qr_image() {
        let img = generate_qr_rgba("https://suntools.dev", 6, 2).unwrap();
        assert_eq!(img.width(), img.height());
        assert!(img.width() > 100);
    }

    #[test]
    fn qr_image_preserves_spacing_and_rejects_empty_or_oversized_inputs() {
        let short = qr_image("text").unwrap();
        assert_ne!(qr_image(" text ").unwrap(), short);
        assert!(qr_image(" \n ").is_err());
        assert!(qr_image(&"x".repeat(8193)).is_err());
        assert!(qr_image(&"汉".repeat(1500)).is_err());
    }

    #[test]
    fn prefix_matching_is_case_insensitive() {
        let p = QrToolProvider::new();
        // Bare "qr" opens the catalog entry; only "qr <text>" generates an image.
        assert!(p.match_manifest_in_search());
        for q in [
            "qr hello",
            "Qr hello",
            "QR hello",
            "Qrcode hello",
            "QRCODE hello",
            "ewm hello",
            "EWM hello",
            "二维码 hello",
        ] {
            let rows = p.query(&SearchQuery::new(q));
            assert_eq!(rows.len(), 1, "{q}");
            assert_eq!(rows[0].payload["qr_text"], "hello", "{q}");
        }
        assert!(p.query(&SearchQuery::new("qrhello")).is_empty());
        assert!(p.query(&SearchQuery::new("qr")).is_empty());
        assert!(p.query(&SearchQuery::new("query something")).is_empty());
    }

    #[test]
    fn uses_fixed_ids_and_truncates_long_subtitle_preview() {
        let p = QrToolProvider::new();
        let url_rows = p.query(&SearchQuery::new("https://example.org/secret?token=123"));
        assert_eq!(url_rows[0].id, "qr:url");

        let long_text = "中".repeat(200);
        let q = format!("qr {long_text}");
        let rows = p.query(&SearchQuery::new(&q));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "qr:text");
        assert_eq!(rows[0].payload["qr_text"], long_text);
        let sub = rows[0].subtitle.as_deref().unwrap();
        assert!(sub.contains('…'));
        assert!(sub.chars().count() < 100);
    }
}
