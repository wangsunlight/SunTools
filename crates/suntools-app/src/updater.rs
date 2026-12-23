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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/wangsunlight/SunTools/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/wangsunlight/SunTools/releases";

const MAX_API_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
/// Per-chunk idle read timeout applied to blocking download reads (no hard total duration cap so
/// slow connections keep making progress, while stalled sockets fail within 30s).
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(30);
const STALE_INSTALLER_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STALE_PART_AGE: Duration = Duration::from_secs(60 * 60);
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
        expected_sha256: String,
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

#[derive(Default)]
struct ReleaseEtagCache {
    etag: Option<String>,
    cached: Option<Option<ReleaseInfo>>,
}

#[derive(Default)]
struct UpdateInner {
    status: UpdateStatus,
    generation: u64,
    last_events_tx: Option<Sender<AppEvent>>,
    etag_cache: ReleaseEtagCache,
}

/// Coordinates background update checks and verified installer downloads.
#[derive(Clone, Default)]
pub struct UpdateManager {
    inner: Arc<Mutex<UpdateInner>>,
    cancel_flag: Arc<AtomicBool>,
}

impl UpdateManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn status(&self) -> UpdateStatus {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .clone()
    }

    /// Compact link to an actionable, non-skipped update in Settings.
    pub fn visible_badge(&self, skipped_version: Option<&str>) -> Option<String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let st = &guard.status;
        let info = st.active_release()?;
        if matches!(st, UpdateStatus::Available(_))
            && skipped_version.is_some_and(|s| s == info.version)
        {
            return None;
        }
        let label = match st {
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
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.generation = guard.generation.wrapping_add(1);
        guard.status = next;
    }

    fn set_if_current(&self, token: u64, next: UpdateStatus, events_tx: &Sender<AppEvent>) -> bool {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.generation != token {
                return false;
            }
            guard.status = next;
        }
        let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
        true
    }

    /// Starts a background check against GitHub Releases. When `silent` is true (e.g. on startup),
    /// it only runs while status is `Idle` and leaves status unchanged on transient network errors.
    pub fn check(&self, events_tx: Sender<AppEvent>, silent: bool) {
        let (token, prev_status, cached_etag, cached_release) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if silent {
                if !matches!(guard.status, UpdateStatus::Idle) {
                    return;
                }
            } else if guard.status.is_busy() {
                return;
            }
            let prev = guard.status.clone();
            guard.generation = guard.generation.wrapping_add(1);
            guard.last_events_tx = Some(events_tx.clone());
            if !silent {
                guard.status = UpdateStatus::Checking;
            }
            (
                guard.generation,
                prev,
                guard.etag_cache.etag.clone(),
                guard.etag_cache.cached.clone(),
            )
        };
        if !silent {
            let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
        }
        let mgr = self.clone();
        let tx_for_err = events_tx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("suntools-update-check".into())
            .spawn(
                move || match fetch_latest_release(cached_etag.as_deref(), cached_release) {
                    Ok(FetchLatestResult::Updated { release, etag }) => {
                        {
                            let mut guard = mgr.inner.lock().unwrap_or_else(|e| e.into_inner());
                            guard.etag_cache.etag = etag;
                            guard.etag_cache.cached = Some(release.clone());
                        }
                        match release {
                            Some(info) => {
                                tracing::info!(
                                    "update available: v{} ({})",
                                    info.version,
                                    info.tag
                                );
                                mgr.set_if_current(
                                    token,
                                    UpdateStatus::Available(info),
                                    &events_tx,
                                );
                            }
                            None => {
                                let checked_at = Local::now().format("%H:%M").to_string();
                                mgr.set_if_current(
                                    token,
                                    UpdateStatus::UpToDate { checked_at },
                                    &events_tx,
                                );
                            }
                        }
                    }
                    Ok(FetchLatestResult::NotModified(release)) => match release {
                        Some(info) => {
                            mgr.set_if_current(token, UpdateStatus::Available(info), &events_tx);
                        }
                        None => {
                            let checked_at = Local::now().format("%H:%M").to_string();
                            mgr.set_if_current(
                                token,
                                UpdateStatus::UpToDate { checked_at },
                                &events_tx,
                            );
                        }
                    },
                    Err(err) => {
                        if silent {
                            tracing::debug!("silent update check failed: {err:#}");
                        } else {
                            tracing::warn!("update check failed: {err:#}");
                            mgr.set_if_current(
                                token,
                                UpdateStatus::Error(err.to_string()),
                                &events_tx,
                            );
                        }
                    }
                },
            )
        {
            tracing::warn!("failed to spawn update check thread: {err}");
            let fallback = if silent {
                prev_status
            } else {
                UpdateStatus::Error(format!("无法启动更新检查线程：{err}"))
            };
            self.set_if_current(token, fallback, &tx_for_err);
        }
    }

    /// Downloads the release installer into `updates_dir`, requiring a matching SHA-256 entry.
    pub fn download(&self, info: ReleaseInfo, updates_dir: PathBuf, events_tx: Sender<AppEvent>) {
        let Some(asset) = info.asset.clone() else {
            return;
        };
        if info
            .checksums_url
            .as_deref()
            .is_none_or(|u| !is_allowed_release_url(u))
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.status.is_busy() {
                guard.generation = guard.generation.wrapping_add(1);
                guard.status = UpdateStatus::Error(
                    "缺少可信的 SHA256SUMS.txt 校验文件，已拒绝内置下载".into(),
                );
                drop(guard);
                let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
            }
            return;
        }
        if !is_allowed_release_url(&asset.download_url) {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.status.is_busy() {
                guard.generation = guard.generation.wrapping_add(1);
                guard.status =
                    UpdateStatus::Error("下载地址不是受信任的 HTTPS 地址，已拒绝".into());
                drop(guard);
                let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);
            }
            return;
        }
        let token = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.status.is_busy() {
                return;
            }
            guard.generation = guard.generation.wrapping_add(1);
            guard.last_events_tx = Some(events_tx.clone());
            guard.status = UpdateStatus::Downloading {
                info: info.clone(),
                downloaded: 0,
                total: asset.size,
            };
            self.cancel_flag.store(false, Ordering::SeqCst);
            guard.generation
        };
        let _ = events_tx.try_send(AppEvent::UpdateStatusChanged);

        let mgr = self.clone();
        let tx_for_err = events_tx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("suntools-update-download".into())
            .spawn(
                move || match mgr.run_download(token, &info, &asset, &updates_dir, &events_tx) {
                    Ok(DownloadOutcome::Ready {
                        path,
                        expected_sha256,
                    }) => {
                        mgr.set_if_current(
                            token,
                            UpdateStatus::ReadyToInstall {
                                info,
                                path,
                                expected_sha256,
                            },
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
        {
            tracing::warn!("failed to spawn update download thread: {err}");
            self.set_if_current(
                token,
                UpdateStatus::Error(format!("无法启动下载线程：{err}")),
                &tx_for_err,
            );
        }
    }

    pub fn cancel_download(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        let notify = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let UpdateStatus::Downloading { info, .. } = &guard.status {
                let info = info.clone();
                guard.generation = guard.generation.wrapping_add(1);
                guard.status = UpdateStatus::Available(info);
                guard.last_events_tx.clone()
            } else {
                None
            }
        };
        if let Some(tx) = notify {
            let _ = tx.try_send(AppEvent::UpdateStatusChanged);
        }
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
        let part_path = updates_dir.join(format!("{filename}.{token}.part"));
        cleanup_updates_dir_inner(updates_dir, Some(&filename), false);

        let sums_url = info
            .checksums_url
            .as_deref()
            .context("缺少 SHA256SUMS.txt，无法校验安装包")?;
        if !is_allowed_release_url(sums_url) {
            bail!("校验文件地址不是受信任的 HTTPS 地址，已拒绝");
        }
        let sums_text = fetch_text_bounded(sums_url, MAX_CHECKSUMS_BYTES)
            .context("无法下载 SHA256SUMS.txt 校验文件")?;
        let expected_sha = parse_sha256_for_asset(&sums_text, &asset.name)
            .with_context(|| format!("校验文件中未找到 {filename} 的哈希值"))?;

        // Reuse an already-downloaded file only when its SHA-256 matches the published checksum.
        if final_path.is_file()
            && sha256_file(&final_path).is_ok_and(|actual| actual == expected_sha)
        {
            return Ok(DownloadOutcome::Ready {
                path: final_path,
                expected_sha256: expected_sha,
            });
        }

        if self.is_cancelled(token) {
            return Ok(DownloadOutcome::Cancelled);
        }

        let client = shared_client()?;
        // Do NOT set a hard total request `.timeout(...)` on the download request: `shared_client`
        // configures a 30s per-read timeout so slow connections keep streaming while stalled sockets
        // fail promptly.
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
                    if !self.set_if_current(
                        token,
                        UpdateStatus::Downloading {
                            info: info.clone(),
                            downloaded,
                            total: total.max(downloaded),
                        },
                        events_tx,
                    ) {
                        return Ok(());
                    }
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

        if !self.set_if_current(
            token,
            UpdateStatus::Verifying { info: info.clone() },
            events_tx,
        ) {
            let _ = fs::remove_file(&part_path);
            return Ok(DownloadOutcome::Cancelled);
        }
        finish_download(
            &part_path,
            final_path,
            &expected_sha,
            &hex::encode(hasher.finalize()),
        )
    }

    fn is_cancelled(&self, token: u64) -> bool {
        self.cancel_flag.load(Ordering::SeqCst)
            || self
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .generation
                != token
    }
}

fn finish_download(
    part: &Path,
    destination: PathBuf,
    expected: &str,
    actual: &str,
) -> Result<DownloadOutcome> {
    if actual != expected {
        let _ = fs::remove_file(part);
        bail!("校验失败：文件 SHA-256 不匹配，已拒绝安装");
    }
    if destination.exists() {
        fs::remove_file(&destination).context("无法替换旧安装包")?;
    }
    fs::rename(part, &destination).context("保存安装包失败")?;
    Ok(DownloadOutcome::Ready {
        path: destination,
        expected_sha256: expected.to_string(),
    })
}

enum DownloadOutcome {
    Ready {
        path: PathBuf,
        expected_sha256: String,
    },
    Cancelled,
}

/// Removes leftover `.part` files and outdated installer packages from `updates_dir`.
/// Safe to invoke once on startup before any download begins.
pub fn cleanup_stale_files(updates_dir: &Path) {
    cleanup_updates_dir_inner(updates_dir, None, true);
}

fn cleanup_updates_dir_inner(updates_dir: &Path, keep_filename: Option<&str>, startup: bool) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if keep_filename.is_some_and(|keep| name_str == keep) {
            continue;
        }
        let path = entry.path();
        let age = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok());
        let is_part = name_str.ends_with(".part");
        let should_remove = if is_part {
            startup || age.is_some_and(|d| d >= STALE_PART_AGE)
        } else if keep_filename.is_some() {
            // Before starting a new download, prune older cached packages of previous versions.
            true
        } else {
            age.is_some_and(|d| d >= STALE_INSTALLER_AGE)
        };
        if should_remove {
            let _ = fs::remove_file(path);
        }
    }
}

/// Re-verifies an installer's canonical location (must reside inside `updates_dir`) and SHA-256
/// digest right before execution to guard against TOCTOU replacement.
pub fn verify_installer_before_launch(
    path: &Path,
    expected_sha256: &str,
    updates_dir: &Path,
) -> Result<PathBuf> {
    let expected = expected_sha256.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("缺少有效的 SHA-256 校验值，已拒绝执行");
    }
    let meta = fs::symlink_metadata(path).context("找不到已下载的安装包")?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        bail!("安装包路径无效或为符号链接，已拒绝执行");
    }
    let canon_dir = fs::canonicalize(updates_dir).context("更新缓存目录无效")?;
    let canon_path = fs::canonicalize(path).context("无法解析安装包真实路径")?;
    if !canon_path.starts_with(&canon_dir) {
        bail!("安装包不在更新缓存目录内，已拒绝执行");
    }
    let actual = sha256_file(&canon_path).context("安装前重新校验 SHA-256 失败")?;
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("安装前二次校验失败：文件 SHA-256 不匹配，已拒绝执行");
    }
    Ok(canon_path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallPreparation {
    /// Windows executable installer verified; caller should release tray/hotkeys/single-instance
    /// locks and then call `launch_installer` before quitting.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    QuitAndLaunch(PathBuf),
    /// Portable zip or macOS DMG already opened/revealed in the OS; keep SunTools running.
    OpenedExternally,
}

/// Verifies the installer in a background thread and either opens non-quitting packages (`.zip`/DMG)
/// immediately or returns `InstallPreparation::QuitAndLaunch` for Windows in-place installers so
/// the main loop can release file locks before launching NSIS.
pub fn prepare_installer_launch(
    path: &Path,
    expected_sha256: &str,
    updates_dir: &Path,
) -> Result<InstallPreparation> {
    let verified = verify_installer_before_launch(path, expected_sha256, updates_dir)?;
    let ext = verified
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "zip" {
        suntools_platform::reveal_in_file_manager(&verified)?;
        return Ok(InstallPreparation::OpenedExternally);
    }

    #[cfg(target_os = "windows")]
    {
        Ok(InstallPreparation::QuitAndLaunch(verified))
    }

    #[cfg(target_os = "macos")]
    {
        let target = verified.to_string_lossy();
        suntools_platform::open_target(&target).context("无法打开 DMG 安装包")?;
        Ok(InstallPreparation::OpenedExternally)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        suntools_platform::reveal_in_file_manager(&verified)?;
        Ok(InstallPreparation::OpenedExternally)
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_installer_args(path: &Path) -> &'static [&'static str] {
    let is_nsis_setup = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with("-setup.exe"));
    if is_nsis_setup {
        // Passive in-place upgrade for cargo-packager NSIS installers:
        // - `/P`: passive progress UI only (skips the uninstall/reinstall wizard and overwrites in place)
        // - `/R`: automatically relaunch SunTools once overwriting completes
        // - `/NS`: preserve existing shortcuts without recreating deleted desktop shortcuts
        &["/P", "/R", "/NS"]
    } else {
        &[]
    }
}

/// Verifies and opens or executes an update package. Returns `Ok(true)` when SunTools should quit
/// immediately so the launched installer can replace the running executable cleanly.
pub fn launch_installer(path: &Path, expected_sha256: &str, updates_dir: &Path) -> Result<bool> {
    let verified = verify_installer_before_launch(path, expected_sha256, updates_dir)?;
    let ext = verified
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "zip" {
        suntools_platform::reveal_in_file_manager(&verified)?;
        return Ok(false);
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new(&verified)
            .args(windows_installer_args(&verified))
            .spawn()
            .context("无法启动安装程序")?;
        Ok(true)
    }

    #[cfg(target_os = "macos")]
    {
        let target = verified.to_string_lossy();
        suntools_platform::open_target(&target).context("无法打开 DMG 安装包")?;
        Ok(false)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        suntools_platform::reveal_in_file_manager(&verified)?;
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
    reqwest::Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some())
}

fn is_allowed_release_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "github.com"
        || h.ends_with(".github.com")
        || h == "githubusercontent.com"
        || h.ends_with(".githubusercontent.com")
}

fn is_allowed_release_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .is_ok_and(|u| u.scheme() == "https" && u.host_str().is_some_and(is_allowed_release_host))
}

// Lazily initialize and reuse a single TLS/HTTP connection pool for update checks and downloads.
// ClientBuilder::timeout applies per blocking operation (30s idle chunk read timeout with no hard
// total duration cap for downloads), while metadata requests pass explicit 15s total timeouts.
fn shared_client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("重定向次数过多");
        }
        let next = attempt.url();
        if next.scheme() != "https" {
            return attempt.error("拒绝重定向到非 HTTPS 地址");
        }
        if !next.host_str().is_some_and(is_allowed_release_host) {
            return attempt.error("拒绝重定向到不受信任的域名");
        }
        attempt.follow()
    });
    let client = Client::builder()
        .user_agent(format!("SunTools/{CURRENT_VERSION}"))
        .connect_timeout(Duration::from_secs(12))
        .timeout(DOWNLOAD_READ_TIMEOUT)
        .redirect(redirect_policy)
        .build()
        .context("无法初始化网络客户端")?;
    Ok(CLIENT.get_or_init(|| client))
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

enum FetchLatestResult {
    Updated {
        release: Option<ReleaseInfo>,
        etag: Option<String>,
    },
    NotModified(Option<ReleaseInfo>),
}

fn fetch_latest_release(
    etag: Option<&str>,
    cached: Option<Option<ReleaseInfo>>,
) -> Result<FetchLatestResult> {
    let client = shared_client()?;
    let mut req = client
        .get(LATEST_RELEASE_API)
        .timeout(Duration::from_secs(15))
        .header("Accept", "application/vnd.github+json");
    if let Some(tag) = etag {
        req = req.header("If-None-Match", tag);
    }
    let resp = req.send().map_err(friendly_request_error)?;
    let status = resp.status();
    if status.as_u16() == 304
        && let Some(prev) = cached
    {
        return Ok(FetchLatestResult::NotModified(prev));
    }
    if status.as_u16() == 404 {
        return Ok(FetchLatestResult::Updated {
            release: None,
            etag: None,
        });
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        bail!("GitHub API 请求受限，请稍后重试或前往发布页");
    }
    if !status.is_success() {
        bail!("检查更新失败（HTTP {}）", status.as_u16());
    }
    let next_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut raw = Vec::new();
    resp.take((MAX_API_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .context("读取版本信息失败")?;
    if raw.len() > MAX_API_RESPONSE_BYTES {
        bail!("GitHub API 响应体积超出安全限制");
    }
    let body = String::from_utf8(raw).context("版本信息编码无效")?;
    let release = parse_latest_release_with_portable(
        &body,
        CURRENT_VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH,
        is_windows_portable_install(),
    )?;
    Ok(FetchLatestResult::Updated {
        release,
        etag: next_etag,
    })
}

fn fetch_text_bounded(url: &str, max_bytes: usize) -> Result<String> {
    let client = shared_client()?;
    let resp = client
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .map_err(friendly_request_error)?;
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
        || trimmed.ends_with('.')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
    {
        return None;
    }
    // Reject Windows reserved device names (with or without extensions, e.g. CON, NUL.exe, COM1).
    let stem = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Detects whether a Windows executable directory belongs to a portable installation rather than
/// an NSIS setup installation (conservative fallback: treats directories without an NSIS
/// `unins*.exe` uninstaller or with an explicit portable marker as portable).
#[cfg(any(target_os = "windows", test))]
fn detect_windows_portable_dir(exe_dir: &Path) -> bool {
    if exe_dir.join(".portable").exists() || exe_dir.join("portable").exists() {
        return true;
    }
    let has_uninstaller = fs::read_dir(exe_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let Ok(ft) = entry.file_type() else {
                return false;
            };
            if !ft.is_file() {
                return false;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            lower.starts_with("unins") && lower.ends_with(".exe")
        });
    !has_uninstaller
}

fn is_windows_portable_install() -> bool {
    #[cfg(target_os = "windows")]
    {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(detect_windows_portable_dir))
            .unwrap_or(true)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn is_x86_32_name(lower: &str) -> bool {
    lower.contains("i686")
        || lower.contains("i386")
        || (lower.contains("x86") && !lower.contains("x86_64"))
}

#[cfg(test)]
pub fn select_platform_asset(
    assets: &[ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<ReleaseAsset> {
    select_platform_asset_with_portable(assets, os, arch, false)
}

pub fn select_platform_asset_with_portable(
    assets: &[ReleaseAsset],
    os: &str,
    arch: &str,
    prefer_portable: bool,
) -> Option<ReleaseAsset> {
    let https_assets: Vec<&ReleaseAsset> = assets
        .iter()
        .filter(|a| {
            is_allowed_release_url(&a.download_url) && safe_asset_filename(&a.name).is_some()
        })
        .collect();
    let find = |pred: &dyn Fn(&str) -> bool| -> Option<ReleaseAsset> {
        https_assets
            .iter()
            .find(|a| pred(&a.name.to_ascii_lowercase()))
            .map(|a| (*a).clone())
    };

    match (os, arch) {
        ("windows", "x86_64") if prefer_portable => {
            find(&|n| n.ends_with("-portable.zip") && (n.contains("x64") || n.contains("x86_64")))
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-portable.zip")
                            && !n.contains("arm64")
                            && !n.contains("aarch64")
                            && !is_x86_32_name(n)
                    })
                })
        }
        ("windows", "x86_64") => {
            find(&|n| n.ends_with("-setup.exe") && (n.contains("x64") || n.contains("x86_64")))
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-setup.exe")
                            && !n.contains("arm64")
                            && !n.contains("aarch64")
                            && !is_x86_32_name(n)
                    })
                })
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-portable.zip") && (n.contains("x64") || n.contains("x86_64"))
                    })
                })
        }
        ("windows", "aarch64") if prefer_portable => find(&|n| {
            n.ends_with("-portable.zip") && (n.contains("arm64") || n.contains("aarch64"))
        })
        .or_else(|| {
            find(&|n| {
                n.ends_with("-portable.zip")
                    && !n.contains("x64")
                    && !n.contains("x86_64")
                    && !is_x86_32_name(n)
            })
        }),
        ("windows", "aarch64") => {
            find(&|n| n.ends_with("-setup.exe") && (n.contains("arm64") || n.contains("aarch64")))
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-setup.exe")
                            && !n.contains("x64")
                            && !n.contains("x86_64")
                            && !is_x86_32_name(n)
                    })
                })
                .or_else(|| {
                    find(&|n| {
                        n.ends_with("-portable.zip")
                            && (n.contains("arm64") || n.contains("aarch64"))
                    })
                })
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
        let Some(hash) = parts.next().map(str::trim) else {
            continue;
        };
        let Some(rest) = parts
            .next()
            .map(|s| s.trim().trim_start_matches('*'))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let file = rest.strip_prefix("./").unwrap_or(rest);
        if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && file == target {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn is_macos_install_note_heading(trimmed: &str) -> bool {
    if !trimmed.starts_with('#') {
        return false;
    }
    let heading = trimmed.trim_start_matches('#').trim().to_ascii_lowercase();
    heading.contains("macos install note") || heading.contains("macos 安装说明")
}

pub fn summarize_release_notes(body: &str, max_lines: usize, max_chars: usize) -> String {
    let mut lines = Vec::new();
    let mut total = 0usize;
    let mut truncated = false;
    let mut skip_section = false;
    let mut in_code_fence = false;

    for raw in body.replace("\r\n", "\n").lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            if skip_section {
                continue;
            }
        }
        if !in_code_fence {
            if is_macos_install_note_heading(trimmed) {
                skip_section = true;
                continue;
            }
            if skip_section {
                if trimmed.starts_with('#') || trimmed == "---" || trimmed == "***" {
                    skip_section = false;
                    if trimmed == "---" || trimmed == "***" {
                        continue;
                    }
                } else {
                    continue;
                }
            }
        } else if skip_section {
            continue;
        }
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

#[cfg(test)]
pub fn parse_latest_release(
    raw_json: &str,
    current_version: &str,
    os: &str,
    arch: &str,
) -> Result<Option<ReleaseInfo>> {
    parse_latest_release_with_portable(raw_json, current_version, os, arch, false)
}

pub fn parse_latest_release_with_portable(
    raw_json: &str,
    current_version: &str,
    os: &str,
    arch: &str,
    prefer_portable: bool,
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
        .find(|a| {
            a.name.eq_ignore_ascii_case("SHA256SUMS.txt") && is_allowed_release_url(&a.download_url)
        })
        .map(|a| a.download_url.clone());
    let asset = checksums_url
        .as_ref()
        .and_then(|_| select_platform_asset_with_portable(&assets, os, arch, prefer_portable));
    let html_url = if is_allowed_release_url(&rel.html_url) {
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
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/SHA256SUMS.txt".into(),
                size: 286,
            },
            ReleaseAsset {
                name: "SunTools_0.2.0_aarch64.dmg".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/SunTools_0.2.0_aarch64.dmg".into(),
                size: 13_000_000,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_x64-portable.zip".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_x64-portable.zip".into(),
                size: 15_000_000,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_x64-setup.exe".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_x64-setup.exe".into(),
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
            download_url: "http://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_x64-setup.exe".into(),
            size: 100,
        }];
        assert!(select_platform_asset(&insecure, "windows", "x86_64").is_none());

        let untrusted = vec![ReleaseAsset {
            name: "suntools_0.2.0_x64-setup.exe".into(),
            download_url: "https://evil.example.com/suntools_0.2.0_x64-setup.exe".into(),
            size: 100,
        }];
        assert!(select_platform_asset(&untrusted, "windows", "x86_64").is_none());

        // Windows x86_64 fallback must NOT select an arm64 installer.
        let arm_only = vec![ReleaseAsset {
            name: "suntools_0.2.0_arm64-setup.exe".into(),
            download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_arm64-setup.exe".into(),
            size: 100,
        }];
        assert!(select_platform_asset(&arm_only, "windows", "x86_64").is_none());
        assert!(select_platform_asset(&arm_only, "windows", "aarch64").is_some());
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
    fn mismatched_download_never_replaces_cached_file() {
        let dir = std::env::temp_dir().join(format!(
            "suntools-update-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let final_file = dir.join("fixture.bin");
        let part = dir.join("fixture.part");
        fs::write(&final_file, b"old").unwrap();
        fs::write(&part, b"new").unwrap();
        let digest = sha256_file(&part).unwrap();
        assert!(finish_download(&part, final_file.clone(), &"0".repeat(64), &digest).is_err());
        assert!(!part.exists());
        assert_eq!(fs::read(&final_file).unwrap(), b"old");
        fs::write(&part, b"new").unwrap();
        let expected =
            parse_sha256_for_asset(&format!("{digest}  fixture.bin"), "fixture.bin").unwrap();
        assert!(
            matches!(finish_download(&part, final_file.clone(), &expected, &digest).unwrap(), DownloadOutcome::Ready { path, expected_sha256 } if path == final_file && expected_sha256 == expected)
        );
        assert_eq!(fs::read(&final_file).unwrap(), b"new");
        fs::remove_file(final_file).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn rejects_unsafe_asset_filenames() {
        assert!(safe_asset_filename("suntools_0.2.0_x64-setup.exe").is_some());
        assert!(safe_asset_filename("../evil.exe").is_none());
        assert!(safe_asset_filename("dir/evil.exe").is_none());
        assert!(safe_asset_filename("dir\\evil.exe").is_none());
        assert!(safe_asset_filename("evil.exe:ads").is_none());
        assert!(safe_asset_filename("CON.exe").is_none());
        assert!(safe_asset_filename("nul").is_none());
        assert!(safe_asset_filename("trailing.").is_none());
        assert!(safe_asset_filename("").is_none());
    }

    #[test]
    fn summarize_release_notes_strips_macos_install_note_section() {
        let body = "\
### macOS 安装说明 / macOS Install Note
当前 macOS `.dmg` 仅含免费 ad-hoc 签名。
```bash
# comment inside fence should stay skipped
xattr -dr com.apple.quarantine /Applications/SunTools.app
```

## What's Changed
- 修复单实例 IPC
- 新增剪贴板脱敏";
        let notes = summarize_release_notes(body, 12, 600);
        assert!(!notes.contains("quarantine"));
        assert!(notes.contains("What's Changed"));
        assert!(notes.contains("修复单实例 IPC"));
    }

    #[test]
    fn silent_check_does_not_overwrite_ready_to_install() {
        let mgr = UpdateManager::new();
        let (tx, _rx) = async_channel::unbounded();
        let info = ReleaseInfo {
            version: "0.2.0".into(),
            tag: "v0.2.0".into(),
            notes: String::new(),
            html_url: RELEASES_PAGE_URL.into(),
            published_date: None,
            asset: None,
            checksums_url: None,
        };
        mgr.set_status_for_test(UpdateStatus::ReadyToInstall {
            info,
            path: PathBuf::from("installer.exe"),
            expected_sha256: "0".repeat(64),
        });
        mgr.check(tx, true);
        assert!(matches!(mgr.status(), UpdateStatus::ReadyToInstall { .. }));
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
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/SHA256SUMS.txt", "size": 100},
                {"name": "suntools_0.2.0_x64-setup.exe", "browser_download_url": "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_x64-setup.exe", "size": 1024}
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
        let missing = json.replace("SHA256SUMS.txt", "notes.txt");
        let release = parse_latest_release(&missing, "0.1.0", "windows", "x86_64")
            .unwrap()
            .unwrap();
        assert!(release.checksums_url.is_none());
        assert!(release.asset.is_none());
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

    #[test]
    fn windows_installer_args_enables_passive_in_place_upgrade_for_nsis_setup() {
        assert_eq!(
            windows_installer_args(Path::new(r"C:\cache\suntools_0.1.4_x64-setup.exe")),
            &["/P", "/R", "/NS"]
        );
        assert_eq!(
            windows_installer_args(Path::new("SunTools_0.1.4_ARM64-SETUP.EXE")),
            &["/P", "/R", "/NS"]
        );
        assert!(windows_installer_args(Path::new("suntools_0.1.4_x64-portable.zip")).is_empty());
        assert!(windows_installer_args(Path::new("custom.exe")).is_empty());
    }

    #[test]
    fn parses_sha256sums_skipping_non_kv_separator_lines() {
        let sums = "---\nSIGNATURE_HEADER\n\
            9CB05159DFEF578B90BBE3CD5D60E6E36AA0E81BC17BB14596F2F4BAD97E42F1  suntools_0.2.0_x64-setup.exe\n";
        assert_eq!(
            parse_sha256_for_asset(sums, "suntools_0.2.0_x64-setup.exe").as_deref(),
            Some("9cb05159dfef578b90bbe3cd5d60e6e36aa0e81bc17bb14596f2f4bad97e42f1")
        );
    }

    #[test]
    fn windows_portable_and_aarch64_asset_selection_behave_safely() {
        let assets = sample_assets();
        // Portable x64 must prefer portable zip and not silently choose -setup.exe.
        assert_eq!(
            select_platform_asset_with_portable(&assets, "windows", "x86_64", true)
                .unwrap()
                .name,
            "suntools_0.2.0_x64-portable.zip"
        );
        // When only -setup.exe exists, portable mode refuses to run NSIS setup.
        let setup_only = vec![assets[3].clone()];
        assert!(
            select_platform_asset_with_portable(&setup_only, "windows", "x86_64", true).is_none()
        );

        // Windows aarch64 must reject i686/x86 installers and fall back to arm64 portable zip.
        let x86_and_arm_zip = vec![
            ReleaseAsset {
                name: "suntools_0.2.0_i686-setup.exe".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_i686-setup.exe".into(),
                size: 100,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_x86-setup.exe".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_x86-setup.exe".into(),
                size: 100,
            },
            ReleaseAsset {
                name: "suntools_0.2.0_arm64-portable.zip".into(),
                download_url: "https://github.com/wangsunlight/SunTools/releases/download/v0.2.0/suntools_0.2.0_arm64-portable.zip".into(),
                size: 100,
            },
        ];
        assert_eq!(
            select_platform_asset(&x86_and_arm_zip, "windows", "aarch64")
                .unwrap()
                .name,
            "suntools_0.2.0_arm64-portable.zip"
        );

        let dir = tempfile::tempdir().unwrap();
        assert!(detect_windows_portable_dir(dir.path()));
        fs::write(dir.path().join("uninstall.exe"), b"nsis").unwrap();
        assert!(!detect_windows_portable_dir(dir.path()));
        fs::write(dir.path().join(".portable"), b"").unwrap();
        assert!(detect_windows_portable_dir(dir.path()));
    }

    #[test]
    fn verify_installer_before_launch_blocks_tampering_and_outside_paths() {
        let updates = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let valid_file = updates.path().join("suntools_0.2.0_x64-setup.exe");
        let outside_file = outside.path().join("suntools_0.2.0_x64-setup.exe");
        fs::write(&valid_file, b"legit-installer").unwrap();
        fs::write(&outside_file, b"legit-installer").unwrap();
        let digest = sha256_file(&valid_file).unwrap();

        // Matching file inside updates_dir succeeds.
        assert!(verify_installer_before_launch(&valid_file, &digest, updates.path()).is_ok());

        // Matching file outside updates_dir is rejected.
        assert!(verify_installer_before_launch(&outside_file, &digest, updates.path()).is_err());

        // Tampered file inside updates_dir is rejected (TOCTOU protection).
        fs::write(&valid_file, b"tampered-installer").unwrap();
        assert!(verify_installer_before_launch(&valid_file, &digest, updates.path()).is_err());
    }

    #[test]
    fn cleanup_stale_files_removes_leftover_parts_on_startup() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("suntools.1.part");
        let pkg = dir.path().join("suntools_0.2.0_x64-setup.exe");
        fs::write(&part, b"partial").unwrap();
        fs::write(&pkg, b"fresh").unwrap();
        cleanup_stale_files(dir.path());
        assert!(!part.exists());
        assert!(pkg.exists());
    }
}
