use crate::storage::{CONFIG, JsonStore};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const SCHEMA_VERSION: u32 = 2;
pub const MAX_HOME_PINS: usize = 12;

pub const MIN_WINDOW_WIDTH: f32 = 600.0;
pub const MAX_WINDOW_WIDTH: f32 = 960.0;
const DEFAULT_WINDOW_WIDTH: f32 = 720.0;
pub const MIN_TOOL_HEIGHT: f32 = 540.0;
pub const MAX_TOOL_HEIGHT: f32 = 780.0;
const DEFAULT_TOOL_HEIGHT: f32 = 590.0;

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
    fn other(self) -> Self {
        match self {
            Self::Developer => Self::General,
            Self::General => Self::Developer,
        }
    }

    fn legacy_color_replacement(self) -> &'static str {
        match self {
            Self::Developer => "tool:curl",
            Self::General => "tool:ip",
        }
    }

    pub fn default_pins(self) -> Vec<String> {
        match self {
            Self::Developer => vec![
                "tool:json".into(),
                "tool:screenshot".into(),
                "tool:timestamp".into(),
                "tool:crypto".into(),
                "tool:curl".into(),
                "tool:qr".into(),
            ],
            Self::General => vec![
                "tool:screenshot".into(),
                "tool:timestamp".into(),
                "tool:qr".into(),
                "tool:ip".into(),
                "tool:crypto".into(),
                "tool:settings".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(skip)]
    pub recovery_notice: Option<String>,
    #[serde(skip)]
    pub read_only: bool,
    pub launcher_hotkey: String,
    pub screenshot_hotkey: String,
    pub pin_clipboard_hotkey: String,
    pub theme: ThemeMode,
    pub auto_start: bool,
    pub hide_on_blur: bool,
    pub extra_app_dirs: Vec<PathBuf>,
    pub default_window_width: f32,
    pub default_tool_height: f32,
    pub home_preset: HomePreset,
    pub pinned_home_items: Vec<String>,
    /// Saved order for the inactive preset. An empty list is a valid layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_preset_pins: Option<Vec<String>>,
    pub onboarding_done: bool,
    pub auto_check_updates: bool,
    pub skipped_version: Option<String>,
    /// Plugin IDs explicitly disabled by the user (preserved across updates/restarts).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_plugins: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            recovery_notice: None,
            read_only: false,
            launcher_hotkey: "Alt+Space".to_string(),
            screenshot_hotkey: "Alt+KeyA".to_string(),
            pin_clipboard_hotkey: "Alt+KeyP".to_string(),
            theme: ThemeMode::System,
            auto_start: false,
            hide_on_blur: true,
            extra_app_dirs: Vec::new(),
            default_window_width: DEFAULT_WINDOW_WIDTH,
            default_tool_height: DEFAULT_TOOL_HEIGHT,
            home_preset: HomePreset::Developer,
            pinned_home_items: HomePreset::Developer.default_pins(),
            other_preset_pins: None,
            onboarding_done: false,
            auto_check_updates: true,
            skipped_version: None,
            disabled_plugins: Vec::new(),
        }
    }
}

fn valid_home_pin(key: &str) -> bool {
    key == "tool:settings"
        || key.strip_prefix("app:").is_some_and(|id| !id.is_empty())
        || suntools_plugin::builtin::pinned(key).is_some()
        || suntools_plugin::is_valid_plugin_pin(key)
}

fn migrate_and_normalize_pins(pins: &mut Vec<String>, preset: HomePreset) {
    let replacement = preset.legacy_color_replacement();
    for pin in pins.iter_mut() {
        if pin == "tool:color" {
            *pin = replacement.into();
        }
    }
    normalize_pins(pins);
}

fn normalize_pins(pins: &mut Vec<String>) {
    // Keep the first occurrence and the existing order, including offline apps.
    let mut kept = 0;
    for i in 0..pins.len() {
        if valid_home_pin(&pins[i]) && !pins[..kept].contains(&pins[i]) {
            pins.swap(kept, i);
            kept += 1;
            if kept == MAX_HOME_PINS {
                break;
            }
        }
    }
    pins.truncate(kept);
}

fn is_safe_hotkey(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut has_primary_mod = false;
    let mut key: Option<String> = None;
    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" | "alt" | "option" | "opt" | "super" | "meta" | "cmd"
            | "command" | "win" => {
                has_primary_mod = true;
            }
            "shift" => {}
            _ => {
                if key.is_some() {
                    return false;
                }
                key = Some(lower);
            }
        }
    }
    let Some(key) = key else {
        return false;
    };
    let is_fn_key = matches!(
        key.as_str(),
        "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12"
    );
    is_fn_key || has_primary_mod
}

fn sanitize_hotkey(slot: &mut String) {
    let trimmed = slot.trim();
    if trimmed.is_empty() || !is_safe_hotkey(trimmed) {
        slot.clear();
    } else if trimmed.len() != slot.len() {
        *slot = trimmed.to_owned();
    }
}

fn migrate_legacy_config_fields(
    from_version: u64,
    _fields: &mut serde_json::Map<String, serde_json::Value>,
) -> bool {
    // v0.1.2+ starts at schema v2; v1 shares compatible fields and can upgrade via defaults.
    from_version == 1
}

impl AppConfig {
    pub fn switch_home_preset(&mut self, next: HomePreset) {
        if self.home_preset == next {
            return;
        }
        let pins = self
            .other_preset_pins
            .take()
            .unwrap_or_else(|| next.default_pins());
        self.other_preset_pins = Some(std::mem::replace(&mut self.pinned_home_items, pins));
        self.home_preset = next;
    }

    pub fn pin_home_item(&mut self, key: &str) -> Result<bool> {
        anyhow::ensure!(valid_home_pin(key), "无法固定此项目");
        if self.pinned_home_items.iter().any(|pin| pin == key) {
            return Ok(false);
        }
        anyhow::ensure!(
            self.pinned_home_items.len() < MAX_HOME_PINS,
            "首页最多固定 {MAX_HOME_PINS} 项，请先移除一项"
        );
        self.pinned_home_items.push(key.to_owned());
        Ok(true)
    }

    fn sanitize(&mut self) {
        sanitize_hotkey(&mut self.launcher_hotkey);
        sanitize_hotkey(&mut self.screenshot_hotkey);
        sanitize_hotkey(&mut self.pin_clipboard_hotkey);
        migrate_and_normalize_pins(&mut self.pinned_home_items, self.home_preset);
        if let Some(pins) = &mut self.other_preset_pins {
            migrate_and_normalize_pins(pins, self.home_preset.other());
        }
        let mut seen_dirs = std::collections::HashSet::new();
        self.extra_app_dirs.retain(|dir| {
            !dir.as_os_str().is_empty()
                && dir.to_str().is_none_or(|s| !s.trim().is_empty())
                && seen_dirs.insert(dir.clone())
        });
        let mut seen_disabled = std::collections::HashSet::new();
        self.disabled_plugins.retain(|id| {
            suntools_plugin::is_valid_plugin_id(id) && seen_disabled.insert(id.clone())
        });
        self.default_window_width = if self.default_window_width.is_finite() {
            self.default_window_width
                .clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH)
        } else {
            DEFAULT_WINDOW_WIDTH
        };
        self.default_tool_height = if self.default_tool_height.is_finite() {
            self.default_tool_height
                .clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT)
        } else {
            DEFAULT_TOOL_HEIGHT
        };
    }

    pub(crate) fn load(store: &JsonStore) -> Self {
        let raw = match store.load(CONFIG) {
            Ok(Some(raw)) => raw,
            Ok(None) => {
                let mut cfg = Self::default();
                if let Err(err) = cfg.save(store) {
                    tracing::warn!("failed to initialize settings: {err:#}");
                    return Self::unavailable("无法保存设置，请检查数据目录的存储权限。");
                }
                return cfg;
            }
            Err(err) => {
                tracing::warn!("failed to read settings: {err:#}");
                return Self::unavailable(
                    "无法读取设置，已暂停自动更新检查。请检查存储权限后重试。",
                );
            }
        };
        let mut fields =
            match serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(&raw) {
                Ok(map) => map,
                Err(err) => {
                    tracing::warn!("invalid settings JSON: {err}");
                    return Self::unavailable(
                        "无法读取配置，已保留原文件。请修复 config.json 后重启。",
                    );
                }
            };
        if let Some(version_val) = fields.remove("schema_version") {
            match version_val.as_u64() {
                Some(v) if v == u64::from(SCHEMA_VERSION) => {}
                Some(v) if v < u64::from(SCHEMA_VERSION) => {
                    if !migrate_legacy_config_fields(v, &mut fields) {
                        tracing::warn!(
                            "unsupported legacy settings schema v{v}, protecting original file"
                        );
                        return Self::unavailable(
                            "配置来自不兼容的旧版本，已暂停自动更新检查并保护原配置。",
                        );
                    }
                }
                Some(v) => {
                    tracing::warn!(
                        "settings schema v{v} is newer than supported v{SCHEMA_VERSION}, protecting original file"
                    );
                    return Self::unavailable(
                        "配置来自更新的版本，已暂停自动更新检查并保护原配置。",
                    );
                }
                None => {
                    tracing::warn!(
                        "invalid settings schema_version type, protecting original file"
                    );
                    return Self::unavailable(
                        "配置版本号格式无效，已暂停自动更新检查并保护原配置。",
                    );
                }
            }
        }
        // Keep valid preferences available in memory without overwriting a damaged file.
        let mut document = serde_json::Value::Object(fields);
        let mut cfg = match Self::deserialize(&document) {
            Ok(cfg) => cfg,
            Err(_) => {
                if let Some(fields) = document.as_object_mut() {
                    fields.retain(|k, v| Self::deserialize(serde_json::json!({ (k): v })).is_ok());
                }
                let Ok(mut recovered) = Self::deserialize(&document) else {
                    return Self::unavailable(
                        "无法读取配置，已保留原文件。请修复 config.json 后重启。",
                    );
                };
                recovered.read_only = true;
                recovered.onboarding_done = true;
                recovered.auto_check_updates = false;
                recovered.recovery_notice =
                    Some("部分设置无法读取，设置已只读。请修复 config.json 后重启。".into());
                recovered
            }
        };
        if document.get("pinned_home_items").is_none() {
            cfg.pinned_home_items = cfg.home_preset.default_pins();
        }
        cfg.sanitize();
        cfg
    }

    fn unavailable(message: &str) -> Self {
        Self {
            recovery_notice: Some(message.into()),
            read_only: true,
            auto_check_updates: false,
            onboarding_done: true,
            ..Self::default()
        }
    }

    pub(crate) fn save(&mut self, store: &JsonStore) -> Result<()> {
        if self.read_only {
            anyhow::bail!("设置处于只读状态，未覆盖原配置");
        }
        self.sanitize();
        let mut document = serde_json::to_value(&*self)?;
        document["schema_version"] = SCHEMA_VERSION.into();
        store.save(CONFIG, &document)
    }

    /// Formats a persisted hotkey string into a friendly platform-specific display label.
    pub fn display_hotkey(raw: &str) -> String {
        let parts: Vec<String> = raw
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| {
                let lower = part.to_ascii_lowercase();
                match lower.as_str() {
                    "alt" | "option" => {
                        if cfg!(target_os = "macos") {
                            "Option".to_string()
                        } else {
                            "Alt".to_string()
                        }
                    }
                    "super" | "meta" | "cmd" | "command" | "win" => {
                        if cfg!(target_os = "macos") {
                            "Cmd".to_string()
                        } else {
                            "Win".to_string()
                        }
                    }
                    "control" | "ctrl" => "Ctrl".to_string(),
                    "shift" => "Shift".to_string(),
                    "space" => "Space".to_string(),
                    "backquote" => "`".to_string(),
                    "slash" => "/".to_string(),
                    "semicolon" => ";".to_string(),
                    "minus" => "-".to_string(),
                    "equal" => "=".to_string(),
                    "bracketleft" => "[".to_string(),
                    "bracketright" => "]".to_string(),
                    "backslash" => "\\".to_string(),
                    "quote" => "'".to_string(),
                    "comma" => ",".to_string(),
                    "period" => ".".to_string(),
                    other => {
                        if let Some(rest) = other.strip_prefix("key")
                            && !rest.is_empty()
                        {
                            rest.to_ascii_uppercase()
                        } else if let Some(rest) = other.strip_prefix("digit")
                            && !rest.is_empty()
                        {
                            rest.to_string()
                        } else if (other.starts_with('f')
                            && other.len() >= 2
                            && other[1..].bytes().all(|b| b.is_ascii_digit()))
                            || (other.len() == 1 && other.is_ascii())
                        {
                            other.to_ascii_uppercase()
                        } else {
                            part.to_string()
                        }
                    }
                }
            })
            .collect();
        if parts.is_empty() {
            return "未设置".to_string();
        }
        parts.join(" + ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn switching_presets_remembers_custom_order_and_empty_layout_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let mut cfg = AppConfig {
            pinned_home_items: vec!["tool:hash".into(), "tool:json".into()],
            ..Default::default()
        };
        cfg.switch_home_preset(HomePreset::General);
        assert_eq!(cfg.pinned_home_items, HomePreset::General.default_pins());
        cfg.pinned_home_items.clear();
        cfg.save(&store).unwrap();
        let mut cfg = AppConfig::load(&store);
        cfg.switch_home_preset(HomePreset::Developer);
        assert_eq!(cfg.pinned_home_items, ["tool:hash", "tool:json"]);
        cfg.switch_home_preset(HomePreset::General);
        assert!(cfg.pinned_home_items.is_empty());
    }

    #[test]
    fn invalid_settings_stay_read_only_without_creating_more_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let path = dir.path().join(CONFIG);
        for raw in [
            r#"{"theme":"unknown","launcher_hotkey":"F5","auto_check_updates":true}"#,
            "{broken",
            r#"{"schema_version":999}"#,
        ] {
            fs::write(&path, raw).unwrap();
            let mut cfg = AppConfig::load(&store);
            if raw.contains("F5") {
                assert_eq!(cfg.launcher_hotkey, "F5");
                assert_eq!(cfg.theme, ThemeMode::System);
            }
            assert!(cfg.read_only && !cfg.auto_check_updates);
            assert!(cfg.recovery_notice.is_some());
            assert!(cfg.save(&store).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let cfg = AppConfig::load(&store);
        assert!(cfg.read_only && !cfg.auto_check_updates);
    }

    #[test]
    fn reading_settings_does_not_rewrite_the_document() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let path = dir.path().join(CONFIG);
        let raw = serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "extra_app_dirs": ["apps"],
            "pinned_home_items": ["tool:json","tool:json"],
            "other_preset_pins": ["app:demo","app:demo"],
            "future_option": true
        })
        .to_string();
        fs::write(&path, &raw).unwrap();
        let cfg = AppConfig::load(&store);
        assert!(!cfg.read_only);
        assert_eq!(cfg.extra_app_dirs, [PathBuf::from("apps")]);
        assert_eq!(cfg.pinned_home_items, ["tool:json"]);
        assert_eq!(cfg.other_preset_pins.unwrap(), ["app:demo"]);
        assert_eq!(fs::read_to_string(path).unwrap(), raw);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn clamps_numeric_fields_and_handles_pins_and_presets() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let path = dir.path().join(CONFIG);
        fs::write(&path,
            r#"{"default_window_width":100.0,"default_tool_height":9999.0,"home_preset":"general"}"#,
        )
        .unwrap();
        let cfg = AppConfig::load(&store);
        assert_eq!(cfg.default_window_width, MIN_WINDOW_WIDTH);
        assert_eq!(cfg.default_tool_height, MAX_TOOL_HEIGHT);
        assert_eq!(cfg.pinned_home_items, HomePreset::General.default_pins());

        // Intentionally empty pins stay empty.
        fs::write(&path, r#"{"pinned_home_items":[]}"#).unwrap();
        assert!(AppConfig::load(&store).pinned_home_items.is_empty());

        // Duplicate/canonical pins are deduplicated and removed tool:color migrates per preset.
        fs::write(
            &path,
            r#"{"home_preset":"developer","pinned_home_items":["feat:builtin.qr:qr.generate","tool:color","tool:json","tool:json","app:demo"],"other_preset_pins":["tool:screenshot","tool:color"]}"#,
        )
        .unwrap();
        let migrated_dev = AppConfig::load(&store);
        assert_eq!(
            migrated_dev.pinned_home_items,
            vec![
                "tool:curl".to_string(),
                "tool:json".to_string(),
                "app:demo".to_string()
            ]
        );
        assert_eq!(
            migrated_dev.other_preset_pins.unwrap(),
            vec!["tool:screenshot".to_string(), "tool:ip".to_string()]
        );

        fs::write(
            &path,
            r#"{"home_preset":"general","pinned_home_items":["tool:qr","tool:color","tool:ip"],"other_preset_pins":["tool:json","tool:color"]}"#,
        )
        .unwrap();
        let migrated_gen = AppConfig::load(&store);
        assert_eq!(
            migrated_gen.pinned_home_items,
            vec!["tool:qr".to_string(), "tool:ip".to_string()]
        );
        assert_eq!(
            migrated_gen.other_preset_pins.unwrap(),
            vec!["tool:json".to_string(), "tool:curl".to_string()]
        );
    }

    #[test]
    fn pin_limits_and_normalization_match_in_memory_and_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let mut cfg = AppConfig::default();
        cfg.pinned_home_items.clear();
        assert!(cfg.pin_home_item("feat:builtin.json:json.format").is_err());
        assert!(cfg.pin_home_item("tool:color").is_err());
        assert!(cfg.pin_home_item("tool:json").unwrap());
        for n in 1..MAX_HOME_PINS {
            assert!(cfg.pin_home_item(&format!("app:{n}")).unwrap());
        }
        assert!(!cfg.pin_home_item("tool:json").unwrap());
        assert!(cfg.pin_home_item("app:overflow").is_err());
        cfg.pinned_home_items.push("app:overflow".into());
        cfg.other_preset_pins = Some(vec![
            "tool:json".into(),
            "file:/private".into(),
            "tool:json".into(),
        ]);
        cfg.default_window_width = 1.;
        cfg.save(&store).unwrap();
        let saved = AppConfig::load(&store);
        assert_eq!(cfg.default_window_width, MIN_WINDOW_WIDTH);
        assert_eq!(cfg.pinned_home_items.len(), MAX_HOME_PINS);
        assert_eq!(cfg.pinned_home_items, saved.pinned_home_items);
        assert_eq!(cfg.other_preset_pins, saved.other_preset_pins);
        assert_eq!(cfg.other_preset_pins.unwrap(), ["tool:json"]);
    }

    #[test]
    fn display_hotkey_is_case_insensitive() {
        assert_eq!(AppConfig::display_hotkey(""), "未设置");
        assert_eq!(AppConfig::display_hotkey("   "), "未设置");
        let expected_alt = if cfg!(target_os = "macos") {
            "Option"
        } else {
            "Alt"
        };
        let expected_meta = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Win"
        };
        assert_eq!(
            AppConfig::display_hotkey("alt+space"),
            format!("{expected_alt} + Space")
        );
        assert_eq!(
            AppConfig::display_hotkey("ALT+keya"),
            format!("{expected_alt} + A")
        );
        assert_eq!(
            AppConfig::display_hotkey("control+shift+digit1"),
            "Ctrl + Shift + 1"
        );
        assert_eq!(
            AppConfig::display_hotkey("super+backquote"),
            format!("{expected_meta} + `")
        );
        assert_eq!(AppConfig::display_hotkey("f5"), "F5");
    }

    #[test]
    fn sanitize_strips_unsafe_hotkeys_dedups_dirs_and_distinguishes_schema_versions() {
        let dir = tempfile::tempdir().unwrap();
        let store = JsonStore::open(dir.path()).unwrap();
        let path = dir.path().join(CONFIG);

        // Bare keys and Shift-only hotkeys are stripped; valid combos and F1-F12 survive.
        fs::write(
            &path,
            serde_json::json!({
                "schema_version": SCHEMA_VERSION,
                "launcher_hotkey": "Shift+KeyA",
                "screenshot_hotkey": "Space",
                "pin_clipboard_hotkey": "Ctrl+Shift+KeyP",
                "extra_app_dirs": ["", "   ", "apps", "apps", "tools"]
            })
            .to_string(),
        )
        .unwrap();
        let cfg = AppConfig::load(&store);
        assert!(!cfg.read_only);
        assert!(cfg.launcher_hotkey.is_empty());
        assert!(cfg.screenshot_hotkey.is_empty());
        assert_eq!(cfg.pin_clipboard_hotkey, "Ctrl+Shift+KeyP");
        assert_eq!(
            cfg.extra_app_dirs,
            vec![PathBuf::from("apps"), PathBuf::from("tools")]
        );

        // Older v1 schema migrates cleanly while future schema > SCHEMA_VERSION stays read-only.
        fs::write(&path, r#"{"schema_version":1,"theme":"dark"}"#).unwrap();
        let migrated = AppConfig::load(&store);
        assert!(!migrated.read_only);
        assert_eq!(migrated.theme, ThemeMode::Dark);

        fs::write(&path, r#"{"schema_version":0}"#).unwrap();
        assert!(AppConfig::load(&store).read_only);

        fs::write(&path, r#"{"schema_version":999}"#).unwrap();
        assert!(AppConfig::load(&store).read_only);
    }
}
