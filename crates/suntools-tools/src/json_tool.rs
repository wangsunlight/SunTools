use serde::de::IgnoredAny;
use serde_json::Value;
use suntools_plugin::{CmdMatcher, FeatureDef, Permission, PluginManifest, ToolProvider};

/// Detailed JSON validation error including 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonErrorInfo {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl From<serde_json::Error> for JsonErrorInfo {
    fn from(err: serde_json::Error) -> Self {
        Self {
            line: err.line(),
            column: err.column(),
            message: err.to_string(),
        }
    }
}

/// Formats JSON with `indent_spaces` indentation while preserving original object key order.
pub fn format_json(input: &str, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    let value: Value = serde_json::from_str(input)?;
    let indent = " ".repeat(indent_spaces.clamp(1, 8));
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    serde::Serialize::serialize(&value, &mut ser)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Minifies JSON into a single-line representation while preserving original object key order.
pub fn minify_json(input: &str) -> Result<String, JsonErrorInfo> {
    let value: Value = serde_json::from_str(input)?;
    serde_json::to_string(&value).map_err(JsonErrorInfo::from)
}

/// Validates JSON syntax without allocating a DOM tree.
pub fn validate_json(input: &str) -> Result<(), JsonErrorInfo> {
    serde_json::from_str::<IgnoredAny>(input)
        .map(|_| ())
        .map_err(JsonErrorInfo::from)
}

pub struct JsonToolProvider {
    manifest: PluginManifest,
}

impl Default for JsonToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.json".into(),
                name: "JSON 格式化".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "JSON 格式化、压缩与语法校验".into(),
                icon: "braces".into(),
                permissions: vec![Permission::ClipboardRead, Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "json.format".into(),
                    title: "JSON 格式化".into(),
                    explain: "格式化、压缩与实时校验".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "json".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "format".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "格式化".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for JsonToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_minifies_preserving_key_order() {
        let raw = r#"{"b": 2, "a": {"z": true, "m": "中文"}}"#;
        let min = minify_json(raw).unwrap();
        assert_eq!(min, r#"{"b":2,"a":{"z":true,"m":"中文"}}"#);

        let pretty = format_json(&min, 2).unwrap();
        assert_eq!(
            pretty,
            "{\n  \"b\": 2,\n  \"a\": {\n    \"z\": true,\n    \"m\": \"中文\"\n  }\n}"
        );
        assert!(validate_json(&pretty).is_ok());
    }

    #[test]
    fn reports_line_and_column_for_invalid_json() {
        let bad = "{\n  \"a\": 1,\n  \"b\": }\n";
        let err = validate_json(bad).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.column >= 8);
    }
}
