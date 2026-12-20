pub mod calculator;
pub mod color_tool;
pub mod crypto_tool;
pub mod generator;
pub mod ip_tool;
pub mod json_tool;
pub mod password;
pub mod qr_tool;
pub mod system_cmd;
pub mod timestamp;

use suntools_plugin::{PluginManifest, ToolProvider};

/// Match an explicit command token without lowercasing its argument.
fn command_argument<'a>(input: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let input = input.trim();
    prefixes.iter().find_map(|prefix| {
        let (head, rest) = input.split_at_checked(prefix.len())?;
        (head.eq_ignore_ascii_case(prefix) && rest.starts_with(char::is_whitespace))
            .then(|| rest.trim_start())
    })
}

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
                icon: "scissors".into(),
                features: suntools_plugin::builtin::features("builtin.screenshot"),
            },
        }
    }
}

impl ToolProvider for ScreenshotProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}
