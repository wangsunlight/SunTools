pub mod calculator;
pub mod color_tool;
pub mod crypto_tool;
pub mod diff_tool;
pub mod generator;
pub mod json_tool;
pub mod qr_tool;
pub mod regex_tool;
pub mod system_cmd;
pub mod timestamp;

use suntools_plugin::{CmdMatcher, FeatureDef, Permission, PluginManifest, ToolProvider};

/// Manifest provider for the built-in screenshot & pin tool (UI handled by `suntools-app`).
pub struct ScreenshotProvider {
    manifest: PluginManifest,
}

impl Default for ScreenshotProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenshotProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.screenshot".into(),
                name: "超级截图与贴图".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "冻结屏幕、区域框选、放大镜取色、标注打码与置顶贴图".into(),
                icon: "scissors".into(),
                permissions: vec![
                    Permission::ScreenCapture,
                    Permission::ClipboardWrite,
                    Permission::FsWrite,
                ],
                features: vec![FeatureDef {
                    code: "screenshot.capture".into(),
                    title: "屏幕截图".into(),
                    explain: "框选、取色、标注打码、保存或置顶贴图".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "screenshot".into(),
                        },
                        CmdMatcher::Keyword { value: "ss".into() },
                        CmdMatcher::Keyword {
                            value: "snip".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "capture".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "截图".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "截屏".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "贴图".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for ScreenshotProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}
