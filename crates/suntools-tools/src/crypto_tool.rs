use aes::{Aes128, Aes192, Aes256};
use aes_gcm::aead::{Aead, OsRng, rand_core::RngCore};
use aes_gcm::{Aes128Gcm, Aes256Gcm, KeyInit as AeadKeyInit, Nonce as GcmNonce};
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::{ChaCha20Poly1305, Nonce as ChaNonce};
use chrono::{DateTime, Local, Utc};
use cipher::block_padding::Pkcs7;
use cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use sm3::Sm3;
use sm4::Sm4;
use std::io::Read;
use std::path::Path;
use suntools_plugin::{CmdMatcher, FeatureDef, Permission, PluginManifest, ToolProvider};

type Aes128CbcEnc = cbc::Encryptor<Aes128>;
type Aes128CbcDec = cbc::Decryptor<Aes128>;
type Aes192CbcEnc = cbc::Encryptor<Aes192>;
type Aes192CbcDec = cbc::Decryptor<Aes192>;
type Aes256CbcEnc = cbc::Encryptor<Aes256>;
type Aes256CbcDec = cbc::Decryptor<Aes256>;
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
pub enum HashKind {
    Md5,
    Sha1,
    Sha256,
    Sha512,
    HmacSha256,
    Crc32,
    Sm3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherKind {
    Aes128Gcm,
    Aes256Gcm,
    Aes128Cbc,
    Aes192Cbc,
    Aes256Cbc,
    ChaCha20Poly1305,
    Sm4Cbc,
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
    pub expires_at: Option<String>,
    pub is_expired: Option<bool>,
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
            let bytes = STANDARD
                .decode(&clean)
                .or_else(|_| URL_SAFE_NO_PAD.decode(clean.trim_end_matches('=')))
                .context("无效的 Base64 输入")?;
            Ok(String::from_utf8(bytes).context("解码结果不是合法 UTF-8 文本")?)
        }
        EncodingKind::Url => urlencoding::decode(input)
            .map(|c| c.into_owned())
            .context("无效的 URL 编码"),
        EncodingKind::Unicode => decode_unicode(input),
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
        if unit == b'\\' as u16 {
            out.push_str(r"\\");
        } else if unit < 0x80 && (unit as u8).is_ascii_graphic() || unit == b' ' as u16 {
            out.push(unit as u8 as char);
        } else {
            out.push_str(&format!("\\u{unit:04x}"));
        }
    }
    out
}

fn decode_unicode(input: &str) -> Result<String> {
    let wrapped = format!(
        "\"{}\"",
        input
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    );
    serde_json::from_str(&wrapped).context("无效的 Unicode \\uXXXX 转义序列")
}

/// Generates `len` cryptographically random bytes encoded as lowercase hex.
pub fn random_hex(len: usize) -> String {
    let mut buf = vec![0u8; len];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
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
pub fn hash_all_file(path: &Path) -> Result<Vec<(&'static str, String)>> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("无法打开文件 {}", path.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut md5 = Md5::new();
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    let mut sm3 = Sm3::new();
    let mut crc = crc32fast::Hasher::new();
    stream_read(&mut file, &mut buf, |c| {
        md5.update(c);
        sha1.update(c);
        sha256.update(c);
        sha512.update(c);
        sm3.update(c);
        crc.update(c);
    })?;
    Ok(vec![
        ("MD5", hex::encode(md5.finalize())),
        ("SHA-1", hex::encode(sha1.finalize())),
        ("SHA-256", hex::encode(sha256.finalize())),
        ("SHA-512", hex::encode(sha512.finalize())),
        ("SM3 (国密)", hex::encode(sm3.finalize())),
        ("CRC32", format!("{:08x}", crc.finalize())),
    ])
}

// --- Hashing (bytes & streaming file) ---

pub fn hash_bytes(kind: HashKind, data: &[u8], hmac_key: &str) -> Result<String> {
    Ok(match kind {
        HashKind::Md5 => hex::encode(Md5::digest(data)),
        HashKind::Sha1 => hex::encode(Sha1::digest(data)),
        HashKind::Sha256 => hex::encode(Sha256::digest(data)),
        HashKind::Sha512 => hex::encode(Sha512::digest(data)),
        HashKind::Sm3 => hex::encode(Sm3::digest(data)),
        HashKind::Crc32 => format!("{:08x}", crc32fast::hash(data)),
        HashKind::HmacSha256 => {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(hmac_key.as_bytes())
                .context("HMAC 密钥初始化失败")?;
            mac.update(data);
            hex::encode(mac.finalize().into_bytes())
        }
    })
}

pub fn hash_file(kind: HashKind, path: &Path, hmac_key: &str) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("无法打开文件 {}", path.display()))?;
    let mut buf = vec![0u8; 64 * 1024];

    Ok(match kind {
        HashKind::Md5 => {
            let mut h = Md5::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            hex::encode(h.finalize())
        }
        HashKind::Sha1 => {
            let mut h = Sha1::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            hex::encode(h.finalize())
        }
        HashKind::Sha256 => {
            let mut h = Sha256::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            hex::encode(h.finalize())
        }
        HashKind::Sha512 => {
            let mut h = Sha512::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            hex::encode(h.finalize())
        }
        HashKind::Sm3 => {
            let mut h = Sm3::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            hex::encode(h.finalize())
        }
        HashKind::Crc32 => {
            let mut h = crc32fast::Hasher::new();
            stream_read(&mut file, &mut buf, |c| h.update(c))?;
            format!("{:08x}", h.finalize())
        }
        HashKind::HmacSha256 => {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(hmac_key.as_bytes())
                .context("HMAC 密钥初始化失败")?;
            stream_read(&mut file, &mut buf, |c| mac.update(c))?;
            hex::encode(mac.finalize().into_bytes())
        }
    })
}

fn stream_read(file: &mut std::fs::File, buf: &mut [u8], mut f: impl FnMut(&[u8])) -> Result<()> {
    loop {
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        f(&buf[..n]);
    }
    Ok(())
}

// --- Symmetric Encryption ---

pub fn cipher_key_len(kind: CipherKind) -> usize {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes128Cbc | CipherKind::Sm4Cbc => 16,
        CipherKind::Aes192Cbc => 24,
        CipherKind::Aes256Gcm | CipherKind::Aes256Cbc | CipherKind::ChaCha20Poly1305 => 32,
    }
}

pub fn cipher_iv_len(kind: CipherKind) -> usize {
    match kind {
        CipherKind::Aes128Gcm | CipherKind::Aes256Gcm | CipherKind::ChaCha20Poly1305 => 12,
        CipherKind::Aes128Cbc
        | CipherKind::Aes192Cbc
        | CipherKind::Aes256Cbc
        | CipherKind::Sm4Cbc => 16,
    }
}

/// Returns true when `raw` matches the required byte length `expected` (raw UTF-8 or Hex).
pub fn is_valid_key_or_iv(raw: &str, expected: usize) -> bool {
    parse_key_or_iv(raw, expected, "key").is_ok()
}

fn parse_key_or_iv(raw: &str, expected: usize, label: &str) -> Result<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{label} 不能为空（需要 {expected} 字节）");
    }
    // Accept hex when prefixed with 0x or exact hex length matches 2 * expected.
    if let Some(hex_body) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        let bytes = hex::decode(hex_body).with_context(|| format!("{label} 不是合法 Hex"))?;
        if bytes.len() != expected {
            bail!(
                "{label} 长度应为 {expected} 字节，当前为 {} 字节",
                bytes.len()
            );
        }
        return Ok(bytes);
    }
    if trimmed.len() == expected * 2 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return hex::decode(trimmed).with_context(|| format!("{label} Hex 解码失败"));
    }
    let bytes = trimmed.as_bytes().to_vec();
    if bytes.len() != expected {
        bail!(
            "{label} 长度应为 {expected} 字节（或 {} 位 Hex），当前为 {} 字节",
            expected * 2,
            bytes.len()
        );
    }
    Ok(bytes)
}

/// Self-contained IV/nonce and ciphertext. The key is never included.
/// The prefix is outside both supported alphabets, so legacy ciphertext is unambiguous.
pub fn encrypt_with_fresh_iv(
    kind: CipherKind,
    plaintext: &str,
    key: &str,
    fmt: BinaryFormat,
) -> Result<String> {
    let iv = random_hex(cipher_iv_len(kind));
    let body = encrypt_symmetric(kind, plaintext, key, &iv, fmt)?;
    Ok(format!("st1:{iv}:{body}"))
}

/// Low-level interoperability API. Callers must supply a fresh IV for every encryption.
pub fn encrypt_symmetric(
    kind: CipherKind,
    plaintext: &str,
    key_str: &str,
    iv_str: &str,
    fmt: BinaryFormat,
) -> Result<String> {
    let key = parse_key_or_iv(key_str, cipher_key_len(kind), "密钥 Key")?;
    let iv = parse_key_or_iv(iv_str, cipher_iv_len(kind), "IV / Nonce")?;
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
        CipherKind::ChaCha20Poly1305 => {
            let cipher = ChaCha20Poly1305::new_from_slice(&key)?;
            cipher
                .encrypt(ChaNonce::from_slice(&iv), pt)
                .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 加密失败"))?
        }
        CipherKind::Aes128Cbc => {
            Aes128CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
        CipherKind::Aes192Cbc => {
            Aes192CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
        CipherKind::Aes256Cbc => {
            Aes256CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
        CipherKind::Sm4Cbc => {
            Sm4CbcEnc::new_from_slices(&key, &iv)?.encrypt_padded_vec_mut::<Pkcs7>(pt)
        }
    };

    Ok(match fmt {
        BinaryFormat::Base64 => STANDARD.encode(&ct),
        BinaryFormat::Hex => hex::encode(&ct),
    })
}

pub fn decrypt_symmetric(
    kind: CipherKind,
    ciphertext: &str,
    key_str: &str,
    iv_str: &str,
    fmt: BinaryFormat,
) -> Result<String> {
    let key = parse_key_or_iv(key_str, cipher_key_len(kind), "密钥 Key")?;
    let (iv_str, ciphertext) = if let Some(rest) = ciphertext.trim().strip_prefix("st1:") {
        let (iv, body) = rest.split_once(':').context("密文缺少 IV 或内容")?;
        if iv.len() != 2 * cipher_iv_len(kind) || !iv.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("密文的 IV / Nonce 格式无效");
        }
        (iv, body)
    } else {
        (iv_str, ciphertext)
    };
    let iv = parse_key_or_iv(iv_str, cipher_iv_len(kind), "IV / Nonce")?;
    let clean: String = ciphertext.chars().filter(|c| !c.is_whitespace()).collect();
    let ct = match fmt {
        BinaryFormat::Base64 => STANDARD.decode(&clean).context("密文不是合法 Base64")?,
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
        CipherKind::ChaCha20Poly1305 => {
            let cipher = ChaCha20Poly1305::new_from_slice(&key)?;
            cipher
                .decrypt(ChaNonce::from_slice(&iv), ct.as_slice())
                .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 解密或认证标签校验失败"))?
        }
        CipherKind::Aes128Cbc => Aes128CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("AES-128-CBC 解密失败（请检查密钥/IV/填充）"))?,
        CipherKind::Aes192Cbc => Aes192CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("AES-192-CBC 解密失败"))?,
        CipherKind::Aes256Cbc => Aes256CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("AES-256-CBC 解密失败"))?,
        CipherKind::Sm4Cbc => Sm4CbcDec::new_from_slices(&key, &iv)?
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow::anyhow!("SM4-CBC 解密失败"))?,
    };

    String::from_utf8(pt).context("解密结果不是合法 UTF-8 文本")
}

// --- JWT Decoder ---

pub fn decode_jwt(token: &str) -> Result<JwtDecoded> {
    let parts: Vec<&str> = token.trim().split('.').collect();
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

    let fmt_ts = |secs: i64| -> Option<String> {
        let dt = DateTime::<Utc>::from_timestamp(secs, 0)?;
        Some(
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string(),
        )
    };

    let issued_at = payload_val
        .get("iat")
        .and_then(|v| v.as_i64())
        .and_then(fmt_ts);
    let exp_sec = payload_val.get("exp").and_then(|v| v.as_i64());
    let expires_at = exp_sec.and_then(fmt_ts);
    let is_expired = exp_sec.map(|e| e < Utc::now().timestamp());

    Ok(JwtDecoded {
        header_pretty: serde_json::to_string_pretty(&header_val)?,
        payload_pretty: serde_json::to_string_pretty(&payload_val)?,
        signature: parts[2].to_string(),
        issued_at,
        expires_at,
        is_expired,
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
                name: "加密解密与编解码".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                description: "Base64/URL/Unicode/Hex、MD5/SHA/SM3、AES/ChaCha20/SM4 与 JWT".into(),
                icon: "key-round".into(),
                permissions: vec![
                    Permission::ClipboardRead,
                    Permission::ClipboardWrite,
                    Permission::FsRead,
                ],
                features: vec![FeatureDef {
                    code: "crypto.main".into(),
                    title: "加密解密与编解码".into(),
                    explain: "编解码、哈希（含国密 SM3/文件校验）、AES/SM4、JWT 解析".into(),
                    cmds: vec![
                        CmdMatcher::Keyword {
                            value: "crypto".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "base64".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "md5".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "sha".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "aes".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "sm3".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "sm4".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "jwt".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "hash".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "url".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "加密".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "解密".into(),
                        },
                        CmdMatcher::Keyword {
                            value: "编码".into(),
                        },
                    ],
                }],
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
                let a = encrypt_with_fresh_iv(kind, "same", &key, fmt).unwrap();
                let b = encrypt_with_fresh_iv(kind, "same", &key, fmt).unwrap();
                assert_ne!(a.split(':').nth(1), b.split(':').nth(1));
                for ct in [a, b] {
                    assert_eq!(decrypt_symmetric(kind, &ct, &key, "", fmt).unwrap(), "same");
                    let mut changed = ct.into_bytes();
                    let pos = changed.iter().rposition(|&b| b == b':').unwrap() + 1;
                    changed[pos] = if changed[pos] == b'a' { b'b' } else { b'a' };
                    assert!(
                        decrypt_symmetric(
                            kind,
                            std::str::from_utf8(&changed).unwrap(),
                            &key,
                            "",
                            fmt
                        )
                        .is_err()
                    );
                }
            }
        }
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
        assert_eq!(
            hash_bytes(HashKind::Md5, b"abc", "").unwrap(),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_bytes(HashKind::Sha256, b"abc", "").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // Official GM/T 0004-2012 SM3("abc")
        assert_eq!(
            hash_bytes(HashKind::Sm3, b"abc", "").unwrap(),
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0"
        );
        assert_eq!(
            hash_bytes(HashKind::Crc32, b"123456789", "").unwrap(),
            "cbf43926"
        );
        assert!(
            !hash_bytes(HashKind::HmacSha256, b"msg", "secret")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn symmetric_ciphers_roundtrip_including_sm4() {
        let msg = "SunTools 机密数据 2026!";
        let cases = [
            (CipherKind::Aes128Gcm, "0123456789abcdef", "123456789012"),
            (
                CipherKind::Aes256Gcm,
                "0123456789abcdef0123456789abcdef",
                "123456789012",
            ),
            (
                CipherKind::ChaCha20Poly1305,
                "0123456789abcdef0123456789abcdef",
                "123456789012",
            ),
            (
                CipherKind::Aes128Cbc,
                "0123456789abcdef",
                "fedcba9876543210",
            ),
            (CipherKind::Sm4Cbc, "0123456789abcdef", "fedcba9876543210"),
        ];
        for (kind, key, iv) in cases {
            for fmt in [BinaryFormat::Base64, BinaryFormat::Hex] {
                let ct = encrypt_symmetric(kind, msg, key, iv, fmt).unwrap();
                let pt = decrypt_symmetric(kind, &ct, key, iv, fmt).unwrap();
                assert_eq!(pt, msg, "cipher {kind:?} {fmt:?}");
            }
        }
    }

    #[test]
    fn jwt_decodes_and_detects_expiry() {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"u1","exp":1000000000}"#);
        let token = format!("{header}.{payload}.sig");
        let decoded = decode_jwt(&token).unwrap();
        assert!(decoded.header_pretty.contains("HS256"));
        assert!(decoded.payload_pretty.contains("u1"));
        assert_eq!(decoded.is_expired, Some(true));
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
}
