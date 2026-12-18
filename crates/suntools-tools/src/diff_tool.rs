use crate::json_tool::sorted_json;
use similar::{ChangeTag, TextDiff};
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
    const PREVIEW_LIMIT: usize = 5000;
    let diff = TextDiff::from_lines(left, right);
    let mut lines = Vec::new();
    let mut stats = DiffStats::default();
    for change in diff.iter_all_changes() {
        let tag = match change.tag() {
            ChangeTag::Equal => {
                stats.unchanged += 1;
                DiffTag::Equal
            }
            ChangeTag::Delete => {
                stats.removed += 1;
                DiffTag::Delete
            }
            ChangeTag::Insert => {
                stats.added += 1;
                DiffTag::Insert
            }
        };
        // A long common prefix must not hide the first replacement pair.
        if stats.added + stats.removed == 1
            && tag != DiffTag::Equal
            && lines.len() >= PREVIEW_LIMIT - 1
        {
            lines.clear();
        }
        if lines.len() < PREVIEW_LIMIT {
            lines.push(DiffLine {
                tag,
                old_line: change.old_index().map(|n| n + 1),
                new_line: change.new_index().map(|n| n + 1),
                text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
            });
        }
    }
    (lines, stats)
}

impl DiffStats {
    pub fn total(self) -> usize {
        self.added + self.removed + self.unchanged
    }
}

fn normalize_sorted_json(side: &str, input: &str) -> Result<String, String> {
    sorted_json(input).map_err(|e| {
        format!(
            "{side} JSON 第 {} 行第 {} 列：{}",
            e.line, e.column, e.message
        )
    })
}

pub fn export_diff(left: &str, right: &str, json: bool) -> Result<String, String> {
    if json {
        Ok(format_unified_diff(
            &normalize_sorted_json("左侧", left)?,
            &normalize_sorted_json("右侧", right)?,
        ))
    } else {
        Ok(format_unified_diff(left, right))
    }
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
    fn preview_limits_do_not_change_statistics() {
        for n in [4999, 5000, 5001] {
            let prefix = "same\n".repeat(n);
            let (rows, stats) = compute_line_diff(&format!("{prefix}A"), &format!("{prefix}B"));
            assert_eq!((stats.unchanged, stats.added, stats.removed), (n, 1, 1));
            assert!(rows.len() <= 5000 && rows.iter().any(|r| r.tag != DiffTag::Equal));
        }
    }

    #[test]
    fn export_and_semantic_diff_agree() {
        assert_eq!(
            export_diff(r#"{"a":1,"b":2}"#, r#"{"b":2,"a":1}"#, true).unwrap(),
            ""
        );
        assert_eq!(
            compute_json_semantic_diff("18446744073709551616", "18446744073709551617")
                .unwrap()
                .1
                .added,
            1
        );
        assert!(export_diff("{}", r#"{"x":1,"x":2}"#, true).is_err());
    }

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
