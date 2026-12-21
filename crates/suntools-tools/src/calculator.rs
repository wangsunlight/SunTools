use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use suntools_plugin::SearchQuery;
use suntools_plugin::{ItemKind, PluginManifest, SearchItem, ToolProvider};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcResult {
    pub value: String,
    pub subtitle: String,
    pub exact: bool,
}

/// Evaluates arithmetic expressions, radix conversions, and common unit conversions.
/// Returns `None` if the input does not look like a calculation (avoiding noisy launcher rows).
pub fn evaluate_inline(raw: &str) -> Option<CalcResult> {
    let raw = raw.trim();
    let argument = crate::command_argument(raw, &["calc"]);
    let explicit = argument.is_some();
    let s = argument.unwrap_or(raw);
    if s.is_empty() || s.len() > 256 {
        return None;
    }

    // Fast zero-allocation prefilter: every valid calculation, radix literal, or unit conversion
    // contains at least one ASCII digit or arithmetic operator byte.
    let mut has_digit = false;
    let mut has_op = false;
    for &b in s.as_bytes() {
        if b.is_ascii_digit() {
            has_digit = true;
        } else if matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'^') {
            has_op = true;
        }
    }
    if !has_digit && !has_op {
        return None;
    }

    // 1. Check `<lhs> to/in <unit>` conversion and direct radix literals (all require a digit).
    let lower = s.to_ascii_lowercase();
    if has_digit {
        if let Some((lhs, rhs)) = split_conversion(&lower) {
            if let Some(res) = eval_radix_conversion(lhs, rhs) {
                return Some(res);
            }
            if let Some(res) = eval_unit_conversion(lhs, rhs) {
                return Some(res);
            }
        }

        // Direct literals and explicit conversions share the same sign and radix rules.
        if let Some((label, _)) = radix_prefix(lower.trim_start_matches(['+', '-'])) {
            return Some(CalcResult {
                value: parse_int_literal(&lower)?.to_string(),
                subtitle: format!("{label} {s} → 十进制"),
                exact: true,
            });
        }
    }

    // 3. Arithmetic expression (must contain at least one binary operator; skip bare dates/signed literals).
    if !has_op || (!explicit && looks_like_date(s)) || looks_like_bare_signed_number(s) {
        return None;
    }
    let mut parser = Parser::new(&lower);
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if !parser.is_eof() {
        return None;
    }
    let (value, exact) = val.display()?;
    let label = if exact {
        "计算结果"
    } else {
        "近似结果"
    };
    Some(CalcResult {
        value,
        subtitle: format!("{label} · {s}"),
        exact,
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
    let mut parts = s.split(sep);
    let (Some(y), Some(m), Some(d), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    y.len() == 4
        && (1..=2).contains(&m.len())
        && (1..=2).contains(&d.len())
        && y.bytes().all(|b| b.is_ascii_digit())
        && m.bytes().all(|b| b.is_ascii_digit())
        && d.bytes().all(|b| b.is_ascii_digit())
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

fn radix_prefix(s: &str) -> Option<(&'static str, u32)> {
    match s.get(..2)? {
        "0x" => Some(("十六进制", 16)),
        "0b" => Some(("二进制", 2)),
        "0o" => Some(("八进制", 8)),
        _ => None,
    }
}

fn parse_int_literal(s: &str) -> Option<i128> {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (digits, radix) = match radix_prefix(body) {
        Some((_, radix)) => (&body[2..], radix),
        None => (body, 10),
    };
    if digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
        || !digits.chars().all(|c| c == '_' || c.is_digit(radix))
    {
        return None;
    }
    let mut clean = digits.replace('_', "");
    if s.starts_with('-') {
        clean.insert(0, '-');
    }
    i128::from_str_radix(&clean, radix).ok()
}

fn eval_radix_conversion(lhs: &str, rhs: &str) -> Option<CalcResult> {
    let n = parse_int_literal(lhs)?;
    // Signed output (`-0x1`) instead of a 128-bit two's complement dump.
    let sign = if n < 0 { "-" } else { "" };
    let m = n.unsigned_abs();
    let (value, label) = match rhs {
        "dec" | "decimal" | "10" => (n.to_string(), "十进制"),
        "hex" | "16" => (format!("{sign}0x{m:x}"), "十六进制"),
        "hexu" => (format!("{sign}0x{m:X}"), "十六进制"),
        "bin" | "binary" | "2" => (format!("{sign}0b{m:b}"), "二进制"),
        "oct" | "octal" | "8" => (format!("{sign}0o{m:o}"), "八进制"),
        _ => return None,
    };
    Some(CalcResult {
        value,
        subtitle: format!("进制转换 · {lhs} → {label}"),
        exact: true,
    })
}

fn split_number_and_unit(s: &str) -> Option<(&str, &str)> {
    let trimmed = s.trim();
    let idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-' && c != '+')
        .unwrap_or(trimmed.len());
    if idx == 0 {
        return None;
    }
    let num = &trimmed[..idx];
    let unit = trimmed[idx..].trim();
    if unit.is_empty() {
        None
    } else {
        Some((num, unit))
    }
}

fn eval_unit_conversion(lhs: &str, rhs: &str) -> Option<CalcResult> {
    let (number, from) = split_number_and_unit(lhs)?;
    let to = rhs.trim();

    let number = parse_decimal(number)?;
    if let Some(res) = convert_temp(&number, from, to) {
        let (value, exact) = decimal_text(&res, false)?;
        let label = if exact {
            "温度换算"
        } else {
            "近似温度换算"
        };
        return Some(CalcResult {
            value: format!("{value} {}", to.to_ascii_uppercase()),
            subtitle: format!("{label} · {lhs} → {to}"),
            exact,
        });
    }

    let (label, src, dst, target) =
        if let (Some(a), Some(b)) = (storage_bytes(from), storage_bytes(to)) {
            ("存储", a, b, to.to_ascii_uppercase())
        } else if let (Some(a), Some(b)) = (length_micrometers(from), length_micrometers(to)) {
            ("长度", a, b, to.to_owned())
        } else {
            (
                "时间",
                time_nanoseconds(from)?,
                time_nanoseconds(to)?,
                to.to_owned(),
            )
        };
    let ratio = number * BigRational::new(src.into(), dst.into());
    let (value, exact) = decimal_text(&ratio, false)?;
    let approx = if exact { "" } else { "近似" };
    Some(CalcResult {
        subtitle: format!("{label}换算 · {lhs} → {approx}{value} {target}"),
        exact,
        value,
    })
}

fn convert_temp(v: &BigRational, from: &str, to: &str) -> Option<BigRational> {
    let ratio = |a: i32, b: i32| BigRational::new(a.into(), b.into());
    let c = match from {
        "c" | "°c" | "celsius" => v.clone(),
        "f" | "°f" | "fahrenheit" => (v - BigInt::from(32)) * ratio(5, 9),
        "k" | "kelvin" => v - ratio(27315, 100),
        _ => return None,
    };
    Some(match to {
        "c" | "°c" | "celsius" => c,
        "f" | "°f" | "fahrenheit" => c * ratio(9, 5) + BigInt::from(32),
        "k" | "kelvin" => c + ratio(27315, 100),
        _ => return None,
    })
}

fn storage_bytes(u: &str) -> Option<i128> {
    Some(match u {
        "b" | "byte" | "bytes" => 1,
        "kb" | "kib" => 1 << 10,
        "mb" | "mib" => 1 << 20,
        "gb" | "gib" => 1 << 30,
        "tb" | "tib" => 1 << 40,
        _ => return None,
    })
}

fn length_micrometers(u: &str) -> Option<i128> {
    Some(match u {
        "mm" => 1_000,
        "cm" => 10_000,
        "m" | "meter" | "meters" => 1_000_000,
        "km" => 1_000_000_000,
        "in" | "inch" => 25_400,
        "ft" | "foot" | "feet" => 304_800,
        "mi" | "mile" => 1_609_344_000,
        _ => return None,
    })
}

fn time_nanoseconds(u: &str) -> Option<i128> {
    Some(match u {
        "ns" => 1,
        "us" | "µs" | "μs" => 1_000,
        "ms" => 1_000_000,
        "s" | "sec" | "second" | "seconds" => 1_000_000_000,
        "m" | "min" | "minute" | "minutes" => 60_000_000_000,
        "h" | "hr" | "hour" | "hours" => 3_600_000_000_000,
        "d" | "day" | "days" => 86_400_000_000_000,
        _ => return None,
    })
}

fn format_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    // Scientific notation keeps tiny values from collapsing to `0` and huge values from
    // flooding the result row with hundreds of digits.
    if v.abs() < 1e-9 || v.abs() >= 1e15 {
        return format!("{v:e}");
    }
    if v.fract() == 0.0 {
        return v.to_string();
    }
    let decimals = (14 - v.abs().log10().floor() as i32).max(1) as usize;
    let s = format!("{v:.decimals$}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

// Bound intermediate values before exponentiation. Even a short pasted expression
// can describe an arbitrarily large power tower.
const MAX_BITS: u64 = 4096;

fn parse_decimal(text: &str) -> Option<BigRational> {
    let (base, exponent) = match text.split_once('e') {
        Some((base, e)) => (base, e.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = base.split_once('.').unwrap_or((base, ""));
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mantissa = format!("{whole}{fraction}").parse::<BigInt>().ok()?;
    let scale = exponent.checked_sub(fraction.len() as i32)?;
    if scale.unsigned_abs() > 1024 {
        return None;
    }
    let factor = BigInt::from(10).pow(scale.unsigned_abs());
    Some(if scale < 0 {
        BigRational::new(mantissa, factor)
    } else {
        BigRational::from_integer(mantissa * factor)
    })
}

fn decimal_text(value: &BigRational, compact: bool) -> Option<(String, bool)> {
    let numerator = value.numer().magnitude();
    let denominator = value.denom().magnitude();
    let digits = numerator / denominator;
    let mut remainder = numerator % denominator;
    let sign = if value.numer().sign() == num_bigint::Sign::Minus {
        "-"
    } else {
        ""
    };
    let mut text = format!("{sign}{digits}");
    if !remainder.is_zero() {
        text.push('.');
        for _ in 0..64 {
            remainder *= 10u8;
            let digit = (&remainder / denominator).to_u8()?;
            text.push((b'0' + digit) as char);
            remainder %= denominator;
            if remainder.is_zero() {
                break;
            }
        }
    }
    if compact && (text.len() > 15 || text.trim_start_matches('-').starts_with("0.000000000")) {
        let v = value.to_f64()?;
        if v.is_finite() {
            let short = format_number(v);
            if short.len() < text.len() && parse_decimal(&short).as_ref() == Some(value) {
                return Some((short, true));
            }
        }
    }
    if remainder.is_zero() {
        return Some((text, true));
    }
    let v = value.to_f64()?;
    (v.is_finite() && v != 0.).then(|| (format_number(v), false))
}

enum Number {
    Exact(BigRational),
    Approx(f64),
}

impl Number {
    fn float(&self) -> Option<f64> {
        let value = match self {
            Self::Exact(r) => r.to_f64()?,
            Self::Approx(v) => *v,
        };
        value.is_finite().then_some(value)
    }

    fn display(self) -> Option<(String, bool)> {
        match self {
            Self::Exact(r) => decimal_text(&r, true),
            Self::Approx(v) => Some((format_number(v), false)),
        }
    }

    fn apply(self, op: u8, rhs: Self) -> Option<Self> {
        let bits = |r: &BigRational| r.numer().bits().max(r.denom().bits());
        if let (Self::Exact(a), Self::Exact(b)) = (&self, &rhs)
            && (op != b'^' || b.is_integer())
        {
            let result = match op {
                b'+' => a + b,
                b'-' => a - b,
                b'*' => a * b,
                b'/' if !b.is_zero() => a / b,
                b'%' if !b.is_zero() => a % b,
                b'^' => {
                    let exp = b.numer().to_i32()?;
                    if (a.is_zero() && exp < 0)
                        || bits(a) * u64::from(exp.unsigned_abs()) > MAX_BITS
                    {
                        return None;
                    }
                    a.pow(exp)
                }
                _ => return None,
            };
            return (bits(&result) <= MAX_BITS).then_some(Self::Exact(result));
        }
        // Constants and non-integral powers are approximate for all subsequent operations.
        let (a, b) = (self.float()?, rhs.float()?);
        let value = match op {
            b'+' => a + b,
            b'-' => a - b,
            b'*' => a * b,
            b'/' if b != 0.0 => a / b,
            b'%' if b != 0.0 => a % b,
            b'^' => a.powf(b),
            _ => return None,
        };
        value.is_finite().then_some(Self::Approx(value))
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

    fn parse_expr(&mut self) -> Option<Number> {
        let mut left = self.parse_term()?;
        loop {
            self.skip_ws();
            let Some(op @ (b'+' | b'-')) = self.peek() else {
                break;
            };
            self.pos += 1;
            left = left.apply(op, self.parse_term()?)?;
        }
        Some(left)
    }

    fn parse_term(&mut self) -> Option<Number> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            let Some(op @ (b'*' | b'/' | b'%')) = self.peek() else {
                break;
            };
            self.pos += 1;
            left = left.apply(op, self.parse_unary()?)?;
        }
        Some(left)
    }

    /// Unary sign binds looser than `^`: `-2^2 == -(2^2)`.
    fn parse_unary(&mut self) -> Option<Number> {
        self.skip_ws();
        if let Some(op @ (b'-' | b'+')) = self.peek() {
            self.pos += 1;
            return Number::Exact(BigRational::zero()).apply(op, self.parse_unary()?);
        }
        self.parse_power()
    }

    /// Right-associative power; the exponent may carry its own sign (`2^-3`).
    fn parse_power(&mut self) -> Option<Number> {
        let base = self.parse_primary()?;
        self.skip_ws();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            base.apply(b'^', self.parse_unary()?)
        } else {
            Some(base)
        }
    }

    fn parse_primary(&mut self) -> Option<Number> {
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
            return Some(Number::Approx(std::f64::consts::PI));
        }
        if self.bytes.get(start) == Some(&b'e')
            && !self
                .bytes
                .get(start + 1)
                .is_some_and(u8::is_ascii_alphanumeric)
        {
            self.pos += 1;
            return Some(Number::Approx(std::f64::consts::E));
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
        if self.peek() == Some(b'e') {
            self.pos += 1;
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.pos += 1;
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()?
            .replace('_', "");
        parse_decimal(&slice).map(Number::Exact)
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
            manifest: PluginManifest::builtin("builtin.calculator", "calculator", vec![]),
        }
    }
}

impl ToolProvider for CalculatorProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let input = query.text;
        let Some(res) = evaluate_inline(input) else {
            return Vec::new();
        };
        vec![SearchItem {
            id: format!("inline:calc:{input}"),
            plugin_id: "builtin.calculator".into(),
            feature_code: "calc.inline".into(),
            kind: ItemKind::Inline,
            title: res.value,
            subtitle: Some(res.subtitle),
            icon: Some("calculator".into()),
            icon_path: None,
            score: 2400.0,
            payload: serde_json::Value::Null,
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
    fn preserves_small_values_and_integer_precision() {
        for (input, expected) in [
            ("1/100000000000", 1e-11),
            ("-1/100000000000", -1e-11),
            ("2^(-40)", 2f64.powi(-40)),
            ("1B to TB", 2f64.powi(-40)),
            ("1e-11*2", 2e-11),
        ] {
            assert_eq!(
                evaluate_inline(input)
                    .unwrap()
                    .value
                    .parse::<f64>()
                    .unwrap(),
                expected
            );
        }
        assert_eq!(evaluate_inline("2^53+1").unwrap().value, "9007199254740993");
        assert_eq!(evaluate_inline("2^53+1-2^53").unwrap().value, "1");
        assert_eq!(evaluate_inline("-2^2").unwrap().value, "-4");
        assert_eq!(evaluate_inline("(-2)^2").unwrap().value, "4");
        assert_eq!(evaluate_inline("0.1+0.2").unwrap().value, "0.3");
        assert!(evaluate_inline("1%0").is_none());
    }

    #[test]
    fn converts_radix_and_units() {
        assert_eq!(evaluate_inline("0xff to dec").unwrap().value, "255");
        assert_eq!(evaluate_inline("255 to hex").unwrap().value, "0xff");
        assert_eq!(evaluate_inline("10 to bin").unwrap().value, "0b1010");
        assert_eq!(evaluate_inline("100MB to KB").unwrap().value, "102400");
        assert_eq!(evaluate_inline("25C to F").unwrap().value, "77 F");
        let temp = evaluate_inline("9007199254740993C to K").unwrap();
        assert_eq!(temp.value, "9007199254741266.15 K");
        assert!(temp.exact);
        assert!(!evaluate_inline("1F to C").unwrap().exact);
        assert_eq!(evaluate_inline("2h to min").unwrap().value, "120");
        assert_eq!(evaluate_inline("1mi to ft").unwrap().value, "5280");
        assert_eq!(evaluate_inline("12in to cm").unwrap().value, "30.48");
        assert_eq!(evaluate_inline("1.5ms to us").unwrap().value, "1500");
        assert_eq!(
            evaluate_inline("9007199254740993KB to B").unwrap().value,
            "9223372036854776832"
        );
        assert_eq!(
            evaluate_inline("1700000000123456us to ns").unwrap().value,
            "1700000000123456000"
        );
    }

    #[test]
    fn unit_conversions_round_trip_fractional_values_beyond_float_precision() {
        for (value, src, dst, converted) in [
            ("1700000000123456789", "ns", "s", "1700000000.123456789"),
            ("-1", "ns", "s", "-0.000000001"),
            ("9007199254740993", "B", "KB", "8796093022208.0009765625"),
        ] {
            let result = evaluate_inline(&format!("{value}{src} to {dst}")).unwrap();
            assert_eq!(result.value, converted);
            let restored = evaluate_inline(&format!("{}{dst} to {src}", result.value)).unwrap();
            assert_eq!(restored.value, value);
        }
    }

    #[test]
    fn unary_minus_binds_looser_than_power() {
        assert_eq!(evaluate_inline("-2^2").unwrap().value, "-4");
        assert_eq!(evaluate_inline("2^-3").unwrap().value, "0.125");
        assert_eq!(evaluate_inline("2^3^2").unwrap().value, "512");
        assert_eq!(evaluate_inline("3 - -2^2").unwrap().value, "7");
    }

    #[test]
    fn formats_tiny_and_huge_values_scientifically() {
        let tiny = evaluate_inline("10^-12").unwrap().value;
        assert!(tiny.contains("e-12") || tiny.contains("e-13"), "{tiny}");
        assert_eq!(evaluate_inline("1/10^11").unwrap().value, "1e-11");
        let huge = evaluate_inline("10^200").unwrap().value;
        assert!(huge.contains("e200") || huge.contains("e199"), "{huge}");
        assert!(huge.len() < 32);
        assert_eq!(evaluate_inline("1.5*10^20").unwrap().value, "1.5e20");
        assert_eq!(evaluate_inline("0.5^2").unwrap().value, "0.25");
    }

    #[test]
    fn computes_exact_intermediates_and_marks_approximation() {
        for expression in [
            "9007199254740993 / 2 * 2 - 9007199254740992",
            "2^53+1-2^53.0",
            "2^127+1-2^127",
            "9999999999999999-9999999999999998.0",
            "1/3*3",
            "1e-8*100000000",
        ] {
            assert_eq!(
                evaluate_inline(expression).unwrap().value,
                "1",
                "{expression}"
            );
        }
        for text in ["1/3", "pi-pi", "4^0.5"] {
            assert!(
                evaluate_inline(text)
                    .unwrap()
                    .subtitle
                    .starts_with("近似结果")
            );
        }
        for text in ["9^9^9", "1e2147483647*2", "0^-1", "1%0", "1e-3.2*2"] {
            assert!(evaluate_inline(text).is_none(), "{text}");
        }
    }

    #[test]
    fn radix_prefixes_share_validation() {
        for bad in [
            "0x-1 to dec",
            "-0x-1 to dec",
            "0b+10 to dec",
            "0o+1",
            "--0x1",
            "0x_1",
            "0x+1",
        ] {
            assert!(evaluate_inline(bad).is_none(), "{bad}");
        }
        let oct = evaluate_inline("10 to oct").unwrap();
        assert_eq!(evaluate_inline(&oct.value).unwrap().value, "10");
        assert_eq!(evaluate_inline("-0o12").unwrap().value, "-10");
    }

    #[test]
    fn negative_radix_conversion_is_signed() {
        assert_eq!(evaluate_inline("-1 to bin").unwrap().value, "-0b1");
        assert_eq!(evaluate_inline("-255 to hex").unwrap().value, "-0xff");
        assert_eq!(evaluate_inline("-0x10 to dec").unwrap().value, "-16");
        assert_eq!(evaluate_inline("-0b101 to dec").unwrap().value, "-5");
    }

    #[test]
    fn query_accepts_calc_keyword_prefix() {
        let p = CalculatorProvider::new();
        assert!(!p.match_manifest_in_search());
        let rows = p.query(&SearchQuery::new("calc 1+2"));
        assert_eq!(rows[0].title, "3");
        let rows = p.query(&SearchQuery::new("CALC 2*3"));
        assert_eq!(rows[0].title, "6");
        assert_eq!(p.query(&SearchQuery::new("calc 1000/10/2"))[0].title, "50");
        assert_eq!(
            p.query(&SearchQuery::new("CALC 2026-12-18"))[0].title,
            "1996"
        );
        assert!(p.query(&SearchQuery::new("2026-12-18")).is_empty());
        assert!(p.query(&SearchQuery::new("calc")).is_empty());
    }
}
