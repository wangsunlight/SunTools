use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use pinyin::ToPinyinMulti;
use regex::Regex;
use std::sync::OnceLock;

const MAX_PINYIN_VARIANTS: usize = 8;
const MAX_SMART_JSON_BYTES: usize = 64 * 1024;
const MAX_COMPACTNESS: f64 = 30.0;
const MAX_QUALITY: f64 = 110.0;
const FUZZY_BASE: f64 = 200.0;
const FUZZY_SCALE: f64 = 2.0;
// Raw matching has the highest base and multiplier of the three fuzzy tiers.
const MAX_FUZZY_SCORE: f64 = FUZZY_BASE + (MAX_QUALITY + MAX_COMPACTNESS) * FUZZY_SCALE;

/// Precomputed searchable representations for a piece of text containing optional Chinese characters.
#[derive(Debug, Clone)]
pub struct PinyinText {
    pub raw: String,
    pub lower: String,
    pub full_pinyin: String,
    pub initials: String,
    alt_full_pinyin: Vec<String>,
    alt_initials: Vec<String>,
}

/// Converts text into lowercase, concatenated full pinyin (no tones), and pinyin initials,
/// including bounded polyphone alternatives (e.g. 重庆 -> zhongqing / chongqing).
pub fn to_pinyin_text(text: &str) -> PinyinText {
    let lower = text.to_lowercase();
    let mut full_variants = vec![String::with_capacity(text.len() * 2)];
    let mut init_variants = vec![String::with_capacity(text.len())];
    let mut prev_sep = true;

    for ch in text.chars() {
        if let Some(multi) = ch.to_pinyin_multi() {
            let mut plains = [""; 4];
            let mut count = 0usize;
            for py in multi {
                let plain = py.plain();
                if !plains[..count].contains(&plain) {
                    plains[count] = plain;
                    count += 1;
                    if count == plains.len() {
                        break;
                    }
                }
            }
            if count > 0 {
                let base_len = full_variants.len();
                if count > 1 && base_len < MAX_PINYIN_VARIANTS {
                    for &plain in &plains[1..count] {
                        let first = plain.chars().next();
                        for i in 0..base_len {
                            if full_variants.len() >= MAX_PINYIN_VARIANTS {
                                break;
                            }
                            let mut next_full = full_variants[i].clone();
                            next_full.push_str(plain);
                            full_variants.push(next_full);

                            let mut next_init = init_variants[i].clone();
                            if let Some(c) = first {
                                next_init.push(c);
                            }
                            init_variants.push(next_init);
                        }
                    }
                }
                let primary = plains[0];
                let first = primary.chars().next();
                for i in 0..base_len {
                    full_variants[i].push_str(primary);
                    if let Some(c) = first {
                        init_variants[i].push(c);
                    }
                }
            }
            prev_sep = false;
        } else if ch.is_ascii_alphanumeric() {
            let lc = ch.to_ascii_lowercase();
            for v in &mut full_variants {
                v.push(lc);
            }
            if prev_sep || ch.is_ascii_uppercase() {
                for v in &mut init_variants {
                    v.push(lc);
                }
            }
            prev_sep = false;
        } else {
            prev_sep = true;
        }
    }

    let mut full_iter = full_variants.into_iter();
    let full_pinyin = full_iter.next().unwrap_or_default();
    let mut alt_full_pinyin = Vec::new();
    for v in full_iter {
        if v != full_pinyin && !alt_full_pinyin.contains(&v) {
            alt_full_pinyin.push(v);
        }
    }

    let mut init_iter = init_variants.into_iter();
    let initials = init_iter.next().unwrap_or_default();
    let mut alt_initials = Vec::new();
    for v in init_iter {
        if v != initials && !alt_initials.contains(&v) {
            alt_initials.push(v);
        }
    }

    PinyinText {
        raw: text.to_string(),
        lower,
        full_pinyin,
        initials,
        alt_full_pinyin,
        alt_initials,
    }
}

struct CachedQuery {
    raw_trimmed: String,
    lower: String,
    char_count: usize,
    is_ascii: bool,
    pattern: Pattern,
}

/// High-performance reusable fuzzy scorer backed by `nucleo-matcher`.
pub struct FuzzyScorer {
    matcher: Matcher,
    buf: Vec<char>,
    cached: Option<CachedQuery>,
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
            cached: None,
        }
    }

    fn ensure_query(&mut self, trimmed: &str) {
        if self
            .cached
            .as_ref()
            .is_some_and(|c| c.raw_trimmed == trimmed)
        {
            return;
        }
        let lower = trimmed.to_lowercase();
        let char_count = lower.chars().count();
        let is_ascii = lower.is_ascii();
        // `Pattern::parse` splits atoms on ASCII spaces; normalize all whitespace.
        let normalized = lower.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut pattern = Pattern::parse(&normalized, CaseMatching::Ignore, Normalization::Smart);
        if pattern.atoms.is_empty() && !normalized.is_empty() {
            // Bare operator tokens like `!` or `^` would otherwise match everything with score 0.
            pattern = Pattern::new(
                &normalized,
                CaseMatching::Ignore,
                Normalization::Smart,
                AtomKind::Fuzzy,
            );
        }
        self.cached = Some(CachedQuery {
            raw_trimmed: trimmed.to_string(),
            lower,
            char_count,
            is_ascii,
            pattern,
        });
    }

    /// Scores `needle` against a precomputed `PinyinText`. Higher is better; `None` means no match.
    pub fn score_pinyin(&mut self, needle: &str, hay: &PinyinText) -> Option<f64> {
        let q = needle.trim();
        if q.is_empty() {
            return Some(1.0);
        }
        self.ensure_query(q);
        let cq = self.cached.as_ref().expect("query just cached");
        let q_lower = cq.lower.as_str();
        let q_chars = cq.char_count;
        let is_single_char = q_chars == 1;
        let hay_chars = hay.lower.chars().count();

        let mut best: Option<f64> = None;
        fn bump(best: &mut Option<f64>, val: f64) {
            *best = Some(best.map_or(val, |b| b.max(val)));
        }

        // 1. Raw text exact / prefix / substring tiers.
        if hay.lower == q_lower {
            bump(&mut best, 1050.0);
        } else if hay.lower.starts_with(q_lower) {
            let bonus = if is_single_char {
                compactness_bonus(q_chars, hay_chars)
            } else {
                score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, &hay.raw)
                    .map(|s| normalize_nucleo(s, q_chars, hay_chars))
                    .unwrap_or_else(|| compactness_bonus(q_chars, hay_chars))
            };
            bump(&mut best, 800.0 + bonus);
        } else if !is_single_char && hay.lower.contains(q_lower) {
            let bonus = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, &hay.raw)
                .map(|s| normalize_nucleo(s, q_chars, hay_chars))
                .unwrap_or_else(|| compactness_bonus(q_chars, hay_chars));
            bump(&mut best, 600.0 + bonus);
        }

        // 2. Pinyin initials & full pinyin tiers (primary + polyphone alternatives).
        if cq.is_ascii {
            for (idx, init) in std::iter::once(&hay.initials)
                .chain(hay.alt_initials.iter())
                .enumerate()
            {
                if init.is_empty() {
                    continue;
                }
                let alt_penalty = if idx == 0 { 0.0 } else { 10.0 };
                let init_chars = init.len();
                if init.as_str() == q_lower {
                    bump(&mut best, 950.0 - alt_penalty);
                } else if init.starts_with(q_lower) {
                    let bonus = if is_single_char {
                        compactness_bonus(q_chars, init_chars)
                    } else {
                        score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, init)
                            .map(|s| normalize_nucleo(s, q_chars, init_chars))
                            .unwrap_or_else(|| compactness_bonus(q_chars, init_chars))
                    };
                    bump(&mut best, 700.0 + bonus - alt_penalty);
                } else if init.contains(q_lower) {
                    if is_single_char {
                        bump(
                            &mut best,
                            420.0 + compactness_bonus(q_chars, init_chars) - alt_penalty,
                        );
                    } else {
                        let bonus =
                            score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, init)
                                .map(|s| normalize_nucleo(s, q_chars, init_chars))
                                .unwrap_or_else(|| compactness_bonus(q_chars, init_chars));
                        bump(&mut best, 520.0 + bonus - alt_penalty);
                    }
                }
            }

            for (idx, full) in std::iter::once(&hay.full_pinyin)
                .chain(hay.alt_full_pinyin.iter())
                .enumerate()
            {
                if full.is_empty() {
                    continue;
                }
                let alt_penalty = if idx == 0 { 0.0 } else { 10.0 };
                let full_chars = full.len();
                if full.as_str() == q_lower {
                    bump(&mut best, 980.0 - alt_penalty);
                } else if full.starts_with(q_lower) {
                    let bonus = if is_single_char {
                        compactness_bonus(q_chars, full_chars)
                    } else {
                        score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, full)
                            .map(|s| normalize_nucleo(s, q_chars, full_chars))
                            .unwrap_or_else(|| compactness_bonus(q_chars, full_chars))
                    };
                    bump(&mut best, 720.0 + bonus - alt_penalty);
                } else if !is_single_char && full.contains(q_lower) {
                    let bonus = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, full)
                        .map(|s| normalize_nucleo(s, q_chars, full_chars))
                        .unwrap_or_else(|| compactness_bonus(q_chars, full_chars));
                    bump(&mut best, 540.0 + bonus - alt_penalty);
                }
            }
        }

        // Single letters are prefix-only. Skip fuzzy work when it cannot improve the score.
        if is_single_char || best.is_some_and(|score| score >= MAX_FUZZY_SCORE) {
            return best;
        }

        // 3. Multi-word AND fuzzy matching via nucleo `Pattern::parse`.
        if let Some(s) = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, &hay.raw) {
            bump(
                &mut best,
                FUZZY_BASE + normalize_nucleo(s, q_chars, hay_chars) * FUZZY_SCALE,
            );
        }
        if cq.is_ascii {
            for (idx, full) in std::iter::once(&hay.full_pinyin)
                .chain(hay.alt_full_pinyin.iter())
                .enumerate()
            {
                if let Some(s) = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, full)
                {
                    let alt_penalty = if idx == 0 { 0.0 } else { 10.0 };
                    bump(
                        &mut best,
                        160.0 + normalize_nucleo(s, q_chars, full.len()) * 1.8 - alt_penalty,
                    );
                }
            }
            for (idx, init) in std::iter::once(&hay.initials)
                .chain(hay.alt_initials.iter())
                .enumerate()
            {
                if let Some(s) = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, init)
                {
                    let alt_penalty = if idx == 0 { 0.0 } else { 10.0 };
                    bump(
                        &mut best,
                        180.0 + normalize_nucleo(s, q_chars, init.len()) * 1.8 - alt_penalty,
                    );
                }
            }
        }

        best
    }
}

fn compactness_bonus(query_chars: usize, hay_chars: usize) -> f64 {
    (query_chars.min(hay_chars) as f64 / hay_chars.max(1) as f64) * MAX_COMPACTNESS
}

/// Normalizes nucleo's length-dependent raw score into `[0.0, 140.0]` so tier bonuses
/// preserve word-boundary/gap quality without letting long fuzzy queries invert exact matches.
fn normalize_nucleo(raw: u32, query_chars: usize, hay_chars: usize) -> f64 {
    let per_char = (raw as f64) / (query_chars.max(1) as f64);
    let quality = (per_char * 2.5).min(MAX_QUALITY);
    quality + compactness_bonus(query_chars, hay_chars)
}

fn score_str_raw(
    matcher: &mut Matcher,
    buf: &mut Vec<char>,
    pattern: &Pattern,
    hay: &str,
) -> Option<u32> {
    if hay.is_empty() || pattern.atoms.is_empty() {
        return None;
    }
    buf.clear();
    let u32_str = Utf32Str::new(hay, buf);
    pattern.score(u32_str, matcher)
}

/// Automatically detected structured input types for context-aware recommendations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartMatchKind {
    Json,
    Jwt,
    Url(url::Url),
}

/// Shared by browser actions, clipboard suggestions and automatic QR previews.
pub fn parse_http_url(trimmed: &str) -> Option<url::Url> {
    if trimmed.len() > 4096 {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    // Reject incomplete input before the URL parser can silently repair it.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.starts_with('@')
        || authority.ends_with(':')
        || trimmed.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let url = url::Url::parse(trimmed).ok()?;
    if url.port() == Some(0) {
        return None;
    }
    let valid = match url.host() {
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => true,
        Some(url::Host::Domain(host)) => {
            // The parser has already converted Unicode names to ASCII (IDNA).
            let host = host.strip_suffix('.').unwrap_or(host);
            (2..=253).contains(&host.len())
                && host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
        }
        None => false,
    };
    valid.then_some(url)
}

/// Cheap prefilter shared by synchronous search and the background clipboard preview.
pub fn has_json_delimiters(text: &str) -> bool {
    matches!(text.as_bytes(), [b'{', .., b'}'] | [b'[', .., b']'])
}

/// The supported input formats are mutually exclusive.
pub fn detect_smart_kind(input: &str) -> Option<SmartMatchKind> {
    let trimmed = input.trim();
    if has_json_delimiters(trimmed) {
        return (trimmed.len() <= MAX_SMART_JSON_BYTES
            && crate::json::validate_json(trimmed).is_ok())
        .then_some(SmartMatchKind::Json);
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
            return Some(SmartMatchKind::Jwt);
        }
    }

    parse_http_url(trimmed).map(SmartMatchKind::Url)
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

        // Exact initials should outrank substring initials, and 2-char initial substring
        // should outrank 1-char initial substring.
        let s_exact = scorer.score_pinyin("jt", &simple).unwrap();
        let s_sub2 = scorer.score_pinyin("jt", &shot).unwrap();
        let s_sub1 = scorer.score_pinyin("j", &shot).unwrap();
        assert!(s_exact > s_sub2);
        assert!(s_sub2 > s_sub1);
    }

    #[test]
    fn multi_word_and_fuzzy_and_polyphones_work() {
        let mut scorer = FuzzyScorer::new();

        assert!(
            scorer
                .score_pinyin("cargo toml", &to_pinyin_text("Cargo.toml"))
                .is_some()
        );
        assert!(
            scorer
                .score_pinyin("vs code", &to_pinyin_text("VSCode"))
                .is_some()
        );
        let explain = to_pinyin_text("JSON 格式化、压缩与实时校验");
        assert!(scorer.score_pinyin("json 校验", &explain).is_some());

        // Tighter prefix match should strictly beat a longer prefix match.
        let short = scorer.score_pinyin("ca", &to_pinyin_text("calc")).unwrap();
        let long = scorer
            .score_pinyin("ca", &to_pinyin_text("calculator_pro_max"))
            .unwrap();
        assert!(short > long);

        // Long fuzzy query must never outrank exact match.
        let long_name = "abcdefghijklmnopqrstuvwxyz_extra_suffix";
        let exact = scorer
            .score_pinyin(long_name, &to_pinyin_text(long_name))
            .unwrap();
        let fuzzy = scorer
            .score_pinyin("abcdefghijklmnopqrstuvwxyz", &to_pinyin_text(long_name))
            .unwrap();
        assert!(exact > fuzzy);

        // Polyphone support: 重庆 -> chongqing / cq, 银行 -> yinhang / yh.
        let cq = to_pinyin_text("重庆");
        assert!(scorer.score_pinyin("chongqing", &cq).is_some());
        assert!(scorer.score_pinyin("cq", &cq).is_some());
        let bank = to_pinyin_text("银行");
        assert!(scorer.score_pinyin("yinhang", &bank).is_some());
        assert!(scorer.score_pinyin("yh", &bank).is_some());

        // Bare fzf operators must not match unrelated strings.
        assert!(scorer.score_pinyin("!", &to_pinyin_text("hello")).is_none());
        assert!(
            scorer
                .score_pinyin("h", &to_pinyin_text("Photoshop"))
                .is_none()
        );
    }

    #[test]
    fn smart_detects_structured_inputs() {
        assert!(detect_smart_kind(r#"{"a": 1, "b": [2, 3]}"#) == Some(SmartMatchKind::Json));
        assert!(detect_smart_kind("{not valid json").is_none());
        // > 64KB JSON skipped in sync smart detect.
        let big_json = format!(r#"{{"x":"{}"}}"#, "a".repeat(70_000));
        assert!(detect_smart_kind(&big_json).is_none());

        for invalid in [r#"{"k":1,"k":2}"#, r#"{"a":"\uD800"}"#] {
            assert!(detect_smart_kind(invalid).is_none());
        }
        assert_eq!(
            detect_smart_kind(r#"{"n":1e999}"#),
            Some(SmartMatchKind::Json)
        );
        assert!(detect_smart_kind("1700000000").is_none());

        assert!(
            detect_smart_kind("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.abc_123")
                == Some(SmartMatchKind::Jwt)
        );
        for url in [
            "https://github.com/zed-industries/gpui",
            "HTTP://EXAMPLE.COM/path",
            "http://a.b",
            "http://localhost:3000",
        ] {
            assert!(matches!(
                detect_smart_kind(url),
                Some(SmartMatchKind::Url(_))
            ));
        }
        assert!(detect_smart_kind("https://!!!").is_none());
        assert!(detect_smart_kind("http://a").is_none());
        for url in [
            "http://wiki/docs",
            "https://例子.测试/项目",
            "https://example.com.",
            "http://[::1]:8080/",
            "https://alice:pwd@api.example.com/path",
        ] {
            assert!(
                matches!(detect_smart_kind(url), Some(SmartMatchKind::Url(_))),
                "{url}"
            );
        }
        for bad in [
            "http:///missing",
            "https://bad..name",
            "http://[:::]",
            "https://wiki:",
            "https://wiki:0",
            "https://wiki:65536",
            "https://host name",
            "https://host\\name",
            "file://server/path",
        ] {
            assert!(parse_http_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn fuzzy_ceiling_cannot_beat_a_substring_match() {
        let mut scorer = FuzzyScorer::new();
        let text = to_pinyin_text("calculator");
        assert_eq!(
            FUZZY_BASE + normalize_nucleo(u32::MAX, 1, 1) * FUZZY_SCALE,
            MAX_FUZZY_SCORE
        );
        assert!(scorer.score_pinyin("lc", &text).unwrap() > MAX_FUZZY_SCORE);
        assert!(scorer.score_pinyin("clr", &text).unwrap() <= MAX_FUZZY_SCORE);
    }

    #[test]
    fn smart_detect_guards_huge_input_against_redos() {
        let huge = format!("eyJ{}.{}", "a".repeat(50_000), "!");
        let start = Instant::now();
        let kinds = detect_smart_kind(&huge);
        assert!(kinds.is_none());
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
