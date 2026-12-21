use crate::password::{MAX_LENGTH, MIN_LENGTH, PasswordOptions};
use rand::Rng;
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};
use uuid::Uuid;

const NANOID_ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_-";

pub fn generate_nanoid(len: usize) -> String {
    let n = len.clamp(4, 128);
    let mut rng = rand::rng();
    (0..n)
        .map(|_| NANOID_ALPHABET[rng.random_range(0..NANOID_ALPHABET.len())] as char)
        .collect()
}

pub fn generate_password(len: usize) -> String {
    PasswordOptions {
        length: len,
        ..Default::default()
    }
    .generate()
    .expect("default password alphabet is nonempty")
}

pub fn generate_alnum_password(len: usize) -> String {
    PasswordOptions {
        length: len,
        symbols: false,
        ..Default::default()
    }
    .generate()
    .expect("alphanumeric alphabet is nonempty")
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
            manifest: PluginManifest::builtin("builtin.generator", "dices", vec![]),
        }
    }
}

fn make_inline(id: &str, value: String, subtitle: String, score: f64) -> SearchItem {
    SearchItem {
        id: id.into(),
        plugin_id: "builtin.generator".into(),
        feature_code: "generator.inline".into(),
        kind: ItemKind::Inline,
        title: value,
        subtitle: Some(subtitle),
        icon: Some("dices".into()),
        icon_path: None,
        score,
        payload: serde_json::Value::Null,
    }
}

/// Optional single length argument: `Ok(None)` = absent, `Ok(Some(n))` = one positive
/// integer, `Err(())` = anything else (extra words, non-numeric, zero) so that plain
/// searches like `password manager` are not hijacked by a random password row.
fn parse_len_arg<'a>(mut rest: impl Iterator<Item = &'a str>) -> Result<Option<usize>, ()> {
    let Some(arg) = rest.next() else {
        return Ok(None);
    };
    if rest.next().is_some() {
        return Err(());
    }
    match arg.parse::<usize>() {
        Ok(n) if n > 0 => Ok(Some(n)),
        _ => Err(()),
    }
}

impl ToolProvider for GeneratorProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let trimmed = query.text;
        if trimmed.is_empty() || trimmed.len() > 32 {
            return Vec::new();
        }
        let mut parts = trimmed.split_whitespace();
        let cmd = parts.next().unwrap_or("");
        let is_uuid = cmd.eq_ignore_ascii_case("uuid")
            || cmd.eq_ignore_ascii_case("uuid4")
            || cmd.eq_ignore_ascii_case("guid");
        let is_uuid7 = !is_uuid && cmd.eq_ignore_ascii_case("uuid7");
        let is_nanoid = !is_uuid
            && !is_uuid7
            && (cmd.eq_ignore_ascii_case("nanoid") || cmd.eq_ignore_ascii_case("nid"));
        let is_pwd = !is_uuid
            && !is_uuid7
            && !is_nanoid
            && (cmd.eq_ignore_ascii_case("pwd")
                || cmd.eq_ignore_ascii_case("pass")
                || cmd.eq_ignore_ascii_case("password")
                || cmd.eq_ignore_ascii_case("mima")
                || cmd == "密码");
        if !is_uuid && !is_uuid7 && !is_nanoid && !is_pwd {
            return Vec::new();
        }
        let Ok(arg_len) = parse_len_arg(parts) else {
            return Vec::new();
        };

        if is_uuid && arg_len.is_none() {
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
        } else if is_uuid7 && arg_len.is_none() {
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
        } else if is_nanoid {
            let len = arg_len.unwrap_or(21).clamp(4, 128);
            vec![make_inline(
                "gen:nanoid",
                generate_nanoid(len),
                format!("NanoID（{len} 位）· 回车复制"),
                2480.0,
            )]
        } else if is_pwd {
            let len = arg_len.unwrap_or(16).clamp(MIN_LENGTH, MAX_LENGTH);
            // Bare descriptive queries open the configurable tool first.
            // Keep the quick-copy shortcuts and explicit lengths at the top.
            let quick = arg_len.is_some()
                || cmd.eq_ignore_ascii_case("pwd")
                || cmd.eq_ignore_ascii_case("pass");
            vec![
                make_inline(
                    "gen:pwd_strong",
                    generate_password(len),
                    format!("随机强密码（{len} 位，含符号）· 回车复制"),
                    if quick { 2480.0 } else { 1200.0 },
                ),
                make_inline(
                    "gen:pwd_alnum",
                    generate_alnum_password(len),
                    format!("随机密码（{len} 位，仅字母数字）· 回车复制"),
                    if quick { 2450.0 } else { 1180.0 },
                ),
            ]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_uuid_nanoid_and_password() {
        let p = GeneratorProvider::new();
        let uuids = p.query(&SearchQuery::new("uuid"));
        assert_eq!(uuids.len(), 3);
        assert!(Uuid::parse_str(&uuids[0].title).is_ok());
        assert_eq!(uuids[1].title.len(), 32);

        let nid = p.query(&SearchQuery::new("nanoid 12"));
        assert_eq!(nid[0].title.len(), 12);

        let pwd = generate_password(20);
        assert_eq!(pwd.len(), 20);
        assert!(pwd.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pwd.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pwd.chars().any(|c| c.is_ascii_digit()));
        assert!(pwd.chars().any(|c| !c.is_ascii_alphanumeric()));
    }

    #[test]
    fn rejects_extra_or_invalid_arguments() {
        let p = GeneratorProvider::new();
        assert!(!p.match_manifest_in_search());
        for q in [
            "password manager",
            "pass key",
            "密码 本",
            "uuid xxx",
            "uuid 12",
            "uuid7 5",
            "pwd 16 x",
            "nanoid abc",
            "pwd 0",
        ] {
            assert!(
                p.query(&SearchQuery::new(q)).is_empty(),
                "{q} should not match"
            );
        }
        assert_eq!(p.query(&SearchQuery::new("pwd 20"))[0].title.len(), 20);
        assert_eq!(p.query(&SearchQuery::new("密码")).len(), 2);
        assert_eq!(p.query(&SearchQuery::new("uuid7")).len(), 2);
    }
}
