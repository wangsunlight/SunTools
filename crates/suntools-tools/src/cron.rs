use crate::timestamp::relative_time_zh;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use serde_json::json;
use std::collections::BTreeSet;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, SearchQuery, ToolProvider};

const MIN_YEAR: i32 = 1970;
const MAX_YEAR: i32 = 2099;
const MAX_SEARCH_YEARS: i32 = 100;
const MAX_SCHEDULER_STEPS: usize = 120_000;

const MONTH_NAMES: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const DOW_NAMES: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const DOW_ZH: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// Recognized Cron dialect / field count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronFormat {
    /// Standard 5-field Linux / Crontab / Kubernetes / GitHub Actions format.
    Standard5,
    /// 6-field Spring / Quartz / robfig/cron format with leading seconds.
    Extended6,
    /// 7-field Quartz format with leading seconds and trailing year.
    Extended7,
    /// Standard Vixie Cron nickname (`@daily`, `@hourly`, etc.).
    Macro(&'static str),
}

impl CronFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standard5 => "5 位 · Linux / Crontab",
            Self::Extended6 => "6 位 · Spring / Quartz",
            Self::Extended7 => "7 位 · Quartz 含年",
            Self::Macro(_) => "预设宏",
        }
    }

    pub fn has_seconds(self) -> bool {
        matches!(self, Self::Extended6 | Self::Extended7)
    }
}

/// Identifies a single Cron field slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronFieldKind {
    Second,
    Minute,
    Hour,
    DayOfMonth,
    Month,
    DayOfWeek,
    Year,
}

impl CronFieldKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Second => "秒",
            Self::Minute => "分",
            Self::Hour => "时",
            Self::DayOfMonth => "日",
            Self::Month => "月",
            Self::DayOfWeek => "周",
            Self::Year => "年",
        }
    }

    pub fn range_hint(self) -> &'static str {
        match self {
            Self::Second => "0–59",
            Self::Minute => "0–59",
            Self::Hour => "0–23",
            Self::DayOfMonth => "1–31 / L / W",
            Self::Month => "1–12 / JAN–DEC",
            Self::DayOfWeek => "0–7 / SUN–SAT",
            Self::Year => "1970–2099",
        }
    }

    pub fn bounds(self) -> (u32, u32) {
        match self {
            Self::Second | Self::Minute => (0, 59),
            Self::Hour => (0, 23),
            Self::DayOfMonth => (1, 31),
            Self::Month => (1, 12),
            Self::DayOfWeek => (0, 6),
            Self::Year => (MIN_YEAR as u32, MAX_YEAR as u32),
        }
    }
}

/// Human-readable breakdown of one field in a parsed Cron expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronFieldBreakdown {
    pub kind: CronFieldKind,
    pub label: &'static str,
    pub raw: String,
    pub range_hint: &'static str,
    pub meaning_zh: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DomMatcher {
    /// True when the field is `*` or `?` (no restriction).
    unrestricted: bool,
    /// Bit `d` (1..=31) set when day `d` matches directly.
    days_mask: u32,
    /// `L` (offset 0) or `L-n` (offset `n`).
    last_offsets: Vec<u32>,
    /// `nW` nearest weekday to day `n` within the same month.
    nearest_weekdays: Vec<u32>,
}

impl DomMatcher {
    fn matches(&self, year: i32, month: u32, day: u32) -> bool {
        if self.unrestricted {
            return true;
        }
        if (self.days_mask & (1u32 << day)) != 0 {
            return true;
        }
        let dim = days_in_month(year, month);
        for &offset in &self.last_offsets {
            if let Some(target) = dim.checked_sub(offset)
                && target >= 1
                && day == target
            {
                return true;
            }
        }
        for &target in &self.nearest_weekdays {
            if target <= dim && nearest_weekday_in_month(year, month, target, dim) == day {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DowMatcher {
    /// True when the field is `*` or `?` (no restriction).
    unrestricted: bool,
    /// Bit `d` (0=Sun..=6=Sat) set when weekday `d` matches directly.
    days_mask: u8,
    /// Bit `d` (0..=6) set for `dL` (last weekday `d` of month).
    last_weekdays_mask: u8,
    /// `(dow 0..=6, nth 1..=5)` for `d#n` (n-th weekday `d` of month).
    nth_weekdays: Vec<(u8, u8)>,
}

impl DowMatcher {
    fn matches(&self, year: i32, month: u32, day: u32) -> bool {
        if self.unrestricted {
            return true;
        }
        let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
            return false;
        };
        let dow = date.weekday().num_days_from_sunday() as u8;
        if (self.days_mask & (1u8 << dow)) != 0 {
            return true;
        }
        let dim = days_in_month(year, month);
        if (self.last_weekdays_mask & (1u8 << dow)) != 0 && day + 7 > dim {
            return true;
        }
        let nth = ((day - 1) / 7 + 1) as u8;
        self.nth_weekdays.iter().any(|&(d, n)| d == dow && n == nth)
    }
}

/// Parsed, validated Cron schedule supporting 5-field Linux, 6-field Spring/Quartz,
/// 7-field Quartz (with year), and `@daily`/`@hourly`/etc. nicknames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    raw: String,
    format: CronFormat,
    seconds: u64,
    minutes: u64,
    hours: u32,
    dom: DomMatcher,
    months: u16,
    dow: DowMatcher,
    /// `None` means any year in `MIN_YEAR..=MAX_YEAR`; otherwise sorted matching years.
    years: Option<Vec<i32>>,
    fields: Vec<CronFieldBreakdown>,
    description_zh: String,
}

impl CronSchedule {
    /// Parses a Cron expression and produces its Chinese description and per-field breakdown.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("请输入 Cron 表达式（支持 5 位 Linux 或 6/7 位 Spring/Quartz）".into());
        }
        if trimmed.len() > 256 {
            return Err("Cron 表达式过长（最多 256 字符）".into());
        }
        if trimmed.contains(['\n', '\r']) {
            return Err("Cron 表达式必须为单行".into());
        }

        if let Some((macro_name, expanded)) = expand_macro(trimmed) {
            let mut inner = Self::parse_tokens(trimmed, expanded, CronFormat::Macro(macro_name))?;
            inner.description_zh = match macro_name {
                "@yearly" | "@annually" => "每年 1 月 1 日 00:00".into(),
                "@monthly" => "每月 1 日 00:00".into(),
                "@weekly" => "每周日 00:00".into(),
                "@daily" | "@midnight" => "每天 00:00".into(),
                "@hourly" => "每小时整点".into(),
                _ => inner.description_zh,
            };
            return Ok(inner);
        }
        if trimmed.starts_with('@') {
            return Err(format!(
                "不支持的宏「{trimmed}」（支持 @yearly、@annually、@monthly、@weekly、@daily、@midnight、@hourly）"
            ));
        }

        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let format = match tokens.len() {
            5 => CronFormat::Standard5,
            6 => CronFormat::Extended6,
            7 => CronFormat::Extended7,
            n => {
                return Err(format!(
                    "字段数量为 {n}，应为 5 位（分 时 日 月 周）、6 位（秒 分 时 日 月 周）或 7 位（含年）"
                ));
            }
        };
        Self::parse_tokens(trimmed, trimmed, format)
    }

    fn parse_tokens(raw_input: &str, expr: &str, format: CronFormat) -> Result<Self, String> {
        let tokens: Vec<&str> = expr.split_whitespace().collect();
        let (sec_tok, min_tok, hour_tok, dom_tok, mon_tok, dow_tok, year_tok) = match tokens.len() {
            5 => (
                None, tokens[0], tokens[1], tokens[2], tokens[3], tokens[4], None,
            ),
            6 => (
                Some(tokens[0]),
                tokens[1],
                tokens[2],
                tokens[3],
                tokens[4],
                tokens[5],
                None,
            ),
            7 => (
                Some(tokens[0]),
                tokens[1],
                tokens[2],
                tokens[3],
                tokens[4],
                tokens[5],
                Some(tokens[6]),
            ),
            _ => unreachable!("validated field count"),
        };

        let seconds = match sec_tok {
            Some(tok) => parse_simple_mask(tok, 0, 59, CronFieldKind::Second, None)?,
            None => 1u64, // second 0
        };
        let minutes = parse_simple_mask(min_tok, 0, 59, CronFieldKind::Minute, None)?;
        let hours = parse_simple_mask(hour_tok, 0, 23, CronFieldKind::Hour, None)? as u32;
        let dom = parse_dom(dom_tok)?;
        let months =
            parse_simple_mask(mon_tok, 1, 12, CronFieldKind::Month, Some(&MONTH_NAMES))? as u16;
        let dow = parse_dow(dow_tok)?;
        let years = match year_tok {
            Some(tok) => parse_years(tok)?,
            None => None,
        };

        let mut fields = Vec::with_capacity(tokens.len());
        if let Some(tok) = sec_tok {
            fields.push(CronFieldBreakdown {
                kind: CronFieldKind::Second,
                label: CronFieldKind::Second.label(),
                raw: tok.to_owned(),
                range_hint: CronFieldKind::Second.range_hint(),
                meaning_zh: describe_simple_field(tok, seconds, 0, 59, "秒", "每秒"),
            });
        }
        fields.push(CronFieldBreakdown {
            kind: CronFieldKind::Minute,
            label: CronFieldKind::Minute.label(),
            raw: min_tok.to_owned(),
            range_hint: CronFieldKind::Minute.range_hint(),
            meaning_zh: describe_simple_field(min_tok, minutes, 0, 59, "分", "每分钟"),
        });
        fields.push(CronFieldBreakdown {
            kind: CronFieldKind::Hour,
            label: CronFieldKind::Hour.label(),
            raw: hour_tok.to_owned(),
            range_hint: CronFieldKind::Hour.range_hint(),
            meaning_zh: describe_simple_field(hour_tok, u64::from(hours), 0, 23, "时", "每小时"),
        });
        fields.push(CronFieldBreakdown {
            kind: CronFieldKind::DayOfMonth,
            label: CronFieldKind::DayOfMonth.label(),
            raw: dom_tok.to_owned(),
            range_hint: CronFieldKind::DayOfMonth.range_hint(),
            meaning_zh: describe_dom(dom_tok, &dom),
        });
        fields.push(CronFieldBreakdown {
            kind: CronFieldKind::Month,
            label: CronFieldKind::Month.label(),
            raw: mon_tok.to_owned(),
            range_hint: CronFieldKind::Month.range_hint(),
            meaning_zh: describe_simple_field(mon_tok, u64::from(months), 1, 12, "月", "每月"),
        });
        fields.push(CronFieldBreakdown {
            kind: CronFieldKind::DayOfWeek,
            label: CronFieldKind::DayOfWeek.label(),
            raw: dow_tok.to_owned(),
            range_hint: CronFieldKind::DayOfWeek.range_hint(),
            meaning_zh: describe_dow(dow_tok, &dow),
        });
        if let Some(tok) = year_tok {
            fields.push(CronFieldBreakdown {
                kind: CronFieldKind::Year,
                label: CronFieldKind::Year.label(),
                raw: tok.to_owned(),
                range_hint: CronFieldKind::Year.range_hint(),
                meaning_zh: describe_years(tok, years.as_deref()),
            });
        }

        let description_zh = build_human_description(&HumanizeCtx {
            sec_tok,
            seconds,
            min_tok,
            minutes,
            hour_tok,
            hours,
            dom_tok,
            dom: &dom,
            mon_tok,
            months,
            dow_tok,
            dow: &dow,
            year_tok,
            years: years.as_deref(),
        });

        Ok(Self {
            raw: raw_input.to_owned(),
            format,
            seconds,
            minutes,
            hours,
            dom,
            months,
            dow,
            years,
            fields,
            description_zh,
        })
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn format(&self) -> CronFormat {
        self.format
    }

    pub fn has_seconds(&self) -> bool {
        self.format.has_seconds()
    }

    pub fn description_zh(&self) -> &str {
        &self.description_zh
    }

    pub fn fields(&self) -> &[CronFieldBreakdown] {
        &self.fields
    }

    /// Converts the expression cleanly between 5-field (Linux) and 6-field (Spring/Quartz).
    pub fn convert_to_six_field(&self, six_field: bool) -> String {
        let base_expr = match self.format {
            CronFormat::Macro(m) => expand_macro(m).map_or(self.raw.as_str(), |(_, e)| e),
            _ => self.raw.as_str(),
        };
        let tokens: Vec<&str> = base_expr.split_whitespace().collect();
        match (six_field, tokens.len()) {
            (true, 5) => {
                // Convert 5-field -> 6-field by prepending `0` seconds.
                format!("0 {}", tokens.join(" "))
            }
            (false, 6 | 7) => {
                // Drop leading seconds (and trailing year if 7-field) and normalize `?` -> `*`.
                tokens[1..6]
                    .iter()
                    .map(|&t| if t == "?" { "*" } else { t })
                    .collect::<Vec<_>>()
                    .join(" ")
            }
            _ => tokens.join(" "),
        }
    }

    fn matches_day(&self, year: i32, month: u32, day: u32) -> bool {
        match (self.dom.unrestricted, self.dow.unrestricted) {
            (true, true) => true,
            (false, true) => self.dom.matches(year, month, day),
            (true, false) => self.dow.matches(year, month, day),
            // Standard Vixie Cron / POSIX rule: when both DOM and DOW are restricted, either match fires.
            (false, false) => {
                self.dom.matches(year, month, day) || self.dow.matches(year, month, day)
            }
        }
    }

    /// Computes up to `count` upcoming naive trigger instants strictly after `after`.
    pub fn next_runs_naive(&self, after: NaiveDateTime, count: usize) -> Vec<NaiveDateTime> {
        if count == 0 {
            return Vec::new();
        }
        let max_year = (after.year().saturating_add(MAX_SEARCH_YEARS)).min(MAX_YEAR);
        let mut out = Vec::with_capacity(count);

        // Start strictly after `after`, snapped to minute boundary for 5-field expressions.
        let Some(mut cur) = (if self.has_seconds() {
            after
                .with_nanosecond(0)
                .and_then(|dt| dt.checked_add_signed(chrono::Duration::seconds(1)))
        } else {
            after
                .with_second(0)
                .and_then(|dt| dt.with_nanosecond(0))
                .and_then(|dt| dt.checked_add_signed(chrono::Duration::minutes(1)))
        }) else {
            return out;
        };

        let mut steps = 0usize;
        while out.len() < count && cur.year() <= max_year && steps < MAX_SCHEDULER_STEPS {
            steps += 1;
            let y = cur.year();

            // 1. Year check
            if let Some(allowed) = &self.years
                && allowed.binary_search(&y).is_err()
            {
                let Some(&next_y) = allowed.iter().find(|&&yr| yr > y && yr <= max_year) else {
                    break;
                };
                let Some(next_dt) =
                    NaiveDate::from_ymd_opt(next_y, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0))
                else {
                    break;
                };
                cur = next_dt;
                continue;
            }

            // 2. Month check
            let m = cur.month();
            if (self.months & (1u16 << m)) == 0 {
                if let Some(next_m) = next_set_bit_u64(u64::from(self.months), m + 1, 12) {
                    let Some(next_dt) =
                        NaiveDate::from_ymd_opt(y, next_m, 1).and_then(|d| d.and_hms_opt(0, 0, 0))
                    else {
                        break;
                    };
                    cur = next_dt;
                } else {
                    let Some(next_dt) =
                        NaiveDate::from_ymd_opt(y + 1, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0))
                    else {
                        break;
                    };
                    cur = next_dt;
                }
                continue;
            }

            // 3. Day check (DOM / DOW combined)
            let d = cur.day();
            if !self.matches_day(y, m, d) {
                let Some(next_dt) = advance_day(y, m, d) else {
                    break;
                };
                cur = next_dt;
                continue;
            }

            // 4. Hour check
            let h = cur.hour();
            if (self.hours & (1u32 << h)) == 0 {
                if let Some(next_h) = next_set_bit_u64(u64::from(self.hours), h + 1, 23) {
                    let Some(next_dt) = cur.date().and_hms_opt(next_h, 0, 0) else {
                        break;
                    };
                    cur = next_dt;
                } else {
                    let Some(next_dt) = advance_day(y, m, d) else {
                        break;
                    };
                    cur = next_dt;
                }
                continue;
            }

            // 5. Minute check
            let min = cur.minute();
            if (self.minutes & (1u64 << min)) == 0 {
                if let Some(next_min) = next_set_bit_u64(self.minutes, min + 1, 59) {
                    let Some(next_dt) = cur.date().and_hms_opt(h, next_min, 0) else {
                        break;
                    };
                    cur = next_dt;
                } else {
                    let Some(next_dt) = cur
                        .date()
                        .and_hms_opt(h, 0, 0)
                        .and_then(|dt| dt.checked_add_signed(chrono::Duration::hours(1)))
                    else {
                        break;
                    };
                    cur = next_dt;
                }
                continue;
            }

            // 6. Second check
            let sec = cur.second();
            if (self.seconds & (1u64 << sec)) == 0 {
                if let Some(next_sec) = next_set_bit_u64(self.seconds, sec + 1, 59) {
                    let Some(next_dt) = cur.date().and_hms_opt(h, min, next_sec) else {
                        break;
                    };
                    cur = next_dt;
                } else {
                    let Some(next_dt) = cur
                        .date()
                        .and_hms_opt(h, min, 0)
                        .and_then(|dt| dt.checked_add_signed(chrono::Duration::minutes(1)))
                    else {
                        break;
                    };
                    cur = next_dt;
                }
                continue;
            }

            out.push(cur);
            let step = if self.has_seconds() {
                chrono::Duration::seconds(1)
            } else {
                chrono::Duration::minutes(1)
            };
            let Some(next_cur) = cur.checked_add_signed(step) else {
                break;
            };
            cur = next_cur;
        }
        out
    }

    /// Computes up to `count` upcoming trigger instants in UTC strictly after `after`.
    pub fn next_runs_utc(&self, after: DateTime<Utc>, count: usize) -> Vec<DateTime<Utc>> {
        self.next_runs_naive(after.naive_utc(), count)
            .into_iter()
            .map(|naive| naive.and_utc())
            .collect()
    }

    /// Computes up to `count` upcoming trigger instants in local time strictly after `after`.
    pub fn next_runs_local(&self, after: DateTime<Local>, count: usize) -> Vec<DateTime<Local>> {
        self.next_runs_naive(after.naive_local(), count)
            .into_iter()
            .filter_map(|naive| {
                Local
                    .from_local_datetime(&naive)
                    .single()
                    .or_else(|| Local.from_local_datetime(&naive).earliest())
                    .or_else(|| Local.from_local_datetime(&naive).latest())
            })
            .collect()
    }
}

/// Formats a trigger datetime with Chinese weekday suffix, e.g. `2026-12-30 09:00:00 周三`.
pub fn format_run_local(dt: DateTime<Local>) -> String {
    let dow = DOW_ZH[dt.weekday().num_days_from_sunday() as usize];
    format!("{} {dow}", dt.format("%Y-%m-%d %H:%M:%S"))
}

/// Formats a UTC trigger datetime with Chinese weekday suffix.
pub fn format_run_utc(dt: DateTime<Utc>) -> String {
    let dow = DOW_ZH[dt.weekday().num_days_from_sunday() as usize];
    format!("{} UTC {dow}", dt.format("%Y-%m-%d %H:%M:%S"))
}

/// Strict prefilter for bare Cron auto-detection in the launcher search box and clipboard.
/// Requires either a standard `@macro` or 5–7 Cron tokens containing at least one structural
/// Cron marker (`*`, `?`, `/`, `L`, `W`, `#`), preventing plain space-separated numbers or prose
/// from false-triggering.
pub fn looks_like_bare_cron(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 96 || s.contains(['\n', '\r']) {
        return false;
    }
    if expand_macro(s).is_some() {
        return true;
    }
    let tokens: Vec<&str> = s.split_whitespace().collect();
    if !(5..=7).contains(&tokens.len()) {
        return false;
    }
    // Leading time fields (minute & hour, or second, minute & hour) never contain letters.
    let numeric_prefix = if tokens.len() == 5 { 2 } else { 3 };
    if !tokens[..numeric_prefix].iter().all(|tok| {
        !tok.is_empty()
            && tok
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'*' | b'/' | b'-' | b','))
    }) {
        return false;
    }
    let has_marker = tokens.iter().any(|tok| {
        tok.bytes().any(|b| matches!(b, b'*' | b'?' | b'/' | b'#'))
            || tok.eq_ignore_ascii_case("L")
            || tok.to_ascii_uppercase().starts_with("L-")
            || (tok.len() >= 2
                && tok.as_bytes()[0].is_ascii_digit()
                && matches!(tok.as_bytes()[tok.len() - 1], b'L' | b'l' | b'W' | b'w'))
    });
    if !has_marker {
        return false;
    }
    tokens.iter().all(|tok| {
        !tok.is_empty()
            && tok.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'*' | b'/' | b'-' | b',' | b'?' | b'#')
            })
    })
}

/// Attempts to parse a bare (unprefixed) Cron expression only when it passes `looks_like_bare_cron`.
pub fn parse_bare_cron(raw: &str) -> Option<CronSchedule> {
    if !looks_like_bare_cron(raw) {
        return None;
    }
    CronSchedule::parse(raw).ok()
}

/// Curated presets for one-click Cron generation.
pub struct CronPreset {
    pub label: &'static str,
    pub expr_5: &'static str,
    pub expr_6: &'static str,
}

pub const PRESETS: &[CronPreset] = &[
    CronPreset {
        label: "每分钟",
        expr_5: "* * * * *",
        expr_6: "0 * * * * ?",
    },
    CronPreset {
        label: "每 5 分钟",
        expr_5: "*/5 * * * *",
        expr_6: "0 */5 * * * ?",
    },
    CronPreset {
        label: "每 15 分钟",
        expr_5: "*/15 * * * *",
        expr_6: "0 */15 * * * ?",
    },
    CronPreset {
        label: "每小时整点",
        expr_5: "0 * * * *",
        expr_6: "0 0 * * * ?",
    },
    CronPreset {
        label: "每天 00:00",
        expr_5: "0 0 * * *",
        expr_6: "0 0 0 * * ?",
    },
    CronPreset {
        label: "每天 09:00",
        expr_5: "0 9 * * *",
        expr_6: "0 0 9 * * ?",
    },
    CronPreset {
        label: "工作日 09:00",
        expr_5: "0 9 * * 1-5",
        expr_6: "0 0 9 ? * 1-5",
    },
    CronPreset {
        label: "每周一 09:00",
        expr_5: "0 9 * * 1",
        expr_6: "0 0 9 ? * 1",
    },
    CronPreset {
        label: "每月 1 日",
        expr_5: "0 0 1 * *",
        expr_6: "0 0 0 1 * ?",
    },
    CronPreset {
        label: "每月最后一天",
        expr_5: "0 0 L * *",
        expr_6: "0 0 0 L * ?",
    },
];

/// Structured builder rule for a single Cron field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldRule {
    Every,
    Unspecified,
    Step { start: u32, step: u32 },
    Range { start: u32, end: u32 },
    Specific(BTreeSet<u32>),
    LastDay,
}

impl FieldRule {
    pub fn to_token(&self, kind: CronFieldKind) -> String {
        let (min, max) = kind.bounds();
        match self {
            Self::Every => "*".into(),
            Self::Unspecified => "?".into(),
            Self::LastDay => "L".into(),
            Self::Step { start, step } => {
                let s = (*step).clamp(1, (max - min).max(1));
                let st = (*start).clamp(min, max);
                if st == min {
                    format!("*/{s}")
                } else {
                    format!("{st}/{s}")
                }
            }
            Self::Range { start, end } => {
                let a = (*start).clamp(min, max);
                let b = (*end).clamp(a, max);
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            }
            Self::Specific(set) => {
                if set.is_empty() {
                    "*".into()
                } else {
                    set.iter()
                        .map(|v| (*v).clamp(min, max).to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                }
            }
        }
    }

    /// Parses a single Cron token into a visual builder rule when representable.
    pub fn from_token(token: &str, kind: CronFieldKind) -> Option<Self> {
        let t = token.trim();
        let (min, max) = kind.bounds();
        if t == "*" {
            return Some(Self::Every);
        }
        if t == "?" && matches!(kind, CronFieldKind::DayOfMonth | CronFieldKind::DayOfWeek) {
            return Some(Self::Unspecified);
        }
        if t.eq_ignore_ascii_case("L") && kind == CronFieldKind::DayOfMonth {
            return Some(Self::LastDay);
        }
        let aliases = match kind {
            CronFieldKind::Month => Some(&MONTH_NAMES[..]),
            CronFieldKind::DayOfWeek => Some(&DOW_NAMES[..]),
            _ => None,
        };
        let norm_val = |raw: &str| -> Option<u32> {
            let v = parse_atom_value(
                raw,
                min,
                if kind == CronFieldKind::DayOfWeek {
                    7
                } else {
                    max
                },
                aliases,
            )?;
            Some(if kind == CronFieldKind::DayOfWeek && v == 7 {
                0
            } else {
                v
            })
        };
        if let Some((left, step_str)) = t.split_once('/')
            && !t.contains(',')
        {
            let step: u32 = step_str.parse().ok()?;
            if step == 0 || step > max - min + 1 {
                return None;
            }
            if left == "*" {
                return Some(Self::Step { start: min, step });
            }
            if !left.contains('-') {
                let start = norm_val(left)?;
                return Some(Self::Step { start, step });
            }
            return None;
        }
        if let Some((a, b)) = t.split_once('-')
            && !t.contains([',', '/'])
        {
            let start = norm_val(a)?;
            let end = norm_val(b)?;
            if start <= end {
                return Some(Self::Range { start, end });
            }
            return None;
        }
        let mut set = BTreeSet::new();
        for part in t.split(',') {
            if part.contains(['-', '/', '*', '?', 'L', 'l', 'W', 'w', '#']) {
                return None;
            }
            set.insert(norm_val(part)?);
        }
        (!set.is_empty()).then_some(Self::Specific(set))
    }
}

/// Interactive bidirectional Cron visual builder state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronBuilder {
    pub six_field: bool,
    pub second: FieldRule,
    pub minute: FieldRule,
    pub hour: FieldRule,
    pub dom: FieldRule,
    pub month: FieldRule,
    pub dow: FieldRule,
}

impl Default for CronBuilder {
    fn default() -> Self {
        Self {
            six_field: false,
            second: FieldRule::Specific(BTreeSet::from([0])),
            minute: FieldRule::Specific(BTreeSet::from([0])),
            hour: FieldRule::Specific(BTreeSet::from([9])),
            dom: FieldRule::Every,
            month: FieldRule::Every,
            dow: FieldRule::Range { start: 1, end: 5 },
        }
    }
}

impl CronBuilder {
    pub fn field(&self, kind: CronFieldKind) -> &FieldRule {
        match kind {
            CronFieldKind::Second => &self.second,
            CronFieldKind::Minute => &self.minute,
            CronFieldKind::Hour => &self.hour,
            CronFieldKind::DayOfMonth => &self.dom,
            CronFieldKind::Month => &self.month,
            CronFieldKind::DayOfWeek => &self.dow,
            CronFieldKind::Year => &self.month,
        }
    }

    pub fn set_field(&mut self, kind: CronFieldKind, rule: FieldRule) {
        match kind {
            CronFieldKind::Second => self.second = rule,
            CronFieldKind::Minute => self.minute = rule,
            CronFieldKind::Hour => self.hour = rule,
            CronFieldKind::DayOfMonth => {
                // In 6-field Quartz mode, keep DOM and DOW mutually clean when restricting one.
                if self.six_field
                    && !matches!(rule, FieldRule::Every | FieldRule::Unspecified)
                    && matches!(self.dow, FieldRule::Every)
                {
                    self.dow = FieldRule::Unspecified;
                }
                self.dom = rule;
            }
            CronFieldKind::Month => self.month = rule,
            CronFieldKind::DayOfWeek => {
                if self.six_field
                    && !matches!(rule, FieldRule::Every | FieldRule::Unspecified)
                    && matches!(self.dom, FieldRule::Every)
                {
                    self.dom = FieldRule::Unspecified;
                }
                self.dow = rule;
            }
            CronFieldKind::Year => {}
        }
    }

    pub fn to_expression(&self) -> String {
        let min = self.minute.to_token(CronFieldKind::Minute);
        let hour = self.hour.to_token(CronFieldKind::Hour);
        let dom = self.dom.to_token(CronFieldKind::DayOfMonth);
        let mon = self.month.to_token(CronFieldKind::Month);
        let dow = self.dow.to_token(CronFieldKind::DayOfWeek);
        if self.six_field {
            let sec = self.second.to_token(CronFieldKind::Second);
            format!("{sec} {min} {hour} {dom} {mon} {dow}")
        } else {
            let dom_5 = if dom == "?" { "*" } else { dom.as_str() };
            let dow_5 = if dow == "?" { "*" } else { dow.as_str() };
            format!("{min} {hour} {dom_5} {mon} {dow_5}")
        }
    }

    /// Best-effort sync from a parsed `CronSchedule` into builder state (updating every field
    /// that can be represented cleanly in the visual builder).
    pub fn sync_from_schedule(&mut self, sched: &CronSchedule) {
        self.six_field = sched.has_seconds();
        for f in sched.fields() {
            if let Some(rule) = FieldRule::from_token(&f.raw, f.kind) {
                match f.kind {
                    CronFieldKind::Second => self.second = rule,
                    CronFieldKind::Minute => self.minute = rule,
                    CronFieldKind::Hour => self.hour = rule,
                    CronFieldKind::DayOfMonth => self.dom = rule,
                    CronFieldKind::Month => self.month = rule,
                    CronFieldKind::DayOfWeek => self.dow = rule,
                    CronFieldKind::Year => {}
                }
            }
        }
    }
}

/// Built-in provider for Cron expression parsing, inline preview, and visual builder launch.
pub struct CronProvider {
    manifest: PluginManifest,
}

impl Default for CronProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CronProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest::builtin(
                "builtin.cron",
                "calendar-clock",
                suntools_plugin::builtin::features("builtin.cron"),
            ),
        }
    }
}

impl ToolProvider for CronProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let s = query.text.trim();
        if s.is_empty() || s.len() > 128 {
            return Vec::new();
        }
        let explicit_arg = crate::command_argument(s, &["cron", "crontab"]);
        let expr = if let Some(arg) = explicit_arg {
            if arg.is_empty() {
                return Vec::new();
            }
            arg
        } else if looks_like_bare_cron(s) {
            s
        } else {
            return Vec::new();
        };

        match CronSchedule::parse(expr) {
            Ok(sched) => {
                let now = Local::now();
                let next = sched.next_runs_local(now, 1).into_iter().next();
                let mut out = Vec::with_capacity(2);
                let subtitle = match next {
                    Some(dt) => {
                        let rel = relative_time_zh(dt.timestamp(), now.timestamp());
                        format!(
                            "下次执行 {}（{rel}）· 回车打开解析与生成",
                            format_run_local(dt)
                        )
                    }
                    None => "未来 100 年内无匹配触发时间 · 回车查看详情".into(),
                };
                out.push(SearchItem {
                    id: "smart:builtin.cron".into(),
                    plugin_id: "builtin.cron".into(),
                    feature_code: "cron.main".into(),
                    kind: ItemKind::SmartTool,
                    title: sched.description_zh().to_owned(),
                    subtitle: Some(subtitle),
                    icon: Some("calendar-clock".into()),
                    icon_path: None,
                    score: 2540.0,
                    payload: json!({ "input": expr }),
                });
                if let Some(dt) = next {
                    out.push(SearchItem {
                        id: "inline:cron:next".into(),
                        plugin_id: "builtin.cron".into(),
                        feature_code: "cron.inline".into(),
                        kind: ItemKind::Inline,
                        title: dt.format("%Y-%m-%d %H:%M:%S").to_string(),
                        subtitle: Some(format!(
                            "Cron 最近一次触发（{}）· 回车复制时间",
                            DOW_ZH[dt.weekday().num_days_from_sunday() as usize]
                        )),
                        icon: Some("calendar-clock".into()),
                        icon_path: None,
                        score: 2490.0,
                        payload: serde_json::Value::Null,
                    });
                }
                out
            }
            Err(err) => {
                // Only surface an inline syntax error for explicit `cron <expr>` when the argument
                // looks like an expression attempt (not keyword queries like `cron 生成`).
                let looks_like_attempt = explicit_arg.is_some()
                    && (expr.starts_with('@')
                        || expr.split_whitespace().count() >= 2
                        || expr.contains(['*', '/', '?']));
                if !looks_like_attempt {
                    return Vec::new();
                }
                vec![SearchItem {
                    id: "smart:builtin.cron".into(),
                    plugin_id: "builtin.cron".into(),
                    feature_code: "cron.main".into(),
                    kind: ItemKind::SmartTool,
                    title: format!("Cron 表达式有误：{err}"),
                    subtitle: Some("回车在 Cron 工具中检查并修正".into()),
                    icon: Some("calendar-clock".into()),
                    icon_path: None,
                    score: 2420.0,
                    payload: json!({ "input": expr }),
                }]
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Internal parsing helpers
// ---------------------------------------------------------------------------

fn expand_macro(s: &str) -> Option<(&'static str, &'static str)> {
    match s.to_ascii_lowercase().as_str() {
        "@yearly" => Some(("@yearly", "0 0 1 1 *")),
        "@annually" => Some(("@annually", "0 0 1 1 *")),
        "@monthly" => Some(("@monthly", "0 0 1 * *")),
        "@weekly" => Some(("@weekly", "0 0 * * 0")),
        "@daily" => Some(("@daily", "0 0 * * *")),
        "@midnight" => Some(("@midnight", "0 0 * * *")),
        "@hourly" => Some(("@hourly", "0 * * * *")),
        _ => None,
    }
}

fn parse_atom_value(raw: &str, min: u32, max: u32, aliases: Option<&[&str]>) -> Option<u32> {
    if raw.is_empty() {
        return None;
    }
    if let Ok(v) = raw.parse::<u32>() {
        return (min..=max).contains(&v).then_some(v);
    }
    if let Some(names) = aliases {
        let idx = names.iter().position(|&n| n.eq_ignore_ascii_case(raw))?;
        let val = min + idx as u32;
        if (min..=max).contains(&val) {
            return Some(val);
        }
    }
    None
}

fn parse_simple_mask(
    token: &str,
    min: u32,
    max: u32,
    kind: CronFieldKind,
    aliases: Option<&[&str]>,
) -> Result<u64, String> {
    let label = kind.label();
    if token.contains('?') {
        return Err(format!(
            "「{label}」字段不支持「?」（仅「日」和「周」支持）"
        ));
    }
    let mut mask = 0u64;
    for part in token.split(',') {
        if part.is_empty() {
            return Err(format!("「{label}」字段存在空列表项"));
        }
        let (base, step) = parse_step_split(part, min, max, label)?;
        if base == "*" {
            let mut v = min;
            while v <= max {
                mask |= 1u64 << v;
                v += step;
            }
            continue;
        }
        if let Some((a_raw, b_raw)) = base.split_once('-') {
            let a = parse_atom_value(a_raw, min, max, aliases)
                .ok_or_else(|| format!("「{label}」字段值「{a_raw}」无效（允许 {min}–{max}）"))?;
            let b = parse_atom_value(b_raw, min, max, aliases)
                .ok_or_else(|| format!("「{label}」字段值「{b_raw}」无效（允许 {min}–{max}）"))?;
            if a > b {
                return Err(format!("「{label}」字段范围「{base}」起始值大于结束值"));
            }
            let mut v = a;
            while v <= b {
                mask |= 1u64 << v;
                v += step;
            }
        } else {
            let a = parse_atom_value(base, min, max, aliases)
                .ok_or_else(|| format!("「{label}」字段值「{base}」无效（允许 {min}–{max}）"))?;
            if part.contains('/') {
                let mut v = a;
                while v <= max {
                    mask |= 1u64 << v;
                    v += step;
                }
            } else {
                mask |= 1u64 << a;
            }
        }
    }
    if mask == 0 {
        return Err(format!("「{label}」字段未匹配任何有效值"));
    }
    Ok(mask)
}

fn parse_step_split<'a>(
    part: &'a str,
    min: u32,
    max: u32,
    label: &str,
) -> Result<(&'a str, u32), String> {
    let Some((base, step_raw)) = part.split_once('/') else {
        return Ok((part, 1));
    };
    if base.is_empty() || step_raw.is_empty() || step_raw.contains('/') {
        return Err(format!("「{label}」字段步长语法「{part}」无效"));
    }
    let step: u32 = step_raw
        .parse()
        .map_err(|_| format!("「{label}」字段步长「{step_raw}」必须为正整数"))?;
    let span = max.saturating_sub(min).saturating_add(1);
    if step == 0 || step > span {
        return Err(format!(
            "「{label}」字段步长「{step}」超出范围（允许 1–{span}）"
        ));
    }
    Ok((base, step))
}

fn parse_dom(token: &str) -> Result<DomMatcher, String> {
    if token == "*" || token == "?" {
        return Ok(DomMatcher {
            unrestricted: true,
            ..Default::default()
        });
    }
    if token.contains('?') {
        return Err("「日」字段中的「?」只能单独使用".into());
    }
    let mut matcher = DomMatcher::default();
    for part in token.split(',') {
        if part.is_empty() {
            return Err("「日」字段存在空列表项".into());
        }
        let upper = part.to_ascii_uppercase();
        if upper == "L" {
            if !matcher.last_offsets.contains(&0) {
                matcher.last_offsets.push(0);
            }
            continue;
        }
        if let Some(off_str) = upper.strip_prefix("L-") {
            let off: u32 = off_str
                .parse()
                .map_err(|_| format!("「日」字段「{part}」偏移值无效"))?;
            if off == 0 || off > 30 {
                return Err(format!(
                    "「日」字段「{part}」偏移超出范围（允许 L-1 至 L-30）"
                ));
            }
            if !matcher.last_offsets.contains(&off) {
                matcher.last_offsets.push(off);
            }
            continue;
        }
        if let Some(day_str) = upper.strip_suffix('W') {
            let day: u32 = day_str
                .parse()
                .map_err(|_| format!("「日」字段「{part}」工作日语法无效（如 15W）"))?;
            if !(1..=31).contains(&day) {
                return Err(format!("「日」字段「{part}」日期超出范围（允许 1–31）"));
            }
            if !matcher.nearest_weekdays.contains(&day) {
                matcher.nearest_weekdays.push(day);
            }
            continue;
        }
        let sub = parse_simple_mask(part, 1, 31, CronFieldKind::DayOfMonth, None)? as u32;
        matcher.days_mask |= sub;
    }
    Ok(matcher)
}

fn parse_dow(token: &str) -> Result<DowMatcher, String> {
    if token == "*" || token == "?" {
        return Ok(DowMatcher {
            unrestricted: true,
            ..Default::default()
        });
    }
    if token.contains('?') {
        return Err("「周」字段中的「?」只能单独使用".into());
    }
    let mut matcher = DowMatcher::default();
    let norm = |v: u32| -> u8 { if v == 7 { 0 } else { v as u8 } };
    for part in token.split(',') {
        if part.is_empty() {
            return Err("「周」字段存在空列表项".into());
        }
        let upper = part.to_ascii_uppercase();
        if let Some((day_raw, nth_raw)) = upper.split_once('#') {
            let d = parse_atom_value(day_raw, 0, 7, Some(&DOW_NAMES))
                .ok_or_else(|| format!("「周」字段「{part}」星期值无效（允许 0–7 或 SUN–SAT）"))?;
            let n: u8 = nth_raw
                .parse()
                .map_err(|_| format!("「周」字段「{part}」第几周无效（允许 1–5）"))?;
            if !(1..=5).contains(&n) {
                return Err(format!("「周」字段「{part}」序号超出范围（允许 1–5）"));
            }
            let pair = (norm(d), n);
            if !matcher.nth_weekdays.contains(&pair) {
                matcher.nth_weekdays.push(pair);
            }
            continue;
        }
        if let Some(day_raw) = upper.strip_suffix('L') {
            if day_raw.is_empty() {
                // Bare `L` in DOW equals Saturday (6) in Quartz; reject bare `L` or map cleanly.
                matcher.days_mask |= 1u8 << 6;
                continue;
            }
            let d = parse_atom_value(day_raw, 0, 7, Some(&DOW_NAMES)).ok_or_else(|| {
                format!("「周」字段「{part}」星期值无效（如 5L 表示最后一个周五）")
            })?;
            matcher.last_weekdays_mask |= 1u8 << norm(d);
            continue;
        }
        let (base, step) = parse_step_split(part, 0, 7, "周")?;
        if base == "*" {
            let mut v = 0u32;
            while v <= 6 {
                matcher.days_mask |= 1u8 << v;
                v += step;
            }
            continue;
        }
        if let Some((a_raw, b_raw)) = base.split_once('-') {
            let a = parse_atom_value(a_raw, 0, 7, Some(&DOW_NAMES))
                .ok_or_else(|| format!("「周」字段值「{a_raw}」无效（允许 0–7 或 SUN–SAT）"))?;
            let mut b = parse_atom_value(b_raw, 0, 7, Some(&DOW_NAMES))
                .ok_or_else(|| format!("「周」字段值「{b_raw}」无效（允许 0–7 或 SUN–SAT）"))?;
            if b == 0 && b_raw.eq_ignore_ascii_case("SUN") && a > 0 {
                b = 7;
            }
            if a > b {
                return Err(format!(
                    "「周」字段范围「{base}」起始值大于结束值（周日可用 7 表示，如 5-7）"
                ));
            }
            let mut v = a;
            while v <= b {
                matcher.days_mask |= 1u8 << norm(v);
                v += step;
            }
        } else {
            let a = parse_atom_value(base, 0, 7, Some(&DOW_NAMES))
                .ok_or_else(|| format!("「周」字段值「{base}」无效（允许 0–7 或 SUN–SAT）"))?;
            if part.contains('/') {
                let mut v = a;
                while v <= 6 {
                    matcher.days_mask |= 1u8 << norm(v);
                    v += step;
                }
            } else {
                matcher.days_mask |= 1u8 << norm(a);
            }
        }
    }
    Ok(matcher)
}

fn parse_years(token: &str) -> Result<Option<Vec<i32>>, String> {
    if token == "*" {
        return Ok(None);
    }
    if token.contains('?') {
        return Err("「年」字段不支持「?」".into());
    }
    let mut years = BTreeSet::new();
    for part in token.split(',') {
        if part.is_empty() {
            return Err("「年」字段存在空列表项".into());
        }
        let (base, step) = parse_step_split(part, MIN_YEAR as u32, MAX_YEAR as u32, "年")?;
        if base == "*" {
            let mut y = MIN_YEAR as u32;
            while y <= MAX_YEAR as u32 {
                years.insert(y as i32);
                y += step;
            }
            continue;
        }
        if let Some((a_raw, b_raw)) = base.split_once('-') {
            let a = parse_atom_value(a_raw, MIN_YEAR as u32, MAX_YEAR as u32, None).ok_or_else(
                || format!("「年」字段值「{a_raw}」无效（允许 {MIN_YEAR}–{MAX_YEAR}）"),
            )?;
            let b = parse_atom_value(b_raw, MIN_YEAR as u32, MAX_YEAR as u32, None).ok_or_else(
                || format!("「年」字段值「{b_raw}」无效（允许 {MIN_YEAR}–{MAX_YEAR}）"),
            )?;
            if a > b {
                return Err(format!("「年」字段范围「{base}」起始值大于结束值"));
            }
            let mut y = a;
            while y <= b {
                years.insert(y as i32);
                y += step;
            }
        } else {
            let a = parse_atom_value(base, MIN_YEAR as u32, MAX_YEAR as u32, None).ok_or_else(
                || format!("「年」字段值「{base}」无效（允许 {MIN_YEAR}–{MAX_YEAR}）"),
            )?;
            if part.contains('/') {
                let mut y = a;
                while y <= MAX_YEAR as u32 {
                    years.insert(y as i32);
                    y += step;
                }
            } else {
                years.insert(a as i32);
            }
        }
    }
    if years.is_empty() {
        return Err("「年」字段未匹配任何有效年份".into());
    }
    Ok(Some(years.into_iter().collect()))
}

// ---------------------------------------------------------------------------
// Calendar helpers
// ---------------------------------------------------------------------------

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn nearest_weekday_in_month(year: i32, month: u32, target: u32, dim: u32) -> u32 {
    let Some(date) = NaiveDate::from_ymd_opt(year, month, target) else {
        return target;
    };
    match date.weekday().num_days_from_sunday() {
        6 => {
            // Saturday -> Friday, unless target == 1 (cannot cross into previous month -> Monday 3).
            if target == 1 { 3 } else { target - 1 }
        }
        0 => {
            // Sunday -> Monday, unless target == dim (cannot cross into next month -> Friday dim-2).
            if target == dim {
                dim.saturating_sub(2)
            } else {
                target + 1
            }
        }
        _ => target,
    }
}

fn next_set_bit_u64(mask: u64, from: u32, max: u32) -> Option<u32> {
    if from > max {
        return None;
    }
    let shifted = mask >> from;
    if shifted == 0 {
        return None;
    }
    let bit = from + shifted.trailing_zeros();
    (bit <= max).then_some(bit)
}

fn advance_day(year: i32, month: u32, day: u32) -> Option<NaiveDateTime> {
    let dim = days_in_month(year, month);
    let (ny, nm, nd) = if day < dim {
        (year, month, day + 1)
    } else if month < 12 {
        (year, month + 1, 1)
    } else {
        (year + 1, 1, 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, nd).and_then(|d| d.and_hms_opt(0, 0, 0))
}

// ---------------------------------------------------------------------------
// Chinese humanizer
// ---------------------------------------------------------------------------

fn full_mask(min: u32, max: u32) -> u64 {
    let mut m = 0u64;
    for v in min..=max {
        m |= 1u64 << v;
    }
    m
}

fn single_bit(mask: u64, min: u32, max: u32) -> Option<u32> {
    if mask.count_ones() == 1 {
        let v = mask.trailing_zeros();
        (min..=max).contains(&v).then_some(v)
    } else {
        None
    }
}

fn step_from_token(token: &str, min: u32) -> Option<(Option<u32>, u32)> {
    let (left, step_raw) = token.split_once('/')?;
    if token.contains([',', '-']) {
        return None;
    }
    let step: u32 = step_raw.parse().ok()?;
    if left == "*" {
        Some((None, step))
    } else {
        let start: u32 = left.parse().ok()?;
        Some((if start == min { None } else { Some(start) }, step))
    }
}

fn collect_bits(mask: u64, min: u32, max: u32) -> Vec<u32> {
    (min..=max).filter(|&v| (mask & (1u64 << v)) != 0).collect()
}

fn format_num_runs(vals: &[u32], unit: &str) -> String {
    if vals.is_empty() {
        return String::new();
    }
    let mut parts = Vec::new();
    let mut i = 0;
    while i < vals.len() {
        let start = vals[i];
        let mut end = start;
        while i + 1 < vals.len() && vals[i + 1] == end + 1 {
            i += 1;
            end = vals[i];
        }
        if end >= start + 2 {
            parts.push(format!("{start}–{end}{unit}"));
        } else if end == start + 1 {
            parts.push(format!("{start}{unit}"));
            parts.push(format!("{end}{unit}"));
        } else {
            parts.push(format!("{start}{unit}"));
        }
        i += 1;
    }
    parts.join("、")
}

fn describe_simple_field(
    token: &str,
    mask: u64,
    min: u32,
    max: u32,
    unit: &str,
    every_label: &str,
) -> String {
    if mask == full_mask(min, max) {
        return every_label.to_owned();
    }
    if let Some((start_opt, step)) = step_from_token(token, min) {
        return match start_opt {
            None => format!("每 {step} {unit}"),
            Some(s) => format!("从第 {s} {unit}起每 {step} {unit}"),
        };
    }
    let vals = collect_bits(mask, min, max);
    if vals.len() <= 6 {
        format!("第 {}", format_num_runs(&vals, unit))
    } else {
        format!(
            "{} 个指定{unit}（{}…）",
            vals.len(),
            format_num_runs(&vals[..3], unit)
        )
    }
}

fn describe_dom(token: &str, dom: &DomMatcher) -> String {
    if token == "?" {
        return "不指定".into();
    }
    if dom.unrestricted || dom.days_mask == full_mask(1, 31) as u32 {
        return "每天".into();
    }
    if dom.last_offsets.is_empty()
        && dom.nearest_weekdays.is_empty()
        && let Some((start_opt, step)) = step_from_token(token, 1)
    {
        return match start_opt {
            None => format!("每 {step} 天"),
            Some(s) => format!("从 {s} 日起每 {step} 天"),
        };
    }
    let mut parts = Vec::new();
    let vals = collect_bits(u64::from(dom.days_mask), 1, 31);
    if !vals.is_empty() {
        parts.push(format_num_runs(&vals, "日"));
    }
    for &off in &dom.last_offsets {
        if off == 0 {
            parts.push("最后一天".into());
        } else {
            parts.push(format!("倒数第 {} 天", off + 1));
        }
    }
    for &d in &dom.nearest_weekdays {
        parts.push(format!("最接近 {d} 日的工作日"));
    }
    parts.join("、")
}

fn describe_dow(token: &str, dow: &DowMatcher) -> String {
    if token == "?" {
        return "不指定".into();
    }
    if dow.unrestricted || dow.days_mask == 0x7F {
        return "每天".into();
    }
    let mut parts = Vec::new();
    if dow.days_mask == 0b011_1110 {
        parts.push("周一至周五".into());
    } else if dow.days_mask == 0b100_0001 {
        parts.push("周六、周日".into());
    } else if dow.days_mask != 0 {
        // Order Monday..Sunday (1..6, 0) for natural Chinese reading.
        const ORDER: [u8; 7] = [1, 2, 3, 4, 5, 6, 0];
        let active: Vec<u8> = ORDER
            .into_iter()
            .filter(|&d| (dow.days_mask & (1u8 << d)) != 0)
            .collect();
        // Check if contiguous in Mon..Sun order.
        let contiguous = active.len() >= 3
            && active.windows(2).all(|w| {
                let p0 = ORDER.iter().position(|&x| x == w[0]).unwrap();
                let p1 = ORDER.iter().position(|&x| x == w[1]).unwrap();
                p1 == p0 + 1
            });
        if contiguous {
            parts.push(format!(
                "{}至{}",
                DOW_ZH[active[0] as usize],
                DOW_ZH[*active.last().unwrap() as usize]
            ));
        } else {
            parts.push(
                active
                    .iter()
                    .map(|&d| DOW_ZH[d as usize])
                    .collect::<Vec<_>>()
                    .join("、"),
            );
        }
    }
    for d in [1u8, 2, 3, 4, 5, 6, 0] {
        if (dow.last_weekdays_mask & (1u8 << d)) != 0 {
            parts.push(format!("最后一个{}", DOW_ZH[d as usize]));
        }
    }
    for &(d, n) in &dow.nth_weekdays {
        parts.push(format!("第 {n} 个{}", DOW_ZH[d as usize]));
    }
    parts.join("、")
}

fn describe_years(token: &str, years: Option<&[i32]>) -> String {
    let Some(ys) = years else {
        return "每年".into();
    };
    if let Some((start_opt, step)) = step_from_token(token, MIN_YEAR as u32) {
        return match start_opt {
            None => format!("每 {step} 年"),
            Some(s) => format!("从 {s} 年起每 {step} 年"),
        };
    }
    if ys.len() == 1 {
        return format!("{} 年", ys[0]);
    }
    let vals: Vec<u32> = ys.iter().map(|&y| y as u32).collect();
    if vals.len() <= 5 {
        format_num_runs(&vals, "年")
    } else {
        format!("{}–{} 年等 {} 个年份", ys[0], ys[ys.len() - 1], ys.len())
    }
}

struct HumanizeCtx<'a> {
    sec_tok: Option<&'a str>,
    seconds: u64,
    min_tok: &'a str,
    minutes: u64,
    hour_tok: &'a str,
    hours: u32,
    dom_tok: &'a str,
    dom: &'a DomMatcher,
    mon_tok: &'a str,
    months: u16,
    dow_tok: &'a str,
    dow: &'a DowMatcher,
    year_tok: Option<&'a str>,
    years: Option<&'a [i32]>,
}

fn build_human_description(ctx: &HumanizeCtx<'_>) -> String {
    let HumanizeCtx {
        sec_tok,
        seconds,
        min_tok,
        minutes,
        hour_tok,
        hours,
        dom_tok,
        dom,
        mon_tok,
        months,
        dow_tok,
        dow,
        year_tok,
        years,
    } = *ctx;
    let all_sec = seconds == full_mask(0, 59);
    let all_min = minutes == full_mask(0, 59);
    let all_hour = hours == full_mask(0, 23) as u32;
    let all_mon = months == full_mask(1, 12) as u16;
    let all_day = dom.unrestricted && dow.unrestricted;

    // 1. Date prefix (Year / Month / Day / Weekday)
    let mut date_parts = Vec::new();
    if let (Some(yt), Some(ys)) = (year_tok, years) {
        date_parts.push(describe_years(yt, Some(ys)));
    }
    if !all_mon {
        let mon_desc = if let Some((start_opt, step)) = step_from_token(mon_tok, 1) {
            match start_opt {
                None => format!("每 {step} 个月"),
                Some(s) => format!("从 {s} 月起每 {step} 个月"),
            }
        } else {
            let vals = collect_bits(u64::from(months), 1, 12);
            format_num_runs(&vals, "月")
        };
        date_parts.push(mon_desc);
    }

    let dom_active = !dom.unrestricted && dom.days_mask != full_mask(1, 31) as u32;
    let dow_active = !dow.unrestricted && dow.days_mask != 0x7F;
    match (dom_active, dow_active) {
        (false, false) => {}
        (true, false) => {
            let d = describe_dom(dom_tok, dom);
            if all_mon {
                if d.starts_with(['最', '倒']) {
                    date_parts.push(format!("每月{d}"));
                } else {
                    date_parts.push(format!("每月 {d}"));
                }
            } else {
                date_parts.push(d);
            }
        }
        (false, true) => {
            let w = describe_dow(dow_tok, dow);
            let need_month_prefix = dow.last_weekdays_mask != 0 || !dow.nth_weekdays.is_empty();
            if need_month_prefix && all_mon {
                date_parts.push(format!("每月{w}"));
            } else if !need_month_prefix && all_mon {
                date_parts.push(format!("每{w}"));
            } else {
                date_parts.push(w);
            }
        }
        (true, true) => {
            let d = describe_dom(dom_tok, dom);
            let w = describe_dow(dow_tok, dow);
            let d_lbl = if all_mon {
                if d.starts_with(['最', '倒']) {
                    format!("每月{d}")
                } else {
                    format!("每月 {d}")
                }
            } else {
                d
            };
            let w_lbl = if dow.last_weekdays_mask == 0 && dow.nth_weekdays.is_empty() {
                format!("每{w}")
            } else {
                w
            };
            date_parts.push(format!("{d_lbl} 或 {w_lbl}"));
        }
    }

    // 2. Time phrase (Hour : Minute [: Second])
    let single_sec = single_bit(seconds, 0, 59);
    let single_min = single_bit(minutes, 0, 59);
    let single_hour = single_bit(u64::from(hours), 0, 23);

    // High-frequency short forms when date is unrestricted.
    if date_parts.is_empty() && all_day && all_mon && years.is_none() {
        if let Some(st) = sec_tok {
            if all_sec && all_min && all_hour {
                return "每秒".into();
            }
            if let Some((None, step)) = step_from_token(st, 0)
                && all_min
                && all_hour
            {
                return format!("每 {step} 秒");
            }
        }
        if single_sec == Some(0) {
            if all_min && all_hour {
                return "每分钟".into();
            }
            if let Some((None, step)) = step_from_token(min_tok, 0)
                && all_hour
            {
                return format!("每 {step} 分钟");
            }
            if single_min == Some(0) && all_hour {
                return "每小时整点".into();
            }
            if single_min == Some(0)
                && let Some((None, step)) = step_from_token(hour_tok, 0)
            {
                return format!("每 {step} 小时整点");
            }
        }
    }

    let time_phrase = match (single_hour, single_min, single_sec, sec_tok) {
        (Some(h), Some(m), Some(s), Some(_)) => format!("{h:02}:{m:02}:{s:02}"),
        (Some(h), Some(m), Some(0), None) => format!("{h:02}:{m:02}"),
        (None, Some(m), Some(0), None) if all_hour => {
            if m == 0 {
                "每小时整点".into()
            } else {
                format!("每小时第 {m:02} 分")
            }
        }
        (None, Some(m), Some(0), Some(_)) if all_hour => {
            if m == 0 {
                "每小时整点".into()
            } else {
                format!("每小时第 {m:02} 分 00 秒")
            }
        }
        _ => {
            let mut tparts = Vec::new();
            if !all_hour {
                tparts.push(describe_simple_field(
                    hour_tok,
                    u64::from(hours),
                    0,
                    23,
                    "时",
                    "每小时",
                ));
            }
            if !all_min {
                tparts.push(describe_simple_field(
                    min_tok,
                    minutes,
                    0,
                    59,
                    "分",
                    "每分钟",
                ));
            } else if !all_hour {
                tparts.push("每分钟".into());
            }
            if let Some(st) = sec_tok {
                if !all_sec {
                    if single_sec != Some(0) || tparts.is_empty() {
                        tparts.push(describe_simple_field(st, seconds, 0, 59, "秒", "每秒"));
                    }
                } else {
                    tparts.push("每秒".into());
                }
            }
            if tparts.is_empty() {
                "每分钟".into()
            } else {
                tparts.join(" ")
            }
        }
    };

    if date_parts.is_empty() {
        if single_hour.is_some() || !all_hour {
            format!("每天 {time_phrase}")
        } else {
            time_phrase
        }
    } else {
        format!("{} {time_phrase}", date_parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, s)
            .unwrap()
    }

    #[test]
    fn parses_standard_5_field_and_computes_exact_next_runs() {
        let sched = CronSchedule::parse("0 9 * * 1-5").unwrap();
        assert_eq!(sched.format(), CronFormat::Standard5);
        assert_eq!(sched.description_zh(), "每周一至周五 09:00");
        assert_eq!(sched.fields().len(), 5);

        // 2026-12-25 is Friday; next runs skip Sat (26) and Sun (27).
        let runs = sched.next_runs_naive(dt(2026, 12, 25, 8, 30, 0), 4);
        assert_eq!(
            runs,
            vec![
                dt(2026, 12, 25, 9, 0, 0),
                dt(2026, 12, 28, 9, 0, 0),
                dt(2026, 12, 29, 9, 0, 0),
                dt(2026, 12, 30, 9, 0, 0),
            ]
        );
    }

    #[test]
    fn parses_6_and_7_field_quartz_macros_and_special_modifiers() {
        let s6 = CronSchedule::parse("*/15 0 9 ? * MON-FRI").unwrap();
        assert_eq!(s6.format(), CronFormat::Extended6);
        let runs = s6.next_runs_naive(dt(2026, 12, 28, 8, 59, 50), 3);
        assert_eq!(
            runs,
            vec![
                dt(2026, 12, 28, 9, 0, 0),
                dt(2026, 12, 28, 9, 0, 15),
                dt(2026, 12, 28, 9, 0, 30),
            ]
        );

        // Last day of month (`L`) across Feb non-leap & leap years.
        let last_day = CronSchedule::parse("0 0 L * *").unwrap();
        assert_eq!(last_day.description_zh(), "每月最后一天 00:00");
        let runs = last_day.next_runs_naive(dt(2028, 1, 31, 0, 0, 0), 3);
        assert_eq!(
            runs,
            vec![
                dt(2028, 2, 29, 0, 0, 0),
                dt(2028, 3, 31, 0, 0, 0),
                dt(2028, 4, 30, 0, 0, 0),
            ]
        );

        // 2nd Monday of the month (`1#2`) and last Friday (`5L`).
        let second_mon = CronSchedule::parse("0 10 ? * 1#2").unwrap();
        let runs = second_mon.next_runs_naive(dt(2026, 12, 1, 0, 0, 0), 2);
        // Dec 2026: 1st is Tue -> Mondays are 7, 14, 21, 28 -> 2nd Monday is Dec 14.
        assert_eq!(runs[0], dt(2026, 12, 14, 10, 0, 0));

        let last_fri = CronSchedule::parse("0 18 ? * 5L").unwrap();
        let runs = last_fri.next_runs_naive(dt(2026, 12, 1, 0, 0, 0), 1);
        assert_eq!(runs[0], dt(2026, 12, 25, 18, 0, 0));

        // 7-field with year constraint.
        let y7 = CronSchedule::parse("0 0 12 1 1 ? 2027,2029").unwrap();
        assert_eq!(y7.format(), CronFormat::Extended7);
        let runs = y7.next_runs_naive(dt(2026, 12, 29, 0, 0, 0), 5);
        assert_eq!(
            runs,
            vec![dt(2027, 1, 1, 12, 0, 0), dt(2029, 1, 1, 12, 0, 0)]
        );

        // Macros
        let daily = CronSchedule::parse("@daily").unwrap();
        assert_eq!(daily.format(), CronFormat::Macro("@daily"));
        assert_eq!(daily.description_zh(), "每天 00:00");
        assert_eq!(
            daily.next_runs_naive(dt(2026, 12, 29, 15, 0, 0), 1),
            vec![dt(2026, 12, 30, 0, 0, 0)]
        );
    }

    #[test]
    fn nearest_weekday_and_leap_day_and_impossible_date_behave_correctly() {
        // 2026-08-01 is Saturday -> 1W must stay in August (Monday 2026-08-03).
        let first_w = CronSchedule::parse("0 9 1W 8 *").unwrap();
        assert_eq!(
            first_w.next_runs_naive(dt(2026, 7, 1, 0, 0, 0), 1),
            vec![dt(2026, 8, 3, 9, 0, 0)]
        );

        // Feb 29 jumps straight to leap year 2028.
        let leap = CronSchedule::parse("0 0 29 2 *").unwrap();
        assert_eq!(
            leap.next_runs_naive(dt(2026, 1, 1, 0, 0, 0), 2),
            vec![dt(2028, 2, 29, 0, 0, 0), dt(2032, 2, 29, 0, 0, 0)]
        );

        // Impossible Feb 31 terminates immediately with empty results.
        let impossible = CronSchedule::parse("0 0 31 2 *").unwrap();
        assert!(
            impossible
                .next_runs_naive(dt(2026, 1, 1, 0, 0, 0), 5)
                .is_empty()
        );
    }

    #[test]
    fn rejects_invalid_syntax_with_clear_errors() {
        for bad in [
            "",
            "* * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "10-5 * * * *",
            "? * * * *",
            "0 0 1 1 * 2026 extra extra",
            "@unknown",
        ] {
            assert!(
                CronSchedule::parse(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn bare_detection_avoids_plain_number_false_positives() {
        assert!(looks_like_bare_cron("0 9 * * 1-5"));
        assert!(looks_like_bare_cron("*/5 * * * *"));
        assert!(looks_like_bare_cron("0 0 12 * * ?"));
        assert!(looks_like_bare_cron("@daily"));
        assert!(!looks_like_bare_cron("1 2 3 4 5"));
        assert!(!looks_like_bare_cron("hello world foo bar baz"));
        assert!(!looks_like_bare_cron("2026-12-29 09:00:00"));
    }

    #[test]
    fn builder_roundtrips_and_format_conversion_works() {
        let mut builder = CronBuilder::default();
        assert_eq!(builder.to_expression(), "0 9 * * 1-5");

        let s5 = CronSchedule::parse("*/15 8-18 * * 1-5").unwrap();
        assert_eq!(s5.convert_to_six_field(true), "0 */15 8-18 * * 1-5");

        let s6 = CronSchedule::parse("0 30 9 ? * 1-5").unwrap();
        assert_eq!(s6.convert_to_six_field(false), "30 9 * * 1-5");

        builder.sync_from_schedule(&s6);
        assert!(builder.six_field);
        assert_eq!(builder.to_expression(), "0 30 9 ? * 1-5");
    }

    #[test]
    fn provider_matches_bare_and_prefixed_cron_with_fixed_privacy_safe_ids() {
        let provider = CronProvider::new();
        let hits = provider.query(&SearchQuery::new("0 9 * * 1-5"));
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "smart:builtin.cron");
        assert_eq!(hits[0].kind, ItemKind::SmartTool);
        assert_eq!(hits[0].title, "每周一至周五 09:00");
        assert_eq!(hits[1].id, "inline:cron:next");
        assert_eq!(hits[1].kind, ItemKind::Inline);

        // Plain keyword query with `cron ` prefix should not emit a bogus syntax error.
        assert!(provider.query(&SearchQuery::new("cron 生成")).is_empty());

        // Invalid expression attempt with `cron ` prefix emits an actionable SmartTool error row.
        let err_hits = provider.query(&SearchQuery::new("cron 99 * * * *"));
        assert_eq!(err_hits.len(), 1);
        assert!(err_hits[0].title.contains("有误"));
    }
}
