use serde_json::{Map, Value};
use std::collections::BTreeMap;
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

/// Flattened representation of a node for fast virtualized JSON tree rendering.
#[derive(Debug, Clone)]
pub struct FlatJsonNode {
    pub path: String,
    pub depth: usize,
    pub key: String,
    pub value_preview: String,
    pub raw_value: String,
    pub kind: &'static str,
    pub has_children: bool,
    pub child_count: usize,
    pub is_expanded: bool,
}

pub fn format_json(input: &str, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    let value: Value = serde_json::from_str(input)?;
    format_value(&value, indent_spaces)
}

pub fn minify_json(input: &str) -> Result<String, JsonErrorInfo> {
    let value: Value = serde_json::from_str(input)?;
    Ok(serde_json::to_string(&value).unwrap_or_default())
}

pub fn sort_json_keys(input: &str, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    let value: Value = serde_json::from_str(input)?;
    let sorted = sort_value(value);
    format_value(&sorted, indent_spaces)
}

pub fn escape_json_string(input: &str) -> String {
    serde_json::to_string(input).unwrap_or_default()
}

pub fn unescape_json_string(input: &str) -> Result<String, JsonErrorInfo> {
    let trimmed = input.trim();
    if trimmed.starts_with('"') && trimmed.ends_with('"') {
        let s: String = serde_json::from_str(trimmed)?;
        Ok(s)
    } else {
        let wrapped = format!("\"{}\"", trimmed);
        let s: String = serde_json::from_str(&wrapped)?;
        Ok(s)
    }
}

pub fn validate_json(input: &str) -> Result<Value, JsonErrorInfo> {
    serde_json::from_str(input).map_err(JsonErrorInfo::from)
}

fn format_value(value: &Value, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    let indent = " ".repeat(indent_spaces.clamp(1, 8));
    let mut buf = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent.as_bytes());
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    serde::Serialize::serialize(value, &mut ser)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn sort_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> =
                map.into_iter().map(|(k, v)| (k, sort_value(v))).collect();
            let mut out = Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(sort_value).collect()),
        other => other,
    }
}

/// Builds a visible flat list of JSON tree nodes respecting `collapsed` JSONPath keys,
/// optionally filtered by a case-insensitive substring on key, path, or value.
pub fn flatten_json_tree(
    value: &Value,
    collapsed: &std::collections::HashSet<String>,
) -> Vec<FlatJsonNode> {
    flatten_json_tree_filtered(value, collapsed, "", 2000).0
}

/// Returns `(nodes, truncated)` capped at `max_nodes` for huge payloads.
pub fn flatten_json_tree_filtered(
    value: &Value,
    collapsed: &std::collections::HashSet<String>,
    filter: &str,
    max_nodes: usize,
) -> (Vec<FlatJsonNode>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    let needle = filter.trim().to_lowercase();
    flatten_rec(
        value,
        "$",
        0,
        "$",
        collapsed,
        &needle,
        max_nodes,
        &mut out,
        &mut truncated,
    );
    (out, truncated)
}

/// Collects JSONPaths of all non-empty objects and arrays (used for "Collapse all").
pub fn collect_container_paths(
    value: &Value,
    max_nodes: usize,
) -> std::collections::HashSet<String> {
    fn walk(v: &Value, path: &str, max_nodes: usize, out: &mut std::collections::HashSet<String>) {
        if out.len() >= max_nodes {
            return;
        }
        match v {
            Value::Object(map) if !map.is_empty() => {
                if path != "$" {
                    out.insert(path.to_string());
                }
                for (k, child) in map {
                    walk(child, &format_child_path(path, k), max_nodes, out);
                }
            }
            Value::Array(arr) if !arr.is_empty() => {
                if path != "$" {
                    out.insert(path.to_string());
                }
                for (i, child) in arr.iter().enumerate() {
                    walk(child, &format!("{path}[{i}]"), max_nodes, out);
                }
            }
            _ => {}
        }
    }
    let mut set = std::collections::HashSet::new();
    walk(value, "$", max_nodes, &mut set);
    set
}

#[allow(clippy::too_many_arguments)]
fn flatten_rec(
    value: &Value,
    path: &str,
    depth: usize,
    key: &str,
    collapsed: &std::collections::HashSet<String>,
    needle: &str,
    max_nodes: usize,
    out: &mut Vec<FlatJsonNode>,
    truncated: &mut bool,
) {
    if out.len() >= max_nodes {
        *truncated = true;
        return;
    }
    let searching = !needle.is_empty();
    let is_expanded = searching || !collapsed.contains(path);
    let matches_self = |preview: &str, raw: &str| -> bool {
        !searching
            || key.to_lowercase().contains(needle)
            || path.to_lowercase().contains(needle)
            || preview.to_lowercase().contains(needle)
            || raw.to_lowercase().contains(needle)
    };
    match value {
        Value::Object(map) => {
            let count = map.len();
            let preview = format!("{{ {count} }}");
            let start_idx = out.len();
            let self_hit = matches_self(&preview, "");
            if !searching || self_hit {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: preview.clone(),
                    raw_value: serde_json::to_string_pretty(value).unwrap_or_default(),
                    kind: "object",
                    has_children: count > 0,
                    child_count: count,
                    is_expanded,
                });
            }
            if is_expanded {
                let before_children = out.len();
                for (k, v) in map {
                    let child_path = format_child_path(path, k);
                    flatten_rec(
                        v,
                        &child_path,
                        depth + 1,
                        k,
                        collapsed,
                        needle,
                        max_nodes,
                        out,
                        truncated,
                    );
                }
                if searching && !self_hit && out.len() > before_children {
                    out.insert(
                        start_idx,
                        FlatJsonNode {
                            path: path.to_string(),
                            depth,
                            key: key.to_string(),
                            value_preview: preview,
                            raw_value: serde_json::to_string_pretty(value).unwrap_or_default(),
                            kind: "object",
                            has_children: count > 0,
                            child_count: count,
                            is_expanded: true,
                        },
                    );
                }
            }
        }
        Value::Array(arr) => {
            let count = arr.len();
            let preview = format!("[ {count} ]");
            let start_idx = out.len();
            let self_hit = matches_self(&preview, "");
            if !searching || self_hit {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: preview.clone(),
                    raw_value: serde_json::to_string_pretty(value).unwrap_or_default(),
                    kind: "array",
                    has_children: count > 0,
                    child_count: count,
                    is_expanded,
                });
            }
            if is_expanded {
                let before_children = out.len();
                for (i, v) in arr.iter().enumerate() {
                    let child_path = format!("{path}[{i}]");
                    let label = format!("[{i}]");
                    flatten_rec(
                        v,
                        &child_path,
                        depth + 1,
                        &label,
                        collapsed,
                        needle,
                        max_nodes,
                        out,
                        truncated,
                    );
                }
                if searching && !self_hit && out.len() > before_children {
                    out.insert(
                        start_idx,
                        FlatJsonNode {
                            path: path.to_string(),
                            depth,
                            key: key.to_string(),
                            value_preview: preview,
                            raw_value: serde_json::to_string_pretty(value).unwrap_or_default(),
                            kind: "array",
                            has_children: count > 0,
                            child_count: count,
                            is_expanded: true,
                        },
                    );
                }
            }
        }
        Value::String(s) => {
            let preview = if s.chars().count() > 80 {
                let head: String = s.chars().take(80).collect();
                format!("\"{head}…\"")
            } else {
                format!("\"{s}\"")
            };
            if matches_self(&preview, s) {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: preview,
                    raw_value: s.clone(),
                    kind: "string",
                    has_children: false,
                    child_count: 0,
                    is_expanded: false,
                });
            }
        }
        Value::Number(n) => {
            let s = n.to_string();
            if matches_self(&s, &s) {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: s.clone(),
                    raw_value: s,
                    kind: "number",
                    has_children: false,
                    child_count: 0,
                    is_expanded: false,
                });
            }
        }
        Value::Bool(b) => {
            let s = b.to_string();
            if matches_self(&s, &s) {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: s.clone(),
                    raw_value: s,
                    kind: "bool",
                    has_children: false,
                    child_count: 0,
                    is_expanded: false,
                });
            }
        }
        Value::Null => {
            if matches_self("null", "null") {
                out.push(FlatJsonNode {
                    path: path.to_string(),
                    depth,
                    key: key.to_string(),
                    value_preview: "null".into(),
                    raw_value: "null".into(),
                    kind: "null",
                    has_children: false,
                    child_count: 0,
                    is_expanded: false,
                });
            }
        }
    }
}

fn format_child_path(parent: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && key.chars().enumerate().all(|(i, c)| {
            (i == 0 && (c.is_ascii_alphabetic() || c == '_'))
                || (i > 0 && (c.is_ascii_alphanumeric() || c == '_'))
        });
    if simple {
        format!("{parent}.{key}")
    } else {
        let escaped = key.replace('\\', "\\\\").replace('\'', "\\'");
        format!("{parent}['{escaped}']")
    }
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
                name: "JSON 工具".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "格式化、压缩、校验、Key 排序、转义与树形 JSONPath 浏览".into(),
                icon: "braces".into(),
                permissions: vec![Permission::ClipboardRead, Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "json.format".into(),
                    title: "JSON 工具".into(),
                    explain: "格式化、压缩、校验、排序、转义与树形视图".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "json".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "format".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "gson".into(),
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
    use std::collections::HashSet;

    #[test]
    fn formats_minifies_and_sorts_json() {
        let raw = r#"{"b": 2, "a": {"z": true, "m": "中文"}}"#;
        let min = minify_json(raw).unwrap();
        assert_eq!(min, r#"{"b":2,"a":{"z":true,"m":"中文"}}"#);

        let sorted = sort_json_keys(raw, 2).unwrap();
        let pos_a = sorted.find("\"a\"").unwrap();
        let pos_b = sorted.find("\"b\"").unwrap();
        let pos_m = sorted.find("\"m\"").unwrap();
        let pos_z = sorted.find("\"z\"").unwrap();
        assert!(pos_a < pos_b);
        assert!(pos_m < pos_z);
    }

    #[test]
    fn reports_line_and_column_for_invalid_json() {
        let bad = "{\n  \"a\": 1,\n  \"b\": }\n";
        let err = validate_json(bad).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.column >= 8);
    }

    #[test]
    fn escapes_and_unescapes_strings() {
        let original = "hello \"world\"\nline2";
        let escaped = escape_json_string(original);
        assert_eq!(unescape_json_string(&escaped).unwrap(), original);
    }

    #[test]
    fn builds_jsonpath_tree() {
        let val =
            validate_json(r#"{"user":{"first-name":"Alice","roles":["dev","admin"]}}"#).unwrap();
        let mut collapsed = HashSet::new();
        let nodes = flatten_json_tree(&val, &collapsed);
        assert!(nodes.iter().any(|n| n.path == "$.user['first-name']"));
        assert!(nodes.iter().any(|n| n.path == "$.user.roles[1]"));

        collapsed.insert("$.user.roles".into());
        let nodes2 = flatten_json_tree(&val, &collapsed);
        assert!(!nodes2.iter().any(|n| n.path == "$.user.roles[0]"));

        let (filtered, truncated) = flatten_json_tree_filtered(&val, &collapsed, "admin", 100);
        assert!(!truncated);
        assert!(filtered.iter().any(|n| n.path == "$.user.roles[1]"));
        assert!(!filtered.iter().any(|n| n.path == "$.user['first-name']"));

        let containers = collect_container_paths(&val, 100);
        assert!(containers.contains("$.user"));
        assert!(containers.contains("$.user.roles"));
    }
}
