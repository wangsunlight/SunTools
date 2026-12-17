use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_plugin::{
    CmdMatcher, FeatureDef, ItemKind, Permission, PluginManifest, SearchItem, ToolProvider,
};

#[derive(Debug, Clone)]
pub struct TimestampSnapshot {
    pub seconds: i64,
    pub millis: i64,
    pub local_str: String,
    pub utc_str: String,
    pub rfc3339: String,
}

pub fn from_unix_seconds(sec: i64) -> Option<TimestampSnapshot> {
    let dt = DateTime::<Utc>::from_timestamp(sec, 0)?;
    Some(snapshot_from_utc(dt))
}

pub fn from_unix_millis(ms: i64) -> Option<TimestampSnapshot> {
    let dt = DateTime::<Utc>::from_timestamp_millis(ms)?;
    Some(snapshot_from_utc(dt))
}

pub fn now_snapshot() -> TimestampSnapshot {
    snapshot_from_utc(Utc::now())
}

/// Formats `target_secs` relative to `now_secs` in concise Chinese (e.g. `3 小时前`, `2 天后`).
pub fn relative_time_zh(target_secs: i64, now_secs: i64) -> String {
    let diff = target_secs - now_secs;
    let abs = diff.unsigned_abs();
    if abs < 5 {
        return "刚刚".into();
    }
    let suffix = if diff < 0 { "前" } else { "后" };
    if abs < 60 {
        format!("{abs} 秒{suffix}")
    } else if abs < 3600 {
        format!("{} 分钟{suffix}", abs / 60)
    } else if abs < 86_400 {
        format!("{} 小时{suffix}", abs / 3600)
    } else if abs < 86_400 * 30 {
        format!("{} 天{suffix}", abs / 86_400)
    } else if abs < 86_400 * 365 {
        format!("{} 个月{suffix}", abs / (86_400 * 30))
    } else {
        format!("{} 年{suffix}", abs / (86_400 * 365))
    }
}

pub fn parse_date_string(input: &str) -> Result<TimestampSnapshot> {
    let s = input.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(snapshot_from_utc(dt.with_timezone(&Utc)));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Ok(snapshot_from_utc(dt.with_timezone(&Utc)));
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S",
        "%Y-%m-%d",
        "%Y/%m/%d",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            let local = Local
                .from_local_datetime(&naive)
                .single()
                .or_else(|| Local.from_local_datetime(&naive).earliest())
                .context("无法解析本地时区时间")?;
            return Ok(snapshot_from_utc(local.with_timezone(&Utc)));
        }
        if let Ok(date) = chrono::NaiveDate::parse_from_str(s, fmt) {
            let naive = date.and_hms_opt(0, 0, 0).unwrap();
            let local = Local
                .from_local_datetime(&naive)
                .single()
                .context("无法解析本地日期")?;
            return Ok(snapshot_from_utc(local.with_timezone(&Utc)));
        }
    }
    anyhow::bail!("无法识别的日期格式（支持 YYYY-MM-DD HH:MM:SS 或 RFC3339）")
}

fn snapshot_from_utc(utc: DateTime<Utc>) -> TimestampSnapshot {
    let local = utc.with_timezone(&Local);
    TimestampSnapshot {
        seconds: utc.timestamp(),
        millis: utc.timestamp_millis(),
        local_str: local.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
        utc_str: utc.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        rfc3339: utc.to_rfc3339(),
    }
}

pub struct TimestampProvider {
    manifest: PluginManifest,
}

impl Default for TimestampProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl TimestampProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.timestamp".into(),
                name: "时间戳转换".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "Unix 秒/毫秒时间戳与多时区日期互转".into(),
                icon: "clock".into(),
                permissions: vec![Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "timestamp.main".into(),
                    title: "时间戳转换".into(),
                    explain: "秒/毫秒时间戳互转、ISO8601 与多时区对照".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "timestamp".into(),
                        },
                        CmdMatcher::Keyword { value: "ts".into() },
                        CmdMatcher::Keyword {
                            value: "time".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "now".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "时间".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "时间戳".into(),
                        },
                    ],
                }],
            },
        }
    }
}

impl ToolProvider for TimestampProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let s = input.trim();
        let lower = s.to_ascii_lowercase();

        if lower == "now" {
            let snap = now_snapshot();
            return vec![
                SearchItem {
                    id: "inline:ts:now:sec".into(),
                    plugin_id: "builtin.timestamp".into(),
                    feature_code: "timestamp.inline".into(),
                    kind: ItemKind::Inline,
                    title: snap.seconds.to_string(),
                    subtitle: Some(format!("当前 Unix 秒 · {}", snap.local_str)),
                    icon: Some("clock".into()),
                    icon_path: None,
                    score: 2450.0,
                    inline_result: Some(snap.seconds.to_string()),
                    payload: json!({}),
                },
                SearchItem {
                    id: "inline:ts:now:ms".into(),
                    plugin_id: "builtin.timestamp".into(),
                    feature_code: "timestamp.inline".into(),
                    kind: ItemKind::Inline,
                    title: snap.millis.to_string(),
                    subtitle: Some("当前 Unix 毫秒时间戳".into()),
                    icon: Some("clock".into()),
                    icon_path: None,
                    score: 2440.0,
                    inline_result: Some(snap.millis.to_string()),
                    payload: json!({}),
                },
            ];
        }

        if s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(snap) = s.parse::<i64>().ok().and_then(from_unix_seconds) {
                return vec![SearchItem {
                    id: format!("inline:ts:{s}"),
                    plugin_id: "builtin.timestamp".into(),
                    feature_code: "timestamp.inline".into(),
                    kind: ItemKind::Inline,
                    title: snap.local_str.clone(),
                    subtitle: Some(format!("时间戳(秒) · {}", snap.utc_str)),
                    icon: Some("clock".into()),
                    icon_path: None,
                    score: 2500.0,
                    inline_result: Some(snap.local_str),
                    payload: json!({}),
                }];
            }
        } else if s.len() == 13
            && s.bytes().all(|b| b.is_ascii_digit())
            && let Some(snap) = s.parse::<i64>().ok().and_then(from_unix_millis)
        {
            return vec![SearchItem {
                id: format!("inline:ts:{s}"),
                plugin_id: "builtin.timestamp".into(),
                feature_code: "timestamp.inline".into(),
                kind: ItemKind::Inline,
                title: snap.local_str.clone(),
                subtitle: Some(format!("时间戳(毫秒) · {}", snap.utc_str)),
                icon: Some("clock".into()),
                icon_path: None,
                score: 2500.0,
                inline_result: Some(snap.local_str),
                payload: json!({}),
            }];
        }

        // Date string like `2026-12-18` or `2026-12-18 09:30:00` or RFC 3339.
        if (8..=40).contains(&s.len())
            && s.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && (s.contains('-') || s.contains('/'))
            && let Ok(snap) = parse_date_string(s)
        {
            return vec![SearchItem {
                id: format!("inline:ts:date:{s}"),
                plugin_id: "builtin.timestamp".into(),
                feature_code: "timestamp.inline".into(),
                kind: ItemKind::Inline,
                title: snap.seconds.to_string(),
                subtitle: Some(format!("Unix 秒 · {}", snap.local_str)),
                icon: Some("clock".into()),
                icon_path: None,
                score: 2420.0,
                inline_result: Some(snap.seconds.to_string()),
                payload: json!({}),
            }];
        }

        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_unix_seconds_and_millis() {
        let s = from_unix_seconds(1_700_000_000).unwrap();
        assert_eq!(s.utc_str, "2023-11-14 22:13:20 UTC");
        let m = from_unix_millis(1_700_000_000_123).unwrap();
        assert_eq!(m.seconds, 1_700_000_000);
    }

    #[test]
    fn parses_rfc3339_and_local_date() {
        let s = parse_date_string("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(s.seconds, 1_700_000_000);
        assert!(parse_date_string("2026-12-18 10:30:00").is_ok());
    }

    #[test]
    fn formats_relative_time_zh() {
        assert_eq!(relative_time_zh(1000, 1002), "刚刚");
        assert_eq!(relative_time_zh(1000, 1180), "3 分钟前");
        assert_eq!(relative_time_zh(1000 + 7200, 1000), "2 小时后");
        assert_eq!(relative_time_zh(1000 - 86_400 * 5, 1000), "5 天前");
    }
}
