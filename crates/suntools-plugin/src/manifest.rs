//! Serializable plugin manifest contract, capability declarations, and execution protocol
//! shared by built-in tools and installable/uninstallable marketplace plugins.

use crate::SearchItem;
use serde::{Deserialize, Serialize};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    MANIFEST_SCHEMA_VERSION
}

/// Where a plugin originates from, used by the plugin manager and future marketplace UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginOrigin {
    #[default]
    Builtin,
    Marketplace {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        package_sha256: Option<String>,
    },
    Local,
}

/// Execution runtime for a plugin package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginRuntime {
    #[default]
    NativeBuiltin,
    /// Out-of-process executable communicating over line-delimited JSON-RPC (future runtime).
    Subprocess {
        entry: String,
        #[serde(default)]
        args: Vec<String>,
    },
    /// Sandboxed WebAssembly component/module (future runtime).
    Wasm { module: String },
}

/// Explicit capability declarations presented before installing a marketplace plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "capability", rename_all = "snake_case")]
pub enum PluginPermission {
    ClipboardRead,
    ClipboardWrite,
    Network {
        #[serde(default)]
        domains: Vec<String>,
    },
    FilesystemRead,
    ShellOpen,
    Storage,
}

/// Interaction mode of a single plugin feature entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FeatureMode {
    #[default]
    BuiltinView,
    Inline,
    Command,
    Detail,
    List,
}

/// A single entry point exposed by a plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureDef {
    pub code: String,
    pub title: String,
    pub explain: String,
    #[serde(default)]
    pub cmds: Vec<String>,
    #[serde(default)]
    pub mode: FeatureMode,
    #[serde(default)]
    pub pinnable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// Unified metadata manifest shared by built-in tools and installable marketplace plugins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    pub icon: String,
    #[serde(default)]
    pub origin: PluginOrigin,
    #[serde(default)]
    pub runtime: PluginRuntime,
    #[serde(default)]
    pub permissions: Vec<PluginPermission>,
    #[serde(default)]
    pub features: Vec<FeatureDef>,
}

impl PluginManifest {
    /// Concise constructor for built-in providers that share the application version and origin.
    pub fn builtin(
        id: impl Into<String>,
        icon: impl Into<String>,
        features: Vec<FeatureDef>,
    ) -> Self {
        let id = id.into();
        let name = features
            .first()
            .map(|f| f.title.clone())
            .unwrap_or_else(|| id.clone());
        let description = features
            .first()
            .map(|f| f.explain.clone())
            .unwrap_or_default();
        Self {
            schema_version: MANIFEST_SCHEMA_VERSION,
            id,
            name,
            version: env!("CARGO_PKG_VERSION").into(),
            description,
            author: "SunTools".into(),
            homepage: None,
            icon: icon.into(),
            origin: PluginOrigin::Builtin,
            runtime: PluginRuntime::NativeBuiltin,
            permissions: Vec::new(),
            features,
        }
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self.origin, PluginOrigin::Builtin)
    }

    /// Validates schema version, identifiers, duplicate feature codes, and relative path safety.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(format!(
                "不支持的插件清单版本：{}（当前支持 {}）",
                self.schema_version, MANIFEST_SCHEMA_VERSION
            ));
        }
        if !is_valid_plugin_id(&self.id) {
            return Err(format!("插件 ID 格式无效：{}", self.id));
        }
        if self.name.trim().is_empty() {
            return Err("插件名称不能为空".into());
        }
        if !is_safe_icon_spec(&self.icon) {
            return Err(format!("插件图标路径不安全：{}", self.icon));
        }
        match &self.runtime {
            PluginRuntime::NativeBuiltin => {}
            PluginRuntime::Subprocess { entry, .. } => {
                if !is_safe_relative_path(entry) {
                    return Err(format!("插件入口路径不安全：{entry}"));
                }
            }
            PluginRuntime::Wasm { module } => {
                if !is_safe_relative_path(module) {
                    return Err(format!("插件 WASM 模块路径不安全：{module}"));
                }
            }
        }
        let mut seen_codes = std::collections::HashSet::with_capacity(self.features.len());
        for feat in &self.features {
            if !is_valid_feature_code(&feat.code) {
                return Err(format!("功能标识格式无效：{}", feat.code));
            }
            if !seen_codes.insert(feat.code.as_str()) {
                return Err(format!("功能标识重复：{}", feat.code));
            }
            if feat.title.trim().is_empty() {
                return Err(format!("功能 {} 缺少标题", feat.code));
            }
            if let Some(icon) = &feat.icon
                && !is_safe_icon_spec(icon)
            {
                return Err(format!("功能图标路径不安全：{icon}"));
            }
        }
        Ok(())
    }
}

/// Structured action returned by `ToolProvider::execute` so external plugins can drive UI
/// and desktop actions without compiling native GPUI views.
#[derive(Debug, Clone)]
pub enum ExecuteResult {
    None,
    CopyText {
        text: String,
        toast: Option<String>,
    },
    OpenUrl {
        url: String,
    },
    ShowToast {
        error: bool,
        message: String,
    },
    ShowDetail {
        title: String,
        content: String,
        copy_text: Option<String>,
    },
    ShowList {
        items: Vec<SearchItem>,
    },
}

/// Validates a reverse-DNS or namespaced plugin ID (safe as a single directory name on all OSes).
pub fn is_valid_plugin_id(id: &str) -> bool {
    if !(3..=64).contains(&id.len()) {
        return false;
    }
    if id.starts_with('.') || id.ends_with('.') || id.contains("..") {
        return false;
    }
    let bytes = id.as_bytes();
    if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_'))
}

/// Validates a feature code inside a plugin manifest.
pub fn is_valid_feature_code(code: &str) -> bool {
    if !(1..=64).contains(&code.len()) || code.contains("..") || code.contains(':') {
        return false;
    }
    code.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn is_safe_relative_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains(':')
    {
        return false;
    }
    !trimmed
        .split(['/', '\\'])
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
}

fn is_safe_icon_spec(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.is_empty() || is_safe_relative_path(trimmed)
}

/// Builds the stable home-pin key for any built-in or installed plugin feature.
pub fn pin_key(plugin_id: &str, feature_code: &str) -> String {
    if let Some(spec) = crate::builtin::entry(plugin_id, feature_code) {
        return spec.pin();
    }
    format!("plugin:{plugin_id}:{feature_code}")
}

/// Parses a `plugin:<plugin_id>:<feature_code>` pin key if both segments are well-formed.
pub fn parse_plugin_pin(key: &str) -> Option<(&str, &str)> {
    let rest = key.strip_prefix("plugin:")?;
    let (plugin_id, feature_code) = rest.split_once(':')?;
    if is_valid_plugin_id(plugin_id) && is_valid_feature_code(feature_code) {
        Some((plugin_id, feature_code))
    } else {
        None
    }
}

pub fn is_valid_plugin_pin(key: &str) -> bool {
    parse_plugin_pin(key).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trip_and_validation() {
        let json = r#"{
            "schema_version": 1,
            "id": "community.gh-search",
            "name": "GitHub Search",
            "version": "1.0.0",
            "description": "Search GitHub repositories",
            "author": "alice",
            "icon": "assets/icon.png",
            "origin": { "kind": "marketplace", "registry": "https://plugins.suntools.dev" },
            "runtime": { "type": "subprocess", "entry": "bin/plugin.exe", "args": ["--stdio"] },
            "permissions": [
                { "capability": "network", "domains": ["api.github.com"] },
                { "capability": "clipboard_write" }
            ],
            "features": [{
                "code": "repo.search",
                "title": "搜索 GitHub 仓库",
                "explain": "快速查找开源项目",
                "cmds": ["gh", "github"],
                "mode": "list",
                "pinnable": true
            }]
        }"#;
        let manifest: PluginManifest = serde_json::from_str(json).unwrap();
        assert!(manifest.validate().is_ok());
        assert!(!manifest.is_builtin());
        assert_eq!(
            pin_key(&manifest.id, "repo.search"),
            "plugin:community.gh-search:repo.search"
        );
        assert!(is_valid_plugin_pin(
            "plugin:community.gh-search:repo.search"
        ));
    }

    #[test]
    fn manifest_validation_rejects_traversal_and_duplicate_codes() {
        let mut m = PluginManifest::builtin("bad/../id", "sparkles", vec![]);
        assert!(m.validate().is_err());

        m.id = "community.demo".into();
        m.runtime = PluginRuntime::Subprocess {
            entry: "../escape.exe".into(),
            args: vec![],
        };
        assert!(m.validate().is_err());

        m.runtime = PluginRuntime::Wasm {
            module: "plugin.wasm".into(),
        };
        let feat = FeatureDef {
            code: "run".into(),
            title: "Run".into(),
            explain: "Run demo".into(),
            cmds: vec![],
            mode: FeatureMode::Command,
            pinnable: false,
            icon: None,
        };
        m.features = vec![feat.clone(), feat];
        assert!(m.validate().is_err());
        assert!(!is_valid_plugin_pin("plugin:../bad:run"));
    }
}
