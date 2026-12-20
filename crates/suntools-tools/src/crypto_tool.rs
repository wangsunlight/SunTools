use aes::Aes128;
use aes_gcm::aead::{Aead, OsRng, rand_core::RngCore};
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit as AeadKeyInit, Nonce as GcmNonce};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use chrono::{DateTime, Local, Utc};
use cipher::block_padding::Pkcs7;
use cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use md5::{Digest, Md5};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use sm3::Sm3;
use sm4::Sm4;
use std::io::Read;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering, compiler_fence};
use suntools_plugin::{PluginManifest, ToolProvider};

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128CbcDec = cbc::Decryptor<Aes128>;
type Sm4CbcEnc = cbc::Encryptor<Sm4>;
type Sm4CbcDec = cbc::Decryptor<Sm4>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingKind {
    Base64,
    Url,
    Unicode,
    Html,
    Hex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherKind {
    Aes128Gcm,
    Aes256Gcm,
    Aes128Cbc,
    Sm4Cbc,
}

impl CipherKind {
    /// Returns true for authenticated encryption modes (AEAD) that detect tampering.
    pub fn is_aead(self) -> bool {
        matches!(self, Self::Aes128Gcm | Self::Aes256Gcm)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyEncoding {
    #[default]
    Hex,
    Utf8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryFormat {
    Base64,
    Hex,
}

#[derive(Debug, Clone)]
pub struct JwtDecoded {
    pub header_pretty: String,
    pub payload_pretty: String,
    pub signature: String,
    pub issued_at: Option<String>,
    pub not_before: Option<String>,
    pub expires_at: Option<String>,
    pub is_expired: Option<bool>,
    pub is_not_yet_valid: Option<bool>,
}

/// Best-effort volatile zeroization of sensitive byte buffers without extra crates.
pub fn wipe_bytes(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned, uniquely borrowed mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Overwrites a `String`'s UTF-8 backing buffer with zeros and clears it.
pub fn wipe_string(s: &mut String) {
    // SAFETY: `wipe_bytes` writes only `0x00` bytes (valid UTF-8), and `clear()` immediately resets length to 0.
    let bytes = unsafe { s.as_bytes_mut() };
    wipe_bytes(bytes);
    s.clear();
}

struct SecretBytes(Vec<u8>);

impl Deref for SecretBytes {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for SecretBytes {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

// --- Encoding / Decoding ---

pub fn encode_text(kind: EncodingKind, input: &str) -> String {
    match kind {
        EncodingKind::Base64 => STANDARD.encode(input.as_bytes()),
        EncodingKind::Url => urlencoding::encode(input).into_owned(),
        EncodingKind::Unicode => encode_unicode(input),
        EncodingKind::Html => html_escape::encode_text(input).into_owned(),
        EncodingKind::Hex => hex::encode(input.as_bytes()),
    }
}

pub fn decode_text(kind: EncodingKind, input: &str) -> Result<String> {
    match kind {
        EncodingKind::Base64 => {
            let clean: String = input.chars().filter(|c| !c.is_whitespace()).collect();
            let trimmed = clean.trim_end_matches('=');
            let bytes = STANDARD
                .decode(&clean)
                .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
                .or_else(|_| URL_SAFE_NO_PAD.decode(trimmed))
                .context("无效的 Base64 输入")?;
            Ok(String::from_utf8(bytes).context("解码结果不是合法 UTF-8 文本")?)
        }
        EncodingKind::Url => urlencoding::decode(input)
            .map(|c| c.into_owned())
            .context("无效的 URL 编码"),
        EncodingKind::Unicode => Ok(decode_unicode(input)),
        EncodingKind::Html => Ok(html_escape::decode_html_entities(input).into_owned()),
        EncodingKind::Hex => {
            let clean: String = input.chars().filter(|c| !c.is_whitespace()).collect();
            let bytes = hex::decode(clean).context("无效的 Hex 十六进制输入")?;
            Ok(String::from_utf8(bytes).context("解码结果不是合法 UTF-8 文本")?)
        }
    }
}

fn encode_unicode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 6);
    for unit in input.encode_utf16() {
        if unit < 0x80
            && unit != b'\\' as u16
            && ((unit as u8).is_ascii_graphic() || unit == b' ' as u16)
        {
            out.push(unit as u8 as char);
        } else {
            out.push_str(&format!("\\u{unit:04x}"));
        }
    }
    out
}

fn parse_u16_escape(bytes: &[u8], i: usize) -> Option<u16> {
    if i + 6 > bytes.len() || bytes[i] != b'\\' || bytes[i + 1] != b'u' {
        return None;
    }
    let hex_part = &bytes[i + 2..i + 6];
    if !hex_part.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let s = std::str::from_utf8(hex_part).ok()?;
    u16::from_str_radix(s, 16).ok()
}

fn decode_unicode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if let Some(u1) = parse_u16_escape(bytes, i) {
            if (0xD800..=0xDBFF).contains(&u1) {
                if let Some(u2) = parse_u16_escape(bytes, i + 6)
                    && (0xDC00..=0xDFFF).contains(&u2)
                {
                    let cp = 0x10000 + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                    if let Some(ch) = char::from_u32(cp) {
                        out.push(ch);
                        i += 12;
                        continue;
                    }
                }
                out.push_str(&input[i..i + 6]);
                i += 6;
                continue;
            } else if (0xDC00..=0xDFFF).contains(&u1) {
                out.push_str(&input[i..i + 6]);
                i += 6;
                continue;
            } else if let Some(ch) = char::from_u32(u1 as u32) {
                out.push(ch);
                i += 6;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Generates `len` cryptographically random bytes encoded as lowercase hex.
pub fn random_hex(len: usize) -> String {
    hex::encode(&*random_bytes(len))
}

fn random_bytes(len: usize) -> SecretBytes {
    let mut buf = SecretBytes(vec![0u8; len]);
    OsRng.fill_bytes(&mut buf.0);
    buf
}

/// Computes the 6 standard keyless digests in a single pass.
pub fn hash_all_bytes(data: &[u8]) -> Vec<(&'static str, String)> {
    vec![
        ("MD5", hex::encode(Md5::digest(data))),
        ("SHA-1", hex::encode(Sha1::digest(data))),
        ("SHA-256", hex::encode(Sha256::digest(data))),
        ("SHA-512", hex::encode(Sha512::digest(data))),
        ("SM3 (国密)", hex::encode(Sm3::digest(data))),
        ("CRC32", format!("{:08x}", crc32fast::hash(data))),
    ]
}

/// Computes the 6 standard keyless digests of a file in a single streaming read.
/// Returns `Ok(None)` when `cancel` is raised before completion.
pub fn hash_all_file(
    path: &Path,
    cancel: &AtomicBool,
) -> Result<Option<Vec<(&'static str, String)>>> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let mut file =
        std::fs::File::open(path).with_context(|| format!("无法打开文件 {}", path.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut md5 = Md5::new();
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut sm3 = Sm3::new();
    let mut crc = crc32fast::Hasher::new();
    let completed = stream_read(&mut file, &mut buf, cancel, |c| {
        md5.update(c);
        sha1.update(c);
        sha256.update(c);
        sha512.update(c);
        sm3.update(c);
        crc.update(c);
    })?;
    if !completed {
        return Ok(None);
    }
    Ok(Some(vec![
        ("MD5", hex::encode(md5.finalize())),
        ("SHA-1", hex::encode(sha1.finalize())),
        ("SHA-256", hex::encode(sha256.finalize())),
        ("SHA-512", hex::encode(sha512.finalize())),
        ("SM3 (国密)", hex::encode(sm3.finalize())),
        ("CRC32", format!("{:08x}", crc.finalize())),
    ]))
}

fn stream_read(
    file: &mut std::fs::File,
    buf: &mut [u8],
    cancel: &AtomicBool,
    mut f: impl FnMut(&[u8]),
) -> Result<bool> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        f(&buf[..n]);
    }
    Ok(true)
}

// --- Symmetric Encryption ---

pub fn cipher_key_len(kind: CipherKind) -> usize {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes128Cbc | CipherKind::Sm4Cbc => 16,
        CipherKind::Aes256Gcm => 32,
    }
}

fn cipher_iv_len(kind: CipherKind) -> usize {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes256Gcm => 12,
        CipherKind::Aes128Cbc | CipherKind::Sm4Cbc => 16,
    }
}

/// Validate the key without retaining decoded bytes.
pub fn validate_key(raw: &str, expected: usize, enc: KeyEncoding) -> Result<()> {
    parse_key(raw, expected, enc).map(|_| ())
}

fn parse_key(raw: &str, expected: usize, enc: KeyEncoding) -> Result<SecretBytes> {
    match enc {
        KeyEncoding::Hex => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                bail!(
                    "密钥 Key 不能为空（需要 {expected} 字节 / {} 位 Hex）",
                    expected * 2
                );
            }
            let body = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .unwrap_or(trimmed);
            if body.is_empty() {
                bail!("密钥 Key 不能为空（需要 {} 位 Hex）", expected * 2);
            }
            let bytes = SecretBytes(hex::decode(body).context("密钥 Key 不是合法 Hex")?);
            if bytes.len() != expected {
                bail!(
                    "密钥 Key Hex 长度应为 {} 位（{expected} 字节），当前为 {} 字节",
                    expected * 2,
                    bytes.len()
                );
            }
            Ok(bytes)
        }
        KeyEncoding::Utf8 => {
            if raw.is_empty() {
                bail!("密钥 Key 不能为空（需要 {expected} 字节 UTF-8）");
            }
            let bytes = SecretBytes(raw.as_bytes().to_vec());
            if bytes.len() != expected {
                bail!(
                    "密钥 Key UTF-8 长度应为 {expected} 字节，当前为 {} 字节",
                    bytes.len()
                );
            }
            Ok(bytes)
        }
    }
}

/// Self-contained IV/nonce and ciphertext. The key is never included.
pub fn encrypt_with_fresh_iv(
    kind: CipherKind,
    plaintext: &str,
    key: &str,
    key_enc: KeyEncoding,
    fmt: BinaryFormat,
) -> Result<String> {
    let key = parse_key(key, cipher_key_len(kind), key_enc)?;
    let iv = random_bytes(cipher_iv_len(kind));
    let pt = plaintext.as_bytes();

    let ct: Vec<u8> = match kind {
        CipherKind::Aes128Gcm => {
            let cipher = Aes128Gcm::new_from_slice(&key)?;
            cipher
                .encrypt(GcmNonce::from_slice(&iv), pt)
                .map_err(|_| anyhow::anyhow!("AES-128-GCM 加密失败"))?
        }
        CipherKind::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(&key)?;
            cipher
                .encrypt(GcmNonce::from_slice(&iv), pt)
                .map_err(|_| anyhow::anyhow!("AES-256-GCM 加密失败"))?
        }
        CipherKind::Aes128Cbc => {
            Aes128CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
        CipherKind::Sm4Cbc => {
            Sm4CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
    };

    let body = match fmt {
        BinaryFormat::Base64 => STANDARD.encode(ct),
        BinaryFormat::Hex => hex::encode(ct),
    };
    Ok(format!("st1:{}:{body}", hex::encode(&*iv)))
}

pub fn decrypt_symmetric(
    kind: CipherKind,
    ciphertext: &str,
    key: &str,
    enc: KeyEncoding,
    fmt: BinaryFormat,
) -> Result<String> {
    let key = parse_key(key, cipher_key_len(kind), enc)?;
    let (iv_hex, ciphertext) = ciphertext
        .trim()
        .strip_prefix("st1:")
        .and_then(|rest| rest.split_once(':'))
        .context("请输入完整的 st1:IV:密文")?;
    if iv_hex.len() != 2 * cipher_iv_len(kind) {
        bail!("密文的 IV / Nonce 长度无效");
    }
    let iv = SecretBytes(hex::decode(iv_hex).context("密文的 IV / Nonce 格式无效")?);
    let clean: String = ciphertext.chars().filter(|c| !c.is_whitespace()).collect();
    let ct = match fmt {
        BinaryFormat::Base64 => STANDARD
            .decode(&clean)
            .or_else(|_| STANDARD_NO_PAD.decode(clean.trim_end_matches('=')))
            .context("密文不是合法 Base64")?,
        BinaryFormat::Hex => hex::decode(&clean).context("密文不是合法 Hex")?,
    };

    let pt: Vec<u8> = match kind {
        CipherKind::Aes128Gcm => {
            let cipher = Aes128Gcm::new_from_slice(&key)?;
            cipher
                .decrypt(GcmNonce::from_slice(&iv), ct.as_slice())
                .map_err(|_| anyhow::anyhow!("AES-128-GCM 解密或认证标签校验失败"))?
        }
        CipherKind::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(&key)?;
            cipher
                .decrypt(GcmNonce::from_slice(&iv), ct.as_slice())
                .map_err(|_| anyhow::anyhow!("AES-256-GCM 解密或认证标签校验失败"))?
        }
        CipherKind::Aes128Cbc => Aes128CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("AES-128-CBC 解密失败（请检查密钥/IV/填充）"))?,
        CipherKind::Sm4Cbc => Sm4CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("SM4-CBC 解密失败（请检查密钥/IV/填充）"))?,
    };

    match String::from_utf8(pt) {
        Ok(text) => Ok(text),
        Err(err) => {
            let mut raw = err.into_bytes();
            wipe_bytes(&mut raw);
            bail!("解密结果不是合法 UTF-8 文本")
        }
    }
}

// --- JWT Decoder ---

fn parse_numeric_date(val: Option<&Value>) -> Option<f64> {
    let v = val?.as_f64()?;
    if v.is_finite() { Some(v) } else { None }
}

pub fn decode_jwt(token: &str) -> Result<JwtDecoded> {
    let n = Utc::now();
    let now = n.timestamp() as f64 + f64::from(n.timestamp_subsec_nanos()) / 1_000_000_000.0;
    decode_jwt_at(token, now)
}

fn decode_jwt_at(token: &str, now: f64) -> Result<JwtDecoded> {
    let mut raw = token.trim();
    if raw
        .as_bytes()
        .get(..6)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"bearer"))
        && raw
            .as_bytes()
            .get(6)
            .is_some_and(|b| b.is_ascii_whitespace())
    {
        raw = raw[7..].trim_start();
    }

    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() != 3 {
        bail!("JWT 应包含由 '.' 分隔的 3 段（header.payload.signature）");
    }
    let header_bytes = URL_SAFE_NO_PAD
        .decode(parts[0].trim_end_matches('='))
        .context("Header Base64URL 解码失败")?;
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(parts[1].trim_end_matches('='))
        .context("Payload Base64URL 解码失败")?;

    let header_val: Value =
        serde_json::from_slice(&header_bytes).context("Header 不是合法 JSON")?;
    let payload_val: Value =
        serde_json::from_slice(&payload_bytes).context("Payload 不是合法 JSON")?;

    let fmt_ts = |secs_f: f64| -> Option<String> {
        if !secs_f.is_finite() {
            return None;
        }
        let floor = secs_f.floor();
        if floor < i64::MIN as f64 || floor >= i64::MAX as f64 {
            return None;
        }
        let whole = floor as i64;
        let nanos = ((secs_f - floor) * 1_000_000_000.0)
            .round()
            .clamp(0.0, 999_999_999.0) as u32;
        let dt = DateTime::<Utc>::from_timestamp(whole, nanos)?;
        Some(
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string(),
        )
    };

    let issued_at = parse_numeric_date(payload_val.get("iat")).and_then(fmt_ts);
    let nbf_sec = parse_numeric_date(payload_val.get("nbf"));
    let not_before = nbf_sec.and_then(fmt_ts);
    let is_not_yet_valid = nbf_sec.map(|n| n > now);
    let exp_sec = parse_numeric_date(payload_val.get("exp"));
    let expires_at = exp_sec.and_then(fmt_ts);
    let is_expired = exp_sec.map(|e| e <= now);

    Ok(JwtDecoded {
        header_pretty: serde_json::to_string_pretty(&header_val)?,
        payload_pretty: serde_json::to_string_pretty(&payload_val)?,
        signature: parts[2].to_string(),
        issued_at,
        not_before,
        expires_at,
        is_expired,
        is_not_yet_valid,
    })
}

pub struct CryptoToolProvider {
    manifest: PluginManifest,
}

impl Default for CryptoToolProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CryptoToolProvider {
    pub fn new() -> Self {
        Self {
            manifest: PluginManifest {
                id: "builtin.crypto".into(),
                icon: "key-round".into(),
                features: suntools_plugin::builtin::features("builtin.crypto"),
            },
        }
    }
}

impl ToolProvider for CryptoToolProvider {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_nonce_and_authenticated_roundtrip() {
        for kind in [CipherKind::Aes128Gcm, CipherKind::Aes256Gcm] {
            let key = random_hex(cipher_key_len(kind));
            for fmt in [BinaryFormat::Hex, BinaryFormat::Base64] {
                let a = encrypt_with_fresh_iv(kind, "same", &key, KeyEncoding::Hex, fmt).unwrap();
                let b = encrypt_with_fresh_iv(kind, "same", &key, KeyEncoding::Hex, fmt).unwrap();
                assert_ne!(a.split(':').nth(1), b.split(':').nth(1));
                for ct in [a, b] {
                    assert_eq!(
                        decrypt_symmetric(kind, &ct, &key, KeyEncoding::Hex, fmt).unwrap(),
                        "same"
                    );
                    let mut changed = ct.into_bytes();
                    let pos = changed.iter().rposition(|&b| b == b':').unwrap() + 1;
                    changed[pos] = if changed[pos] == b'a' { b'b' } else { b'a' };
                    assert!(
                        decrypt_symmetric(
                            kind,
                            std::str::from_utf8(&changed).unwrap(),
                            &key,
                            KeyEncoding::Hex,
                            fmt,
                        )
                        .is_err()
                    );
                }
            }
        }
        // UTF-8 key paired with fresh random Hex IV in st1 envelope
        let utf8_key = " 12345678901234 ";
        let ct = encrypt_with_fresh_iv(
            CipherKind::Aes128Gcm,
            "secret",
            utf8_key,
            KeyEncoding::Utf8,
            BinaryFormat::Base64,
        )
        .unwrap();
        assert_eq!(
            decrypt_symmetric(
                CipherKind::Aes128Gcm,
                &ct,
                utf8_key,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap(),
            "secret"
        );
    }

    #[test]
    fn key_encoding_modes_reject_silent_fallback() {
        // 32 hex chars = 16 bytes (AES-128). Switching to AES-256 must error, NOT reinterpret as 32 ASCII bytes.
        let key_128_hex = random_hex(16);
        assert_eq!(key_128_hex.len(), 32);
        assert!(validate_key(&key_128_hex, 16, KeyEncoding::Hex).is_ok());
        assert!(validate_key(&key_128_hex, 32, KeyEncoding::Hex).is_err());
        assert!(
            encrypt_with_fresh_iv(
                CipherKind::Aes256Gcm,
                "hello",
                &key_128_hex,
                KeyEncoding::Hex,
                BinaryFormat::Base64,
            )
            .is_err()
        );

        // Hex mode trims whitespace and accepts 0x prefix
        let spaced_hex = format!("  0x{key_128_hex}\n");
        assert!(validate_key(&spaced_hex, 16, KeyEncoding::Hex).is_ok());
        assert!(validate_key("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", 16, KeyEncoding::Hex).is_err());

        // UTF-8 mode does NOT trim whitespace and does NOT decode Hex
        assert!(validate_key(" 12345678901234 ", 16, KeyEncoding::Utf8).is_ok());
        assert!(validate_key(" 1234567890123456 ", 16, KeyEncoding::Utf8).is_err());
        assert!(validate_key(&key_128_hex, 16, KeyEncoding::Utf8).is_err());
    }

    #[test]
    fn unicode_preserves_literal_escapes() {
        for text in [
            r"C:\Users\test",
            r"\u0041",
            r"C:\new\test",
            r#"\""#,
            "🔆\t中文\n",
        ] {
            let encoded = encode_text(EncodingKind::Unicode, text);
            assert_eq!(decode_text(EncodingKind::Unicode, &encoded).unwrap(), text);
        }
    }

    #[test]
    fn decode_unicode_manual_scanner_handles_surrogates_and_literals() {
        assert_eq!(
            decode_text(EncodingKind::Unicode, r"\u4f60\u597d").unwrap(),
            "你好"
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, r"\uD83D\uDE00").unwrap(),
            "😀"
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, r#"a\"b\tc"#).unwrap(),
            r#"a\"b\tc"#
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, "tab\there\nline").unwrap(),
            "tab\there\nline"
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, r"C:\Users\test\").unwrap(),
            r"C:\Users\test\"
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, r"\u12 \uZZZZ \u+041 \uD83D \uDE00").unwrap(),
            r"\u12 \uZZZZ \u+041 \uD83D \uDE00"
        );
        assert_eq!(
            decode_text(EncodingKind::Unicode, r"\uD83D\uD83D\uDE00").unwrap(),
            r"\uD83D😀"
        );
    }

    #[test]
    fn base64_decode_supports_unpadded_standard_and_urlsafe() {
        // Contains '/' without '=' padding -> fails STANDARD and URL_SAFE_NO_PAD, succeeds STANDARD_NO_PAD
        assert_eq!(
            decode_text(EncodingKind::Base64, "Pz8/Pw==").unwrap(),
            "????"
        );
        assert_eq!(decode_text(EncodingKind::Base64, "Pz8/Pw").unwrap(), "????");
        // Contains '+' without '=' padding
        assert_eq!(
            decode_text(EncodingKind::Base64, "P+S4rQ==").unwrap(),
            "?中"
        );
        assert_eq!(decode_text(EncodingKind::Base64, "P+S4rQ").unwrap(), "?中");
        // URL-safe without padding
        assert_eq!(decode_text(EncodingKind::Base64, "Pz8_Pw").unwrap(), "????");
        assert_eq!(decode_text(EncodingKind::Base64, "P-S4rQ").unwrap(), "?中");
    }

    #[test]
    fn encodings_roundtrip() {
        let s = "Hello SunTools 你好 <tag>&?a=1";
        for kind in [
            EncodingKind::Base64,
            EncodingKind::Url,
            EncodingKind::Unicode,
            EncodingKind::Html,
            EncodingKind::Hex,
        ] {
            let enc = encode_text(kind, s);
            let dec = decode_text(kind, &enc).unwrap();
            assert_eq!(dec, s, "roundtrip failed for {kind:?}");
        }
    }

    #[test]
    fn standard_hashes_match_known_vectors() {
        let all_abc = hash_all_bytes(b"abc");
        assert_eq!(
            all_abc[0],
            ("MD5", "900150983cd24fb0d6963f7d28e17f72".into())
        );
        assert_eq!(
            all_abc[2],
            (
                "SHA-256",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
            )
        );
        // Official GM/T 0004-2012 SM3("abc")
        assert_eq!(
            all_abc[4],
            (
                "SM3 (国密)",
                "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0".into(),
            )
        );
        let all_crc = hash_all_bytes(b"123456789");
        assert_eq!(all_crc[5], ("CRC32", "cbf43926".into()));
    }

    #[test]
    fn hash_all_file_supports_cancellation() {
        let path =
            std::env::temp_dir().join(format!("suntools_hash_cancel_{}.tmp", std::process::id()));
        std::fs::write(&path, b"abc").unwrap();

        let ok = hash_all_file(&path, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert_eq!(ok, hash_all_bytes(b"abc"));

        let cancelled = hash_all_file(&path, &AtomicBool::new(true)).unwrap();
        assert!(cancelled.is_none());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn symmetric_ciphers_roundtrip_including_sm4() {
        let msg = "SunTools 机密数据 2026!";
        let utf8_cases = [
            (CipherKind::Aes128Gcm, "0123456789abcdef"),
            (CipherKind::Aes256Gcm, "0123456789abcdef0123456789abcdef"),
            (CipherKind::Aes128Cbc, "0123456789abcdef"),
            (CipherKind::Sm4Cbc, "0123456789abcdef"),
        ];
        for (kind, key) in utf8_cases {
            for fmt in [BinaryFormat::Base64, BinaryFormat::Hex] {
                let ct = encrypt_with_fresh_iv(kind, msg, key, KeyEncoding::Utf8, fmt).unwrap();
                let pt = decrypt_symmetric(kind, &ct, key, KeyEncoding::Utf8, fmt).unwrap();
                let body = ct.rsplit_once(':').unwrap().1;
                assert!(decrypt_symmetric(kind, body, key, KeyEncoding::Utf8, fmt).is_err());
                assert_eq!(pt, msg, "cipher {kind:?} {fmt:?}");
            }
        }
        assert!(CipherKind::Aes128Gcm.is_aead());
        assert!(CipherKind::Aes256Gcm.is_aead());
        assert!(!CipherKind::Aes128Cbc.is_aead());
        assert!(!CipherKind::Sm4Cbc.is_aead());
    }

    #[test]
    fn jwt_decodes_bearer_nbf_exp_and_float_dates() {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD
            .encode(r#"{"sub":"u1","iat":1700000000.5,"nbf":1700000100.25,"exp":1700000200.75}"#);
        let token = format!("  bEaReR   {header}.{payload}.sig_part ");

        // Before nbf: not yet valid, not expired
        let early = decode_jwt_at(&token, 1700000050.0).unwrap();
        assert!(early.header_pretty.contains("HS256"));
        assert!(early.payload_pretty.contains("u1"));
        assert_eq!(early.signature, "sig_part");
        assert!(early.issued_at.is_some());
        assert!(early.not_before.is_some());
        assert!(early.expires_at.is_some());
        assert_eq!(early.is_not_yet_valid, Some(true));
        assert_eq!(early.is_expired, Some(false));

        // Exact nbf boundary: valid (not_yet_valid == false)
        let at_nbf = decode_jwt_at(&token, 1700000100.25).unwrap();
        assert_eq!(at_nbf.is_not_yet_valid, Some(false));
        assert_eq!(at_nbf.is_expired, Some(false));

        // Exact exp boundary (RFC 7519 §4.1.4: now >= exp is expired)
        let at_exp = decode_jwt_at(&token, 1700000200.75).unwrap();
        assert_eq!(at_exp.is_expired, Some(true));

        // Standard decode_jwt with past exp
        let old_payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"u1","exp":1000000000}"#);
        let old_token = format!("Bearer {header}.{old_payload}.sig");
        let decoded = decode_jwt(&old_token).unwrap();
        assert_eq!(decoded.is_expired, Some(true));
        assert_eq!(decoded.is_not_yet_valid, None);
        assert_eq!(decoded.signature, "sig");
    }

    #[test]
    fn hashes_all_and_generates_random_hex() {
        let all = hash_all_bytes(b"abc");
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].0, "MD5");
        assert_eq!(
            all[4].1,
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0"
        );
        let a = random_hex(16);
        let b = random_hex(16);
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn wipe_helpers_zero_buffers() {
        let mut buf = vec![0xAAu8; 32];
        wipe_bytes(&mut buf);
        assert!(buf.iter().all(|&b| b == 0));

        let mut secret = String::from("top-secret-plaintext");
        wipe_string(&mut secret);
        assert!(secret.is_empty());
    }
}
