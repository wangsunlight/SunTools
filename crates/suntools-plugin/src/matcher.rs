use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use pinyin::ToPinyin;
use regex::Regex;
use std::sync::OnceLock;

/// Precomputed searchable representations for a piece of text containing optional Chinese characters.
#[derive(Debug, Clone)]
pub struct PinyinText {
    pub raw: String,
    pub lower: String,
    pub full_pinyin: String,
    pub initials: String,
}

/// Converts text into lowercase, concatenated full pinyin (no tones), and pinyin initials.
pub fn to_pinyin_text(text: &str) -> PinyinText {
    let lower = text.to_lowercase();
    let mut full_pinyin = String::with_capacity(text.len() * 2);
    let mut initials = String::with_capacity(text.len());
    let mut prev_sep = true;

    for ch in text.chars() {
        if let Some(py) = ch.to_pinyin() {
            let plain = py.plain();
            full_pinyin.push_str(plain);
            if let Some(first) = plain.chars().next() {
                initials.push(first);
            }
            prev_sep = false;
        } else if ch.is_ascii_alphanumeric() {
            let lc = ch.to_ascii_lowercase();
            full_pinyin.push(lc);
            if prev_sep || ch.is_ascii_uppercase() {
                initials.push(lc);
            }
            prev_sep = false;
        } else {
            prev_sep = true;
        }
    }

    PinyinText {
        raw: text.to_string(),
        lower,
        full_pinyin,
        initials,
    }
}

/// High-performance reusable fuzzy scorer backed by `nucleo-matcher`.
pub struct FuzzyScorer {
    matcher: Matcher,
    buf: Vec<char>,
}

impl Default for FuzzyScorer {
    fn default() -> Self {
        Self::new()
    }
}

impl FuzzyScorer {
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            buf: Vec::with_capacity(128),
        }
    }

    /// Scores `needle` against a precomputed `PinyinText`. Higher is better; `None` means no match.
    pub fn score_pinyin(&mut self, needle: &str, hay: &PinyinText) -> Option<f64> {
        let q = needle.trim();
        if q.is_empty() {
            return Some(1.0);
        }
        let q_lower = q.to_lowercase();
        let is_single_char = q_lower.chars().count() == 1;

        let mut best: Option<f64> = None;

        // Exact & prefix fast bonuses on raw text.
        if hay.lower == q_lower {
            best = Some(1000.0);
        } else if hay.lower.starts_with(&q_lower) {
            best = Some(850.0);
        } else if !is_single_char && hay.lower.contains(&q_lower) {
            best = Some(700.0);
        }

        // Exact/prefix on pinyin initials (e.g. "jt" -> "截图").
        if q_lower.is_ascii() {
            if !hay.initials.is_empty() {
                if hay.initials == q_lower {
                    best = Some(best.map_or(900.0, |b| b.max(900.0)));
                } else if hay.initials.starts_with(&q_lower) {
                    best = Some(best.map_or(760.0, |b| b.max(760.0)));
                } else if is_single_char && hay.initials.contains(&q_lower) {
                    best = Some(best.map_or(420.0, |b| b.max(420.0)));
                }
            }
            if !hay.full_pinyin.is_empty() {
                if hay.full_pinyin == q_lower {
                    best = Some(best.map_or(920.0, |b| b.max(920.0)));
                } else if hay.full_pinyin.starts_with(&q_lower) {
                    best = Some(best.map_or(780.0, |b| b.max(780.0)));
                }
            }
        }

        // Avoid noisy mid-word fuzzy hits like "h" matching "Photoshop" or "Character Map".
        if is_single_char {
            return best;
        }

        let pattern = Pattern::new(
            &q_lower,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );

        let raw_score = self.score_str(&pattern, &hay.raw).map(|s| s as f64);
        let py_score = if q_lower.is_ascii() {
            self.score_str(&pattern, &hay.full_pinyin)
                .map(|s| s as f64 * 0.92)
        } else {
            None
        };
        let init_score = if q_lower.is_ascii() {
            self.score_str(&pattern, &hay.initials)
                .map(|s| s as f64 * 0.95)
        } else {
            None
        };

        for candidate in [raw_score, py_score, init_score].into_iter().flatten() {
            best = Some(best.map_or(candidate, |b| b.max(candidate)));
        }

        best
    }

    /// Scores `needle` directly against a plain string.
    pub fn score_plain(&mut self, needle: &str, text: &str) -> Option<f64> {
        let q = needle.trim();
        if q.is_empty() {
            return Some(1.0);
        }
        let q_lower = q.to_lowercase();
        let t_lower = text.to_lowercase();

        let mut best: Option<f64> = if t_lower == q_lower {
            Some(1000.0)
        } else if t_lower.starts_with(&q_lower) {
            Some(850.0)
        } else if t_lower.contains(&q_lower) {
            Some(700.0)
        } else {
            None
        };

        let pattern = Pattern::new(
            &q_lower,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        if let Some(s) = self.score_str(&pattern, text) {
            let v = s as f64;
            best = Some(best.map_or(v, |b| b.max(v)));
        }
        best
    }

    fn score_str(&mut self, pattern: &Pattern, hay: &str) -> Option<u32> {
        if hay.is_empty() {
            return None;
        }
        self.buf.clear();
        let u32_str = Utf32Str::new(hay, &mut self.buf);
        pattern.score(u32_str, &mut self.matcher)
    }
}

/// Automatically detected structured input types for context-aware recommendations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartMatchKind {
    Json,
    TimestampSeconds(i64),
    TimestampMillis(i64),
    Jwt,
    HexColor,
    Url,
}

/// Detects whether raw launcher input matches a well-known structured format.
/// Uses bounded/linear-time checks so arbitrarily huge pasted strings stay instantaneous.
pub fn detect_smart_kind(input: &str) -> Vec<SmartMatchKind> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    let mut kinds = Vec::new();

    // JSON object/array detection (guard size for instant keystroke check).
    if trimmed.len() >= 2 && trimmed.len() <= 2 * 1024 * 1024 {
        let first = trimmed.as_bytes()[0];
        let last = trimmed.as_bytes()[trimmed.len() - 1];
        if ((first == b'{' && last == b'}') || (first == b'[' && last == b']'))
            && serde_json::from_str::<serde::de::IgnoredAny>(trimmed).is_ok()
        {
            kinds.push(SmartMatchKind::Json);
        }
    }

    // Unix timestamp (10-digit seconds or 13-digit milliseconds, 1973..5138 range).
    if trimmed.len() == 10 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(sec) = trimmed.parse::<i64>() {
            kinds.push(SmartMatchKind::TimestampSeconds(sec));
        }
    } else if trimmed.len() == 13
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && let Ok(ms) = trimmed.parse::<i64>()
    {
        kinds.push(SmartMatchKind::TimestampMillis(ms));
    }

    // JWT: three base64url segments starting with "eyJ".
    if trimmed.starts_with("eyJ")
        && trimmed.len() <= 16_384
        && !trimmed.contains(char::is_whitespace)
    {
        static JWT_RE: OnceLock<Regex> = OnceLock::new();
        let re = JWT_RE.get_or_init(|| {
            Regex::new(r"^eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]*$").unwrap()
        });
        if re.is_match(trimmed) {
            kinds.push(SmartMatchKind::Jwt);
        }
    }

    // HEX color: #RGB, #RGBA, #RRGGBB, #RRGGBBAA.
    if trimmed.starts_with('#')
        && matches!(trimmed.len(), 4 | 5 | 7 | 9)
        && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        kinds.push(SmartMatchKind::HexColor);
    }

    // HTTP/HTTPS URL.
    if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
        && trimmed.len() > 10
        && trimmed.len() <= 4096
        && !trimmed.contains(char::is_whitespace)
    {
        kinds.push(SmartMatchKind::Url);
    }

    kinds
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn pinyin_matches_chinese_full_and_initials() {
        let mut scorer = FuzzyScorer::new();
        let shot = to_pinyin_text("超级截图与贴图");
        let simple = to_pinyin_text("截图");
        let json = to_pinyin_text("JSON 格式化");

        assert!(scorer.score_pinyin("截图", &simple).is_some());
        assert!(scorer.score_pinyin("jietu", &simple).is_some());
        assert!(scorer.score_pinyin("jt", &simple).is_some());
        assert!(scorer.score_pinyin("cjjt", &shot).is_some());
        assert!(scorer.score_pinyin("gsh", &json).is_some());
        assert!(scorer.score_pinyin("xyz", &simple).is_none());

        // Exact initials should outrank unrelated loose match.
        let s_exact = scorer.score_pinyin("jt", &simple).unwrap();
        let s_sub = scorer.score_pinyin("jt", &shot).unwrap();
        assert!(s_exact > s_sub);
    }

    #[test]
    fn smart_detects_structured_inputs() {
        assert!(detect_smart_kind(r#"{"a": 1, "b": [2, 3]}"#).contains(&SmartMatchKind::Json));
        assert!(detect_smart_kind("{not valid json").is_empty());
        assert!(
            detect_smart_kind("1700000000").contains(&SmartMatchKind::TimestampSeconds(1700000000))
        );
        assert!(
            detect_smart_kind("1700000000123")
                .contains(&SmartMatchKind::TimestampMillis(1700000000123))
        );
        assert!(
            detect_smart_kind("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.abc_123")
                .contains(&SmartMatchKind::Jwt)
        );
        assert!(detect_smart_kind("#3B82F6").contains(&SmartMatchKind::HexColor));
        assert!(detect_smart_kind("#ZZZ").is_empty());
        assert!(
            detect_smart_kind("https://github.com/zed-industries/gpui")
                .contains(&SmartMatchKind::Url)
        );
    }

    #[test]
    fn smart_detect_guards_huge_input_against_redos() {
        let huge = format!("eyJ{}.{}", "a".repeat(50_000), "!");
        let start = Instant::now();
        let kinds = detect_smart_kind(&huge);
        assert!(kinds.is_empty());
        assert!(start.elapsed().as_millis() < 50);
    }

    #[test]
    fn fuzzy_search_10k_items_is_fast() {
        let items: Vec<PinyinText> = (0..10_000)
            .map(|i| {
                if i == 7777 {
                    to_pinyin_text("超级截图工具")
                } else {
                    to_pinyin_text(&format!("示例应用项目_{i}"))
                }
            })
            .collect();
        let mut scorer = FuzzyScorer::new();
        let start = Instant::now();
        let hits: usize = items
            .iter()
            .filter_map(|it| scorer.score_pinyin("cjjt", it))
            .count();
        let elapsed = start.elapsed();
        assert_eq!(hits, 1);
        // Generous upper bound for unoptimized debug test runs; release is < 5ms.
        assert!(elapsed.as_millis() < 2000, "took {elapsed:?}");
    }
}
