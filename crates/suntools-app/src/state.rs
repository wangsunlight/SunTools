use crate::ui;
use anyhow::{Context, Result};
use async_channel::Sender;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use raw_window_handle::HasWindowHandle;
use serde_json::Value;
use smallvec::smallvec;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use suntools_core::{AppConfig, SunToolsEngine, ThemeMode};
use suntools_platform::AppPaths;
use suntools_search::{AppSearchProvider, FileSearchEngine};
use suntools_tools::crypto_tool::EncodingKind;

/// Events sent from background OS hooks (hotkeys, tray menu, second instance) to GPUI's main loop.
#[derive(Debug, Clone)]
pub enum AppEvent {
    ToggleLauncher,
    ShowLauncher,
    OpenTool(ActiveTool),
    StartScreenshot,
    PinClipboard,
    ToggleAllPins,
    RestoreAllPinsClickThrough,
    RescanApps,
    OpenSettings,
    CheckForUpdates,
    UpdateStatusChanged,
    ReloadHotkeys,
    Quit,
}

/// Identifies a built-in full-panel tool view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveTool {
    Json {
        initial: Option<String>,
    },
    Crypto {
        initial_tab: usize,
        initial: Option<String>,
        initial_enc: Option<EncodingKind>,
    },
    Files {
        initial_query: Option<String>,
    },
    Timestamp {
        initial: Option<String>,
    },
    Regex {
        pattern: Option<String>,
        text: Option<String>,
    },
    Diff {
        left: Option<String>,
        right: Option<String>,
        json_mode: bool,
    },
    Settings,
}

impl ActiveTool {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Json { .. } => "JSON 格式化",
            Self::Crypto { .. } => "加密解密与编解码",
            Self::Files { .. } => "极速文件搜索",
            Self::Timestamp { .. } => "时间戳转换",
            Self::Regex { .. } => "正则测试",
            Self::Diff { .. } => "文本 / JSON 对比",
            Self::Settings => "偏好设置",
        }
    }

    pub fn from_feature(plugin_id: &str, payload: &Value) -> Option<Self> {
        match plugin_id {
            "builtin.json" => Some(Self::Json {
                initial: payload
                    .get("input")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
            }),
            "builtin.crypto" => {
                let query = payload
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let tab = match payload.get("tab").and_then(|v| v.as_str()) {
                    Some("hash") => 1,
                    Some("cipher") => 2,
                    Some("jwt") => 3,
                    Some("encode") => 0,
                    _ => infer_crypto_tab(&query),
                };
                let initial_enc = match payload.get("enc").and_then(|v| v.as_str()) {
                    Some("url") => Some(EncodingKind::Url),
                    Some("unicode") => Some(EncodingKind::Unicode),
                    Some("hex") => Some(EncodingKind::Hex),
                    Some("html") => Some(EncodingKind::Html),
                    Some("base64") => Some(EncodingKind::Base64),
                    _ if query == "url" => Some(EncodingKind::Url),
                    _ if query == "unicode" => Some(EncodingKind::Unicode),
                    _ if query == "hex" => Some(EncodingKind::Hex),
                    _ if query == "html" => Some(EncodingKind::Html),
                    _ => None,
                };
                Some(Self::Crypto {
                    initial_tab: tab,
                    initial: payload
                        .get("input")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                    initial_enc,
                })
            }
            "builtin.files" => Some(Self::Files {
                initial_query: payload
                    .get("query")
                    .and_then(|v| v.as_str())
                    .filter(|s| {
                        let l = s.to_ascii_lowercase();
                        !matches!(
                            l.as_str(),
                            "file" | "files" | "find" | "search" | "文件" | "搜索"
                        )
                    })
                    .map(ToString::to_string),
            }),
            "builtin.timestamp" => Some(Self::Timestamp {
                initial: payload
                    .get("input")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
            }),
            "builtin.regex" => Some(Self::Regex {
                pattern: payload
                    .get("pattern")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                text: payload
                    .get("input")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
            }),
            "builtin.diff" => Some(Self::Diff {
                left: payload
                    .get("left")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                right: payload
                    .get("right")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                json_mode: payload
                    .get("json_mode")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            }),
            _ => None,
        }
    }
}

fn infer_crypto_tab(lower_query: &str) -> usize {
    if lower_query.is_empty() {
        return 0;
    }
    if lower_query.contains("jwt") || lower_query.contains("token") {
        3
    } else if lower_query.contains("md5")
        || lower_query.contains("sha")
        || lower_query.contains("sm3")
        || lower_query.contains("hash")
        || lower_query.contains("crc")
        || lower_query.contains("哈希")
        || lower_query.contains("校验")
    {
        1
    } else if lower_query.contains("aes")
        || lower_query.contains("sm4")
        || lower_query.contains("chacha")
        || lower_query.contains("加密")
        || lower_query.contains("解密")
        || lower_query.contains("对称")
    {
        2
    } else {
        0
    }
}

/// Shared mutable handles to open GPUI windows.
#[derive(Default)]
pub struct WindowRegistry {
    pub launcher: Option<AnyWindowHandle>,
    pub launcher_view: Option<Entity<crate::launcher::LauncherView>>,
    pub launcher_visible: bool,
    /// Timestamp when the launcher was last hidden, used to prevent tray-click double bounce.
    pub last_hidden_at: Option<Instant>,
    /// Timestamp when the launcher was last shown, used to ignore transient blur and skip redundant re-centering.
    pub last_shown_at: Option<Instant>,
    pub settings: Option<AnyWindowHandle>,
    pub settings_view: Option<Entity<crate::views::SettingsView>>,
    pub detached: Vec<AnyWindowHandle>,
    pub screenshots: Vec<AnyWindowHandle>,
    pub pins: Vec<AnyWindowHandle>,
    pub pins_hidden: bool,
}

/// Global application state accessible from any GPUI view via `cx.global::<AppState>()`.
#[derive(Clone)]
pub struct AppState {
    pub paths: Arc<AppPaths>,
    pub engine: Arc<SunToolsEngine>,
    pub apps: Arc<AppSearchProvider>,
    pub files: Arc<FileSearchEngine>,
    pub windows: Arc<Mutex<WindowRegistry>>,
    pub hotkey_warnings: Arc<Mutex<Vec<String>>>,
    pub updater: crate::updater::UpdateManager,
    pub events_tx: Sender<AppEvent>,
}

impl Global for AppState {}

impl AppState {
    pub fn config(&self) -> AppConfig {
        self.engine.config()
    }

    pub fn save_config(&self, cfg: AppConfig, cx: &mut App) -> Result<()> {
        let prev = self.engine.config();
        save_with_auto_launch(prev.auto_start, cfg.auto_start, sync_auto_launch, || {
            self.engine.update_config(cfg.clone())
        })?;
        apply_theme(cfg.theme, cx);
        self.files
            .set_use_everything(cfg.use_everything_if_available);
        self.files.set_max_results(cfg.max_file_results);
        if prev.index_roots != cfg.index_roots || prev.ignored_index_dirs != cfg.ignored_index_dirs
        {
            self.files
                .set_scope(cfg.index_roots.clone(), cfg.ignored_index_dirs.clone());
        }
        if prev.extra_app_dirs != cfg.extra_app_dirs {
            self.apps.set_extra_dirs(cfg.extra_app_dirs.clone());
            let _ = self.events_tx.try_send(AppEvent::RescanApps);
        }
        if prev.launcher_hotkey != cfg.launcher_hotkey
            || prev.screenshot_hotkey != cfg.screenshot_hotkey
            || prev.pin_clipboard_hotkey != cfg.pin_clipboard_hotkey
        {
            let _ = self.events_tx.try_send(AppEvent::ReloadHotkeys);
        }
        cx.refresh_windows();
        Ok(())
    }

    pub fn emit(&self, ev: AppEvent) {
        let _ = self.events_tx.try_send(ev);
    }

    pub fn diagnostics_summary(&self) -> String {
        let cfg = self.config();
        let fs_status = self.files.status();
        let warns = self.hotkey_warnings.lock().unwrap().clone();
        let warn_str = if warns.is_empty() {
            "无".to_string()
        } else {
            warns.join("；")
        };
        format!(
            "SunTools v{}\nOS: {}\nApps indexed: {}\nFile backend: {} ({} items, indexing={})\nHotkeys: launcher={}, screenshot={}, pin_clipboard={}\nHotkey warnings: {}\nWindow width: {}px, max_file_results: {}\nData dir: {}\nLogs dir: {}",
            env!("CARGO_PKG_VERSION"),
            suntools_platform::os_version_summary(),
            self.apps.count(),
            fs_status.backend,
            fs_status.indexed_count,
            fs_status.indexing,
            AppConfig::display_hotkey(&cfg.launcher_hotkey),
            AppConfig::display_hotkey(&cfg.screenshot_hotkey),
            AppConfig::display_hotkey(&cfg.pin_clipboard_hotkey),
            warn_str,
            cfg.default_window_width as i32,
            cfg.max_file_results,
            self.paths.data_dir.display(),
            self.paths.logs_dir.display(),
        )
    }
}

pub fn apply_theme(mode: ThemeMode, cx: &mut App) {
    let is_dark = ui::apply_suntools_theme(mode, cx);
    cx.defer(move |cx| {
        if let Some(state) = cx.try_global::<AppState>().cloned() {
            let handles: Vec<AnyWindowHandle> = {
                let mut reg = state.windows.lock().unwrap();
                let mut list = Vec::new();
                if let Some(h) = reg.launcher {
                    list.push(h);
                }
                if let Some(h) = reg.settings {
                    list.push(h);
                }
                reg.detached
                    .retain(|h| cx.update_window(*h, |_, _, _| {}).is_ok());
                list.extend(reg.detached.iter().copied());
                list
            };
            for h in handles {
                let _ = cx.update_window(h, |_, window, _| {
                    apply_native_chrome(window, is_dark, true);
                });
            }
        }
        cx.refresh_windows();
    });
}

pub fn apply_native_chrome(window: &Window, is_dark: bool, round_corners: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::apply_window_chrome(wh.as_raw(), is_dark, round_corners);
    }
}

fn save_with_auto_launch(
    previous: bool,
    enabled: bool,
    sync: impl Fn(bool) -> Result<()>,
    save: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if previous == enabled {
        return save();
    }
    if let Err(err) = sync(enabled)
        .context("开机自启动未生效")
        .and_then(|_| save())
    {
        if let Err(rollback) = sync(previous) {
            anyhow::bail!("{err}，未能恢复系统自启动设置，请手动检查（{rollback}）");
        }
        return Err(err);
    }
    Ok(())
}

fn sync_auto_launch(enabled: bool) -> Result<()> {
    let exe = std::env::current_exe().context("cannot resolve current executable")?;
    let exe_str = exe.to_string_lossy().to_string();
    let auto = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("SunTools")
        .set_app_path(&exe_str)
        .set_args(&["--silent"])
        .build()?;
    if auto.is_enabled()? != enabled {
        if enabled {
            auto.enable()?;
        } else {
            auto.disable()?;
        }
    }
    anyhow::ensure!(auto.is_enabled()? == enabled, "系统未应用自启动设置");
    Ok(())
}

/// Converts a straight RGBA image into a GPUI `RenderImage` (performing the required RGBA -> BGRA swap).
pub fn rgba_to_render_image(src: &RgbaImage) -> Arc<RenderImage> {
    let bgra = suntools_capture::rgba_to_bgra(src);
    Arc::new(RenderImage::new(smallvec![Frame::new(bgra)]))
}

/// Writes UTF-8 text to the system clipboard.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    cb.set_text(text.to_string())
        .context("写入剪贴板文本失败")?;
    Ok(())
}

/// Reads UTF-8 text from the system clipboard.
pub fn read_text_from_clipboard() -> Result<String> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    cb.get_text().context("剪贴板中没有文本内容")
}

/// Reads UTF-8 text from the system clipboard only when non-empty and within `max_bytes`.
pub fn read_clipboard_text_bounded(max_bytes: usize) -> Option<String> {
    let txt = read_text_from_clipboard().ok()?;
    if txt.trim().is_empty() || txt.len() > max_bytes {
        return None;
    }
    Some(txt)
}

/// Reads an RGBA image from the system clipboard if present.
pub fn read_image_from_clipboard() -> Result<RgbaImage> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    let data = cb.get_image().context("剪贴板中没有图片内容")?;
    RgbaImage::from_raw(
        data.width as u32,
        data.height as u32,
        data.bytes.into_owned(),
    )
    .ok_or_else(|| anyhow::anyhow!("剪贴板图片缓冲区尺寸不匹配"))
}

/// Writes a straight RGBA image to the system clipboard.
pub fn copy_image_to_clipboard(img: &RgbaImage) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    let data = arboard::ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: std::borrow::Cow::Borrowed(img.as_raw()),
    };
    cb.set_image(data).context("写入剪贴板图片失败")?;
    Ok(())
}

pub fn raw_window_handle_of(window: &Window) -> Option<raw_window_handle::RawWindowHandle> {
    HasWindowHandle::window_handle(window)
        .ok()
        .map(|wh| wh.as_raw())
}

/// Runs a native OS window operation on GPUI's foreground executor *outside* `App`'s mutable
/// `RefCell` borrow so synchronous Win32 messages (`WM_MOVE`, `WM_ACTIVATE`, etc.) cannot re-enter.
pub fn run_native_deferred(
    window: &Window,
    cx: &App,
    f: impl FnOnce(raw_window_handle::RawWindowHandle) + 'static,
) {
    if let Some(raw) = raw_window_handle_of(window) {
        cx.foreground_executor()
            .spawn(async move {
                f(raw);
            })
            .detach();
    }
}

/// Configures a GPUI `Window`'s underlying OS handle as a floating launcher window.
pub fn apply_launcher_native_style(window: &Window, is_dark: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        let raw = wh.as_raw();
        suntools_platform::configure_launcher_window(raw);
        suntools_platform::apply_window_chrome(raw, is_dark, true);
    }
}

/// Configures a GPUI `Window` as an overlay (pin or screenshot).
#[cfg(not(target_os = "windows"))]
pub fn apply_overlay_native_style(window: &Window, screen_saver_level: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::configure_overlay_window(wh.as_raw(), screen_saver_level);
    }
}

pub fn set_native_click_through(window: &Window, enabled: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::set_window_click_through(wh.as_raw(), enabled);
    }
}

pub fn set_native_topmost(window: &Window, topmost: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::set_window_topmost(wh.as_raw(), topmost);
    }
}

/// Runs a blocking native `rfd` dialog on a fresh OS thread (so Windows COM initializes cleanly
/// as STA instead of colliding with an MTA worker thread) and returns the result asynchronously.
pub fn spawn_native_dialog<T, F>(f: F) -> async_channel::Receiver<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name("suntools-file-dialog".into())
        .spawn(move || {
            let _ = tx.send_blocking(f());
        })
        .ok();
    rx
}

pub fn set_native_opacity(window: &Window, opacity: f32) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::set_window_opacity(wh.as_raw(), opacity);
    }
}

/// Formats byte sizes cleanly for UI metadata.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx < UNITS.len() - 1 {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.1} {}", UNITS[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::save_with_auto_launch;
    use std::cell::Cell;

    #[test]
    fn failed_auto_start_does_not_persist_or_claim_success() {
        assert!(
            save_with_auto_launch(
                false,
                true,
                |enable| {
                    anyhow::ensure!(!enable, "denied");
                    Ok(())
                },
                || panic!("must not save")
            )
            .is_err()
        );
        let system = Cell::new(false);
        assert!(
            save_with_auto_launch(
                false,
                true,
                |enable| {
                    system.set(enable);
                    Ok(())
                },
                || {
                    assert!(system.get());
                    anyhow::bail!("storage error")
                }
            )
            .is_err()
        );
        assert!(!system.get());
    }
}
