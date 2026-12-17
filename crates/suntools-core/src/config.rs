use crate::Database;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const CONFIG_KEY: &str = "app_config_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub launcher_hotkey: String,
    pub screenshot_hotkey: String,
    pub theme: ThemeMode,
    pub auto_start: bool,
    pub hide_on_blur: bool,
    pub use_everything_if_available: bool,
    pub index_roots: Vec<PathBuf>,
    pub max_file_results: usize,
    pub default_window_width: f32,
    pub default_tool_height: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        let (launcher_hotkey, screenshot_hotkey) =
            ("Alt+Space".to_string(), "Alt+KeyA".to_string());
        #[cfg(not(target_os = "macos"))]
        let (launcher_hotkey, screenshot_hotkey) =
            ("Alt+Space".to_string(), "Alt+KeyA".to_string());

        Self {
            launcher_hotkey,
            screenshot_hotkey,
            theme: ThemeMode::System,
            auto_start: false,
            hide_on_blur: true,
            use_everything_if_available: true,
            index_roots: suntools_platform::default_index_roots(),
            max_file_results: 30,
            default_window_width: 720.0,
            default_tool_height: 540.0,
        }
    }
}

impl AppConfig {
    pub fn load(db: &Database) -> Self {
        match db.get_setting(CONFIG_KEY) {
            Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or_default(),
            _ => Self::default(),
        }
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let raw = serde_json::to_string_pretty(self)?;
        db.set_setting(CONFIG_KEY, &raw)
    }

    /// Formats a persisted hotkey string into a friendly platform-specific display label.
    pub fn display_hotkey(raw: &str) -> String {
        raw.split('+')
            .map(|part| match part.trim() {
                "Alt" => {
                    if cfg!(target_os = "macos") {
                        "Option"
                    } else {
                        "Alt"
                    }
                }
                "Super" | "Meta" => {
                    if cfg!(target_os = "macos") {
                        "Cmd"
                    } else {
                        "Win"
                    }
                }
                "Control" => "Ctrl",
                other => other.strip_prefix("Key").unwrap_or(other),
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}
