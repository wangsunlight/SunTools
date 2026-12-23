//! Lightweight developer HTTP client and cURL command import/export.
//! Search and clipboard detection stay local and only prefill the tool; requests are
//! executed exclusively when the user explicitly clicks Send.

use base64::Engine as _;
use reqwest::{
    Method, Version,
    blocking::Client,
    header::{HeaderName, HeaderValue},
};
use std::io::Read;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use suntools_plugin::{
    ItemKind, PluginManifest, SearchItem, SearchQuery, ToolProvider, json::auto_format,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 10;
pub const MAX_RESPONSE_BYTES: usize = 5 * 1024 * 1024;
const BINARY_PREVIEW_BYTES: usize = 512;
const MAX_AUTO_JSON_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl HttpMethod {
    pub const ALL: [Self; 7] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Head,
        Self::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GET" => Some(Self::Get),
            "POST" => Some(Self::Post),
            "PUT" => Some(Self::Put),
            "PATCH" => Some(Self::Patch),
            "DELETE" => Some(Self::Delete),
            "HEAD" => Some(Self::Head),
            "OPTIONS" => Some(Self::Options),
            _ => None,
        }
    }

    fn to_reqwest(self) -> Method {
        match self {
            Self::Get => Method::GET,
            Self::Post => Method::POST,
            Self::Put => Method::PUT,
            Self::Patch => Method::PATCH,
            Self::Delete => Method::DELETE,
            Self::Head => Method::HEAD,
            Self::Options => Method::OPTIONS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValueRow {
    pub enabled: bool,
    pub key: String,
    pub value: String,
}

impl KeyValueRow {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            enabled: true,
            key: key.into(),
            value: value.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BodyMode {
    #[default]
    None,
    Json,
    Text,
    FormUrlEncoded,
}

impl BodyMode {
    pub const ALL: [Self; 4] = [Self::None, Self::Json, Self::Text, Self::FormUrlEncoded];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "无",
            Self::Json => "JSON",
            Self::Text => "Text",
            Self::FormUrlEncoded => "Form",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CurlRequest {
    pub method: HttpMethod,
    pub url: String,
    pub params: Vec<KeyValueRow>,
    pub headers: Vec<KeyValueRow>,
    pub body_mode: BodyMode,
    pub body: String,
    pub form_fields: Vec<KeyValueRow>,
}

impl CurlRequest {
    /// Returns the URL combined with enabled query parameters. When `params` is empty or
    /// already matches the URL's query pairs, preserves the user's raw URL string verbatim.
    pub fn effective_url(&self) -> String {
        let trimmed = self.url.trim();
        if trimmed.is_empty() || self.params.is_empty() {
            return trimmed.to_owned();
        }
        let current = extract_query_params(trimmed);
        let enabled: Vec<(&str, &str)> = self
            .params
            .iter()
            .filter(|r| r.enabled && !r.key.trim().is_empty())
            .map(|r| (r.key.trim(), r.value.as_str()))
            .collect();
        let current_pairs: Vec<(&str, &str)> = current
            .iter()
            .map(|r| (r.key.as_str(), r.value.as_str()))
            .collect();
        if enabled == current_pairs {
            trimmed.to_owned()
        } else {
            apply_query_params(trimmed, &self.params)
        }
    }

    pub fn has_content_type_header(&self) -> bool {
        self.headers.iter().any(|h| {
            h.enabled
                && !h.key.trim().is_empty()
                && h.key.trim().eq_ignore_ascii_case("content-type")
        })
    }

    pub fn encoded_form_body(&self) -> String {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for row in &self.form_fields {
            if row.enabled && !row.key.trim().is_empty() {
                ser.append_pair(row.key.trim(), &row.value);
            }
        }
        ser.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlParseResult {
    pub request: CurlRequest,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseLanguage {
    Json,
    Html,
    Yaml,
    Plain,
}

impl ResponseLanguage {
    pub fn editor_language(self) -> Option<&'static str> {
        match self {
            Self::Json => Some("json"),
            Self::Html => Some("html"),
            Self::Yaml => Some("yaml"),
            Self::Plain => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseBody {
    Text {
        raw: String,
        pretty_json: Option<String>,
        language: ResponseLanguage,
    },
    Binary {
        content_type: Option<String>,
        preview_hex: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlResponse {
    pub status: u16,
    pub reason: String,
    pub version: String,
    pub final_url: String,
    pub elapsed_ms: u64,
    pub size_bytes: usize,
    pub truncated: bool,
    pub headers: Vec<(String, String)>,
    pub body: ResponseBody,
}

pub struct CurlProvider(PluginManifest);

impl Default for CurlProvider {
    fn default() -> Self {
        Self(PluginManifest::builtin(
            "builtin.curl",
            "send",
            suntools_plugin::builtin::features("builtin.curl"),
        ))
    }
}

impl ToolProvider for CurlProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }

    fn query(&self, query: &SearchQuery<'_>) -> Vec<SearchItem> {
        let input = query.text;
        if input.len() > 16 * 1024 || !is_curl_command(input) {
            return Vec::new();
        }
        let Ok(parsed) = parse_curl_command(input) else {
            return Vec::new();
        };
        let preview = redact_target_preview(&parsed.request.url);
        vec![SearchItem {
            // Fixed ID: never store user URLs, tokens, or command lines in usage history.
            id: "feat:builtin.curl:curl.request".into(),
            plugin_id: self.0.id.clone(),
            feature_code: "curl.request".into(),
            kind: ItemKind::SmartTool,
            title: format!("预填 {} 请求", parsed.request.method.as_str()),
            subtitle: Some(format!("{preview} · 仅预填，不自动发送")),
            icon: Some(self.0.icon.clone()),
            icon_path: None,
            score: 2560.0,
            payload: serde_json::json!({ "input": input }),
        }]
    }
}

/// Fast prefix check for `curl ...` / `$ curl ...` / `curl.exe ...` snippets.
pub fn is_curl_command(raw: &str) -> bool {
    let s = strip_shell_prompt(raw.trim());
    crate::command_argument(s, &["curl.exe", "curl"]).is_some_and(|rest| !rest.trim().is_empty())
}

fn strip_shell_prompt(trimmed: &str) -> &str {
    if let Some(rest) = trimmed.strip_prefix('$')
        && rest.starts_with(char::is_whitespace)
    {
        return rest.trim_start();
    }
    trimmed
}

/// Validates and normalizes a user-supplied URL, prepending `http://` when the scheme is omitted
/// for common host forms (e.g. `localhost:8080/api`, `127.0.0.1:3000`, `api.example.com/v1`).
pub fn normalize_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入请求地址".into());
    }
    if trimmed.contains(|c: char| c.is_control() || c.is_whitespace()) {
        return Err("请求地址包含空白或非法控制字符".into());
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else if let Some((scheme, _)) = trimmed.split_once(':')
        && !scheme.is_empty()
        && !trimmed.starts_with('[')
        && !scheme.eq_ignore_ascii_case("localhost")
        && !scheme.contains('.')
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || matches!(b, b'+' | b'-' | b'.'))
        && trimmed[scheme.len() + 1..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_ascii_digit())
    {
        return Err("仅支持 http:// 或 https:// 协议".into());
    } else {
        format!("http://{trimmed}")
    };

    let parsed =
        url::Url::parse(&candidate).map_err(|_| "请求地址格式无效，请检查 URL".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("仅支持 http:// 或 https:// 协议".into());
    }
    if parsed.port() == Some(0) {
        return Err("端口号不能为 0".into());
    }
    match parsed.host() {
        Some(url::Host::Ipv4(_) | url::Host::Ipv6(_)) => Ok(parsed),
        Some(url::Host::Domain(host)) if !host.is_empty() => Ok(parsed),
        _ => Err("请求地址缺少有效主机名".into()),
    }
}

/// Extracts query parameters from a raw URL string without mutating the path or scheme.
pub fn extract_query_params(raw_url: &str) -> Vec<KeyValueRow> {
    let without_frag = raw_url.split_once('#').map_or(raw_url, |(b, _)| b);
    let Some((_, query)) = without_frag.split_once('?') else {
        return Vec::new();
    };
    if query.is_empty() {
        return Vec::new();
    }
    url::form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| KeyValueRow::new(k.into_owned(), v.into_owned()))
        .collect()
}

/// Rebuilds the `?query` section of `raw_url` from enabled rows in `params`, keeping the base
/// URL and optional `#fragment` intact.
pub fn apply_query_params(raw_url: &str, params: &[KeyValueRow]) -> String {
    let (without_frag, frag) = match raw_url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (raw_url, None),
    };
    let base = without_frag
        .split_once('?')
        .map_or(without_frag, |(b, _)| b);
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    let mut count = 0usize;
    for row in params {
        if row.enabled && !row.key.trim().is_empty() {
            ser.append_pair(row.key.trim(), &row.value);
            count += 1;
        }
    }
    let query = ser.finish();
    let mut out = String::with_capacity(base.len() + query.len() + 16);
    out.push_str(base);
    if count > 0 {
        out.push('?');
        out.push_str(&query);
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Returns a redacted `origin + path` preview (omitting credentials, query values, and fragments)
/// safe to display in launcher search subtitles and clipboard banners.
pub fn redact_target_preview(raw_url: &str) -> String {
    let preview = match normalize_url(raw_url) {
        Ok(parsed) => {
            let origin = parsed.origin().unicode_serialization();
            let path = parsed.path();
            if path.is_empty() || path == "/" {
                origin
            } else {
                format!("{origin}{path}")
            }
        }
        Err(_) => raw_url
            .trim()
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    };
    truncate_chars(&preview, 54)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Parses either a `curl ...` command or a standalone HTTP(S) URL into a `CurlParseResult`.
pub fn parse_curl_or_url(raw: &str) -> Result<CurlParseResult, String> {
    let trimmed = raw.trim();
    if is_curl_command(trimmed) {
        parse_curl_command(trimmed)
    } else {
        let _ = normalize_url(trimmed)?;
        let params = extract_query_params(trimmed);
        Ok(CurlParseResult {
            request: CurlRequest {
                method: HttpMethod::Get,
                url: trimmed.to_owned(),
                params,
                ..Default::default()
            },
            warnings: Vec::new(),
        })
    }
}

/// Parses a POSIX bash or Windows CMD `curl` command into a structured [`CurlRequest`].
pub fn parse_curl_command(raw: &str) -> Result<CurlParseResult, String> {
    let trimmed = strip_shell_prompt(raw.trim());
    if trimmed.is_empty() {
        return Err("cURL 命令不能为空".into());
    }
    let tokens = tokenize_curl(trimmed)?;
    if tokens.is_empty() {
        return Err("未能解析出有效的 cURL 命令".into());
    }
    if !tokens[0].eq_ignore_ascii_case("curl") && !tokens[0].eq_ignore_ascii_case("curl.exe") {
        return Err("命令必须以 curl 开头".into());
    }

    let mut method: Option<HttpMethod> = None;
    let mut force_get = false;
    let mut url: Option<String> = None;
    let mut headers: Vec<KeyValueRow> = Vec::new();
    let mut data_parts: Vec<(String, bool)> = Vec::new(); // (content, is_urlencode)
    let mut json_flag = false;
    let mut warnings: Vec<String> = Vec::new();
    let mut push_warn = |msg: String| {
        if !warnings.contains(&msg) {
            warnings.push(msg);
        }
    };

    let mut i = 1usize;
    let mut end_of_flags = false;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        i += 1;

        if end_of_flags {
            if url.is_none() {
                url = Some(tok.to_owned());
            }
            continue;
        }
        if tok == "--" {
            end_of_flags = true;
            continue;
        }

        // Handle `--flag=value` forms.
        if let Some(rest) = tok.strip_prefix("--") {
            let (flag, inline_val) = match rest.split_once('=') {
                Some((f, v)) => (f, Some(v)),
                None => (rest, None),
            };
            let take_val = |inline: Option<&str>,
                            idx: &mut usize,
                            tokens: &[String]|
             -> Result<String, String> {
                if let Some(v) = inline {
                    return Ok(v.to_owned());
                }
                if *idx < tokens.len() {
                    let v = tokens[*idx].clone();
                    *idx += 1;
                    Ok(v)
                } else {
                    Err(format!("参数 --{flag} 缺少对应的值"))
                }
            };

            match flag {
                "request" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    method = Some(
                        HttpMethod::parse(&v)
                            .ok_or_else(|| format!("暂不支持的 HTTP 方法：{v}"))?,
                    );
                }
                "url" => {
                    url = Some(take_val(inline_val, &mut i, &tokens)?);
                }
                "header" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    if let Some(row) = parse_header_line(&v) {
                        headers.push(row);
                    }
                }
                "user-agent" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    upsert_header(&mut headers, "User-Agent", v);
                }
                "referer" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    upsert_header(&mut headers, "Referer", v);
                }
                "cookie" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    if v.contains('=') {
                        upsert_header(&mut headers, "Cookie", v);
                    } else {
                        push_warn("不支持从文件读取 Cookie（已忽略 --cookie）".into());
                    }
                }
                "user" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    let encoded = base64::engine::general_purpose::STANDARD.encode(v.as_bytes());
                    upsert_header(&mut headers, "Authorization", format!("Basic {encoded}"));
                }
                "data" | "data-ascii" | "data-binary" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    if v.starts_with('@') {
                        push_warn("出于安全考虑，不支持读取本地文件（已忽略 @文件 参数）".into());
                    } else {
                        data_parts.push((v, false));
                    }
                }
                "data-raw" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    data_parts.push((v, false));
                }
                "data-urlencode" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    if v.starts_with('@') || v.contains("=@") {
                        push_warn("出于安全考虑，不支持读取本地文件（已忽略 @文件 参数）".into());
                    } else {
                        data_parts.push((v, true));
                    }
                }
                "json" => {
                    let v = take_val(inline_val, &mut i, &tokens)?;
                    if v.starts_with('@') {
                        push_warn("出于安全考虑，不支持读取本地文件（已忽略 @文件 参数）".into());
                    } else {
                        json_flag = true;
                        data_parts.push((v, false));
                    }
                }
                "head" => {
                    method = Some(HttpMethod::Head);
                }
                "get" => {
                    force_get = true;
                }
                "insecure" => {
                    push_warn("极简模式始终校验 HTTPS 证书（已忽略 --insecure）".into());
                }
                "form" | "form-string" => {
                    let _ = take_val(inline_val, &mut i, &tokens)?;
                    push_warn("暂不支持 multipart 表单上传（已忽略 --form）".into());
                }
                // Known harmless no-arg flags frequently emitted by DevTools / docs.
                "silent" | "show-error" | "verbose" | "include" | "location" | "compressed"
                | "http1.1" | "http2" | "http3" | "globoff" | "fail" | "no-buffer" | "raw"
                | "ipv4" | "ipv6" => {}
                // Known value-taking flags safely ignored in minimal mode.
                "output" | "max-time" | "connect-timeout" | "proxy" | "write-out"
                | "cookie-jar" | "cacert" | "cert" | "key" | "resolve" | "retry" | "interface" => {
                    let _ = take_val(inline_val, &mut i, &tokens)?;
                    push_warn(format!("极简模式已忽略参数 --{flag}"));
                }
                other => {
                    if inline_val.is_none() {
                        push_warn(format!("已忽略未识别的参数 --{other}"));
                    }
                }
            }
            continue;
        }

        // Handle short flags `-X`, `-H`, `-d`, `-sSL`, `-XPOST`, etc.
        if let Some(short) = tok.strip_prefix('-')
            && !short.is_empty()
        {
            let mut chars = short.chars();
            while let Some(ch) = chars.next() {
                let rest: &str = chars.as_str();
                let mut take_short_val = |flag_ch: char| -> Result<String, String> {
                    if !rest.is_empty() {
                        Ok(rest.to_owned())
                    } else if i < tokens.len() {
                        let v = tokens[i].clone();
                        i += 1;
                        Ok(v)
                    } else {
                        Err(format!("参数 -{flag_ch} 缺少对应的值"))
                    }
                };

                match ch {
                    'X' => {
                        let v = take_short_val(ch)?;
                        method = Some(
                            HttpMethod::parse(&v)
                                .ok_or_else(|| format!("暂不支持的 HTTP 方法：{v}"))?,
                        );
                        break;
                    }
                    'H' => {
                        let v = take_short_val(ch)?;
                        if let Some(row) = parse_header_line(&v) {
                            headers.push(row);
                        }
                        break;
                    }
                    'A' => {
                        let v = take_short_val(ch)?;
                        upsert_header(&mut headers, "User-Agent", v);
                        break;
                    }
                    'e' => {
                        let v = take_short_val(ch)?;
                        upsert_header(&mut headers, "Referer", v);
                        break;
                    }
                    'b' => {
                        let v = take_short_val(ch)?;
                        if v.contains('=') {
                            upsert_header(&mut headers, "Cookie", v);
                        } else {
                            push_warn("不支持从文件读取 Cookie（已忽略 -b）".into());
                        }
                        break;
                    }
                    'u' => {
                        let v = take_short_val(ch)?;
                        let encoded =
                            base64::engine::general_purpose::STANDARD.encode(v.as_bytes());
                        upsert_header(&mut headers, "Authorization", format!("Basic {encoded}"));
                        break;
                    }
                    'd' => {
                        let v = take_short_val(ch)?;
                        if v.starts_with('@') {
                            push_warn(
                                "出于安全考虑，不支持读取本地文件（已忽略 @文件 参数）".into(),
                            );
                        } else {
                            data_parts.push((v, false));
                        }
                        break;
                    }
                    'F' => {
                        let _ = take_short_val(ch)?;
                        push_warn("暂不支持 multipart 表单上传（已忽略 -F）".into());
                        break;
                    }
                    'I' => {
                        method = Some(HttpMethod::Head);
                    }
                    'G' => {
                        force_get = true;
                    }
                    'k' => {
                        push_warn("极简模式始终校验 HTTPS 证书（已忽略 -k）".into());
                    }
                    // Harmless short boolean flags.
                    's' | 'S' | 'v' | 'i' | 'L' | 'g' | 'f' | 'N' | '4' | '6' => {}
                    // Ignored value-taking short flags.
                    'o' | 'm' | 'x' | 'w' | 'c' | 'D' | 'T' => {
                        let _ = take_short_val(ch)?;
                        push_warn(format!("极简模式已忽略参数 -{ch}"));
                        break;
                    }
                    other => {
                        push_warn(format!("已忽略未识别的参数 -{other}"));
                    }
                }
            }
            continue;
        }

        // Positional argument: first non-flag token is the URL.
        if url.is_none() {
            url = Some(tok.to_owned());
        }
    }

    let mut raw_url = url.ok_or_else(|| "未在 cURL 命令中找到请求地址".to_owned())?;
    let _ = normalize_url(&raw_url)?;

    if json_flag {
        if !headers
            .iter()
            .any(|h| h.key.eq_ignore_ascii_case("content-type"))
        {
            headers.push(KeyValueRow::new("Content-Type", "application/json"));
        }
        if !headers.iter().any(|h| h.key.eq_ignore_ascii_case("accept")) {
            headers.push(KeyValueRow::new("Accept", "application/json"));
        }
    }

    let mut params = extract_query_params(&raw_url);
    let mut body_mode = BodyMode::None;
    let mut body = String::new();
    let mut form_fields = Vec::new();

    if force_get {
        for (part, is_urlencode) in data_parts {
            append_data_to_kv(&mut params, &part, is_urlencode);
        }
        raw_url = apply_query_params(&raw_url, &params);
        method = Some(HttpMethod::Get);
    } else if !data_parts.is_empty() {
        let content_type = headers
            .iter()
            .rev()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase());
        let any_urlencode = data_parts.iter().any(|(_, u)| *u);
        let joined = if any_urlencode {
            let mut fields = Vec::new();
            for (part, is_urlencode) in &data_parts {
                append_data_to_kv(&mut fields, part, *is_urlencode);
            }
            form_fields = fields;
            String::new()
        } else {
            data_parts
                .iter()
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join("&")
        };

        let is_form_ct = content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("application/x-www-form-urlencoded"));
        let is_json_ct = json_flag
            || content_type
                .as_deref()
                .is_some_and(|ct| ct.contains("json"));

        if any_urlencode || is_form_ct {
            body_mode = BodyMode::FormUrlEncoded;
            if form_fields.is_empty() && !joined.is_empty() {
                append_data_to_kv(&mut form_fields, &joined, false);
            }
        } else if is_json_ct || looks_like_json_payload(&joined) {
            body_mode = BodyMode::Json;
            body = auto_format(&joined).ok().flatten().unwrap_or(joined);
        } else {
            body_mode = BodyMode::Text;
            body = joined;
        }
    }

    let final_method = method.unwrap_or_else(|| {
        if body_mode != BodyMode::None {
            HttpMethod::Post
        } else {
            HttpMethod::Get
        }
    });

    Ok(CurlParseResult {
        request: CurlRequest {
            method: final_method,
            url: raw_url,
            params,
            headers,
            body_mode,
            body,
            form_fields,
        },
        warnings,
    })
}

fn looks_like_json_payload(s: &str) -> bool {
    let trimmed = s.trim();
    matches!(trimmed.as_bytes(), [b'{', .., b'}'] | [b'[', .., b']'])
        && trimmed.len() <= MAX_AUTO_JSON_BYTES
        && suntools_plugin::json::validate_json(trimmed).is_ok()
}

fn append_data_to_kv(target: &mut Vec<KeyValueRow>, raw: &str, is_urlencode: bool) {
    if is_urlencode {
        if let Some((k, v)) = raw.split_once('=') {
            target.push(KeyValueRow::new(k, v));
        } else if !raw.is_empty() {
            target.push(KeyValueRow::new(raw, ""));
        }
    } else {
        for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
            target.push(KeyValueRow::new(k.into_owned(), v.into_owned()));
        }
    }
}

fn parse_header_line(raw: &str) -> Option<KeyValueRow> {
    let (key, val) = raw.split_once(':')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some(KeyValueRow::new(key, val.trim()))
}

fn upsert_header(headers: &mut Vec<KeyValueRow>, name: &str, value: String) {
    if let Some(existing) = headers
        .iter_mut()
        .find(|h| h.key.eq_ignore_ascii_case(name))
    {
        existing.enabled = true;
        existing.value = value;
    } else {
        headers.push(KeyValueRow::new(name, value));
    }
}

/// Tokenizes a POSIX bash or Windows CMD cURL command string.
fn tokenize_curl(input: &str) -> Result<Vec<String>, String> {
    let normalized = if looks_like_windows_cmd_curl(input) {
        unescape_windows_cmd(input)
    } else {
        input.to_owned()
    };

    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = normalized.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            // Line continuation in POSIX shells: backslash followed by LF or CRLF.
            '\\' if matches!(chars.peek(), Some('\n' | '\r')) => {
                if chars.peek() == Some(&'\r') {
                    chars.next();
                }
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            // ANSI-C quoting: $'...' (frequently generated by Chrome DevTools).
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                in_token = true;
                parse_ansi_c_single_quoted(&mut chars, &mut current)?;
            }
            '\'' => {
                in_token = true;
                let mut closed = false;
                for c in chars.by_ref() {
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(c);
                }
                if !closed {
                    return Err("cURL 命令存在未闭合的单引号".into());
                }
            }
            '"' => {
                in_token = true;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '"' {
                        closed = true;
                        break;
                    }
                    if c == '\\' {
                        match chars.peek().copied() {
                            Some('\r') => {
                                chars.next();
                                if chars.peek() == Some(&'\n') {
                                    chars.next();
                                }
                            }
                            Some('\n') => {
                                chars.next();
                            }
                            Some(esc @ ('"' | '\\' | '$' | '`')) => {
                                chars.next();
                                current.push(esc);
                            }
                            Some(_) => {
                                current.push('\\');
                            }
                            None => {}
                        }
                    } else {
                        current.push(c);
                    }
                }
                if !closed {
                    return Err("cURL 命令存在未闭合的双引号".into());
                }
            }
            '\\' => {
                in_token = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            other => {
                in_token = true;
                current.push(other);
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn parse_ansi_c_single_quoted(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<(), String> {
    while let Some(c) = chars.next() {
        if c == '\'' {
            return Ok(());
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(esc) = chars.next() else {
            return Err("cURL 命令存在未闭合的 $'...' 引号".into());
        };
        match esc {
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '\'' => out.push('\''),
            '"' => out.push('"'),
            'x' => {
                let mut hex = String::new();
                for _ in 0..2 {
                    if let Some(&h) = chars.peek()
                        && h.is_ascii_hexdigit()
                    {
                        hex.push(h);
                        chars.next();
                    }
                }
                if let Ok(byte) = u8::from_str_radix(&hex, 16) {
                    out.push(byte as char);
                }
            }
            'u' => {
                let mut hex = String::new();
                for _ in 0..4 {
                    if let Some(&h) = chars.peek()
                        && h.is_ascii_hexdigit()
                    {
                        hex.push(h);
                        chars.next();
                    }
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    out.push(ch);
                }
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Err("cURL 命令存在未闭合的 $'...' 引号".into())
}

fn looks_like_windows_cmd_curl(input: &str) -> bool {
    input.contains("^\n") || input.contains("^\r\n") || input.contains("^\"")
}

fn unescape_windows_cmd(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^' {
            match chars.peek().copied() {
                Some('\r') => {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    out.push(' ');
                }
                Some('\n') => {
                    chars.next();
                    out.push(' ');
                }
                Some(next) => {
                    chars.next();
                    out.push(next);
                }
                None => out.push('^'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Generates a POSIX single-quoted `curl` command from the current request configuration.
pub fn to_curl_command(req: &CurlRequest) -> String {
    let url = req.effective_url();
    let mut parts: Vec<String> = Vec::new();
    let mut head = String::from("curl");

    let has_body = match req.body_mode {
        BodyMode::None => false,
        BodyMode::Json | BodyMode::Text => !req.body.is_empty(),
        BodyMode::FormUrlEncoded => req
            .form_fields
            .iter()
            .any(|r| r.enabled && !r.key.trim().is_empty()),
    };

    if req.method == HttpMethod::Head {
        head.push_str(" -I");
    } else if req.method != HttpMethod::Get || has_body {
        head.push_str(" -X ");
        head.push_str(req.method.as_str());
    }
    if !url.is_empty() {
        head.push(' ');
        head.push_str(&shell_single_quote(&url));
    }
    parts.push(head);

    for h in &req.headers {
        if h.enabled && !h.key.trim().is_empty() {
            let line = format!("{}: {}", h.key.trim(), h.value.trim());
            parts.push(format!("-H {}", shell_single_quote(&line)));
        }
    }

    if has_body && !req.has_content_type_header() {
        match req.body_mode {
            BodyMode::Json => {
                parts.push("-H 'Content-Type: application/json'".into());
            }
            BodyMode::FormUrlEncoded => {
                parts.push("-H 'Content-Type: application/x-www-form-urlencoded'".into());
            }
            BodyMode::Text | BodyMode::None => {}
        }
    }

    match req.body_mode {
        BodyMode::None => {}
        BodyMode::Json | BodyMode::Text if !req.body.is_empty() => {
            parts.push(format!("--data-raw {}", shell_single_quote(&req.body)));
        }
        BodyMode::FormUrlEncoded => {
            for row in &req.form_fields {
                if row.enabled && !row.key.trim().is_empty() {
                    let pair = format!("{}={}", row.key.trim(), row.value);
                    parts.push(format!("--data-urlencode {}", shell_single_quote(&pair)));
                }
            }
        }
        BodyMode::Json | BodyMode::Text => {}
    }

    if parts.len() == 1 {
        parts.remove(0)
    } else {
        parts.join(" \\\n  ")
    }
}

fn shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn http_client() -> Result<&'static Client, String> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .user_agent(concat!("SunTools/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(MAX_REDIRECTS))
        .build()
        .map_err(|err| format!("无法初始化 HTTP 客户端：{err}"))?;
    Ok(CLIENT.get_or_init(|| client))
}

/// Blocking HTTP execution. Always run on a background worker thread, never on the UI thread.
pub fn execute_request(req: &CurlRequest, cancel: &AtomicBool) -> Result<CurlResponse, String> {
    execute_request_with_limit(req, cancel, MAX_RESPONSE_BYTES)
}

fn execute_request_with_limit(
    req: &CurlRequest,
    cancel: &AtomicBool,
    max_response_bytes: usize,
) -> Result<CurlResponse, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("请求已取消".into());
    }
    let effective = req.effective_url();
    let parsed_url = normalize_url(&effective)?;
    let client = http_client()?;

    let mut builder = client.request(req.method.to_reqwest(), parsed_url);

    for row in &req.headers {
        if !row.enabled || row.key.trim().is_empty() {
            continue;
        }
        let name = HeaderName::from_bytes(row.key.trim().as_bytes())
            .map_err(|_| format!("请求头名称无效：{}", row.key.trim()))?;
        let value = HeaderValue::from_str(row.value.trim())
            .map_err(|_| format!("请求头 {} 的值包含非法字符", row.key.trim()))?;
        builder = builder.header(name, value);
    }

    if req.method != HttpMethod::Head {
        match req.body_mode {
            BodyMode::None => {}
            BodyMode::Json => {
                if !req.body.is_empty() {
                    if !req.has_content_type_header() {
                        builder = builder.header(reqwest::header::CONTENT_TYPE, "application/json");
                    }
                    builder = builder.body(req.body.clone());
                }
            }
            BodyMode::Text => {
                if !req.body.is_empty() {
                    if !req.has_content_type_header() {
                        builder = builder
                            .header(reqwest::header::CONTENT_TYPE, "text/plain; charset=utf-8");
                    }
                    builder = builder.body(req.body.clone());
                }
            }
            BodyMode::FormUrlEncoded => {
                let encoded = req.encoded_form_body();
                if !encoded.is_empty() {
                    if !req.has_content_type_header() {
                        builder = builder.header(
                            reqwest::header::CONTENT_TYPE,
                            "application/x-www-form-urlencoded",
                        );
                    }
                    builder = builder.body(encoded);
                }
            }
        }
    }

    let started = Instant::now();
    let mut response = builder.send().map_err(describe_reqwest_error)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("请求已取消".into());
    }

    let status = response.status();
    let version = format_http_version(response.version());
    let final_url = response.url().to_string();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_owned(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut raw_bytes = Vec::new();
    let mut truncated = false;
    let mut buf = [0u8; 8192];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("请求已取消".into());
        }
        let n = response
            .read(&mut buf)
            .map_err(|err| format!("读取响应内容失败：{err}"))?;
        if n == 0 {
            break;
        }
        let remaining = max_response_bytes.saturating_sub(raw_bytes.len());
        if n > remaining {
            raw_bytes.extend_from_slice(&buf[..remaining]);
            truncated = true;
            break;
        }
        raw_bytes.extend_from_slice(&buf[..n]);
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let size_bytes = raw_bytes.len();

    let body = decode_response_body(raw_bytes, content_type, truncated);
    Ok(CurlResponse {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_owned(),
        version,
        final_url,
        elapsed_ms,
        size_bytes,
        truncated,
        headers,
        body,
    })
}

fn decode_response_body(
    bytes: Vec<u8>,
    content_type: Option<String>,
    truncated: bool,
) -> ResponseBody {
    let ct_lower = content_type.as_deref().unwrap_or("").to_ascii_lowercase();
    let looks_binary_ct = ct_lower.starts_with("image/")
        || ct_lower.starts_with("audio/")
        || ct_lower.starts_with("video/")
        || ct_lower.contains("octet-stream")
        || ct_lower.contains("pdf")
        || ct_lower.contains("zip");

    if looks_binary_ct {
        return ResponseBody::Binary {
            content_type,
            preview_hex: format_hex_dump(&bytes[..bytes.len().min(BINARY_PREVIEW_BYTES)]),
        };
    }

    match String::from_utf8(bytes) {
        Ok(raw) => {
            let is_json_ct = ct_lower.contains("json");
            let pretty_json = if !truncated
                && raw.len() <= MAX_AUTO_JSON_BYTES
                && (is_json_ct || looks_like_json_payload(&raw))
            {
                auto_format(&raw).ok().flatten()
            } else {
                None
            };
            let language = if is_json_ct || pretty_json.is_some() {
                ResponseLanguage::Json
            } else if ct_lower.contains("html")
                || ct_lower.contains("xml")
                || ct_lower.contains("svg")
            {
                ResponseLanguage::Html
            } else if ct_lower.contains("yaml") || ct_lower.contains("yml") {
                ResponseLanguage::Yaml
            } else {
                ResponseLanguage::Plain
            };
            ResponseBody::Text {
                raw,
                pretty_json,
                language,
            }
        }
        Err(err) => {
            let bytes = err.into_bytes();
            ResponseBody::Binary {
                content_type,
                preview_hex: format_hex_dump(&bytes[..bytes.len().min(BINARY_PREVIEW_BYTES)]),
            }
        }
    }
}

fn format_hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        if row > 0 {
            out.push('\n');
        }
        use std::fmt::Write as _;
        let _ = write!(out, "{:04x}  ", row * 16);
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                let _ = write!(out, "{b:02x} ");
            } else {
                out.push_str("   ");
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &b in chunk {
            let ch = if (0x20..=0x7e).contains(&b) {
                b as char
            } else {
                '.'
            };
            out.push(ch);
        }
    }
    out
}

fn format_http_version(v: Version) -> String {
    match v {
        Version::HTTP_09 => "HTTP/0.9".into(),
        Version::HTTP_10 => "HTTP/1.0".into(),
        Version::HTTP_11 => "HTTP/1.1".into(),
        Version::HTTP_2 => "HTTP/2".into(),
        Version::HTTP_3 => "HTTP/3".into(),
        _ => "HTTP".into(),
    }
}

fn describe_reqwest_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        return "请求超时，请检查服务响应速度或网络连接".into();
    }
    if err.is_redirect() {
        return "重定向次数过多，已中止请求".into();
    }
    if err.is_connect() {
        return format!("无法连接到目标服务器：{}", root_error_message(&err));
    }
    format!("请求失败：{}", root_error_message(&err))
}

fn root_error_message(err: &dyn std::error::Error) -> String {
    let mut cur: &dyn std::error::Error = err;
    while let Some(src) = cur.source() {
        cur = src;
    }
    cur.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn parses_bash_devtools_curl_with_headers_ansi_c_body_and_ignored_flags() {
        let cmd = r#"$ curl 'https://api.example.com/v1/users?page=2&tag=dev' \
  -H 'Accept: application/json' \
  -H 'Authorization: Bearer tok_123' \
  -u 'alice:secret' \
  --data-raw $'{\n  "name":"Alice",\n  "bio":"line1\\nline2"\n}' \
  --compressed -sSL"#;
        let parsed = parse_curl_command(cmd).unwrap();
        let req = parsed.request;
        assert_eq!(req.method, HttpMethod::Post);
        assert_eq!(req.url, "https://api.example.com/v1/users?page=2&tag=dev");
        assert_eq!(req.params.len(), 2);
        assert_eq!(req.params[0], KeyValueRow::new("page", "2"));
        assert_eq!(req.params[1], KeyValueRow::new("tag", "dev"));
        assert!(
            req.headers
                .iter()
                .any(|h| h.key == "Accept" && h.value == "application/json")
        );
        // `-u` updates Authorization header to Basic auth.
        let auth = req
            .headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("authorization"))
            .unwrap();
        assert_eq!(auth.value, "Basic YWxpY2U6c2VjcmV0");
        assert_eq!(req.body_mode, BodyMode::Json);
        assert!(req.body.contains("\"name\": \"Alice\""));
        assert!(req.body.contains("line1\\nline2"));
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn parses_windows_cmd_devtools_curl() {
        let cmd = "curl ^\"https://api.example.com/items?a=1^&b=2^\" ^\r\n  -X PUT ^\r\n  -H ^\"content-type: application/json^\" ^\r\n  --data-raw ^\"^{^\\\"count^\\\":42^}^\"";
        let parsed = parse_curl_command(cmd).unwrap();
        assert_eq!(parsed.request.method, HttpMethod::Put);
        assert_eq!(parsed.request.url, "https://api.example.com/items?a=1&b=2");
        assert_eq!(parsed.request.body_mode, BodyMode::Json);
        assert!(parsed.request.body.contains("\"count\": 42"));
    }

    #[test]
    fn handles_get_data_json_head_and_refuses_local_file_reads() {
        let g = parse_curl_command(
            "curl -G 'https://api.example.com/search' --data-urlencode 'q=rust gpui' -d 'limit=10'",
        )
        .unwrap();
        assert_eq!(g.request.method, HttpMethod::Get);
        assert_eq!(g.request.body_mode, BodyMode::None);
        assert_eq!(g.request.params.len(), 2);
        assert_eq!(g.request.params[0], KeyValueRow::new("q", "rust gpui"));
        assert!(g.request.url.contains("q=rust+gpui"));

        let j = parse_curl_command(r#"curl --json '{"ok":true}' https://api.example.com/hook"#)
            .unwrap();
        assert_eq!(j.request.method, HttpMethod::Post);
        assert_eq!(j.request.body_mode, BodyMode::Json);
        assert!(j.request.has_content_type_header());

        let head = parse_curl_command("curl -I https://example.com").unwrap();
        assert_eq!(head.request.method, HttpMethod::Head);

        // Local file reference via `-d @...` or `-F` must never read disk and must warn.
        let unsafe_cmd =
            parse_curl_command("curl -X POST https://example.com -d @/etc/passwd -F a=@b -k")
                .unwrap();
        assert!(unsafe_cmd.request.body.is_empty());
        assert!(unsafe_cmd.warnings.len() >= 3);
    }

    #[test]
    fn round_trips_export_and_parse_with_single_quotes() {
        let req = CurlRequest {
            method: HttpMethod::Post,
            url: "https://api.example.com/v1/echo?x=1".into(),
            params: vec![KeyValueRow::new("x", "1")],
            headers: vec![
                KeyValueRow::new("X-Note", "it's ok"),
                KeyValueRow {
                    enabled: false,
                    key: "X-Disabled".into(),
                    value: "skip".into(),
                },
            ],
            body_mode: BodyMode::Json,
            body: "{\"msg\":\"hello 'world'\"}".into(),
            form_fields: Vec::new(),
        };
        let exported = to_curl_command(&req);
        assert!(!exported.contains("X-Disabled"));
        assert!(exported.contains("Content-Type: application/json"));
        let reparsed = parse_curl_command(&exported).unwrap().request;
        assert_eq!(reparsed.method, HttpMethod::Post);
        assert_eq!(reparsed.url, "https://api.example.com/v1/echo?x=1");
        assert!(
            reparsed
                .headers
                .iter()
                .any(|h| h.key == "X-Note" && h.value == "it's ok")
        );
        assert_eq!(reparsed.body_mode, BodyMode::Json);
        assert!(reparsed.body.contains("hello 'world'"));
    }

    #[test]
    fn url_validation_and_redaction_protect_secrets() {
        assert!(normalize_url("localhost:8080/health").is_ok());
        assert!(normalize_url("127.0.0.1:3000/api").is_ok());
        assert!(normalize_url("file:///etc/passwd").is_err());
        assert!(normalize_url("ftp://example.com").is_err());
        assert!(normalize_url("https://example.com:0").is_err());
        assert!(normalize_url("   ").is_err());

        let preview =
            redact_target_preview("https://alice:pw@api.example.com/v1/login?token=supersecret#s");
        assert_eq!(preview, "https://api.example.com/v1/login");
        assert!(!preview.contains("supersecret"));
        assert!(!preview.contains("alice"));
    }

    #[test]
    fn provider_matches_curl_commands_with_fixed_id_and_ignores_bare_urls() {
        let provider = CurlProvider::default();
        assert!(provider.query(&SearchQuery::new("curl")).is_empty());
        assert!(
            provider
                .query(&SearchQuery::new("https://example.com"))
                .is_empty()
        );

        let items = provider.query(&SearchQuery::new(
            "curl -X POST https://api.example.com/v1/pay?secret=123 -H 'Authorization: Bearer xyz'",
        ));
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "feat:builtin.curl:curl.request");
        assert_eq!(items[0].kind, ItemKind::SmartTool);
        assert_eq!(items[0].title, "预填 POST 请求");
        let sub = items[0].subtitle.as_deref().unwrap();
        assert!(!sub.contains("123"));
        assert!(!sub.contains("xyz"));
    }

    fn spawn_single_response_server(
        response: &'static [u8],
    ) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 4096];
            let n = stream.read(&mut req_buf).unwrap_or(0);
            let _ = stream.write_all(response);
            let _ = stream.flush();
            String::from_utf8_lossy(&req_buf[..n]).into_owned()
        });
        (format!("http://{addr}/test"), handle)
    }

    #[test]
    fn executes_local_http_post_json_truncation_binary_and_cancel() {
        // 1. POST JSON + custom header + JSON pretty-print.
        let (url, handle) = spawn_single_response_server(
            b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nX-Echo: ok\r\nContent-Length: 19\r\nConnection: close\r\n\r\n{\"ok\":true,\"id\":42}",
        );
        let req = CurlRequest {
            method: HttpMethod::Post,
            url,
            headers: vec![KeyValueRow::new("X-Client", "suntools-test")],
            body_mode: BodyMode::Json,
            body: r#"{"hello":"world"}"#.into(),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let res = execute_request(&req, &cancel).unwrap();
        let raw_req = handle.join().unwrap();
        assert!(raw_req.starts_with("POST /test HTTP/1.1"));
        assert!(
            raw_req
                .to_ascii_lowercase()
                .contains("x-client: suntools-test")
        );
        assert!(raw_req.contains(r#"{"hello":"world"}"#));
        assert_eq!(res.status, 201);
        assert!(!res.truncated);
        assert!(res.headers.iter().any(|(k, v)| k == "x-echo" && v == "ok"));
        match res.body {
            ResponseBody::Text {
                raw,
                pretty_json,
                language,
            } => {
                assert_eq!(raw, r#"{"ok":true,"id":42}"#);
                assert!(pretty_json.unwrap().contains("\"id\": 42"));
                assert_eq!(language, ResponseLanguage::Json);
            }
            other => panic!("expected json text response, got {other:?}"),
        }

        // 2. Response size truncation guard.
        let (url, handle) = spawn_single_response_server(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 20\r\nConnection: close\r\n\r\n0123456789abcdefghij",
        );
        let res = execute_request_with_limit(
            &CurlRequest {
                url,
                ..Default::default()
            },
            &cancel,
            8,
        )
        .unwrap();
        let _ = handle.join();
        assert!(res.truncated);
        assert_eq!(res.size_bytes, 8);

        // 3. Binary response falls back to hex preview.
        let (url, handle) = spawn_single_response_server(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\x89PNG",
        );
        let res = execute_request(
            &CurlRequest {
                url,
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let _ = handle.join();
        match res.body {
            ResponseBody::Binary { preview_hex, .. } => {
                assert!(preview_hex.contains("89 50 4e 47"))
            }
            other => panic!("expected binary response, got {other:?}"),
        }

        // 4. Pre-cancelled request aborts immediately without dialing.
        let cancelled = AtomicBool::new(true);
        let err = execute_request(
            &CurlRequest {
                url: "http://127.0.0.1:1".into(),
                ..Default::default()
            },
            &cancelled,
        )
        .unwrap_err();
        assert!(err.contains("取消"));
    }
}
