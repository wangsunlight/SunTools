use std::borrow::Cow;
use std::collections::HashSet;

/// Detailed JSON validation error including 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonErrorInfo {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

/// Collect only the top-level information needed by clipboard suggestions.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct JsonSummary {
    pub keys: Vec<String>,
    pub count: usize,
    pub first_is_container: bool,
}

const MAX_JSON_DEPTH: usize = 128;
const MAX_FORMAT_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

struct Writer {
    text: String,
    indent: usize,
    limit: usize,
}

impl Writer {
    fn line(&mut self, depth: usize) {
        if self.indent != 0 {
            self.text.push('\n');
            self.text
                .extend(std::iter::repeat_n(' ', self.indent * depth));
        }
    }
}

// One grammar for validation, redacted previews and formatting. No value tree is
// retained. The only per-object state is the set of decoded keys for duplicate checks.
struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    summary: Option<JsonSummary>,
    output: Option<Writer>,
    fail_on_limit: bool,
    output_overflowed: bool,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            summary: None,
            output: None,
            fail_on_limit: false,
            output_overflowed: false,
        }
    }

    fn emit(&mut self, write: impl FnOnce(&mut Writer)) {
        if let Some(out) = &mut self.output {
            write(out);
            // Finish validation even when an automatic preview would be too large.
            if out.text.len() > out.limit {
                self.output = None;
                self.output_overflowed = true;
            }
        }
    }

    fn check_output_limit(&self) -> Result<(), JsonErrorInfo> {
        if self.fail_on_limit && self.output_overflowed {
            return Err(self.error_at(self.pos, "JSON 输出体积超过限制"));
        }
        Ok(())
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn error_at(&self, offset: usize, message: impl Into<String>) -> JsonErrorInfo {
        let mut end = offset.min(self.src.len());
        while end > 0 && !self.src.is_char_boundary(end) {
            end -= 1;
        }
        let prefix = &self.src[..end];
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        JsonErrorInfo {
            message: message.into(),
            line,
            column,
        }
    }

    fn parse_root(&mut self) -> Result<(), JsonErrorInfo> {
        self.parse_value(0)?;
        self.skip_ws();
        if self.pos < self.bytes.len() {
            return Err(self.error_at(self.pos, "JSON 末尾存在多余内容"));
        }
        Ok(())
    }

    fn parse_value(&mut self, depth: usize) -> Result<(), JsonErrorInfo> {
        self.check_output_limit()?;
        self.skip_ws();
        let start = self.pos;
        match self.peek() {
            Some(open @ (b'{' | b'[')) => return self.parse_container(open, depth),
            Some(b'"') => {
                let value = self.parse_string(self.output.is_some())?;
                self.emit(|out| write_escaped_string(&value, &mut out.text));
                return self.check_output_limit();
            }
            Some(b't') => self.parse_literal(b"true")?,
            Some(b'f') => self.parse_literal(b"false")?,
            Some(b'n') => self.parse_literal(b"null")?,
            Some(b'-' | b'0'..=b'9') => self.parse_number()?,
            None => return Err(self.error_at(self.pos, "意外到达输入末尾")),
            _ => return Err(self.error_at(self.pos, "非法的 JSON 值")),
        }
        let token = &self.src[start..self.pos];
        self.emit(|out| out.text.push_str(token));
        self.check_output_limit()
    }

    fn parse_literal(&mut self, lit: &[u8]) -> Result<(), JsonErrorInfo> {
        if !self.bytes[self.pos..].starts_with(lit) {
            return Err(self.error_at(self.pos, "非法的 JSON 关键字"));
        }
        self.pos += lit.len();
        Ok(())
    }

    fn parse_container(&mut self, open: u8, depth: usize) -> Result<(), JsonErrorInfo> {
        if depth >= MAX_JSON_DEPTH {
            return Err(self.error_at(self.pos, "JSON 嵌套层数超过 128 层"));
        }
        let object = open == b'{';
        let close = if object { b'}' } else { b']' };
        self.pos += 1;
        self.skip_ws();
        self.emit(|out| out.text.push(open as char));
        if self.peek() != Some(close) {
            let mut seen = HashSet::new();
            loop {
                self.emit(|out| out.line(depth + 1));
                if depth == 0
                    && let Some(summary) = &mut self.summary
                {
                    if summary.count == 0 {
                        summary.first_is_container =
                            matches!(self.bytes.get(self.pos), Some(b'{' | b'['));
                    }
                    summary.count += 1;
                }
                if object {
                    let key_start = self.pos;
                    if self.peek() != Some(b'"') {
                        return Err(self.error_at(self.pos, "对象键名必须为字符串"));
                    }
                    let key = self.parse_string(true)?;
                    if depth == 0
                        && let Some(summary) = &mut self.summary
                        && summary.keys.len() < 4
                    {
                        let mut chars = key.chars();
                        let mut label: String = chars.by_ref().take(16).collect();
                        if chars.next().is_some() {
                            label.push('…');
                        }
                        summary.keys.push(label);
                    }
                    self.emit(|out| {
                        write_escaped_string(&key, &mut out.text);
                        out.text.push(':');
                        if out.indent != 0 {
                            out.text.push(' ');
                        }
                    });
                    if let Some(key) = seen.replace(key) {
                        return Err(self
                            .error_at(key_start, format!("键名重复「{key}」，请先处理重复字段")));
                    }
                    self.skip_ws();
                    if self.peek() != Some(b':') {
                        return Err(self.error_at(self.pos, "键名后缺少冒号「:」"));
                    }
                    self.pos += 1;
                }
                self.parse_value(depth + 1)?;
                self.skip_ws();
                if self.peek() == Some(close) {
                    break;
                }
                if self.peek() != Some(b',') {
                    return Err(
                        self.error_at(self.pos, format!("期望「,」或「{}」", close as char))
                    );
                }
                self.pos += 1;
                self.skip_ws();
                self.emit(|out| out.text.push(','));
            }
            self.emit(|out| out.line(depth));
        }
        self.pos += 1;
        self.emit(|out| out.text.push(close as char));
        Ok(())
    }

    fn parse_hex4(&mut self, err_pos: usize) -> Result<u16, JsonErrorInfo> {
        let Some(slice) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err(self.error_at(err_pos, "不完整的 \\uXXXX Unicode 转义"));
        };
        let mut val: u16 = 0;
        for &b in slice {
            let d = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(self.error_at(err_pos, "非法的 \\uXXXX 十六进制字符")),
            };
            val = (val << 4) | d;
        }
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self, decode: bool) -> Result<Cow<'a, str>, JsonErrorInfo> {
        self.pos += 1;
        let mut start = self.pos;
        let mut out = String::new();
        while let Some(b) = self.peek() {
            let pos = self.pos;
            self.pos += 1;
            match b {
                b'"' => {
                    let tail = &self.src[start..pos];
                    if out.is_empty() {
                        return Ok(Cow::Borrowed(tail));
                    }
                    out.push_str(tail);
                    return Ok(Cow::Owned(out));
                }
                b'\\' => {
                    let escaped = self.parse_escape(pos)?;
                    if decode {
                        out.push_str(&self.src[start..pos]);
                        out.push(escaped);
                    }
                    start = self.pos;
                }
                0..=0x1f => return Err(self.error_at(pos, "字符串包含未转义的控制字符")),
                _ => {}
            }
        }
        Err(self.error_at(self.pos, "字符串未闭合"))
    }

    fn parse_escape(&mut self, pos: usize) -> Result<char, JsonErrorInfo> {
        let ch = self.peek();
        self.pos += 1;
        match ch {
            Some(b @ (b'"' | b'\\' | b'/')) => Ok(b as char),
            Some(b'b') => Ok('\u{0008}'),
            Some(b'f') => Ok('\u{000C}'),
            Some(b'n') => Ok('\n'),
            Some(b'r') => Ok('\r'),
            Some(b't') => Ok('\t'),
            Some(b'u') => {
                let first = self.parse_hex4(pos)?;
                let cp = match first {
                    0xD800..=0xDBFF => {
                        if !self.bytes[self.pos..].starts_with(b"\\u") {
                            return Err(self.error_at(pos, "孤立的 UTF-16 高代理项"));
                        }
                        self.pos += 2;
                        let second = self.parse_hex4(pos)?;
                        if !(0xDC00..=0xDFFF).contains(&second) {
                            return Err(self.error_at(pos, "非法的 UTF-16 低代理项"));
                        }
                        0x10000 + (((first as u32 - 0xD800) << 10) | (second as u32 - 0xDC00))
                    }
                    0xDC00..=0xDFFF => return Err(self.error_at(pos, "孤立的 UTF-16 低代理项")),
                    _ => first as u32,
                };
                char::from_u32(cp).ok_or_else(|| self.error_at(pos, "非法的 Unicode 码点"))
            }
            _ => Err(self.error_at(pos, "非法的字符串转义序列")),
        }
    }

    fn parse_number(&mut self) -> Result<(), JsonErrorInfo> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error_at(self.pos, "非法的数字格式")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.error_at(self.pos, "小数点后缺少数字"));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.error_at(self.pos, "指数部分缺少数字"));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        Ok(())
    }
}

fn write_escaped_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn transform(input: &str, indent: usize, limit: usize) -> Result<Option<String>, JsonErrorInfo> {
    let mut parser = Parser::new(input);
    parser.output = Some(Writer {
        text: String::with_capacity(input.len().min(limit)),
        indent,
        limit,
    });
    parser.parse_root()?;
    Ok(parser.output.map(|out| out.text))
}

fn transform_strict(input: &str, indent: usize, limit: usize) -> Result<String, JsonErrorInfo> {
    let mut parser = Parser::new(input);
    parser.fail_on_limit = true;
    parser.output = Some(Writer {
        text: String::with_capacity(input.len().min(limit)),
        indent,
        limit,
    });
    parser.parse_root()?;
    if parser.output_overflowed {
        return Err(parser.error_at(parser.pos, "JSON 输出体积超过限制"));
    }
    match parser.output {
        Some(out) => Ok(out.text),
        None => Err(parser.error_at(parser.pos, "JSON 输出体积超过限制")),
    }
}

pub fn format_json(input: &str, indent_spaces: usize) -> Result<String, JsonErrorInfo> {
    transform_strict(input, indent_spaces.clamp(1, 8), MAX_FORMAT_OUTPUT_BYTES)
}

pub fn minify_json(input: &str) -> Result<String, JsonErrorInfo> {
    transform_strict(input, 0, MAX_FORMAT_OUTPUT_BYTES)
}

/// Keep the original document editable when automatic indentation would expand it too far.
pub fn auto_format(input: &str) -> Result<Option<String>, JsonErrorInfo> {
    transform(input, 2, 1024 * 1024)
}

pub fn validate_json(input: &str) -> Result<(), JsonErrorInfo> {
    Parser::new(input).parse_root()
}

pub fn summarize_json(input: &str) -> Result<JsonSummary, JsonErrorInfo> {
    let mut parser = Parser::new(input);
    parser.summary = Some(JsonSummary::default());
    parser.parse_root()?;
    Ok(parser.summary.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_minifies_preserving_key_order() {
        let raw = r#"{"b": 2, "a": {"z": true, "m": "中文"}}"#;
        let min = minify_json(raw).unwrap();
        assert_eq!(min, r#"{"b":2,"a":{"z":true,"m":"中文"}}"#);

        let pretty = format_json(&min, 2).unwrap();
        assert_eq!(
            pretty,
            "{\n  \"b\": 2,\n  \"a\": {\n    \"z\": true,\n    \"m\": \"中文\"\n  }\n}"
        );
        assert!(validate_json(&pretty).is_ok());
    }

    #[test]
    fn preview_and_validation_obey_the_formatter_limits() {
        for depth in [128, 129] {
            let text = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
            assert_eq!(validate_json(&text).is_ok(), depth == 128);
            assert_eq!(summarize_json(&text).is_ok(), depth == 128);
        }
        let summary =
            summarize_json(r#"{"k":1e999,"b":[1,2],"c":{"x":"value"},"d":null,"e":42}"#).unwrap();
        assert_eq!(summary.keys, ["k", "b", "c", "d"]);
        assert_eq!(summary.count, 5);
        let input = format!(
            "{}[{}0]{}",
            "[".repeat(126),
            "0,".repeat(7970),
            "]".repeat(126)
        );
        assert!(auto_format(&input).unwrap().is_none());
        assert!(auto_format(&(input.clone() + "!")).is_err());
        assert_eq!(minify_json(&input).unwrap(), input);
    }

    #[test]
    fn exact_numbers_and_duplicate_keys() {
        let raw = r#"{"a":[18446744073709551617,1234567890.123456789,1e500,-0,1.20E+03],"$serde_json::private::Number":42}"#;
        assert_eq!(minify_json(&format_json(raw, 2).unwrap()).unwrap(), raw);
        let duplicate = r#"[{"a":1,"\u0061":2}]"#;
        assert!(
            validate_json(duplicate)
                .unwrap_err()
                .message
                .contains("重复")
        );
        assert!(minify_json(duplicate).is_err());
        assert!(format_json(duplicate, 2).is_err());
        assert!(validate_json(&format!("{}0{}", "[".repeat(140), "]".repeat(140))).is_err());
    }

    #[test]
    fn reports_line_and_column_for_invalid_json() {
        let bad = "{\n  \"a\": 1,\n  \"b\": }\n";
        let err = validate_json(bad).unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.column >= 8);
    }

    #[test]
    fn duplicate_key_column_counts_unicode_characters() {
        let dup = "{\"中文\":1,\"a\":1,\"a\":2}";
        let err = validate_json(dup).unwrap_err();
        assert_eq!(err.line, 1);
        // Prefix `{"中文":1,"a":1,` is 14 Unicode scalar values (18 UTF-8 bytes) -> 1-based col 15.
        assert_eq!(err.column, 15);

        let surrogate_dup = r#"{"\uD83D\uDE00":1,"😀":2}"#;
        assert!(
            validate_json(surrogate_dup)
                .unwrap_err()
                .message
                .contains("重复")
        );
    }

    #[test]
    fn handles_deep_nesting_and_rejects_rfc8259_violations() {
        let deep = format!("{}0{}", "[".repeat(120), "]".repeat(120));
        assert_eq!(minify_json(&deep).unwrap(), deep);

        for bad in [
            "",
            "   ",
            r#"{"a": 1,}"#,
            "[1, 2,]",
            "01",
            r#""\uD800""#,
            r#""\uDC00""#,
            "\"raw\nnewline\"",
            "{} []",
            "1.",
            "1e+",
        ] {
            assert!(validate_json(bad).is_err(), "{bad:?} should be invalid");
        }
    }

    #[test]
    fn format_json_enforces_output_size_limit_with_error_info() {
        let small = r#"{"a":[1,2,3,4,5]}"#;
        let err = transform_strict(small, 4, 16).unwrap_err();
        assert!(err.message.contains("体积超过限制"));
        assert!(err.line >= 1 && err.column >= 1);

        // Deeply nested small input (~140 KB) would expand past 64 MiB with 8-space indentation.
        let bomb = format!(
            "{}[{}0]{}",
            "[".repeat(126),
            "0,".repeat(68_000),
            "]".repeat(126)
        );
        let err = format_json(&bomb, 8).unwrap_err();
        assert!(err.message.contains("体积超过限制"));
        // Minify stays well under the 64 MiB cap and succeeds.
        assert_eq!(minify_json(&bomb).unwrap(), bomb);
    }
}
