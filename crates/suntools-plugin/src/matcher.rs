use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use pinyin::ToPinyinMulti;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::cell::RefCell;

const MAX_PINYIN_VARIANTS: usize = 8;
const MAX_SMART_JSON_BYTES: usize = 64 * 1024;
const MAX_COMPACTNESS: f64 = 30.0;
const MAX_QUALITY: f64 = 110.0;
const FUZZY_BASE: f64 = 200.0;
const FUZZY_SCALE: f64 = 2.0;
// Raw matching has the highest base and multiplier of the three fuzzy tiers.
const MAX_FUZZY_SCORE: f64 = FUZZY_BASE + (MAX_QUALITY + MAX_COMPACTNESS) * FUZZY_SCALE;

/// Precomputed searchable representations for a piece of text containing optional Chinese characters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinyinText {
    pub raw: String,
    pub lower: String,
    pub full_pinyin: String,
    pub initials: String,
    lower_char_count: usize,
    /// True when every character in `raw` is ASCII or a CJK ideograph/punctuation, guaranteeing
    /// no non-ASCII character can fold to an ASCII alphanumeric under Unicode normalization.
    raw_mask_exact: bool,
    raw_ascii_mask: u64,
    full_pinyin_mask: u64,
    initials_mask: u64,
    alt_full_pinyin: Vec<String>,
    alt_initials: Vec<String>,
}

/// Computes a 36-bit ASCII alphanumeric presence mask (`a..=z` -> 0..26, `0..=9` -> 26..36).
/// Used as a mathematically lossless O(1) single-instruction prefilter before string/fuzzy scans.
#[inline]
fn ascii_alnum_mask(s: &str) -> u64 {
    let mut mask = 0u64;
    for &b in s.as_bytes() {
        let bit = match b {
            b'a'..=b'z' => b - b'a',
            b'A'..=b'Z' => b - b'A',
            b'0'..=b'9' => 26 + (b - b'0'),
            _ => continue,
        };
        mask |= 1u64 << bit;
    }
    mask
}

enum PinyinToken {
    Cjk {
        plains: [&'static str; 4],
        full_count: usize,
        init_chars: [char; 4],
        init_count: usize,
    },
    Ascii {
        ch: char,
        is_initial: bool,
    },
}

/// Converts text into lowercase, concatenated full pinyin (no tones), and pinyin initials,
/// including bounded polyphone alternatives (e.g. 重庆 -> zhongqing / chongqing).
///
/// Full pinyin and initials are expanded independently in two passes within `MAX_PINYIN_VARIANTS`:
/// pass 1 expands common primary/secondary readings so rare 3rd/4th readings of earlier characters
/// never starve common readings of later polyphones (e.g. "中国工商银行重庆分行"); pass 2 uses
/// remaining budget to pair 3rd/4th readings against the primary string.
pub fn to_pinyin_text(text: &str) -> PinyinText {
    let lower = text.to_lowercase();
    let mut tokens = Vec::with_capacity(text.len());
    let mut prev_sep = true;

    for ch in text.chars() {
        if let Some(multi) = ch.to_pinyin_multi() {
            let mut plains = [""; 4];
            let mut full_count = 0usize;
            let mut init_chars = ['\0'; 4];
            let mut init_count = 0usize;
            for py in multi {
                let plain = py.plain();
                if full_count < plains.len() && !plains[..full_count].contains(&plain) {
                    plains[full_count] = plain;
                    full_count += 1;
                }
                if let Some(first) = plain.chars().next()
                    && init_count < init_chars.len()
                    && !init_chars[..init_count].contains(&first)
                {
                    init_chars[init_count] = first;
                    init_count += 1;
                }
            }
            if full_count > 0 {
                tokens.push(PinyinToken::Cjk {
                    plains,
                    full_count,
                    init_chars,
                    init_count,
                });
            }
            prev_sep = false;
        } else if ch.is_ascii_alphanumeric() {
            let lc = ch.to_ascii_lowercase();
            tokens.push(PinyinToken::Ascii {
                ch: lc,
                is_initial: prev_sep || ch.is_ascii_uppercase(),
            });
            prev_sep = false;
        } else {
            prev_sep = true;
        }
    }

    let mut full_variants = vec![String::with_capacity(text.len() * 2)];
    let mut init_variants = vec![String::with_capacity(text.len())];

    // Pass 1: expand primary + first secondary reading so later polyphones aren't starved
    // by rare 3rd/4th readings of earlier characters.
    for token in &tokens {
        match *token {
            PinyinToken::Cjk {
                plains,
                full_count,
                init_chars,
                init_count,
            } => {
                let base_full = full_variants.len();
                if full_count > 1 && base_full < MAX_PINYIN_VARIANTS {
                    let secondary = plains[1];
                    for i in 0..base_full {
                        if full_variants.len() >= MAX_PINYIN_VARIANTS {
                            break;
                        }
                        let mut next_full = full_variants[i].clone();
                        next_full.push_str(secondary);
                        full_variants.push(next_full);
                    }
                }
                let primary = plains[0];
                for v in &mut full_variants[..base_full] {
                    v.push_str(primary);
                }

                if init_count > 0 {
                    let base_init = init_variants.len();
                    if init_count > 1 && base_init < MAX_PINYIN_VARIANTS {
                        let secondary_init = init_chars[1];
                        for i in 0..base_init {
                            if init_variants.len() >= MAX_PINYIN_VARIANTS {
                                break;
                            }
                            let mut next_init = init_variants[i].clone();
                            next_init.push(secondary_init);
                            init_variants.push(next_init);
                        }
                    }
                    let primary_init = init_chars[0];
                    for v in &mut init_variants[..base_init] {
                        v.push(primary_init);
                    }
                }
            }
            PinyinToken::Ascii { ch, is_initial } => {
                for v in &mut full_variants {
                    v.push(ch);
                }
                if is_initial {
                    for v in &mut init_variants {
                        v.push(ch);
                    }
                }
            }
        }
    }

    // Pass 2: use any remaining slots to pair 3rd/4th readings against the primary string.
    for (pos, token) in tokens.iter().enumerate() {
        let PinyinToken::Cjk {
            plains,
            full_count,
            init_chars,
            init_count,
        } = *token
        else {
            continue;
        };
        if full_count > 2 && full_variants.len() < MAX_PINYIN_VARIANTS {
            for &alt in &plains[2..full_count] {
                if full_variants.len() >= MAX_PINYIN_VARIANTS {
                    break;
                }
                let mut variant = String::with_capacity(full_variants[0].len() + 4);
                for (idx, tok) in tokens.iter().enumerate() {
                    match *tok {
                        PinyinToken::Cjk { plains: p, .. } => {
                            variant.push_str(if idx == pos { alt } else { p[0] });
                        }
                        PinyinToken::Ascii { ch, .. } => variant.push(ch),
                    }
                }
                full_variants.push(variant);
            }
        }
        if init_count > 2 && init_variants.len() < MAX_PINYIN_VARIANTS {
            for &alt in &init_chars[2..init_count] {
                if init_variants.len() >= MAX_PINYIN_VARIANTS {
                    break;
                }
                let mut variant = String::with_capacity(init_variants[0].len());
                for (idx, tok) in tokens.iter().enumerate() {
                    match *tok {
                        PinyinToken::Cjk {
                            init_chars: ic,
                            init_count: cnt,
                            ..
                        } if cnt > 0 => {
                            variant.push(if idx == pos { alt } else { ic[0] });
                        }
                        PinyinToken::Ascii {
                            ch,
                            is_initial: true,
                        } => variant.push(ch),
                        _ => {}
                    }
                }
                init_variants.push(variant);
            }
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

    let lower_char_count = lower.chars().count();
    let raw_mask_exact = text.chars().all(|c| {
        c.is_ascii()
            || matches!(
                c,
                '\u{3000}'..='\u{303F}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
            )
    });
    let raw_ascii_mask = ascii_alnum_mask(&lower);
    let mut full_pinyin_mask = ascii_alnum_mask(&full_pinyin);
    for alt in &alt_full_pinyin {
        full_pinyin_mask |= ascii_alnum_mask(alt);
    }
    let mut initials_mask = ascii_alnum_mask(&initials);
    for alt in &alt_initials {
        initials_mask |= ascii_alnum_mask(alt);
    }
    PinyinText {
        raw: text.to_string(),
        lower,
        full_pinyin,
        initials,
        lower_char_count,
        raw_mask_exact,
        raw_ascii_mask,
        full_pinyin_mask,
        initials_mask,
        alt_full_pinyin,
        alt_initials,
    }
}

struct CachedQuery {
    raw_trimmed: String,
    lower: String,
    char_count: usize,
    is_ascii: bool,
    /// Required ASCII alphanumeric characters when no OR (`|`) or negation (`!`) operator is present.
    positive_alnum_mask: u64,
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

/// Reuses a thread-local `FuzzyScorer` across providers on the same keystroke so
/// `nucleo-matcher` scratch slabs and the parsed `Pattern` cache are not reallocated per query.
pub fn with_fuzzy_scorer<R>(f: impl FnOnce(&mut FuzzyScorer) -> R) -> R {
    thread_local! {
        static SCORER: RefCell<FuzzyScorer> = RefCell::new(FuzzyScorer::new());
    }
    SCORER.with(|cell| {
        if let Ok(mut scorer) = cell.try_borrow_mut() {
            f(&mut scorer)
        } else {
            let mut fallback = FuzzyScorer::new();
            f(&mut fallback)
        }
    })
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
        let positive_alnum_mask = if !lower.contains(['|', '!']) {
            ascii_alnum_mask(&lower)
        } else {
            0
        };
        // `Pattern::parse` splits atoms on ASCII spaces; avoid allocating for single-word queries.
        let normalized: Cow<'_, str> = if lower.contains(char::is_whitespace) {
            Cow::Owned(lower.split_whitespace().collect::<Vec<_>>().join(" "))
        } else {
            Cow::Borrowed(lower.as_str())
        };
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
            positive_alnum_mask,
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
        let cq = self.cached.as_ref()?;
        let q_mask = cq.positive_alnum_mask;
        let raw_possible =
            q_mask == 0 || !hay.raw_mask_exact || (q_mask & !hay.raw_ascii_mask) == 0;
        let init_possible = cq.is_ascii && (q_mask == 0 || (q_mask & !hay.initials_mask) == 0);
        let full_possible = cq.is_ascii && (q_mask == 0 || (q_mask & !hay.full_pinyin_mask) == 0);
        if !raw_possible && !init_possible && !full_possible {
            return None;
        }

        let q_lower = cq.lower.as_str();
        let q_chars = cq.char_count;
        let is_single_char = q_chars == 1;
        let hay_chars = hay.lower_char_count;

        let mut best: Option<f64> = None;
        fn bump(best: &mut Option<f64>, val: f64) {
            *best = Some(best.map_or(val, |b| b.max(val)));
        }

        // 1. Raw text exact / prefix / substring tiers.
        if raw_possible {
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
        }

        // 2. Pinyin initials & full pinyin tiers (primary + polyphone alternatives).
        if init_possible {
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
        }

        if full_possible {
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
        if raw_possible
            && let Some(s) = score_str_raw(&mut self.matcher, &mut self.buf, &cq.pattern, &hay.raw)
        {
            bump(
                &mut best,
                FUZZY_BASE + normalize_nucleo(s, q_chars, hay_chars) * FUZZY_SCALE,
            );
        }
        if full_possible {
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
        }
        if init_possible {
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

#[inline]
fn is_base64url_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Matches three base64url JWT segments starting with `"eyJ"` (empty signature allowed).
fn is_jwt_token(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("eyJ") else {
        return false;
    };
    let mut parts = rest.split('.');
    let (Some(header_tail), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !header_tail.is_empty()
        && !payload.is_empty()
        && header_tail.bytes().all(is_base64url_byte)
        && payload.bytes().all(is_base64url_byte)
        && sig.bytes().all(is_base64url_byte)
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
    if trimmed.len() <= 16_384 && is_jwt_token(trimmed) {
        return Some(SmartMatchKind::Jwt);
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
        let max_ms = if cfg!(debug_assertions) { 2_000 } else { 50 };
        assert!(start.elapsed().as_millis() < max_ms);
    }

    #[test]
    fn smart_detect_validates_jwt_segments_strictly() {
        for valid in [
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.sig_123-abc",
            "eyJa.b.",
        ] {
            assert_eq!(
                detect_smart_kind(valid),
                Some(SmartMatchKind::Jwt),
                "{valid}"
            );
        }
        for invalid in [
            "eyJ.abc.def",
            "eyJa..def",
            "eyJa.b",
            "eyJa.b.c.d",
            "eyJa.b.c!",
            "eyJ a.b.c",
            "abc.def.ghi",
        ] {
            assert_eq!(detect_smart_kind(invalid), None, "{invalid}");
        }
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
        let max_ms = if cfg!(debug_assertions) { 10_000 } else { 500 };
        assert!(elapsed.as_millis() < max_ms, "took {elapsed:?}");
    }

    #[test]
    fn later_polyphones_in_long_names_keep_secondary_readings() {
        let mut scorer = FuzzyScorer::new();
        let long_name = to_pinyin_text("中国工商银行重庆分行");
        assert!(scorer.score_pinyin("chongqing", &long_name).is_some());
        assert!(scorer.score_pinyin("yinhang", &long_name).is_some());
        assert!(scorer.score_pinyin("fenhang", &long_name).is_some());
        assert!(
            scorer
                .score_pinyin("yinhangchongqingfenhang", &long_name)
                .is_some()
        );
        assert!(scorer.score_pinyin("cqfh", &long_name).is_some());
        assert!(scorer.score_pinyin("zggsyhcqfh", &long_name).is_some());

        // When slots remain after Pass 1, 3rd readings are still paired with the primary string.
        let bank_3rd = to_pinyin_text("重庆银行");
        assert!(scorer.score_pinyin("zhongqingyinheng", &bank_3rd).is_some());
    }

    #[test]
    fn bitmask_prefilter_preserves_diacritics_polyphones_and_operators() {
        let mut scorer = FuzzyScorer::new();
        // Accented Latin must bypass the strict ASCII mask so Unicode Smart normalization still matches.
        let cafe = to_pinyin_text("Café Studio");
        assert!(!cafe.raw_mask_exact);
        assert!(scorer.score_pinyin("cafe", &cafe).is_some());

        // CJK + ASCII sets `raw_mask_exact` while preserving pinyin, polyphones, and nucleo operators.
        let chongqing = to_pinyin_text("重庆 2026 银行");
        assert!(chongqing.raw_mask_exact);
        assert!(scorer.score_pinyin("cq2yh", &chongqing).is_some());
        assert!(scorer.score_pinyin("zq2yh", &chongqing).is_some());
        assert!(scorer.score_pinyin("chongqing", &chongqing).is_some());
        assert!(scorer.score_pinyin("2026", &chongqing).is_some());
        assert!(scorer.score_pinyin("^cq", &chongqing).is_some());
        assert!(scorer.score_pinyin("hang$", &chongqing).is_some());
        assert!(scorer.score_pinyin("2026 !missing", &chongqing).is_some());
        assert!(scorer.score_pinyin("2026 !2026", &chongqing).is_none());
        assert!(scorer.score_pinyin("zzzz", &chongqing).is_none());
    }
}
