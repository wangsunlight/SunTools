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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HomePreset {
    #[default]
    Developer,
    General,
}

impl HomePreset {
    pub fn default_pins(self) -> Vec<String> {
        match self {
            Self::Developer => vec![
                "tool:json".into(),
                "tool:screenshot".into(),
                "tool:files".into(),
                "tool:timestamp".into(),
                "tool:crypto".into(),
                "tool:regex".into(),
            ],
            Self::General => vec![
                "tool:screenshot".into(),
                "tool:files".into(),
                "tool:timestamp".into(),
                "tool:qr".into(),
                "tool:color".into(),
                "tool:settings".into(),
            ],
        }
    }
}

pub fn default_ignored_clipboard_apps() -> Vec<String> {
    vec![
        "1Password".into(),
        "Bitwarden".into(),
        "KeePass".into(),
        "KeePassXC".into(),
        "Keychain Access".into(),
        "Enpass".into(),
        "Dashlane".into(),
        "LastPass".into(),
    ]
}

fn default_true() -> bool {
    true
}

fn default_pin_hotkey() -> String {
    "Alt+KeyP".to_string()
}

fn default_pinned_home_items() -> Vec<String> {
    HomePreset::Developer.default_pins()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub launcher_hotkey: String,
    pub screenshot_hotkey: String,
    #[serde(default = "default_pin_hotkey")]
    pub pin_clipboard_hotkey: String,
    pub theme: ThemeMode,
    pub auto_start: bool,
    pub hide_on_blur: bool,
    pub use_everything_if_available: bool,
    pub index_roots: Vec<PathBuf>,
    pub ignored_index_dirs: Vec<String>,
    pub extra_app_dirs: Vec<PathBuf>,
    pub max_file_results: usize,
    pub default_window_width: f32,
    pub default_tool_height: f32,
    pub home_preset: HomePreset,
    #[serde(default = "default_pinned_home_items")]
    pub pinned_home_items: Vec<String>,
    pub onboarding_done: bool,
    #[serde(default = "default_true")]
    pub clipboard_smart_detect: bool,
    #[serde(default = "default_ignored_clipboard_apps")]
    pub ignored_clipboard_apps: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let (launcher_hotkey, screenshot_hotkey) =
            ("Alt+Space".to_string(), "Alt+KeyA".to_string());
        Self {
            launcher_hotkey,
            screenshot_hotkey,
            pin_clipboard_hotkey: default_pin_hotkey(),
            theme: ThemeMode::System,
            auto_start: false,
            hide_on_blur: true,
            use_everything_if_available: true,
            index_roots: suntools_platform::default_index_roots(),
            ignored_index_dirs: Vec::new(),
            extra_app_dirs: Vec::new(),
            max_file_results: 30,
            default_window_width: 720.0,
            default_tool_height: 590.0,
            home_preset: HomePreset::Developer,
            pinned_home_items: default_pinned_home_items(),
            onboarding_done: false,
            clipboard_smart_detect: true,
            ignored_clipboard_apps: default_ignored_clipboard_apps(),
            auto_check_updates: true,
            skipped_version: None,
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
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return "未设置".to_string();
        }
        trimmed
            .split('+')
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
                "Backquote" => "`",
                "Slash" => "/",
                "Semicolon" => ";",
                other => other
                    .strip_prefix("Key")
                    .or_else(|| other.strip_prefix("Digit"))
                    .unwrap_or(other),
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}
