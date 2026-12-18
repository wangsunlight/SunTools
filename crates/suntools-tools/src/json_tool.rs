use serde::de::{MapAccess, Visitor};
use serde::{Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use std::collections::HashSet;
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

// Keep numbers as JSON tokens, including -0, very long decimals and large exponents.
// Only the object and array structure needs to change for pretty printing or sorting.
enum Node<'a> {
    Scalar(&'a RawValue),
    Text(String),
    Object(Vec<(String, Node<'a>)>),
    Array(Vec<Node<'a>>),
}

impl Serialize for Node<'_> {
    fn serialize<S: Serializer>(&self, ser: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Scalar(raw) => raw.serialize(ser),
            Self::Text(text) => text.serialize(ser),
            Self::Array(items) => items.serialize(ser),
            Self::Object(items) => ser.collect_map(items.iter().map(|(k, v)| (k, v))),
        }
    }
}

struct ObjectEntries;
impl<'de> Visitor<'de> for ObjectEntries {
    type Value = Vec<(String, &'de RawValue)>;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(pair) = map.next_entry()? {
            entries.push(pair);
        }
        Ok(entries)
    }
}

fn parse_node<'a>(
    source: &str,
    raw: &'a RawValue,
    sorted: bool,
    depth: usize,
) -> Result<Node<'a>, JsonErrorInfo> {
    let text = raw.get();
    let error = |at: &str, message: String| {
        // All raw values are borrowed slices of the original input.
        let prefix = &source[..at.as_ptr() as usize - source.as_ptr() as usize];
        JsonErrorInfo {
            line: prefix.bytes().filter(|&b| b == b'\n').count() + 1,
            column: prefix.rsplit('\n').next().unwrap_or_default().len() + 1,
            message,
        }
    };
    if depth > 128 {
        return Err(error(text, "JSON 嵌套层数超过 128 层".into()));
    }
    let child = |v| parse_node(source, v, sorted, depth + 1);
    match text.as_bytes()[0] {
        b'{' => {
            let mut de = serde_json::Deserializer::from_str(text);
            let mut entries = de.deserialize_map(ObjectEntries)?;
            {
                let mut seen = HashSet::new();
                for (k, v) in &entries {
                    if !seen.insert(k) {
                        return Err(error(v.get(), format!("键名重复「{k}」，请先处理重复字段")));
                    }
                }
            }
            if sorted {
                entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            }
            let fields = entries
                .into_iter()
                .map(|(k, v)| Ok((k, child(v)?)))
                .collect::<Result<_, JsonErrorInfo>>()?;
            Ok(Node::Object(fields))
        }
        b'[' => {
            let values = serde_json::from_str::<Vec<&RawValue>>(text)?;
            Ok(Node::Array(
                values.into_iter().map(child).collect::<Result<_, _>>()?,
            ))
        }
        b'"' => Ok(Node::Text(serde_json::from_str(text)?)),
        _ => Ok(Node::Scalar(raw)),
    }
}

fn parse(input: &str, sorted: bool) -> Result<Node<'_>, JsonErrorInfo> {
    parse_node(input, serde_json::from_str(input)?, sorted, 0)
}

pub fn format_json(input: &str, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    let value = parse(input, false)?;
    let indent = " ".repeat(indent_spaces.clamp(1, 8));
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value.serialize(&mut ser)?;
    Ok(String::from_utf8(buf).expect("JSON serializer emits UTF-8"))
}

pub fn minify_json(input: &str) -> Result<String, JsonErrorInfo> {
    Ok(serde_json::to_string(&parse(input, false)?)?)
}

pub(crate) fn sorted_json(input: &str) -> Result<String, JsonErrorInfo> {
    Ok(serde_json::to_string_pretty(&parse(input, true)?)?)
}

pub fn validate_json(input: &str) -> Result<(), JsonErrorInfo> {
    parse(input, false).map(drop)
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
    fn exact_numbers_and_duplicate_keys() {
        let raw = r#"{"a":[18446744073709551617,1234567890.123456789,1e500,-0,1.20E+03],"$serde_json::private::Number":42}"#;
        assert_eq!(minify_json(&format_json(raw, 2).unwrap()).unwrap(), raw);
        let duplicate = r#"[{"a":1,"\u0061":2}]"#;
        assert!(
            validate_json(duplicate)
                .unwrap_err()
                .message
                .contains("重复")
        );
        assert!(minify_json(duplicate).is_err());
        assert!(format_json(duplicate, 2).is_err());
        assert!(validate_json(&format!("{}0{}", "[".repeat(140), "]".repeat(140))).is_err());
    }

    #[test]
    fn reports_line_and_column_for_invalid_json() {
        let bad = "{\n  \"a\": 1,\n  \"b\": }\n";
        let err = validate_json(bad).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.column >= 8);
    }
}
