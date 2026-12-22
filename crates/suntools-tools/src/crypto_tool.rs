use aes::Aes128;
use aes_gcm::aead::{Aead, OsRng, Payload, rand_core::RngCore};
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit as AeadKeyInit, Nonce as GcmNonce};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, Local, Utc};
use cipher::block_padding::Pkcs7;
use cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use md5::{Digest, Md5};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use sm3::Sm3;
use sm4::Sm4;
use std::borrow::Cow;
use std::fmt::Write as _;
use std::io::Read;
use std::mem::MaybeUninit;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering, compiler_fence};
use suntools_plugin::{PluginManifest, ToolProvider};

/// Guard interactive text operations against accidental multi-hundred-MB pastes.
const MAX_TEXT_INPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_JWT_BYTES: usize = 1024 * 1024;
const CBC_MAC_LEN: usize = 32;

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

    fn envelope_alg(self) -> &'static str {
        match self {
            Self::Aes128Gcm => "aes128gcm",
            Self::Aes256Gcm => "aes256gcm",
            Self::Aes128Cbc => "aes128cbc",
            Self::Sm4Cbc => "sm4cbc",
        }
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

fn wipe_spare_capacity(spare: &mut [MaybeUninit<u8>]) {
    for slot in spare.iter_mut() {
        // SAFETY: `slot` is a valid, aligned, uniquely borrowed mutable reference to `MaybeUninit<u8>`.
        unsafe { std::ptr::write_volatile(slot, MaybeUninit::zeroed()) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Overwrites a `String`'s UTF-8 backing buffer (including spare capacity) with zeros and clears it.
pub fn wipe_string(s: &mut String) {
    s.clear();
    // SAFETY: `s` is empty (valid UTF-8) and `spare_capacity_mut()` covers the entire backing
    // allocation `0..capacity`; writing zeroed `MaybeUninit<u8>` slots leaves length at 0.
    let spare = unsafe { s.as_mut_vec() }.spare_capacity_mut();
    wipe_spare_capacity(spare);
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
        wipe_spare_capacity(self.0.spare_capacity_mut());
    }
}

fn strip_whitespace_cow(input: &str) -> Cow<'_, str> {
    if !input.chars().any(char::is_whitespace) {
        Cow::Borrowed(input)
    } else {
        Cow::Owned(input.chars().filter(|c| !c.is_whitespace()).collect())
    }
}

fn check_base64_padding(clean: &str) -> Result<usize> {
    let eq_count = clean.bytes().rev().take_while(|&b| b == b'=').count();
    if eq_count > 2 {
        bail!("无效的 Base64 填充");
    }
    if eq_count > 0 && (!clean.len().is_multiple_of(4) || clean.len() < 4) {
        bail!("无效的 Base64 填充长度");
    }
    Ok(eq_count)
}

fn decode_base64_strict(clean: &str) -> Result<Vec<u8>> {
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let eq_count = check_base64_padding(clean)?;
    if eq_count > 0 {
        STANDARD
            .decode(clean)
            .or_else(|_| URL_SAFE.decode(clean))
            .context("无效的 Base64 输入")
    } else {
        STANDARD_NO_PAD
            .decode(clean)
            .or_else(|_| URL_SAFE_NO_PAD.decode(clean))
            .context("无效的 Base64 输入")
    }
}

fn decode_base64_standard_strict(clean: &str) -> Result<Vec<u8>> {
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    let eq_count = check_base64_padding(clean)?;
    if eq_count > 0 {
        STANDARD.decode(clean).context("密文不是合法 Base64")
    } else {
        STANDARD_NO_PAD.decode(clean).context("密文不是合法 Base64")
    }
}

fn decode_base64url_strict(part: &str) -> Result<Vec<u8>> {
    if part.is_empty() {
        return Ok(Vec::new());
    }
    let eq_count = check_base64_padding(part)?;
    if eq_count > 0 {
        URL_SAFE.decode(part).context("Base64URL 解码失败")
    } else {
        URL_SAFE_NO_PAD.decode(part).context("Base64URL 解码失败")
    }
}

fn is_valid_base64url_chars(part: &str) -> bool {
    let Ok(eq_count) = check_base64_padding(part) else {
        return false;
    };
    let body = &part.as_bytes()[..part.len() - eq_count];
    body.iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_'))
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
    if input.len() > MAX_TEXT_INPUT_BYTES {
        bail!("输入内容过大，请缩短后重试");
    }
    match kind {
        EncodingKind::Base64 => {
            let clean = strip_whitespace_cow(input);
            let bytes = decode_base64_strict(&clean).context("无效的 Base64 输入")?;
            Ok(String::from_utf8(bytes).context("解码结果不是合法 UTF-8 文本")?)
        }
        EncodingKind::Url => urlencoding::decode(input)
            .map(|c| c.into_owned())
            .context("无效的 URL 编码"),
        EncodingKind::Unicode => Ok(decode_unicode(input)),
        EncodingKind::Html => Ok(html_escape::decode_html_entities(input).into_owned()),
        EncodingKind::Hex => {
            let clean = strip_whitespace_cow(input);
            let body = clean
                .strip_prefix("0x")
                .or_else(|| clean.strip_prefix("0X"))
                .unwrap_or(&clean);
            let bytes = hex::decode(body).context("无效的 Hex 十六进制输入")?;
            Ok(String::from_utf8(bytes).context("解码结果不是合法 UTF-8 文本")?)
        }
    }
}

fn encode_unicode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for unit in input.encode_utf16() {
        if unit < 0x80
            && unit != b'\\' as u16
            && ((unit as u8).is_ascii_graphic() || unit == b' ' as u16)
        {
            out.push(unit as u8 as char);
        } else {
            let _ = write!(out, "\\u{unit:04x}");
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
    // Check file type before opening so Unix FIFOs / named pipes cannot block `open()` forever.
    let meta =
        std::fs::metadata(path).with_context(|| format!("无法读取文件信息 {}", path.display()))?;
    if !meta.is_file() {
        bail!("仅支持计算普通文件的哈希值：{}", path.display());
    }
    let mut file =
        std::fs::File::open(path).with_context(|| format!("无法打开文件 {}", path.display()))?;
    if !file
        .metadata()
        .with_context(|| format!("无法读取文件元数据 {}", path.display()))?
        .is_file()
    {
        bail!("仅支持计算普通文件的哈希值：{}", path.display());
    }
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
        match file.read(buf) {
            Ok(0) => break,
            Ok(n) => f(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(true)
}

/// RFC 2104 HMAC for 64-byte block / 32-byte digest hashes (SHA-256 and SM3).
fn hmac_64<D: Digest + Default>(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = D::digest(key);
        k_block[..digest.len()].copy_from_slice(&digest);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k_block[i];
        opad[i] ^= k_block[i];
    }
    let mut inner = D::new();
    inner.update(ipad);
    for part in parts {
        inner.update(part);
    }
    let inner_hash = inner.finalize();
    let mut outer = D::new();
    outer.update(opad);
    outer.update(inner_hash);
    let outer_hash = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_hash);
    wipe_bytes(&mut k_block);
    wipe_bytes(&mut ipad);
    wipe_bytes(&mut opad);
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    compiler_fence(Ordering::SeqCst);
    diff == 0
}

fn compute_cbc_mac(kind: CipherKind, key: &[u8], header: &[u8], ct: &[u8]) -> [u8; CBC_MAC_LEN] {
    let domain = b"suntools-st2-mac-v1:";
    let alg = kind.envelope_alg().as_bytes();
    match kind {
        CipherKind::Aes128Cbc => {
            let mut mac_key = hmac_64::<Sha256>(key, &[domain, alg]);
            let tag = hmac_64::<Sha256>(&mac_key, &[header, b":", ct]);
            wipe_bytes(&mut mac_key);
            tag
        }
        CipherKind::Sm4Cbc => {
            let mut mac_key = hmac_64::<Sm3>(key, &[domain, alg]);
            let tag = hmac_64::<Sm3>(&mac_key, &[header, b":", ct]);
            wipe_bytes(&mut mac_key);
            tag
        }
        CipherKind::Aes128Gcm | CipherKind::Aes256Gcm => unreachable!("GCM uses native AEAD tag"),
    }
}

fn cbc_auth_error(kind: CipherKind) -> anyhow::Error {
    match kind {
        CipherKind::Aes128Cbc => anyhow::anyhow!("AES-128-CBC 解密或认证校验失败"),
        CipherKind::Sm4Cbc => anyhow::anyhow!("SM4-CBC 解密或认证校验失败"),
        CipherKind::Aes128Gcm => anyhow::anyhow!("AES-128-GCM 解密或认证标签校验失败"),
        CipherKind::Aes256Gcm => anyhow::anyhow!("AES-256-GCM 解密或认证标签校验失败"),
    }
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

/// Self-contained authenticated envelope (`st2:<alg>:<iv_hex>:<body_encoded>`).
/// The key is never included; AES-GCM binds the header as AAD and CBC modes use Encrypt-then-MAC.
pub fn encrypt_with_fresh_iv(
    kind: CipherKind,
    plaintext: &str,
    key: &str,
    key_enc: KeyEncoding,
    fmt: BinaryFormat,
) -> Result<String> {
    if plaintext.len() > MAX_TEXT_INPUT_BYTES {
        bail!("明文内容过大，请缩短后重试");
    }
    let key = parse_key(key, cipher_key_len(kind), key_enc)?;
    let iv = random_bytes(cipher_iv_len(kind));
    let iv_hex = hex::encode(&*iv);
    let header = format!("st2:{}:{iv_hex}", kind.envelope_alg());
    let pt = plaintext.as_bytes();

    let ct: Vec<u8> = match kind {
        CipherKind::Aes128Gcm => {
            let cipher = Aes128Gcm::new_from_slice(&key)?;
            cipher
                .encrypt(
                    GcmNonce::from_slice(&iv),
                    Payload {
                        msg: pt,
                        aad: header.as_bytes(),
                    },
                )
                .map_err(|_| anyhow::anyhow!("AES-128-GCM 加密失败"))?
        }
        CipherKind::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(&key)?;
            cipher
                .encrypt(
                    GcmNonce::from_slice(&iv),
                    Payload {
                        msg: pt,
                        aad: header.as_bytes(),
                    },
                )
                .map_err(|_| anyhow::anyhow!("AES-256-GCM 加密失败"))?
        }
        CipherKind::Aes128Cbc => {
            let mut buf =
                Aes128CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt);
            let tag = compute_cbc_mac(kind, &key, header.as_bytes(), &buf);
            buf.extend_from_slice(&tag);
            buf
        }
        CipherKind::Sm4Cbc => {
            let mut buf =
                Sm4CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt);
            let tag = compute_cbc_mac(kind, &key, header.as_bytes(), &buf);
            buf.extend_from_slice(&tag);
            buf
        }
    };

    let body = match fmt {
        BinaryFormat::Base64 => STANDARD.encode(ct),
        BinaryFormat::Hex => hex::encode(ct),
    };
    Ok(format!("{header}:{body}"))
}

enum ParsedEnvelope<'a> {
    V1 {
        iv_hex: &'a str,
        body: &'a str,
    },
    V2 {
        header: &'a str,
        alg: &'a str,
        iv_hex: &'a str,
        body: &'a str,
    },
}

fn parse_envelope(trimmed: &str) -> Result<ParsedEnvelope<'_>> {
    if let Some(rest) = trimmed.strip_prefix("st2:") {
        let (alg, rest2) = rest
            .split_once(':')
            .context("请输入完整的 st2:算法:IV:密文")?;
        let (iv_hex, body) = rest2
            .split_once(':')
            .context("请输入完整的 st2:算法:IV:密文")?;
        let header_len = trimmed.len() - body.len() - 1;
        let header = &trimmed[..header_len];
        return Ok(ParsedEnvelope::V2 {
            header,
            alg,
            iv_hex,
            body,
        });
    }
    if let Some(rest) = trimmed.strip_prefix("st1:") {
        let (iv_hex, body) = rest.split_once(':').context("请输入完整的 st1:IV:密文")?;
        return Ok(ParsedEnvelope::V1 { iv_hex, body });
    }
    bail!("请输入完整的 st2:算法:IV:密文 或 st1:IV:密文")
}

pub fn decrypt_symmetric(
    kind: CipherKind,
    ciphertext: &str,
    key: &str,
    enc: KeyEncoding,
    fmt: BinaryFormat,
) -> Result<String> {
    if ciphertext.len() > MAX_TEXT_INPUT_BYTES * 2 {
        bail!("密文内容过大，请缩短后重试");
    }
    let key = parse_key(key, cipher_key_len(kind), enc)?;
    let trimmed = ciphertext.trim();
    let envelope = parse_envelope(trimmed)?;

    let (header_aad, iv_hex, body_str) = match envelope {
        ParsedEnvelope::V2 {
            header,
            alg,
            iv_hex,
            body,
        } => {
            if alg != kind.envelope_alg() {
                return Err(cbc_auth_error(kind));
            }
            (Some(header.as_bytes()), iv_hex, body)
        }
        ParsedEnvelope::V1 { iv_hex, body } => (None, iv_hex, body),
    };

    if iv_hex.len() != 2 * cipher_iv_len(kind) {
        bail!("密文的 IV / Nonce 长度无效");
    }
    let iv = SecretBytes(hex::decode(iv_hex).context("密文的 IV / Nonce 格式无效")?);
    let clean = strip_whitespace_cow(body_str);
    let ct = match fmt {
        BinaryFormat::Base64 => decode_base64_standard_strict(&clean)?,
        BinaryFormat::Hex => hex::decode(clean.as_ref()).context("密文不是合法 Hex")?,
    };

    let pt: Vec<u8> = match kind {
        CipherKind::Aes128Gcm => {
            let cipher = Aes128Gcm::new_from_slice(&key)?;
            cipher
                .decrypt(
                    GcmNonce::from_slice(&iv),
                    Payload {
                        msg: ct.as_slice(),
                        aad: header_aad.unwrap_or(&[]),
                    },
                )
                .map_err(|_| cbc_auth_error(kind))?
        }
        CipherKind::Aes256Gcm => {
            let cipher = Aes256Gcm::new_from_slice(&key)?;
            cipher
                .decrypt(
                    GcmNonce::from_slice(&iv),
                    Payload {
                        msg: ct.as_slice(),
                        aad: header_aad.unwrap_or(&[]),
                    },
                )
                .map_err(|_| cbc_auth_error(kind))?
        }
        CipherKind::Aes128Cbc | CipherKind::Sm4Cbc => {
            let raw_ct = if let Some(aad) = header_aad {
                if ct.len() < CBC_MAC_LEN + 16 || !(ct.len() - CBC_MAC_LEN).is_multiple_of(16) {
                    return Err(cbc_auth_error(kind));
                }
                let (raw_ct, provided_tag) = ct.split_at(ct.len() - CBC_MAC_LEN);
                let expected_tag = compute_cbc_mac(kind, &key, aad, raw_ct);
                if !ct_eq(provided_tag, &expected_tag) {
                    return Err(cbc_auth_error(kind));
                }
                raw_ct
            } else {
                ct.as_slice()
            };
            match kind {
                CipherKind::Aes128Cbc => Aes128CbcDec::new_from_slices(&key, &iv)?
                    .decrypt_padded_vec_mut::<Pkcs7>(raw_ct)
                    .map_err(|_| cbc_auth_error(kind))?,
                CipherKind::Sm4Cbc => Sm4CbcDec::new_from_slices(&key, &iv)?
                    .decrypt_padded_vec_mut::<Pkcs7>(raw_ct)
                    .map_err(|_| cbc_auth_error(kind))?,
                _ => unreachable!(),
            }
        }
    };

    match String::from_utf8(pt) {
        Ok(text) => Ok(text),
        Err(err) => {
            let mut raw = err.into_bytes();
            wipe_bytes(&mut raw);
            if matches!(kind, CipherKind::Aes128Cbc | CipherKind::Sm4Cbc) {
                Err(cbc_auth_error(kind))
            } else {
                bail!("解密结果不是合法 UTF-8 文本")
            }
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
    if token.len() > MAX_JWT_BYTES {
        bail!("JWT 内容过大，请检查输入");
    }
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
    let header_bytes = decode_base64url_strict(parts[0]).context("Header Base64URL 解码失败")?;
    let payload_bytes = decode_base64url_strict(parts[1]).context("Payload Base64URL 解码失败")?;
    if !parts[2].is_empty() && !is_valid_base64url_chars(parts[2]) {
        bail!("Signature 段包含非法 Base64URL 字符");
    }

    let header_val: Value =
        serde_json::from_slice(&header_bytes).context("Header 不是合法 JSON")?;
    let payload_val: Value =
        serde_json::from_slice(&payload_bytes).context("Payload 不是合法 JSON")?;
    if !header_val.is_object() {
        bail!("Header 必须是 JSON 对象");
    }
    if !payload_val.is_object() {
        bail!("Payload 必须是 JSON 对象");
    }

    let fmt_ts = |secs_f: f64| -> Option<String> {
        if !secs_f.is_finite() {
            return None;
        }
        let floor = secs_f.floor();
        if floor < i64::MIN as f64 || floor >= i64::MAX as f64 {
            return None;
        }
        let mut whole = floor as i64;
        let mut nanos = ((secs_f - floor) * 1_000_000_000.0).round() as u64;
        if nanos >= 1_000_000_000 {
            whole = whole.checked_add(1)?;
            nanos -= 1_000_000_000;
        }
        let dt = DateTime::<Utc>::from_timestamp(whole, nanos as u32)?;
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
            manifest: PluginManifest::builtin(
                "builtin.crypto",
                "key-round",
                suntools_plugin::builtin::features("builtin.crypto"),
            ),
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
                assert!(a.starts_with("st2:"));
                assert_ne!(a.split(':').nth(2), b.split(':').nth(2));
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
        secret.truncate(3);
        let cap = secret.capacity();
        wipe_string(&mut secret);
        assert!(secret.is_empty());
        assert_eq!(secret.capacity(), cap);
        // SAFETY: `secret` still owns its allocation of `cap` initialized/zeroed bytes.
        let raw_all = unsafe { std::slice::from_raw_parts(secret.as_ptr(), cap) };
        assert!(raw_all.iter().all(|&b| b == 0));
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_vector() {
        // RFC 4231 Test Case 2
        let tag = hmac_64::<Sha256>(b"Jefe", &[b"what do ya want for nothing?"]);
        assert_eq!(
            hex::encode(tag),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn st2_authenticates_header_and_cbc_and_remains_backward_compatible_with_st1() {
        let key = "0123456789abcdef";
        let key256 = "0123456789abcdef0123456789abcdef";

        // Tampering with ciphertext, IV, or algorithm in st2 fails for ALL 4 ciphers (including CBC).
        for (kind, k) in [
            (CipherKind::Aes128Gcm, key),
            (CipherKind::Aes256Gcm, key256),
            (CipherKind::Aes128Cbc, key),
            (CipherKind::Sm4Cbc, key),
        ] {
            let ct = encrypt_with_fresh_iv(
                kind,
                "secret msg",
                k,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap();
            assert!(ct.starts_with(&format!("st2:{}:", kind.envelope_alg())));

            // Tampering with body fails
            let mut tampered_body = ct.clone().into_bytes();
            let last = tampered_body.len() - 2;
            tampered_body[last] = if tampered_body[last] == b'A' {
                b'B'
            } else {
                b'A'
            };
            assert!(
                decrypt_symmetric(
                    kind,
                    std::str::from_utf8(&tampered_body).unwrap(),
                    k,
                    KeyEncoding::Utf8,
                    BinaryFormat::Base64,
                )
                .is_err()
            );

            // Tampering with IV hex (AAD/MAC bound) fails
            let parts: Vec<&str> = ct.split(':').collect();
            let mut iv_bytes = parts[2].as_bytes().to_vec();
            iv_bytes[0] = if iv_bytes[0] == b'0' { b'1' } else { b'0' };
            let tampered_iv = format!(
                "{}:{}:{}:{}",
                parts[0],
                parts[1],
                std::str::from_utf8(&iv_bytes).unwrap(),
                parts[3]
            );
            assert!(
                decrypt_symmetric(
                    kind,
                    &tampered_iv,
                    k,
                    KeyEncoding::Utf8,
                    BinaryFormat::Base64,
                )
                .is_err()
            );
        }

        // Cross-algorithm confusion between AES-128-CBC and SM4-CBC is rejected.
        let sm4_ct = encrypt_with_fresh_iv(
            CipherKind::Sm4Cbc,
            "gm secret",
            key,
            KeyEncoding::Utf8,
            BinaryFormat::Base64,
        )
        .unwrap();
        assert!(
            decrypt_symmetric(
                CipherKind::Aes128Cbc,
                &sm4_ct,
                key,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .is_err()
        );

        // Legacy st1 backward compatibility for all 4 ciphers.
        let iv12 = [0x11u8; 12];
        let iv16 = [0x22u8; 16];
        let legacy_gcm128 = Aes128Gcm::new_from_slice(key.as_bytes())
            .unwrap()
            .encrypt(GcmNonce::from_slice(&iv12), b"legacy gcm128".as_ref())
            .unwrap();
        let st1_gcm128 = format!(
            "st1:{}:{}",
            hex::encode(iv12),
            STANDARD.encode(legacy_gcm128)
        );
        assert_eq!(
            decrypt_symmetric(
                CipherKind::Aes128Gcm,
                &st1_gcm128,
                key,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap(),
            "legacy gcm128"
        );

        let legacy_gcm256 = Aes256Gcm::new_from_slice(key256.as_bytes())
            .unwrap()
            .encrypt(GcmNonce::from_slice(&iv12), b"legacy gcm256".as_ref())
            .unwrap();
        let st1_gcm256 = format!(
            "st1:{}:{}",
            hex::encode(iv12),
            STANDARD.encode(legacy_gcm256)
        );
        assert_eq!(
            decrypt_symmetric(
                CipherKind::Aes256Gcm,
                &st1_gcm256,
                key256,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap(),
            "legacy gcm256"
        );

        let legacy_cbc = Aes128CbcEnc::new_from_slices(key.as_bytes(), &iv16)
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(b"legacy cbc");
        let st1_cbc = format!("st1:{}:{}", hex::encode(iv16), STANDARD.encode(legacy_cbc));
        assert_eq!(
            decrypt_symmetric(
                CipherKind::Aes128Cbc,
                &st1_cbc,
                key,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap(),
            "legacy cbc"
        );

        let legacy_sm4 = Sm4CbcEnc::new_from_slices(key.as_bytes(), &iv16)
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(b"legacy sm4");
        let st1_sm4 = format!("st1:{}:{}", hex::encode(iv16), STANDARD.encode(legacy_sm4));
        assert_eq!(
            decrypt_symmetric(
                CipherKind::Sm4Cbc,
                &st1_sm4,
                key,
                KeyEncoding::Utf8,
                BinaryFormat::Base64,
            )
            .unwrap(),
            "legacy sm4"
        );

        // CBC padding error and invalid-UTF-8 error return the exact same error string (no oracle).
        let bad_utf8_ct = Aes128CbcEnc::new_from_slices(key.as_bytes(), &iv16)
            .unwrap()
            .encrypt_padded_vec_mut::<Pkcs7>(&[0xff, 0xfe]);
        let st1_bad_utf8 = format!("st1:{}:{}", hex::encode(iv16), STANDARD.encode(bad_utf8_ct));
        let err_utf8 = decrypt_symmetric(
            CipherKind::Aes128Cbc,
            &st1_bad_utf8,
            key,
            KeyEncoding::Utf8,
            BinaryFormat::Base64,
        )
        .unwrap_err()
        .to_string();
        let err_pad = decrypt_symmetric(
            CipherKind::Aes128Cbc,
            &format!("st1:{}:{}", hex::encode(iv16), STANDARD.encode([0u8; 16])),
            key,
            KeyEncoding::Utf8,
            BinaryFormat::Base64,
        )
        .unwrap_err()
        .to_string();
        assert_eq!(err_utf8, err_pad);
    }

    #[test]
    fn base64_strict_padding_hex_prefix_and_jwt_validation() {
        // Reject excessive or misaligned '=' padding
        for bad in ["SGVsbG8========", "======", "====", "==", "SGVsbG8=="] {
            assert!(decode_text(EncodingKind::Base64, bad).is_err(), "{bad}");
        }
        // Valid padded Base64 and URL-safe Base64 still succeed
        assert_eq!(
            decode_text(EncodingKind::Base64, "SGVsbG8=").unwrap(),
            "Hello"
        );
        assert_eq!(
            decode_text(EncodingKind::Base64, "Pz8_Pw==").unwrap(),
            "????"
        );

        // Hex decode accepts optional 0x/0X prefix
        assert_eq!(
            decode_text(EncodingKind::Hex, "0x48656c6c6f").unwrap(),
            "Hello"
        );
        assert_eq!(decode_text(EncodingKind::Hex, " 0X48 65 ").unwrap(), "He");

        // JWT rejects non-object header/payload and invalid signature characters
        assert!(decode_jwt("MA.MA.").is_err());
        let ok_hdr = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256"}"#);
        let ok_pay = URL_SAFE_NO_PAD.encode(r#"{"sub":"u1","iat":1700000000.9999999999}"#);
        let arr_pay = URL_SAFE_NO_PAD.encode("[1,2,3]");
        assert!(decode_jwt(&format!("{ok_hdr}.{arr_pay}.sig")).is_err());
        assert!(decode_jwt(&format!("{ok_hdr}.{ok_pay}.bad+sig/chars")).is_err());
        assert!(decode_jwt(&format!("{ok_hdr}.{ok_pay}.sig====")).is_err());

        // Fractional timestamp rounding up to 1_000_000_000 nanos carries +1s cleanly.
        let decoded = decode_jwt(&format!("{ok_hdr}.{ok_pay}.sig")).unwrap();
        let expected_sec = DateTime::<Utc>::from_timestamp(1_700_000_001, 0)
            .unwrap()
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %:z")
            .to_string();
        assert_eq!(decoded.issued_at.as_deref(), Some(expected_sec.as_str()));

        // hash_all_file rejects directories (non-regular files).
        assert!(hash_all_file(&std::env::temp_dir(), &AtomicBool::new(false)).is_err());
    }
}
