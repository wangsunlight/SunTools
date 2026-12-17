use serde_json::{Map, Value};
use similar::{ChangeTag, TextDiff};
use std::collections::BTreeMap;
use suntools_plugin::{CmdMatcher, FeatureDef, Permission, PluginManifest, ToolProvider};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffTag {
    Equal,
    Insert,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub added: usize,
    pub removed: usize,
    pub unchanged: usize,
}

pub fn compute_line_diff(left: &str, right: &str) -> (Vec<DiffLine>, DiffStats) {
    let diff = TextDiff::from_lines(left, right);
    let mut lines = Vec::new();
    let mut stats = DiffStats::default();
    let mut old_no = 1usize;
    let mut new_no = 1usize;

    for change in diff.iter_all_changes() {
        let raw = change
            .value()
            .trim_end_matches(&['\r', '\n'][..])
            .to_string();
        match change.tag() {
            ChangeTag::Equal => {
                stats.unchanged += 1;
                lines.push(DiffLine {
                    tag: DiffTag::Equal,
                    old_line: Some(old_no),
                    new_line: Some(new_no),
                    text: raw,
                });
                old_no += 1;
                new_no += 1;
            }
            ChangeTag::Delete => {
                stats.removed += 1;
                lines.push(DiffLine {
                    tag: DiffTag::Delete,
                    old_line: Some(old_no),
                    new_line: None,
                    text: raw,
                });
                old_no += 1;
            }
            ChangeTag::Insert => {
                stats.added += 1;
                lines.push(DiffLine {
                    tag: DiffTag::Insert,
                    old_line: None,
                    new_line: Some(new_no),
                    text: raw,
                });
                new_no += 1;
            }
        }
        if lines.len() >= 5000 {
            break;
        }
    }
    (lines, stats)
}

fn sort_json_value(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .into_iter()
                .map(|(k, val)| (k, sort_json_value(val)))
                .collect();
            let mut out = Map::with_capacity(sorted.len());
            for (k, val) in sorted {
                out.insert(k, val);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(sort_json_value).collect()),
        other => other,
    }
}

fn normalize_sorted_json(side: &str, input: &str) -> Result<String, String> {
    let parsed: Value = serde_json::from_str(input.trim())
        .map_err(|e| format!("{side} JSON 第 {} 行第 {} 列：{e}", e.line(), e.column()))?;
    serde_json::to_string_pretty(&sort_json_value(parsed)).map_err(|e| e.to_string())
}

/// Normalizes both inputs as key-sorted pretty JSON before diffing.
pub fn compute_json_semantic_diff(
    left: &str,
    right: &str,
) -> Result<(Vec<DiffLine>, DiffStats), String> {
    let l_norm = normalize_sorted_json("左侧", left)?;
    let r_norm = normalize_sorted_json("右侧", right)?;
    Ok(compute_line_diff(&l_norm, &r_norm))
}

pub fn format_unified_diff(left: &str, right: &str) -> String {
    TextDiff::from_lines(left, right)
        .unified_diff()
        .header("a/left", "b/right")
        .to_string()
}

pub struct DiffToolProvider {
    manifest: PluginManifest,
}

impl Default for DiffToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.diff".into(),
                name: "文本 / JSON 对比".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "行级文本差异对比与 JSON 语义排序对比".into(),
                icon: "file-diff".into(),
                permissions: vec![Permission::ClipboardRead, Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "diff.compare".into(),
                    title: "文本 / JSON Diff".into(),
                    explain: "行级对比与 JSON Key 排序语义对比".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "diff".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "compare".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "对比".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "比较".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "chayi".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for DiffToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_json_diff_ignores_key_order() {
        let (_lines, stats) =
            compute_json_semantic_diff(r#"{"b":2,"a":1}"#, r#"{"a": 1, "b": 2}"#).unwrap();
        assert_eq!(stats.added, 0);
        assert_eq!(stats.removed, 0);
    }

    #[test]
    fn line_diff_counts_changes() {
        let (_lines, stats) = compute_line_diff("a\nb\nc\n", "a\nx\nc\nd\n");
        assert_eq!(stats.removed, 1);
        assert_eq!(stats.added, 2);
        assert_eq!(stats.unchanged, 2);
    }
}
