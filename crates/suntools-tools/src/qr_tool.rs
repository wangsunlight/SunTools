use anyhow::Result;
use image::{Rgba, RgbaImage};
use qrcode::{Color, QrCode};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_plugin::{
    CmdMatcher, FeatureDef, ItemKind, Permission, PluginManifest, SearchItem, ToolProvider,
};

/// Generates a crisp black-on-white RGBA QR code image (V04-06).
pub fn generate_qr_rgba(text: &str, module_px: u32, quiet_zone: u32) -> Result<RgbaImage> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        anyhow::bail!("二维码内容不能为空");
    }
    let code = QrCode::new(trimmed.as_bytes())
        .map_err(|e| anyhow::anyhow!("内容过长或无法编码为二维码: {e:?}"))?;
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
            manifest: PluginManifest {
                id: "builtin.qr".into(),
                name: "二维码生成".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "输入 qr <文本/链接> 即时生成二维码预览与图片复制".into(),
                icon: "qr-code".into(),
                permissions: vec![Permission::ClipboardWrite, Permission::FsWrite],
                features: vec![FeatureDef {
                    code: "qr.generate".into(),
                    title: "生成二维码".into(),
                    explain: "输入 qr <内容> 右侧预览，回车复制二维码图片".into(),
                    cmds: vec![
                        CmdMatcher::Keyword { value: "qr".into() },
                        CmdMatcher::Keyword {
                            value: "qrcode".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "二维码".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for QrToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let trimmed = input.trim();
        let lower = trimmed.to_ascii_lowercase();
        let rest = if let Some(r) = trimmed
            .strip_prefix("qr ")
            .or_else(|| trimmed.strip_prefix("QR "))
            .or_else(|| trimmed.strip_prefix("qrcode "))
            .or_else(|| trimmed.strip_prefix("二维码 "))
        {
            r.trim()
        } else if lower == "qr" || lower == "qrcode" || trimmed == "二维码" || lower == "ewm" {
            return vec![SearchItem {
                id: "qr:hint".into(),
                plugin_id: "builtin.qr".into(),
                feature_code: "qr.generate".into(),
                kind: ItemKind::Inline,
                title: "输入 qr <链接或文本> 生成二维码".into(),
                subtitle: Some("例如：qr https://github.com · 或输入网址后直接预览".into()),
                icon: Some("qr-code".into()),
                icon_path: None,
                score: 960.0,
                inline_result: None,
                payload: json!({}),
            }];
        } else if (lower.starts_with("http://") || lower.starts_with("https://"))
            && trimmed.len() <= 1024
            && !trimmed.contains(char::is_whitespace)
        {
            // Also offer QR preview as secondary item for URLs.
            return vec![SearchItem {
                id: format!("qr:url:{trimmed}"),
                plugin_id: "builtin.qr".into(),
                feature_code: "qr.generate".into(),
                kind: ItemKind::Inline,
                title: "生成此链接的二维码".into(),
                subtitle: Some("右侧实时预览 · 回车复制二维码图片".into()),
                icon: Some("qr-code".into()),
                icon_path: None,
                score: 1950.0,
                inline_result: None,
                payload: json!({ "qr_text": trimmed }),
            }];
        } else {
            return Vec::new();
        };

        if rest.is_empty() || rest.len() > 2048 {
            return Vec::new();
        }
        vec![SearchItem {
            id: format!("qr:text:{rest}"),
            plugin_id: "builtin.qr".into(),
            feature_code: "qr.generate".into(),
            kind: ItemKind::Inline,
            title: "生成二维码".into(),
            subtitle: Some(format!("{rest} · 回车复制二维码图片")),
            icon: Some("qr-code".into()),
            icon_path: None,
            score: 2520.0,
            inline_result: None,
            payload: json!({ "qr_text": rest }),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_non_empty_qr_image() {
        let img = generate_qr_rgba("https://suntools.dev", 6, 2).unwrap();
        assert_eq!(img.width(), img.height());
        assert!(img.width() > 100);
    }
}
