use rand::Rng;
use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_plugin::{
    CmdMatcher, FeatureDef, ItemKind, Permission, PluginManifest, SearchItem, ToolProvider,
};
use uuid::Uuid;

const NANOID_ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_-";
const PWD_LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const PWD_UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const PWD_DIGIT: &[u8] = b"0123456789";
const PWD_SYMBOL: &[u8] = b"!@#$%^&*()-_=+[]{}?";
const PWD_ALL: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_=+[]{}?";

pub fn generate_nanoid(len: usize) -> String {
    let n = len.clamp(4, 128);
    let mut rng = rand::rng();
    (0..n)
        .map(|_| NANOID_ALPHABET[rng.random_range(0..NANOID_ALPHABET.len())] as char)
        .collect()
}

pub fn generate_password(len: usize) -> String {
    let n = len.clamp(6, 128);
    let mut rng = rand::rng();
    let mut chars = Vec::with_capacity(n);
    chars.push(PWD_LOWER[rng.random_range(0..PWD_LOWER.len())] as char);
    chars.push(PWD_UPPER[rng.random_range(0..PWD_UPPER.len())] as char);
    chars.push(PWD_DIGIT[rng.random_range(0..PWD_DIGIT.len())] as char);
    chars.push(PWD_SYMBOL[rng.random_range(0..PWD_SYMBOL.len())] as char);
    while chars.len() < n {
        chars.push(PWD_ALL[rng.random_range(0..PWD_ALL.len())] as char);
    }
    // Fisher-Yates shuffle
    for i in (1..chars.len()).rev() {
        let j = rng.random_range(0..=i);
        chars.swap(i, j);
    }
    chars.into_iter().collect()
}

pub fn generate_alnum_password(len: usize) -> String {
    const ALNUM: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let n = len.clamp(6, 128);
    let mut rng = rand::rng();
    (0..n)
        .map(|_| ALNUM[rng.random_range(0..ALNUM.len())] as char)
        .collect()
}

/// Inline UUID v4/v7, NanoID, and random password generator (V04-01).
pub struct GeneratorProvider {
    manifest: PluginManifest,
}

impl Default for GeneratorProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl GeneratorProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.generator".into(),
                name: "随机生成器".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "内联生成 UUID v4/v7、NanoID 与随机强密码".into(),
                icon: "dices".into(),
                permissions: vec![Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "generator.inline".into(),
                    title: "UUID / 随机密码".into(),
                    explain: "输入 uuid / uuid7 / nanoid / pwd 16 直接回车复制".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "uuid".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "uuid7".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "guid".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "nanoid".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "pwd".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "pass".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "password".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "密码".into(),
                        },
                    ],
                }],
            },
        }
    }
}

fn make_inline(id: &str, value: String, subtitle: String, score: f64) -> SearchItem {
    SearchItem {
        id: id.into(),
        plugin_id: "builtin.generator".into(),
        feature_code: "generator.inline".into(),
        kind: ItemKind::Inline,
        title: value.clone(),
        subtitle: Some(subtitle),
        icon: Some("dices".into()),
        icon_path: None,
        score,
        inline_result: Some(value),
        payload: json!({}),
    }
}

impl ToolProvider for GeneratorProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed.len() > 32 {
            return Vec::new();
        }
        let mut parts = trimmed.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
        let arg_len = parts
            .next()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|_| parts.next().is_none());

        match cmd.as_str() {
            "uuid" | "uuid4" | "guid" if arg_len.is_none() => {
                let v4 = Uuid::new_v4();
                let v7 = Uuid::now_v7();
                vec![
                    make_inline(
                        "gen:uuid4",
                        v4.to_string(),
                        "UUID v4（随机）· 回车复制".into(),
                        2480.0,
                    ),
                    make_inline(
                        "gen:uuid4_simple",
                        v4.simple().to_string(),
                        "UUID v4（32 位无横线）· 回车复制".into(),
                        2460.0,
                    ),
                    make_inline(
                        "gen:uuid7",
                        v7.to_string(),
                        "UUID v7（时间有序）· 回车复制".into(),
                        2450.0,
                    ),
                ]
            }
            "uuid7" if arg_len.is_none() => {
                let v7 = Uuid::now_v7();
                vec![
                    make_inline(
                        "gen:uuid7",
                        v7.to_string(),
                        "UUID v7（时间有序）· 回车复制".into(),
                        2500.0,
                    ),
                    make_inline(
                        "gen:uuid7_simple",
                        v7.simple().to_string(),
                        "UUID v7（32 位无横线）· 回车复制".into(),
                        2470.0,
                    ),
                ]
            }
            "nanoid" | "nid" => {
                let len = arg_len.unwrap_or(21).clamp(4, 128);
                vec![make_inline(
                    "gen:nanoid",
                    generate_nanoid(len),
                    format!("NanoID（{len} 位）· 回车复制"),
                    2480.0,
                )]
            }
            "pwd" | "pass" | "password" | "mima" | "密码" => {
                let len = arg_len.unwrap_or(16).clamp(6, 128);
                vec![
                    make_inline(
                        "gen:pwd_strong",
                        generate_password(len),
                        format!("随机强密码（{len} 位，含符号）· 回车复制"),
                        2480.0,
                    ),
                    make_inline(
                        "gen:pwd_alnum",
                        generate_alnum_password(len),
                        format!("随机密码（{len} 位，仅字母数字）· 回车复制"),
                        2450.0,
                    ),
                ]
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_uuid_nanoid_and_password() {
        let cancel = AtomicBool::new(false);
        let p = GeneratorProvider::new();
        let uuids = p.query("uuid", &cancel);
        assert_eq!(uuids.len(), 3);
        assert!(Uuid::parse_str(uuids[0].inline_result.as_deref().unwrap()).is_ok());
        assert_eq!(uuids[1].inline_result.as_deref().unwrap().len(), 32);

        let nid = p.query("nanoid 12", &cancel);
        assert_eq!(nid[0].inline_result.as_deref().unwrap().len(), 12);

        let pwd = generate_password(20);
        assert_eq!(pwd.len(), 20);
        assert!(pwd.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pwd.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pwd.chars().any(|c| c.is_ascii_digit()));
        assert!(pwd.chars().any(|c| !c.is_ascii_alphanumeric()));
    }
}
