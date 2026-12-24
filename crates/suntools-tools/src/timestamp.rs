use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone, Utc};
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};

#[derive(Debug, Clone)]
pub struct TimestampSnapshot {
    pub seconds: i64,
    pub millis: i64,
    subsec_nanos: u32,
    pub local_str: String,
    pub utc_str: String,
    pub rfc3339: Option<String>,
}

impl TimestampSnapshot {
    pub fn seconds_text(&self) -> String {
        SECONDS.format(self.seconds.into())
    }

    pub fn millis_text(&self) -> String {
        MILLIS.format(self.millis.into())
    }

    pub fn has_submillis(&self) -> bool {
        !self.subsec_nanos.is_multiple_of(1_000_000)
    }

    /// Use the coarsest unit that still describes the exact instant.
    pub fn unix_value(&self) -> (String, &'static str) {
        let extra_secs = i64::from(self.subsec_nanos / 1_000_000_000);
        let subsec_nanos = self.subsec_nanos % 1_000_000_000;
        let seconds = self.seconds.saturating_add(extra_secs);
        let unit = if subsec_nanos == 0 {
            SECONDS
        } else if subsec_nanos.is_multiple_of(1_000_000) {
            MILLIS
        } else if subsec_nanos.is_multiple_of(1_000) {
            MICROS
        } else {
            NANOS
        };
        let ticks = i128::from(seconds) * unit.per_second
            + i128::from(subsec_nanos) / (NANOS.per_second / unit.per_second);
        (unit.format(ticks), unit.label)
    }

    pub fn shifted_seconds(&self, offset: i64) -> Option<Self> {
        let extra_secs = i64::from(self.subsec_nanos / 1_000_000_000);
        let subsec_nanos = self.subsec_nanos % 1_000_000_000;
        let secs = self.seconds.checked_add(extra_secs)?.checked_add(offset)?;
        DateTime::from_timestamp(secs, subsec_nanos).map(snapshot_from_utc)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct UnixUnit {
    suffix: &'static str,
    label: &'static str,
    per_second: i128,
}

const SECONDS: UnixUnit = UnixUnit {
    suffix: "s",
    label: "秒",
    per_second: 1,
};
const MILLIS: UnixUnit = UnixUnit {
    suffix: "ms",
    label: "毫秒",
    per_second: 1_000,
};
const MICROS: UnixUnit = UnixUnit {
    suffix: "us",
    label: "微秒",
    per_second: 1_000_000,
};
const NANOS: UnixUnit = UnixUnit {
    suffix: "ns",
    label: "纳秒",
    per_second: 1_000_000_000,
};

impl UnixUnit {
    fn infer(digits: usize) -> Option<Self> {
        match digits {
            1..=11 => Some(SECONDS),
            12..=14 => Some(MILLIS),
            15..=17 => Some(MICROS),
            18..=20 => Some(NANOS),
            _ => None,
        }
    }

    fn format(self, value: i128) -> String {
        let mut text = value.to_string();
        // For example, 1500 milliseconds would be read as 1500 seconds.
        if Self::infer(text.trim_start_matches('-').len()) != Some(self) {
            text.push_str(self.suffix);
        }
        text
    }

    fn parse(self, number: &str) -> Option<TimestampSnapshot> {
        let ticks = number.parse::<i128>().ok()?;
        let secs = ticks.div_euclid(self.per_second).try_into().ok()?;
        let nanos = ticks.rem_euclid(self.per_second) * (NANOS.per_second / self.per_second);
        DateTime::from_timestamp(secs, nanos as u32).map(snapshot_from_utc)
    }
}

pub fn from_unix_seconds(sec: i64) -> Option<TimestampSnapshot> {
    let dt = DateTime::<Utc>::from_timestamp(sec, 0)?;
    Some(snapshot_from_utc(dt))
}

pub fn from_unix_millis(ms: i64) -> Option<TimestampSnapshot> {
    let dt = DateTime::<Utc>::from_timestamp_millis(ms)?;
    Some(snapshot_from_utc(dt))
}

fn unix_parts(raw: &str) -> Option<(&str, UnixUnit)> {
    let s = raw.trim();
    let number = s
        .trim_end_matches(|c: char| c.is_ascii_alphabetic() || matches!(c, 'µ' | 'μ'))
        .trim_end();
    let unsigned = number.strip_prefix(['+', '-']).unwrap_or(number);
    if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let suffix = s[number.len()..].trim_start();
    let unit = if suffix.is_empty() {
        UnixUnit::infer(unsigned.len())?
    } else if suffix.eq_ignore_ascii_case("µs") || suffix.eq_ignore_ascii_case("μs") {
        MICROS
    } else {
        [SECONDS, MILLIS, MICROS, NANOS]
            .into_iter()
            .find(|u| suffix.eq_ignore_ascii_case(u.suffix))?
    };
    Some((number, unit))
}

/// Explicit s/ms/us/µs/ns suffixes take precedence over the unsigned digit count.
pub fn parse_unix_timestamp(raw: &str) -> Option<std::result::Result<TimestampSnapshot, String>> {
    let s = raw.trim();
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.len() > 20 && digits.bytes().all(|b| b.is_ascii_digit()) {
        return Some(Err("时间戳位数超出范围".into()));
    }
    let (number, unit) = unix_parts(s)?;
    Some(
        unit.parse(number)
            .ok_or_else(|| format!("{}级时间戳超出范围", unit.label)),
    )
}

/// Keep short bare numbers and zero-padded IDs out of automatic suggestions.
pub fn inline_timestamp(s: &str) -> Option<(TimestampSnapshot, &'static str)> {
    let s = s.trim();
    if s.len() > 32 {
        return None;
    }
    let (number, unit) = unix_parts(s)?;
    let digits = number.strip_prefix(['+', '-']).unwrap_or(number);
    if number == s {
        if digits.len() > 1 && digits.starts_with('0') {
            return None;
        }
        if !matches!(digits.len(), 10 | 13 | 16 | 19) {
            return None;
        }
    }
    Some((unit.parse(number)?, unit.label))
}

pub fn now_snapshot() -> TimestampSnapshot {
    let utc = normalize_leap_second(Utc::now());
    let mut snap = from_unix_seconds(utc.timestamp()).unwrap_or_else(|| snapshot_from_utc(utc));
    snap.millis = utc.timestamp_millis();
    snap
}

/// Formats `target_secs` relative to `now_secs` in concise Chinese (e.g. `3 小时前`, `2 天后`).
pub fn relative_time_zh(target_secs: i64, now_secs: i64) -> String {
    let diff = target_secs.saturating_sub(now_secs);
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
        let months = ((u128::from(abs) * 12) / (86_400 * 365)).clamp(1, 11);
        format!("{months} 个月{suffix}")
    } else {
        format!("{} 年{suffix}", abs / (86_400 * 365))
    }
}

fn strip_ascii_utc_suffix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let split = bytes.len() - 3;
    if bytes[split..].eq_ignore_ascii_case(b"utc") && bytes[split - 1].is_ascii_whitespace() {
        Some(s[..split - 1].trim_end())
    } else {
        None
    }
}

pub fn parse_date_string(input: &str) -> Result<TimestampSnapshot> {
    let s = input.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(snapshot_from_utc(dt.with_timezone(&Utc)));
    }
    for tz_fmt in [
        "%Y-%m-%d %H:%M:%S%.f %:z",
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M %:z",
        "%Y-%m-%d %H:%M %z",
        "%Y/%m/%d %H:%M:%S%.f %:z",
        "%Y/%m/%d %H:%M:%S%.f %z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(s, tz_fmt) {
            return Ok(snapshot_from_utc(dt.with_timezone(&Utc)));
        }
    }
    if let Some(text) = strip_ascii_utc_suffix(s) {
        for utc_fmt in [
            "%Y-%m-%d %H:%M:%S%.f",
            "%Y-%m-%d %H:%M",
            "%Y/%m/%d %H:%M:%S%.f",
            "%Y/%m/%d %H:%M",
        ] {
            if let Ok(dt) = NaiveDateTime::parse_from_str(text, utc_fmt) {
                return Ok(snapshot_from_utc(dt.and_utc()));
            }
        }
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Ok(snapshot_from_utc(dt.with_timezone(&Utc)));
    }

    const DATETIME_FORMATS: &[&str] = &[
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y/%m/%d %H:%M:%S%.f",
        "%Y/%m/%d %H:%M",
    ];
    for fmt in DATETIME_FORMATS {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            let local = Local
                .from_local_datetime(&naive)
                .single()
                .or_else(|| Local.from_local_datetime(&naive).earliest())
                .or_else(|| Local.from_local_datetime(&naive).latest())
                .context("无法解析本地时区时间")?;
            return Ok(snapshot_from_utc(local.with_timezone(&Utc)));
        }
    }

    const DATE_FORMATS: &[&str] = &["%Y-%m-%d", "%Y/%m/%d"];
    for fmt in DATE_FORMATS {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(s, fmt) {
            let naive = date.and_hms_opt(0, 0, 0).unwrap();
            let local = Local
                .from_local_datetime(&naive)
                .single()
                .or_else(|| Local.from_local_datetime(&naive).earliest())
                .or_else(|| Local.from_local_datetime(&naive).latest())
                .or_else(|| {
                    let shifted = date.and_hms_opt(1, 0, 0)?;
                    Local.from_local_datetime(&shifted).earliest()
                })
                .context("无法解析本地日期")?;
            return Ok(snapshot_from_utc(local.with_timezone(&Utc)));
        }
    }
    anyhow::bail!("无法识别的日期格式（支持 YYYY-MM-DD HH:MM:SS 或 RFC3339）")
}

fn normalize_leap_second(utc: DateTime<Utc>) -> DateTime<Utc> {
    let nanos = utc.timestamp_subsec_nanos();
    if nanos >= 1_000_000_000 {
        let carry_secs = i64::from(nanos / 1_000_000_000);
        let rem_nanos = nanos % 1_000_000_000;
        if let Some(secs) = utc.timestamp().checked_add(carry_secs)
            && let Some(normalized) = DateTime::from_timestamp(secs, rem_nanos)
        {
            return normalized;
        }
    }
    utc
}

fn snapshot_from_utc(utc: DateTime<Utc>) -> TimestampSnapshot {
    let utc = normalize_leap_second(utc);
    let local = utc.with_timezone(&Local);
    TimestampSnapshot {
        seconds: utc.timestamp(),
        millis: utc.timestamp_millis(),
        subsec_nanos: utc.timestamp_subsec_nanos(),
        local_str: local.format("%Y-%m-%d %H:%M:%S%.f %:z").to_string(),
        utc_str: utc.format("%Y-%m-%d %H:%M:%S%.f UTC").to_string(),
        rfc3339: (0..=9999).contains(&utc.year()).then(|| utc.to_rfc3339()),
    }
}

fn looks_like_date_candidate(s: &str) -> bool {
    if !(8..=48).contains(&s.len()) {
        return false;
    }
    let first = s.as_bytes()[0];
    if first.is_ascii_digit() || matches!(first, b'+' | b'-') {
        return s.contains('-')
            || s.contains('/')
            || (first.is_ascii_digit() && s.contains(':') && s.contains(' '));
    }
    // RFC 2822 strings such as "Tue, 14 Nov 2023 22:13:20 +0000".
    first.is_ascii_alphabetic() && s.contains(',') && s.contains(':')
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
            manifest: PluginManifest::builtin(
                "builtin.timestamp",
                "clock",
                suntools_plugin::builtin::features("builtin.timestamp"),
            ),
        }
    }
}

impl ToolProvider for TimestampProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let s = query.text;
        if s.eq_ignore_ascii_case("now") {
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
                    payload: serde_json::Value::Null,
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
                    payload: serde_json::Value::Null,
                },
            ];
        }

        if let Some((snap, unit)) = inline_timestamp(s) {
            return vec![SearchItem {
                id: format!("inline:ts:{s}"),
                plugin_id: "builtin.timestamp".into(),
                feature_code: "timestamp.inline".into(),
                kind: ItemKind::Inline,
                title: snap.local_str,
                subtitle: Some(format!("时间戳({unit}) · {}", snap.utc_str)),
                icon: Some("clock".into()),
                icon_path: None,
                score: 2500.0,
                payload: serde_json::Value::Null,
            }];
        }

        // Date string like `2026-12-18`, `2026-12-18 09:30:00`, RFC 3339, RFC 2822, or extended years.
        if looks_like_date_candidate(s)
            && let Ok(snap) = parse_date_string(s)
        {
            let (value, unit) = snap.unix_value();
            return vec![SearchItem {
                id: format!("inline:ts:date:{s}"),
                plugin_id: "builtin.timestamp".into(),
                feature_code: "timestamp.inline".into(),
                kind: ItemKind::Inline,
                title: value,
                subtitle: Some(format!("Unix {unit} · {}", snap.local_str)),
                icon: Some("clock".into()),
                icon_path: None,
                score: 2420.0,
                payload: serde_json::Value::Null,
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
    fn explicit_units_and_fractional_dates_round_trip_without_losing_precision() {
        for (date, unix) in [
            ("1970-01-01T00:00:01.500Z", "1500ms"),
            ("1969-12-31T23:59:59.999Z", "-1ms"),
            ("1970-01-01T00:00:00.000123Z", "123us"),
            ("1969-12-31T23:59:59.999999999Z", "-1ns"),
            ("2023-11-14T22:13:20.123456789Z", "1700000000123456789"),
            ("2500-01-01T00:00:00.000000001Z", "16725225600000000001"),
        ] {
            let snap = parse_date_string(date).unwrap();
            assert_eq!(snap.unix_value().0, unix);
            let parsed = parse_unix_timestamp(unix).unwrap().unwrap();
            assert_eq!(parsed.rfc3339, snap.rfc3339);
            for text in [&snap.utc_str, &snap.local_str] {
                assert_eq!(parse_date_string(text).unwrap().unix_value().0, unix);
            }
        }
        assert_eq!(parse_unix_timestamp("1500").unwrap().unwrap().seconds, 1500);
        assert_eq!(
            parse_unix_timestamp("+1500 MS").unwrap().unwrap().millis,
            1500
        );
        assert_eq!(
            parse_unix_timestamp("123µs")
                .unwrap()
                .unwrap()
                .unix_value()
                .0,
            "123us"
        );
        assert!(parse_unix_timestamp("1m").is_none());
        assert!(
            parse_unix_timestamp("99999999999999999999999s")
                .unwrap()
                .is_err()
        );
        let p = TimestampProvider::new();
        let date = "1970-01-01T00:00:01.500Z";
        let unix = p.query(&SearchQuery::new(date))[0].title.clone();
        assert_eq!(
            p.query(&SearchQuery::new(&unix))[0].title,
            parse_date_string(date).unwrap().local_str
        );
        assert!(p.query(&SearchQuery::new("1500")).is_empty());
    }

    #[test]
    fn copied_dates_round_trip_to_the_same_millisecond() {
        for ms in [1700000000123, 1700000000000, -1] {
            let snap = from_unix_millis(ms).unwrap();
            for date in [
                &snap.local_str,
                &snap.utc_str,
                snap.rfc3339.as_ref().unwrap(),
            ] {
                assert_eq!(parse_date_string(date).unwrap().millis, ms, "{date}");
            }
        }
        let value =
            TimestampProvider::new().query(&SearchQuery::new("2023-11-14 22:13:20.123 UTC"));
        assert_eq!(value[0].title, "1700000000123");
    }

    #[test]
    fn rfc3339_requires_a_four_digit_utc_year() {
        for sec in [253402300800, -62167219201] {
            let snap = from_unix_seconds(sec).unwrap();
            assert!(snap.rfc3339.is_none());
            assert_eq!(parse_date_string(&snap.utc_str).unwrap().seconds, sec);
        }
        for sec in [253402300799, -62167219200] {
            let snap = from_unix_seconds(sec).unwrap();
            assert_eq!(
                parse_date_string(&snap.rfc3339.unwrap()).unwrap().seconds,
                sec
            );
        }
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
        // Extreme i64 values must not panic on subtraction overflow.
        let _ = relative_time_zh(i64::MAX, i64::MIN);
        let _ = relative_time_zh(i64::MIN, i64::MAX);
    }

    #[test]
    fn parses_signed_and_subsecond_unix_timestamps_and_naive_iso() {
        // Leading '+' on an 11-digit second timestamp must not be misclassified as millis.
        let pos_sec = parse_unix_timestamp("+1700000000").unwrap().unwrap();
        assert_eq!(pos_sec.seconds, 1_700_000_000);
        let pos_11 = parse_unix_timestamp("+10000000000").unwrap().unwrap();
        assert_eq!(pos_11.seconds, 10_000_000_000);

        let ms = parse_unix_timestamp("1700000000123").unwrap().unwrap();
        assert_eq!(ms.millis, 1_700_000_000_123);

        let us = parse_unix_timestamp("1700000000123456").unwrap().unwrap();
        assert_eq!(us.seconds, 1_700_000_000);
        assert_eq!(us.millis, 1_700_000_000_123);

        let ns = parse_unix_timestamp("1700000000123456789")
            .unwrap()
            .unwrap();
        assert_eq!(ns.seconds, 1_700_000_000);
        assert_eq!(ns.millis, 1_700_000_000_123);

        assert!(parse_unix_timestamp("2026-12-18").is_none());
        assert!(parse_date_string("2026-12-18T10:30:00").is_ok());
        assert!(parse_date_string("2026-12-18T10:30:00.500").is_ok());
        assert!(parse_date_string("2026-12-18").is_ok());
    }

    #[test]
    fn normalizes_leap_second_and_rejects_zero_padded_bare_numbers() {
        let leap = parse_date_string("2016-12-31T23:59:60Z").unwrap();
        assert_eq!(leap.seconds, 1_483_228_800);
        assert_eq!(leap.unix_value(), ("1483228800".into(), "秒"));
        let shifted = leap.shifted_seconds(3600).unwrap();
        assert_eq!(shifted.utc_str, "2017-01-01 01:00:00 UTC");

        // Bare zero-padded numbers must not hijack launcher suggestions.
        for padded in ["0000000001", "0000000000001", "+0000000001", "-0000000001"] {
            assert!(inline_timestamp(padded).is_none(), "{padded}");
        }
        // Explicit unit suffix still works for 0s.
        assert_eq!(inline_timestamp("0s").unwrap().0.seconds, 0);
    }

    #[test]
    fn parses_extended_formats_rfc2822_in_query_and_smooth_relative_months() {
        let p = TimestampProvider::new();
        // RFC 2822 query
        let rfc2822 = p.query(&SearchQuery::new("Tue, 14 Nov 2023 22:13:20 +0000"));
        assert_eq!(rfc2822.len(), 1);
        assert_eq!(rfc2822[0].title, "1700000000");

        // Negative & 5-digit years in query
        let neg_year = p.query(&SearchQuery::new("-0001-12-31 23:59:59 UTC"));
        assert_eq!(neg_year.len(), 1);
        assert_eq!(neg_year[0].title, "-62167219201");
        let five_digit = p.query(&SearchQuery::new("+10000-01-01 00:00:00 UTC"));
        assert_eq!(five_digit.len(), 1);
        assert_eq!(five_digit[0].title, "253402300800s");

        // Lowercase utc, %z offset without colon, T-HH:MM, and slash HH:MM
        assert_eq!(
            parse_date_string("2023-11-14 22:13:20 utc")
                .unwrap()
                .seconds,
            1_700_000_000
        );
        assert_eq!(
            parse_date_string("2023-11-14 22:13:20 +0000")
                .unwrap()
                .seconds,
            1_700_000_000
        );
        assert!(parse_date_string("2026-12-18T10:30").is_ok());
        assert!(parse_date_string("2026/12/18 10:30").is_ok());

        // Relative time smoothly avoids "12 个月前/后" in 360-364 day range.
        for days in 360..=364 {
            assert_eq!(relative_time_zh(0, 86_400 * days), "11 个月前");
            assert_eq!(relative_time_zh(86_400 * days, 0), "11 个月后");
        }
        assert_eq!(relative_time_zh(0, 86_400 * 365), "1 年前");
    }

    #[test]
    fn now_snapshot_formats_whole_seconds_while_keeping_live_millis() {
        let snap = now_snapshot();
        assert!(!snap.local_str.contains('.'), "{}", snap.local_str);
        assert!(!snap.utc_str.contains('.'), "{}", snap.utc_str);
        assert!(!snap.has_submillis());
        assert_eq!(snap.millis.div_euclid(1000), snap.seconds);
    }
}
