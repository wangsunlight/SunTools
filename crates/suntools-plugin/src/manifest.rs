//! Serializable plugin manifest contract, capability declarations, and execution protocol
//! shared by built-in tools and installable/uninstallable marketplace plugins.

use crate::SearchItem;
use serde::{Deserialize, Serialize};

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

const MAX_NAME_LEN: usize = 128;
const MAX_VERSION_LEN: usize = 64;
const MAX_DESCRIPTION_LEN: usize = 1024;
const MAX_AUTHOR_LEN: usize = 128;
const MAX_PATH_LEN: usize = 256;
const MAX_RUNTIME_ARGS: usize = 64;
const MAX_RUNTIME_ARG_LEN: usize = 512;
const MAX_PERMISSIONS: usize = 32;
const MAX_NETWORK_DOMAINS: usize = 64;
const MAX_DOMAIN_LEN: usize = 253;
const MAX_FEATURES: usize = 64;
const MAX_FEATURE_TITLE_LEN: usize = 128;
const MAX_FEATURE_EXPLAIN_LEN: usize = 512;
const MAX_FEATURE_CMDS: usize = 64;
const MAX_CMD_LEN: usize = 128;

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

    /// Validates schema version, identifiers, duplicate feature codes, URLs, length limits,
    /// and relative path safety.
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
        let name_trimmed = self.name.trim();
        if name_trimmed.is_empty() || self.name.len() > MAX_NAME_LEN || has_control_char(&self.name)
        {
            return Err("插件名称无效或超出长度限制".into());
        }
        if self.version.len() > MAX_VERSION_LEN || has_control_char(&self.version) {
            return Err("插件版本号格式无效或超出长度限制".into());
        }
        if self.description.len() > MAX_DESCRIPTION_LEN || self.description.contains('\0') {
            return Err("插件描述超出长度限制或包含非法字符".into());
        }
        if self.author.len() > MAX_AUTHOR_LEN || has_control_char(&self.author) {
            return Err("插件作者字段无效或超出长度限制".into());
        }
        if let Some(homepage) = &self.homepage
            && crate::matcher::parse_http_url(homepage).is_none()
        {
            return Err(format!("插件主页 URL 无效：{homepage}"));
        }
        if let PluginOrigin::Marketplace {
            registry,
            package_sha256,
        } = &self.origin
        {
            if let Some(reg) = registry
                && crate::matcher::parse_http_url(reg).is_none()
            {
                return Err(format!("插件市场地址 URL 无效：{reg}"));
            }
            if let Some(sha) = package_sha256
                && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err("插件包 SHA-256 校验和格式无效".into());
            }
        }
        if !is_safe_icon_spec(&self.icon) {
            return Err(format!("插件图标路径不安全：{}", self.icon));
        }
        match &self.runtime {
            PluginRuntime::NativeBuiltin => {}
            PluginRuntime::Subprocess { entry, args } => {
                if !is_safe_relative_path(entry) {
                    return Err(format!("插件入口路径不安全：{entry}"));
                }
                if args.len() > MAX_RUNTIME_ARGS {
                    return Err(format!("插件启动参数数量超过上限（{MAX_RUNTIME_ARGS}）"));
                }
                for arg in args {
                    if arg.len() > MAX_RUNTIME_ARG_LEN || arg.contains('\0') {
                        return Err("插件启动参数超出长度限制或包含非法字符".into());
                    }
                }
            }
            PluginRuntime::Wasm { module } => {
                if !is_safe_relative_path(module) {
                    return Err(format!("插件 WASM 模块路径不安全：{module}"));
                }
            }
        }
        if self.permissions.len() > MAX_PERMISSIONS {
            return Err(format!("插件权限声明数量超过上限（{MAX_PERMISSIONS}）"));
        }
        for perm in &self.permissions {
            if let PluginPermission::Network { domains } = perm {
                if domains.len() > MAX_NETWORK_DOMAINS {
                    return Err(format!("网络权限域名数量超过上限（{MAX_NETWORK_DOMAINS}）"));
                }
                for domain in domains {
                    if domain.is_empty()
                        || domain.len() > MAX_DOMAIN_LEN
                        || domain.chars().any(|c| c.is_whitespace() || c.is_control())
                    {
                        return Err(format!("网络权限域名格式无效：{domain}"));
                    }
                }
            }
        }
        if self.features.len() > MAX_FEATURES {
            return Err(format!("插件功能数量超过上限（{MAX_FEATURES}）"));
        }
        let mut seen_codes = std::collections::HashSet::with_capacity(self.features.len());
        for feat in &self.features {
            if !is_valid_feature_code(&feat.code) {
                return Err(format!("功能标识格式无效：{}", feat.code));
            }
            if !seen_codes.insert(feat.code.as_str()) {
                return Err(format!("功能标识重复：{}", feat.code));
            }
            if feat.title.trim().is_empty()
                || feat.title.len() > MAX_FEATURE_TITLE_LEN
                || has_control_char(&feat.title)
            {
                return Err(format!("功能 {} 标题无效或超出长度限制", feat.code));
            }
            if feat.explain.len() > MAX_FEATURE_EXPLAIN_LEN || feat.explain.contains('\0') {
                return Err(format!("功能 {} 说明超出长度限制或包含非法字符", feat.code));
            }
            if feat.cmds.len() > MAX_FEATURE_CMDS {
                return Err(format!(
                    "功能 {} 触发词数量超过上限（{MAX_FEATURE_CMDS}）",
                    feat.code
                ));
            }
            for cmd in &feat.cmds {
                if cmd.trim().is_empty() || cmd.len() > MAX_CMD_LEN || has_control_char(cmd) {
                    return Err(format!("功能 {} 包含无效触发词", feat.code));
                }
            }
            if let Some(icon) = &feat.icon
                && !is_safe_icon_spec(icon)
            {
                return Err(format!("功能图标路径不安全：{icon}"));
            }
        }
        Ok(())
    }

    /// Stricter origin-sensitive validation for external (marketplace/local) plugin packages.
    /// Rejects built-in namespaces, built-in origins, and `PluginRuntime::NativeBuiltin`.
    pub fn validate_external(&self) -> Result<(), String> {
        self.validate()?;
        if self.id.starts_with("builtin.") || self.is_builtin() {
            return Err(format!("外部插件不能使用内置命名空间或来源：{}", self.id));
        }
        if matches!(self.runtime, PluginRuntime::NativeBuiltin) {
            return Err("外部插件不能声明 native_builtin 运行时".into());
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

fn has_control_char(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// Returns true for Windows DOS reserved device names (including with any extension like `con.txt`).
fn is_windows_reserved_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let lower = stem.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    )
}

/// Validates a reverse-DNS or namespaced plugin ID (safe as a single directory name on all OSes).
pub fn is_valid_plugin_id(id: &str) -> bool {
    if !(3..=64).contains(&id.len()) {
        return false;
    }
    if id.starts_with('.') || id.ends_with('.') || id.contains("..") {
        return false;
    }
    if is_windows_reserved_name(id) {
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
    if raw.is_empty()
        || raw.len() > MAX_PATH_LEN
        || raw != raw.trim()
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains(':')
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    !raw.split(['/', '\\']).any(|seg| {
        seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.ends_with('.')
            || seg.ends_with(' ')
            || is_windows_reserved_name(seg)
    })
}

fn is_safe_icon_spec(raw: &str) -> bool {
    raw.is_empty() || is_safe_relative_path(raw)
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

    #[test]
    fn manifest_blocks_windows_reserved_names_unsafe_paths_urls_and_external_builtin() {
        for bad_id in [
            "con",
            "nul",
            "prn",
            "aux",
            "com1",
            "lpt9",
            "con.demo",
            "nul.plugin",
        ] {
            assert!(!is_valid_plugin_id(bad_id), "{bad_id} must be rejected");
        }
        for bad_path in [
            " bin/run.exe",
            "bin/run.exe ",
            "bin/foo./run.exe",
            "bin/foo /run.exe",
            "bin/con.exe",
            "bin/NUL.txt",
            "bin/lpt1",
            "bin/a<b.exe",
            "bin/a?b.exe",
            "bin/a|b.exe",
            "bin/a\nb.exe",
        ] {
            assert!(
                !is_safe_relative_path(bad_path),
                "{bad_path:?} must be rejected"
            );
        }

        let mut external = PluginManifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            id: "community.safe".into(),
            name: "Safe".into(),
            version: "1.0.0".into(),
            description: "Desc".into(),
            author: "tester".into(),
            homepage: Some("https://example.com".into()),
            icon: "assets/icon.png".into(),
            origin: PluginOrigin::Marketplace {
                registry: Some("https://plugins.suntools.dev".into()),
                package_sha256: Some("a".repeat(64)),
            },
            runtime: PluginRuntime::Subprocess {
                entry: "bin/plugin".into(),
                args: vec!["--stdio".into()],
            },
            permissions: vec![],
            features: vec![],
        };
        assert!(external.validate_external().is_ok());

        // Non-HTTP homepage or registry URLs are rejected.
        external.homepage = Some("javascript:alert(1)".into());
        assert!(external.validate().is_err());
        external.homepage = Some("file:///etc/passwd".into());
        assert!(external.validate().is_err());
        external.homepage = None;

        external.origin = PluginOrigin::Marketplace {
            registry: Some("file:///tmp/reg".into()),
            package_sha256: None,
        };
        assert!(external.validate().is_err());
        external.origin = PluginOrigin::Local;

        // External manifests cannot claim NativeBuiltin runtime.
        external.runtime = PluginRuntime::NativeBuiltin;
        assert!(external.validate_external().is_err());

        // Feature count / cmd limits enforced.
        external.runtime = PluginRuntime::Wasm {
            module: "plugin.wasm".into(),
        };
        external.features = (0..=MAX_FEATURES)
            .map(|i| FeatureDef {
                code: format!("f{i}"),
                title: "T".into(),
                explain: "E".into(),
                cmds: vec![],
                mode: FeatureMode::Command,
                pinnable: false,
                icon: None,
            })
            .collect();
        assert!(external.validate().is_err());
    }
}
