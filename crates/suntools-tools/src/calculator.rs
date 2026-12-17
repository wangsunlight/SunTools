use serde_json::json;
use std::sync::atomic::AtomicBool;
use suntools_plugin::{
    CmdMatcher, FeatureDef, ItemKind, Permission, PluginManifest, SearchItem, ToolProvider,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcResult {
    pub value: String,
    pub subtitle: String,
}

/// Evaluates arithmetic expressions, radix conversions, and common unit conversions.
/// Returns `None` if the input does not look like a calculation (avoiding noisy launcher rows).
pub fn evaluate_inline(raw: &str) -> Option<CalcResult> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 256 {
        return None;
    }

    // 1. Check `<lhs> to/in <unit>` conversion.
    let lower = s.to_ascii_lowercase();
    if let Some((lhs, rhs)) = split_conversion(&lower) {
        if let Some(res) = eval_radix_conversion(lhs, rhs) {
            return Some(res);
        }
        if let Some(res) = eval_unit_conversion(lhs, rhs) {
            return Some(res);
        }
    }

    // 2. Direct radix literal (e.g. `0xff`, `0b1010`).
    if let Some(rest) = lower.strip_prefix("0x")
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_')
        && let Ok(n) = i128::from_str_radix(&rest.replace('_', ""), 16)
    {
        return Some(CalcResult {
            value: n.to_string(),
            subtitle: format!("十六进制 {s} → 十进制"),
        });
    }
    if let Some(rest) = lower.strip_prefix("0b")
        && !rest.is_empty()
        && rest.bytes().all(|b| b == b'0' || b == b'1' || b == b'_')
        && let Ok(n) = i128::from_str_radix(&rest.replace('_', ""), 2)
    {
        return Some(CalcResult {
            value: n.to_string(),
            subtitle: format!("二进制 {s} → 十进制"),
        });
    }

    // 3. Arithmetic expression (must contain at least one binary operator; skip bare dates/signed literals).
    if looks_like_date(s) || looks_like_bare_signed_number(s) {
        return None;
    }
    let has_op = s
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^'));
    if !has_op {
        return None;
    }
    let mut parser = Parser::new(&lower);
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if !parser.is_eof() || !val.is_finite() {
        return None;
    }
    let formatted = format_number(val);
    Some(CalcResult {
        value: formatted,
        subtitle: format!("计算结果 · {s}"),
    })
}

fn looks_like_date(s: &str) -> bool {
    let sep = if s.contains('-') && !s.contains('/') {
        '-'
    } else if s.contains('/') && !s.contains('-') {
        '/'
    } else {
        return false;
    };
    let parts: Vec<&str> = s.split(sep).collect();
    if parts.len() != 3 {
        return false;
    }
    parts[0].len() == 4
        && (1..=2).contains(&parts[1].len())
        && (1..=2).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
}

fn looks_like_bare_signed_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-').or_else(|| s.strip_prefix('+')) else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b'_')
}

fn split_conversion(lower: &str) -> Option<(&str, &str)> {
    for sep in [" to ", " in ", " -> ", " => "] {
        if let Some((a, b)) = lower.split_once(sep) {
            let a = a.trim();
            let b = b.trim();
            if !a.is_empty() && !b.is_empty() {
                return Some((a, b));
            }
        }
    }
    None
}

fn parse_int_literal(s: &str) -> Option<i128> {
    let clean = s.replace('_', "");
    if let Some(r) = clean.strip_prefix("0x") {
        i128::from_str_radix(r, 16).ok()
    } else if let Some(r) = clean.strip_prefix("0b") {
        i128::from_str_radix(r, 2).ok()
    } else if let Some(r) = clean.strip_prefix("0o") {
        i128::from_str_radix(r, 8).ok()
    } else {
        clean.parse::<i128>().ok()
    }
}

fn eval_radix_conversion(lhs: &str, rhs: &str) -> Option<CalcResult> {
    let n = parse_int_literal(lhs)?;
    let (value, label) = match rhs {
        "dec" | "decimal" | "10" => (n.to_string(), "十进制"),
        "hex" | "16" => (format!("0x{n:x}"), "十六进制"),
        "hexu" => (format!("0x{n:X}"), "十六进制"),
        "bin" | "binary" | "2" => (format!("0b{n:b}"), "二进制"),
        "oct" | "octal" | "8" => (format!("0o{n:o}"), "八进制"),
        _ => return None,
    };
    Some(CalcResult {
        value,
        subtitle: format!("进制转换 · {lhs} → {label}"),
    })
}

fn split_number_and_unit(s: &str) -> Option<(f64, &str)> {
    let trimmed = s.trim();
    let idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != '+')
        .unwrap_or(trimmed.len());
    if idx == 0 {
        return None;
    }
    let num: f64 = trimmed[..idx].parse().ok()?;
    let unit = trimmed[idx..].trim();
    if unit.is_empty() {
        None
    } else {
        Some((num, unit))
    }
}

fn eval_unit_conversion(lhs: &str, rhs: &str) -> Option<CalcResult> {
    let (val, from) = split_number_and_unit(lhs)?;
    let to = rhs.trim();

    // Temperature
    if let Some(res) = convert_temp(val, from, to) {
        return Some(CalcResult {
            value: format!("{} {}", format_number(res), to.to_ascii_uppercase()),
            subtitle: format!("温度换算 · {lhs} → {to}"),
        });
    }

    // Storage (binary 1024)
    if let (Some(fb), Some(tb)) = (storage_bytes(from), storage_bytes(to)) {
        let res = val * fb / tb;
        return Some(CalcResult {
            value: format_number(res),
            subtitle: format!(
                "存储换算 · {lhs} → {} {}",
                format_number(res),
                to.to_ascii_uppercase()
            ),
        });
    }

    // Length (meters)
    if let (Some(fm), Some(tm)) = (length_meters(from), length_meters(to)) {
        let res = val * fm / tm;
        return Some(CalcResult {
            value: format_number(res),
            subtitle: format!("长度换算 · {lhs} → {} {to}", format_number(res)),
        });
    }

    // Time (seconds)
    if let (Some(fs), Some(ts)) = (time_seconds(from), time_seconds(to)) {
        let res = val * fs / ts;
        return Some(CalcResult {
            value: format_number(res),
            subtitle: format!("时间换算 · {lhs} → {} {to}", format_number(res)),
        });
    }

    None
}

fn convert_temp(v: f64, from: &str, to: &str) -> Option<f64> {
    let c = match from {
        "c" | "°c" | "celsius" => v,
        "f" | "°f" | "fahrenheit" => (v - 32.0) * 5.0 / 9.0,
        "k" | "kelvin" => v - 273.15,
        _ => return None,
    };
    Some(match to {
        "c" | "°c" | "celsius" => c,
        "f" | "°f" | "fahrenheit" => c * 9.0 / 5.0 + 32.0,
        "k" | "kelvin" => c + 273.15,
        _ => return None,
    })
}

fn storage_bytes(u: &str) -> Option<f64> {
    Some(match u {
        "b" | "byte" | "bytes" => 1.0,
        "kb" | "kib" => 1024.0,
        "mb" | "mib" => 1024.0_f64.powi(2),
        "gb" | "gib" => 1024.0_f64.powi(3),
        "tb" | "tib" => 1024.0_f64.powi(4),
        _ => return None,
    })
}

fn length_meters(u: &str) -> Option<f64> {
    Some(match u {
        "mm" => 0.001,
        "cm" => 0.01,
        "m" | "meter" | "meters" => 1.0,
        "km" => 1000.0,
        "in" | "inch" => 0.0254,
        "ft" | "foot" | "feet" => 0.3048,
        "mi" | "mile" => 1609.344,
        _ => return None,
    })
}

fn time_seconds(u: &str) -> Option<f64> {
    Some(match u {
        "ms" => 0.001,
        "s" | "sec" | "second" | "seconds" => 1.0,
        "m" | "min" | "minute" | "minutes" => 60.0,
        "h" | "hr" | "hour" | "hours" => 3600.0,
        "d" | "day" | "days" => 86400.0,
        _ => return None,
    })
}

fn format_number(v: f64) -> String {
    if (v.fract()).abs() < 1e-10 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.10}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut left = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    left += self.parse_term()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    left -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut left = self.parse_power()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    left *= self.parse_power()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left /= rhs;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    left %= rhs;
                }
                _ => break,
            }
        }
        Some(left)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        self.skip_ws();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            Some(base.powf(exp))
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self) -> Option<f64> {
        self.skip_ws();
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        self.skip_ws();
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let val = self.parse_expr()?;
            self.skip_ws();
            if self.peek() == Some(b')') {
                self.pos += 1;
                return Some(val);
            }
            return None;
        }

        // Constants `pi` / `e`
        let start = self.pos;
        if self.bytes[start..].starts_with(b"pi")
            && !self
                .bytes
                .get(start + 2)
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            self.pos += 2;
            return Some(std::f64::consts::PI);
        }
        if self.bytes.get(start) == Some(&b'e')
            && !self
                .bytes
                .get(start + 1)
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            self.pos += 1;
            return Some(std::f64::consts::E);
        }

        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || b == b'.' || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return None;
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        slice.replace('_', "").parse::<f64>().ok()
    }
}

pub struct CalculatorProvider {
    manifest: PluginManifest,
}

impl Default for CalculatorProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CalculatorProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.calculator".into(),
                name: "内联计算器".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "表达式求值、进制转换与常用单位换算".into(),
                icon: "calculator".into(),
                permissions: vec![Permission::ClipboardWrite],
                features: vec![FeatureDef {
                    code: "calc.inline".into(),
                    title: "计算器".into(),
                    explain: "在搜索框直接输入算式或单位换算".into(),
                    cmds: vec![CmdMatcher::Keyword {
                        value: "calc".into(),
                    }],
                }],
            },
        }
    }
}

impl ToolProvider for CalculatorProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, input: &str, _cancel: &AtomicBool) -> Vec<SearchItem> {
        let Some(res) = evaluate_inline(input) else {
            return Vec::new();
        };
        vec![SearchItem {
            id: format!("inline:calc:{input}"),
            plugin_id: "builtin.calculator".into(),
            feature_code: "calc.inline".into(),
            kind: ItemKind::Inline,
            title: res.value.clone(),
            subtitle: Some(res.subtitle),
            icon: Some("calculator".into()),
            icon_path: None,
            score: 2400.0,
            inline_result: Some(res.value),
            payload: json!({}),
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic_and_precedence() {
        assert_eq!(evaluate_inline("(128 + 64) * 3.5").unwrap().value, "672");
        assert_eq!(evaluate_inline("2^16").unwrap().value, "65536");
        assert_eq!(evaluate_inline("10 / 0"), None);
        assert_eq!(evaluate_inline("-5 + 12 / 4").unwrap().value, "-2");
        assert_eq!(evaluate_inline("2026-12-18"), None);
        assert_eq!(evaluate_inline("2026/01/05"), None);
        assert_eq!(evaluate_inline("-100"), None);
        assert_eq!(evaluate_inline("+42.5"), None);
    }

    #[test]
    fn converts_radix_and_units() {
        assert_eq!(evaluate_inline("0xff to dec").unwrap().value, "255");
        assert_eq!(evaluate_inline("255 to hex").unwrap().value, "0xff");
        assert_eq!(evaluate_inline("10 to bin").unwrap().value, "0b1010");
        assert_eq!(evaluate_inline("100MB to KB").unwrap().value, "102400");
        assert_eq!(evaluate_inline("25C to F").unwrap().value, "77 F");
        assert_eq!(evaluate_inline("2h to min").unwrap().value, "120");
    }
}
