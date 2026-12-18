use regex::RegexBuilder;
use suntools_plugin::{CmdMatcher, FeatureDef, Permission, PluginManifest, ToolProvider};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RegexFlags {
    pub case_insensitive: bool,
    pub multi_line: bool,
    pub dot_matches_new_line: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexMatch {
    pub index: usize,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub groups: Vec<(String, Option<String>)>,
}

pub const REGEX_TEMPLATES: &[(&str, &str)] = &[
    ("邮箱", r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}"),
    ("手机号", r"1[3-9]\d{9}"),
    ("URL", r"https?://[^\s/$.?#].[^\s]*"),
    ("IPv4", r"\b(?:\d{1,3}\.){3}\d{1,3}\b"),
    ("日期", r"\b\d{4}[-/]\d{1,2}[-/]\d{1,2}\b"),
    (
        "HEX 颜色",
        r"#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\b",
    ),
    ("中文", r"[\u4e00-\u9fa5]+"),
    ("数字", r"-?\d+(?:\.\d+)?"),
];

fn build_regex(pattern: &str, flags: RegexFlags) -> Result<regex::Regex, String> {
    RegexBuilder::new(pattern)
        .case_insensitive(flags.case_insensitive)
        .multi_line(flags.multi_line)
        .dot_matches_new_line(flags.dot_matches_new_line)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|e| e.to_string())
}

pub const PREVIEW_LIMIT: usize = 500;

#[derive(Default)]
pub struct RegexReport {
    pub matches: Vec<RegexMatch>,
    pub total: usize,
    pub replaced: String,
}

pub fn evaluate(
    pattern: &str,
    text: &str,
    flags: RegexFlags,
    replacement: Option<&str>,
) -> Result<RegexReport, String> {
    if pattern.is_empty() {
        return Ok(RegexReport {
            replaced: replacement.map(|_| text.to_string()).unwrap_or_default(),
            ..Default::default()
        });
    }
    let re = build_regex(pattern, flags)?;
    let matches = preview(&re, text);
    let total = if matches.len() < PREVIEW_LIMIT {
        matches.len()
    } else {
        re.find_iter(text).count()
    };
    let replaced = match replacement {
        None => String::new(),
        Some(rep) => re.replace_all(text, rep).into_owned(),
    };
    Ok(RegexReport {
        matches,
        total,
        replaced,
    })
}

/// Avoid retaining all capture groups just to export the matched strings.
pub fn all_matches(pattern: &str, text: &str, flags: RegexFlags) -> Result<String, String> {
    if pattern.is_empty() {
        return Ok(String::new());
    }
    let re = build_regex(pattern, flags)?;
    let mut output = String::new();
    for (i, hit) in re.find_iter(text).enumerate() {
        if i > 0 {
            output.push('\n');
        }
        output.push_str(hit.as_str());
    }
    Ok(output)
}

pub fn run_regex(pattern: &str, text: &str, flags: RegexFlags) -> Result<Vec<RegexMatch>, String> {
    if pattern.is_empty() {
        return Ok(Vec::new());
    }
    let re = build_regex(pattern, flags)?;
    Ok(preview(&re, text))
}

fn preview(re: &regex::Regex, text: &str) -> Vec<RegexMatch> {
    let names: Vec<Option<&str>> = re.capture_names().collect();
    let mut out = Vec::new();
    for (idx, caps) in re.captures_iter(text).take(PREVIEW_LIMIT).enumerate() {
        let Some(m) = caps.get(0) else {
            continue;
        };
        let mut groups = Vec::new();
        for gi in 1..caps.len() {
            let label = names
                .get(gi)
                .and_then(|n| *n)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("${gi}"));
            groups.push((label, caps.get(gi).map(|g| g.as_str().to_string())));
        }
        out.push(RegexMatch {
            index: idx + 1,
            start: m.start(),
            end: m.end(),
            text: m.as_str().to_string(),
            groups,
        });
    }
    out
}

pub fn replace_regex(
    pattern: &str,
    text: &str,
    replacement: &str,
    flags: RegexFlags,
) -> Result<String, String> {
    if pattern.is_empty() {
        return Ok(text.to_string());
    }
    let re = build_regex(pattern, flags)?;
    Ok(re.replace_all(text, replacement).into_owned())
}

pub struct RegexToolProvider {
    manifest: PluginManifest,
}

impl Default for RegexToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl RegexToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.regex".into(),
                name: "正则测试".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "实时匹配、捕获组查看、替换预览与常用模板".into(),
                icon: "regex".into(),
                permissions: vec![Permission::ClipboardRead, Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "regex.test".into(),
                    title: "正则测试".into(),
                    explain: "匹配高亮、捕获组列表与常用正则模板".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "regex".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "regexp".into(),
                        },
                        CmdMatcher::Keyword { value: "re".into() },
                        CmdMatcher::Keyword {
                            value: "正则".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "zhengze".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for RegexToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_does_not_limit_copy_or_replace() {
        let s = "x".repeat(501);
        let r = evaluate("x", &s, RegexFlags::default(), Some("y")).unwrap();
        assert_eq!((r.total, r.matches.len()), (501, 500));
        assert_eq!(r.replaced, "y".repeat(501));
        assert_eq!(
            all_matches("x", &s, RegexFlags::default())
                .unwrap()
                .lines()
                .count(),
            501
        );
    }
    #[test]
    fn extracts_matches_and_named_groups() {
        let hits = run_regex(
            r"(?P<user>\w+)@(?P<host>[\w.]+)",
            "a@b.com and c@d.org",
            RegexFlags::default(),
        )
        .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].text, "a@b.com");
        assert_eq!(hits[0].groups[0], ("user".into(), Some("a".into())));
        assert_eq!(hits[0].groups[1], ("host".into(), Some("b.com".into())));
    }
}
