use crate::state::AppEvent;
use anyhow::{Context, Result, bail};
use async_channel::Sender;
use chrono::Local;
use reqwest::blocking::Client;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/wangsunlight/SunTools/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/wangsunlight/SunTools/releases";

const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_NOTIFY_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub html_url: String,
    pub published_date: Option<String>,
    pub asset: Option<ReleaseAsset>,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_at: String,
    },
    Available(ReleaseInfo),
    Downloading {
        info: ReleaseInfo,
        downloaded: u64,
        total: u64,
    },
    Verifying {
        info: ReleaseInfo,
    },
    ReadyToInstall {
        info: ReleaseInfo,
        path: PathBuf,
    },
    Error(String),
}

impl UpdateStatus {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Verifying { .. }
        )
    }

    pub fn active_release(&self) -> Option<&ReleaseInfo> {
        match self {
            Self::Available(info)
            | Self::Downloading { info, .. }
            | Self::Verifying { info }
            | Self::ReadyToInstall { info, .. } => Some(info),
            _ => None,
        }
    }
}

/// Coordinates background update checks and verified installer downloads.
#[derive(Clone, Default)]
pub struct UpdateManager {
    status: Arc<Mutex<UpdateStatus>>,
    cancel_flag: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn status(&self) -> UpdateStatus {
        self.status.lock().unwrap().clone()
    }

    /// Returns a compact label and status when a non-skipped update is actionable for the launcher footer.
    pub fn visible_badge(&self, skipped_version: Option<&str>) -> Option<String> {
        let st = self.status.lock().unwrap();
        let info = st.active_release()?;
        if matches!(&*st, UpdateStatus::Available(_))
            && skipped_version.is_some_and(|s| s == info.version)
        {
            return None;
        }
        let label = match &*st {
            UpdateStatus::Available(_) => format!("新版本 v{}", info.version),
            UpdateStatus::Downloading { .. } | UpdateStatus::Verifying { .. } => {
                format!("更新 v{}…", info.version)
            }
            UpdateStatus::ReadyToInstall { .. } => format!("安装 v{}", info.version),
            _ => return None,
        };
        Some(label)
    }

    #[cfg(test)]
    pub fn set_status_for_test(&self, next: UpdateStatus) {
        *self.status.lock().unwrap() = next;
    }

    fn set_if_current(&self, token: u64, next: UpdateStatus, events_tx: &Sender<AppEvent>) -> bool {
        if self.generation.load(Ordering::SeqCst) != token {
            return false;
        }
        *self.status.lock().unwrap() = next;
        let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
        true
    }

    /// Starts a background check against GitHub Releases. When `silent` is true (e.g. on startup),
    /// transient network errors leave the state idle instead of displaying an error.
    pub fn check(&self, events_tx: Sender<AppEvent>, silent: bool) {
        {
            let mut st = self.status.lock().unwrap();
            if st.is_busy() {
                return;
            }
            if !silent {
                *st = UpdateStatus::Checking;
            }
        }
        if !silent {
            let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
        }
        let token = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let mgr = self.clone();
        std::thread::Builder::new()
            .name("suntools-update-check".into())
            .spawn(move || match fetch_latest_release() {
                Ok(Some(info)) => {
                    tracing::info!("update available: v{} ({})", info.version, info.tag);
                    mgr.set_if_current(token, UpdateStatus::Available(info), &events_tx);
                }
                Ok(None) => {
                    let checked_at = Local::now().format("%H:%M").to_string();
                    mgr.set_if_current(token, UpdateStatus::UpToDate { checked_at }, &events_tx);
                }
                Err(err) => {
                    if silent {
                        tracing::debug!("silent update check failed: {err:#}");
                    } else {
                        tracing::warn!("update check failed: {err:#}");
                        mgr.set_if_current(token, UpdateStatus::Error(err.to_string()), &events_tx);
                    }
                }
            })
            .ok();
    }

    /// Downloads the release installer into `updates_dir`, verifying `SHA256SUMS.txt` when present.
    pub fn download(&self, info: ReleaseInfo, updates_dir: PathBuf, events_tx: Sender<AppEvent>) {
        let Some(asset) = info.asset.clone() else {
            return;
        };
        if !is_https_url(&asset.download_url) {
            *self.status.lock().unwrap() = UpdateStatus::Error("下载地址不是 HTTPS，已拒绝".into());
            let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
            return;
        }
        {
            let mut st = self.status.lock().unwrap();
            if st.is_busy() {
                return;
            }
            *st = UpdateStatus::Downloading {
                info: info.clone(),
                downloaded: 0,
                total: asset.size,
            };
        }
        self.cancel_flag.store(false, Ordering::SeqCst);
        let token = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);

        let mgr = self.clone();
        std::thread::Builder::new()
            .name("suntools-update-download".into())
            .spawn(
                move || match mgr.run_download(token, &info, &asset, &updates_dir, &events_tx) {
                    Ok(DownloadOutcome::Ready(path)) => {
                        mgr.set_if_current(
                            token,
                            UpdateStatus::ReadyToInstall { info, path },
                            &events_tx,
                        );
                    }
                    Ok(DownloadOutcome::Cancelled) => {
                        mgr.set_if_current(token, UpdateStatus::Available(info), &events_tx);
                    }
                    Err(err) => {
                        tracing::warn!("update download failed: {err:#}");
                        mgr.set_if_current(token, UpdateStatus::Error(err.to_string()), &events_tx);
                    }
                },
            )
            .ok();
    }

    pub fn cancel_download(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    fn run_download(
        &self,
        token: u64,
        info: &ReleaseInfo,
        asset: &ReleaseAsset,
        updates_dir: &Path,
        events_tx: &Sender<AppEvent>,
    ) -> Result<DownloadOutcome> {
        let filename = safe_asset_filename(&asset.name).context("安装包文件名无效")?;
        fs::create_dir_all(updates_dir).context("无法创建更新缓存目录")?;
        let final_path = updates_dir.join(&filename);
        let part_path = updates_dir.join(format!("{filename}.part"));

        let expected_sha = if let Some(sums_url) = info.checksums_url.as_deref() {
            if !is_https_url(sums_url) {
                bail!("校验文件地址不是 HTTPS，已拒绝");
            }
            let sums_text = fetch_text_bounded(sums_url, MAX_CHECKSUMS_BYTES)
                .context("无法下载 SHA256SUMS.txt 校验文件")?;
            let Some(hash) = parse_sha256_for_asset(&sums_text, &asset.name) else {
                bail!("校验文件中未找到 {filename} 的哈希值");
            };
            Some(hash)
        } else {
            None
        };

        // Reuse an already-downloaded file only when its SHA-256 matches the published checksum.
        if let Some(expected) = expected_sha.as_deref()
            && final_path.is_file()
            && sha256_file(&final_path).is_ok_and(|actual| actual == expected)
        {
            return Ok(DownloadOutcome::Ready(final_path));
        }

        if self.is_cancelled(token) {
            return Ok(DownloadOutcome::Cancelled);
        }

        let client = build_client(Duration::from_secs(600))?;
        let mut resp = client
            .get(&asset.download_url)
            .send()
            .map_err(friendly_request_error)?;
        if !resp.status().is_success() {
            bail!("下载失败（HTTP {}）", resp.status().as_u16());
        }
        let total = resp.content_length().unwrap_or(asset.size);
        if total > MAX_DOWNLOAD_BYTES {
            bail!("安装包体积超出安全限制（512 MB）");
        }

        let mut file = File::create(&part_path).context("无法写入临时下载文件")?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
        let mut downloaded: u64 = 0;
        let mut last_notify = Instant::now();

        let write_result: Result<()> = (|| {
            loop {
                if self.is_cancelled(token) {
                    return Ok(());
                }
                let n = resp.read(&mut buf).context("读取下载数据失败")?;
                if n == 0 {
                    break;
                }
                downloaded = downloaded.saturating_add(n as u64);
                if downloaded > MAX_DOWNLOAD_BYTES {
                    bail!("安装包体积超出安全限制（512 MB）");
                }
                file.write_all(&buf[..n]).context("写入下载文件失败")?;
                hasher.update(&buf[..n]);
                if last_notify.elapsed() >= PROGRESS_NOTIFY_INTERVAL {
                    self.set_if_current(
                        token,
                        UpdateStatus::Downloading {
                            info: info.clone(),
                            downloaded,
                            total: total.max(downloaded),
                        },
                        events_tx,
                    );
                    last_notify = Instant::now();
                }
            }
            file.flush().context("刷新下载文件失败")?;
            Ok(())
        })();
        drop(file);

        if let Err(err) = write_result {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
        if self.is_cancelled(token) {
            let _ = fs::remove_file(&part_path);
            return Ok(DownloadOutcome::Cancelled);
        }

        self.set_if_current(
            token,
            UpdateStatus::Verifying { info: info.clone() },
            events_tx,
        );
        if let Some(expected) = expected_sha.as_deref() {
            let actual = hex::encode(hasher.finalize());
            if actual != expected {
                let _ = fs::remove_file(&part_path);
                bail!("校验失败：文件 SHA-256 不匹配，已删除下载文件");
            }
        }

        if final_path.exists() {
            let _ = fs::remove_file(&final_path);
        }
        fs::rename(&part_path, &final_path).context("保存安装包失败")?;
        Ok(DownloadOutcome::Ready(final_path))
    }

    fn is_cancelled(&self, token: u64) -> bool {
        self.cancel_flag.load(Ordering::SeqCst) || self.generation.load(Ordering::SeqCst) != token
    }
}

enum DownloadOutcome {
    Ready(PathBuf),
    Cancelled,
}

/// Opens or executes a verified update package. Returns `Ok(true)` when SunTools should quit
/// immediately so the launched installer can replace the running executable cleanly.
pub fn launch_installer(path: &Path) -> Result<bool> {
    if !path.is_file() {
        bail!("找不到已下载的安装包");
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "zip" {
        suntools_platform::reveal_in_file_manager(path)?;
        return Ok(false);
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(path)
            .spawn()
            .context("无法启动安装程序")?;
        Ok(true)
    }

    #[cfg(target_os = "macos")]
    {
        let target = path.to_string_lossy();
        suntools_platform::open_target(&target).context("无法打开 DMG 安装包")?;
        Ok(false)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        suntools_platform::reveal_in_file_manager(path)?;
        Ok(false)
    }
}

pub fn open_https_url(url: &str) -> Result<()> {
    if !is_https_url(url) {
        bail!("仅允许打开 HTTPS 链接");
    }
    suntools_platform::open_target(url)
}

fn is_https_url(url: &str) -> bool {
    url.starts_with("https://")
}

fn build_client(timeout: Duration) -> Result<Client> {
    Client::builder()
        .user_agent(format!("SunTools/{CURRENT_VERSION}"))
        .connect_timeout(Duration::from_secs(12))
        .timeout(timeout)
        .build()
        .context("无法初始化网络客户端")
}

fn friendly_request_error(err: reqwest::Error) -> anyhow::Error {
    if err.is_timeout() {
        anyhow::anyhow!("连接超时，请检查网络或系统代理")
    } else if err.is_connect() {
        anyhow::anyhow!("无法连接 GitHub，请检查网络或系统代理")
    } else {
        anyhow::anyhow!("网络请求失败：{err}")
    }
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>> {
    let client = build_client(Duration::from_secs(15))?;
    let resp = client
        .get(LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(friendly_request_error)?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Ok(None);
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        bail!("GitHub API 请求受限，请稍后重试或前往发布页");
    }
    if !status.is_success() {
        bail!("检查更新失败（HTTP {}）", status.as_u16());
    }
    let body = resp.text().context("读取版本信息失败")?;
    parse_latest_release(
        &body,
        CURRENT_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn fetch_text_bounded(url: &str, max_bytes: usize) -> Result<String> {
    let client = build_client(Duration::from_secs(15))?;
    let resp = client.get(url).send().map_err(friendly_request_error)?;
    if !resp.status().is_success() {
        bail!("HTTP {}", resp.status().as_u16());
    }
    let mut out = Vec::new();
    resp.take((max_bytes + 1) as u64)
        .read_to_end(&mut out)
        .context("读取响应失败")?;
    if out.len() > max_bytes {
        bail!("响应内容过大");
    }
    String::from_utf8(out).context("校验文件编码无效")
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub fn parse_semver(raw: &str) -> Option<Version> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(stripped).ok()
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

pub fn safe_asset_filename(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
    {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn select_platform_asset(
    assets: &[ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<ReleaseAsset> {
    let https_assets: Vec<&ReleaseAsset> = assets
        .iter()
        .filter(|a| is_https_url(&a.download_url) && safe_asset_filename(&a.name).is_some())
        .collect();
    let find = |pred: &dyn Fn(&str) -> bool| -> Option<ReleaseAsset> {
        https_assets
            .iter()
            .find(|a| pred(&a.name.to_ascii_lowercase()))
            .map(|a| (*a).clone())
    };

    match (os, arch) {
        ("windows", "x86_64") => {
            find(&|n| n.ends_with("-setup.exe") && (n.contains("x64") || n.contains("x86_64")))
                .or_else(|| find(&|n| n.ends_with("-setup.exe")))
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-portable.zip") && (n.contains("x64") || n.contains("x86_64"))
                    })
                })
        }
        ("windows", "aarch64") => {
            find(&|n| n.ends_with("-setup.exe") && (n.contains("arm64") || n.contains("aarch64")))
                .or_else(|| find(&|n| n.ends_with("-setup.exe")))
        }
        ("macos", "aarch64") => {
            find(&|n| n.ends_with(".dmg") && (n.contains("aarch64") || n.contains("arm64")))
        }
        ("macos", "x86_64") => {
            find(&|n| n.ends_with(".dmg") && (n.contains("x64") || n.contains("x86_64")))
        }
        _ => None,
    }
}

pub fn parse_sha256_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim();
    for line in sums_text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let rest = parts.next()?.trim().trim_start_matches('*');
        let file = rest.strip_prefix("./").unwrap_or(rest);
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && file == target {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn summarize_release_notes(body: &str, max_lines: usize, max_chars: usize) -> String {
    let mut lines = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    for raw in body.replace("\r\n", "\n").lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() && lines.is_empty() {
            continue;
        }
        if lines.len() >= max_lines {
            truncated = true;
            break;
        }
        let count = trimmed.chars().count();
        if total + count > max_chars {
            let take = max_chars.saturating_sub(total);
            if take > 0 {
                let slice: String = trimmed.chars().take(take).collect();
                lines.push(format!("{}…", slice.trim_end()));
            }
            truncated = true;
            break;
        }
        lines.push(trimmed.to_string());
        total += count + 1;
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if truncated && !lines.last().is_some_and(|l| l.ends_with('…')) {
        lines.push("…".to_string());
    }
    lines.join("\n")
}

pub fn parse_latest_release(
    raw_json: &str,
    current_version: &str,
    os: &str,
    arch: &str,
) -> Result<Option<ReleaseInfo>> {
    let rel: GithubRelease = serde_json::from_str(raw_json).context("解析版本 JSON 失败")?;
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    let Some(parsed) = parse_semver(&rel.tag_name) else {
        return Ok(None);
    };
    if !is_newer_version(current_version, &rel.tag_name) {
        return Ok(None);
    }
    let assets: Vec<ReleaseAsset> = rel
        .assets
        .into_iter()
        .map(|a| ReleaseAsset {
            name: a.name,
            download_url: a.browser_download_url,
            size: a.size,
        })
        .collect();
    let checksums_url = assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt") && is_https_url(&a.download_url))
        .map(|a| a.download_url.clone());
    let asset = select_platform_asset(&assets, os, arch);
    let html_url = if is_https_url(&rel.html_url) {
        rel.html_url
    } else {
        RELEASES_PAGE_URL.to_string()
    };
    let published_date = rel
        .published_at
        .as_deref()
        .and_then(|s| s.split('T').next())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let notes = summarize_release_notes(rel.body.as_deref().unwrap_or(""), 12, 600);
    Ok(Some(ReleaseInfo {
        version: parsed.to_string(),
        tag: rel.tag_name,
        notes,
        html_url,
        published_date,
        asset,
        checksums_url,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_assets() -> Vec<ReleaseAsset> {
        vec![
            ReleaseAsset {
                name: "SHA256SUMS.txt".into(),
                download_url: "https://example.com/SHA256SUMS.txt".into(),
                size: 286,
            },
            ReleaseAsset {
                name: "SunTools_0.2.0_aarch64.dmg".into(),
                download_url: "https://example.com/SunTools_0.2.0_aarch64.dmg".into(),
                size: 13_000_000,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_x64-portable.zip".into(),
                download_url: "https://example.com/suntools_0.2.0_x64-portable.zip".into(),
                size: 15_000_000,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_x64-setup.exe".into(),
                download_url: "https://example.com/suntools_0.2.0_x64-setup.exe".into(),
                size: 11_000_000,
            },
        ]
    }

    #[test]
    fn compares_semver_tags() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "V0.2.0"));
        assert!(is_newer_version("0.1.0", "1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert!(!is_newer_version("0.1.0", "v0.1.0-beta.1"));
        assert!(!is_newer_version("0.1.0", "invalid"));
    }

    #[test]
    fn picks_matching_platform_asset_and_rejects_http() {
        let assets = sample_assets();
        assert_eq!(
            select_platform_asset(&assets, "windows", "x86_64")
                .unwrap()
                .name,
            "suntools_0.2.0_x64-setup.exe"
        );
        assert_eq!(
            select_platform_asset(&assets, "macos", "aarch64")
                .unwrap()
                .name,
            "SunTools_0.2.0_aarch64.dmg"
        );
        assert!(select_platform_asset(&assets, "macos", "x86_64").is_none());

        let insecure = vec![ReleaseAsset {
            name: "suntools_0.2.0_x64-setup.exe".into(),
            download_url: "http://example.com/suntools_0.2.0_x64-setup.exe".into(),
            size: 100,
        }];
        assert!(select_platform_asset(&insecure, "windows", "x86_64").is_none());
    }

    #[test]
    fn parses_sha256sums_lines() {
        let sums = "2a81fb21664309ba8abec4e6132f2af9d5a09c8c3cdd4fc4dae29dcc6a5f2e91  SunTools_0.2.0_aarch64.dmg\r\n\
                    9CB05159DFEF578B90BBE3CD5D60E6E36AA0E81BC17BB14596F2F4BAD97E42F1 *./suntools_0.2.0_x64-setup.exe\n\
                    notahash  broken.exe\n";
        assert_eq!(
            parse_sha256_for_asset(sums, "suntools_0.2.0_x64-setup.exe").as_deref(),
            Some("9cb05159dfef578b90bbe3cd5d60e6e36aa0e81bc17bb14596f2f4bad97e42f1")
        );
        assert!(parse_sha256_for_asset(sums, "broken.exe").is_none());
        assert!(parse_sha256_for_asset(sums, "missing.exe").is_none());
    }

    #[test]
    fn rejects_unsafe_asset_filenames() {
        assert!(safe_asset_filename("suntools_0.2.0_x64-setup.exe").is_some());
        assert!(safe_asset_filename("../evil.exe").is_none());
        assert!(safe_asset_filename("dir/evil.exe").is_none());
        assert!(safe_asset_filename("dir\\evil.exe").is_none());
        assert!(safe_asset_filename("").is_none());
    }

    #[test]
    fn parses_latest_release_and_skips_draft_or_same_version() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "body": "\n- 新增自动更新\n- 修复图标\n",
            "html_url": "https://github.com/wangsunlight/SunTools/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-19T08:00:00Z",
            "assets": [
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/SHA256SUMS.txt", "size": 100},
                {"name": "suntools_0.2.0_x64-setup.exe", "browser_download_url": "https://example.com/suntools_0.2.0_x64-setup.exe", "size": 1024}
            ]
        }"#;
        let info = parse_latest_release(json, "0.1.0", "windows", "x86_64")
            .unwrap()
            .unwrap();
        assert_eq!(info.version, "0.2.0");
        assert_eq!(info.published_date.as_deref(), Some("2026-12-19"));
        assert_eq!(info.notes, "- 新增自动更新\n- 修复图标");
        assert!(info.checksums_url.is_some());
        assert_eq!(info.asset.unwrap().name, "suntools_0.2.0_x64-setup.exe");

        assert!(
            parse_latest_release(json, "0.2.0", "windows", "x86_64")
                .unwrap()
                .is_none()
        );
        let draft = json.replace("\"draft\": false", "\"draft\": true");
        assert!(
            parse_latest_release(&draft, "0.1.0", "windows", "x86_64")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn visible_badge_respects_skipped_version() {
        let mgr = UpdateManager::new();
        assert!(mgr.visible_badge(None).is_none());
        let info = ReleaseInfo {
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            notes: String::new(),
            html_url: RELEASES_PAGE_URL.into(),
            published_date: None,
            asset: None,
            checksums_url: None,
        };
        mgr.set_status_for_test(UpdateStatus::Available(info));
        assert_eq!(mgr.visible_badge(None).as_deref(), Some("新版本 v0.2.0"));
        assert!(mgr.visible_badge(Some("0.2.0")).is_none());
        assert_eq!(
            mgr.visible_badge(Some("0.1.9")).as_deref(),
            Some("新版本 v0.2.0")
        );
    }
}
