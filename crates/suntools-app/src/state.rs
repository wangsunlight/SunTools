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
use suntools_search::AppSearchProvider;
use suntools_tools::crypto_tool::EncodingKind;

/// Events sent from background OS hooks (hotkeys, tray menu, second instance) to GPUI's main loop.
#[derive(Debug, Clone)]
pub enum AppEvent {
    ToggleLauncher,
    ShowLauncher,
    OpenTool(ActiveTool),
    StartScreenshot,
    PinClipboard,
    PinCommand(u64, crate::views::pin::PinCommand),
    ToggleAllPins,
    AppsRefreshed,
    OpenSettings,
    CheckForUpdates,
    UpdateStatusChanged,
    LaunchInstallerAndQuit {
        path: std::path::PathBuf,
        expected_sha256: String,
    },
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
    Timestamp {
        initial: Option<String>,
    },
    Cron {
        initial: Option<String>,
    },
    Ip {
        initial: Option<String>,
    },
    Curl {
        initial: Option<String>,
    },
    Qr {
        initial: Option<String>,
        scan: bool,
    },
    Password,
    Settings,
    PluginDetail {
        title: String,
        content: String,
        copy_text: Option<String>,
    },
}

impl ActiveTool {
    pub fn title(&self) -> &str {
        match self {
            Self::Json { .. } => "JSON 格式化",
            Self::Crypto { .. } => "加密解密与编解码",
            Self::Timestamp { .. } => "时间戳转换",
            Self::Cron { .. } => "Cron 表达式",
            Self::Ip { .. } => "IP 地址查询",
            Self::Curl { .. } => "cURL 请求",
            Self::Qr { .. } => "二维码",
            Self::Password => "密码生成",
            Self::Settings => "偏好设置",
            Self::PluginDetail { title, .. } => title.as_str(),
        }
    }

    pub fn from_feature(item: &suntools_plugin::SearchItem) -> Option<Self> {
        let entry = suntools_plugin::builtin::entry(&item.plugin_id, &item.feature_code)?;
        Self::from_route(entry.route, &item.payload)
    }

    pub fn from_route(route: suntools_plugin::builtin::ToolRoute, payload: &Value) -> Option<Self> {
        use suntools_plugin::builtin::ToolRoute::*;
        let initial = payload
            .get("input")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let crypto = |initial_tab, initial_enc| Self::Crypto {
            initial_tab,
            initial: initial.clone(),
            initial_enc,
        };
        Some(match route {
            Json => Self::Json { initial },
            Timestamp => Self::Timestamp { initial },
            Cron => Self::Cron { initial },
            Ip => Self::Ip { initial },
            Curl => Self::Curl { initial },
            Crypto => crypto(0, None),
            Hash => crypto(1, None),
            Cipher => crypto(2, None),
            Jwt => crypto(3, None),
            Base64 => crypto(0, Some(EncodingKind::Base64)),
            Hex => crypto(0, Some(EncodingKind::Hex)),
            Html => crypto(0, Some(EncodingKind::Html)),
            Url => crypto(0, Some(EncodingKind::Url)),
            Unicode => crypto(0, Some(EncodingKind::Unicode)),
            Qr => Self::Qr {
                initial,
                scan: payload
                    .get("query")
                    .and_then(Value::as_str)
                    .is_some_and(|q| {
                        q.eq_ignore_ascii_case("qrscan")
                            || ["扫码", "扫描", "解析", "识别"]
                                .iter()
                                .any(|word| q.contains(word))
                    }),
            },
            Password => Self::Password,
            Screenshot => return None,
        })
    }
}

pub(crate) type QrCaptureResult = std::result::Result<RgbaImage, &'static str>;

/// Shared mutable handles to open GPUI windows.
#[derive(Default)]
pub struct WindowRegistry {
    pub launcher: Option<AnyWindowHandle>,
    pub launcher_view: Option<Entity<crate::launcher::LauncherView>>,
    pub launcher_opening: bool,
    pub launcher_visible: bool,
    /// Timestamp when the launcher was last hidden, used for compositor settle and tray debounce.
    pub last_hidden_at: Option<Instant>,
    /// True only when the most recent hide came from window blur (used to debounce tray-click reopen
    /// without swallowing a quick hotkey reopen after an explicit `Esc` dismiss).
    pub last_hidden_by_blur: bool,
    /// Timestamp when the launcher was last shown, used to ignore transient blur and skip redundant re-centering.
    pub last_shown_at: Option<Instant>,
    pub settings: Option<AnyWindowHandle>,
    pub settings_opening: bool,
    pub detached: Vec<AnyWindowHandle>,
    pub screenshots: Vec<(
        AnyWindowHandle,
        WeakEntity<crate::views::ScreenshotOverlayView>,
    )>,
    pub screenshot_epoch: u64,
    pub pending_screenshots: usize,
    /// Last confirmed screenshot selection (in-memory only, never written to disk), paired with
    /// the monitor's physical origin so pressing `R` before selecting can repeat the previous crop.
    pub last_screenshot_selection: Option<((i32, i32), suntools_capture::Rect2D)>,
    /// A single return channel shared by every monitor in the current QR selection.
    pub qr_capture: Option<Sender<QrCaptureResult>>,
    pub pins: Vec<(AnyWindowHandle, WeakEntity<crate::views::PinView>)>,
    pub pins_hidden: bool,
}

impl WindowRegistry {
    pub fn finish_qr_capture(&mut self, result: QrCaptureResult) {
        if let Some(tx) = self.qr_capture.take() {
            let _ = tx.try_send(result);
        }
    }

    pub fn invalidate_screenshots(&mut self) -> Vec<AnyWindowHandle> {
        self.screenshot_epoch = self.screenshot_epoch.wrapping_add(1);
        self.pending_screenshots = 0;
        // Dropping an unanswered sender signals cancellation to the originating window.
        self.qr_capture = None;
        std::mem::take(&mut self.screenshots)
            .into_iter()
            .map(|(h, _)| h)
            .collect()
    }
}

/// Shared mutex that always recovers from poisoning so a panic in one callback
/// never cascades into subsequent hotkey, tray, or window events.
pub struct SharedMutex<T>(Arc<Mutex<T>>);

impl<T> Clone for SharedMutex<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Default> Default for SharedMutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> SharedMutex<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(value)))
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Global application state accessible from any GPUI view via `cx.global::<AppState>()`.
#[derive(Clone)]
pub struct AppState {
    pub paths: Arc<AppPaths>,
    pub engine: Arc<SunToolsEngine>,
    pub apps: Arc<AppSearchProvider>,
    pub scanner: Option<std::sync::mpsc::SyncSender<()>>,
    pub windows: SharedMutex<WindowRegistry>,
    pub hotkey_warnings: SharedMutex<Vec<String>>,
    pub updater: crate::updater::UpdateManager,
    pub events_tx: Sender<AppEvent>,
}

impl Global for AppState {}

impl AppState {
    pub fn config(&self) -> AppConfig {
        self.engine.config()
    }

    pub fn rescan_apps(&self) -> Result<(), &'static str> {
        use std::sync::mpsc::TrySendError;
        match self.scanner.as_ref().map(|tx| tx.try_send(())) {
            Some(Ok(()) | Err(TrySendError::Full(()))) => Ok(()),
            _ => Err("应用扫描服务不可用，请重启 SunTools 后重试"),
        }
    }

    pub fn save_config(&self, cfg: AppConfig, cx: &mut App) -> Result<()> {
        let prev = self.engine.config();
        let persist = || {
            save_with_auto_launch(prev.auto_start, cfg.auto_start, sync_auto_launch, || {
                self.engine.update_config(cfg.clone())
            })
        };
        if prev.launcher_hotkey != cfg.launcher_hotkey
            || prev.screenshot_hotkey != cfg.screenshot_hotkey
            || prev.pin_clipboard_hotkey != cfg.pin_clipboard_hotkey
            || !self.hotkey_warnings.lock().is_empty()
        {
            use crate::hotkeys::HotkeyController;
            anyhow::ensure!(
                cx.has_global::<HotkeyController>(),
                "全局热键不可用，请重启后重试"
            );
            let warnings =
                cx.global_mut::<HotkeyController>()
                    .apply_config(Some(&prev), &cfg, persist)?;
            *self.hotkey_warnings.lock() = warnings;
        } else {
            persist()?;
        }
        if prev.theme != cfg.theme {
            apply_theme(cfg.theme, cx);
        }
        if prev.default_window_width != cfg.default_window_width
            || prev.default_tool_height != cfg.default_tool_height
            || prev.pinned_home_items != cfg.pinned_home_items
        {
            // Embedded settings may still be updating inside the launcher window.
            let windows = self.windows.clone();
            cx.defer(move |cx| {
                let target = {
                    let reg = windows.lock();
                    reg.launcher.zip(reg.launcher_view.clone())
                };
                if let Some((handle, view)) = target {
                    let _ = cx.update_window(handle, |_, w, cx| {
                        view.update(cx, |v, cx| {
                            v.clamp_home_focus(cx);
                            v.sync_window_size(w, true, cx);
                            cx.notify();
                        });
                    });
                }
            });
        }
        if prev.extra_app_dirs != cfg.extra_app_dirs {
            self.apps.set_extra_dirs(cfg.extra_app_dirs);
            if let Err(err) = self.rescan_apps() {
                tracing::warn!("{err}");
            }
        }
        cx.refresh_windows();
        Ok(())
    }

    pub fn emit(&self, ev: AppEvent) {
        let _ = self.events_tx.try_send(ev);
    }

    pub fn diagnostics_summary(&self) -> String {
        let cfg = self.config();
        let warns = self.hotkey_warnings.lock().clone();
        let warn_str = if warns.is_empty() {
            "无".to_string()
        } else {
            warns.join("；")
        };
        format!(
            "SunTools v{}\nOS: {}\nApps indexed: {}\nHotkeys: launcher={}, screenshot={}, pin_clipboard={}\nHotkey warnings: {}\nWindow width: {}px\nData dir: {}\nLogs dir: {}",
            env!("CARGO_PKG_VERSION"),
            suntools_platform::os_version_summary(),
            self.apps.count(),
            AppConfig::display_hotkey(&cfg.launcher_hotkey),
            AppConfig::display_hotkey(&cfg.screenshot_hotkey),
            AppConfig::display_hotkey(&cfg.pin_clipboard_hotkey),
            warn_str,
            cfg.default_window_width as i32,
            self.paths.data_dir.display(),
            self.paths.logs_dir.display(),
        )
    }
}

pub fn apply_theme(mode: ThemeMode, cx: &mut App) {
    let is_dark = ui::apply_suntools_theme(mode, cx);
    apply_theme_to_windows(is_dark, cx);
}

pub fn apply_theme_with_appearance(
    mode: ThemeMode,
    appearance: Option<WindowAppearance>,
    cx: &mut App,
) {
    let is_dark = ui::apply_suntools_theme_with_appearance(mode, appearance, cx);
    apply_theme_to_windows(is_dark, cx);
}

fn apply_theme_to_windows(is_dark: bool, cx: &mut App) {
    cx.defer(move |cx| {
        if let Some(state) = cx.try_global::<AppState>().cloned() {
            // Snapshot handles and release the registry lock BEFORE calling `cx.update_window`
            // so any window callback that touches `state.windows` cannot deadlock on the main thread.
            let (launcher, settings, detached) = {
                let reg = state.windows.lock();
                (reg.launcher, reg.settings, reg.detached.clone())
            };
            if let Some(h) = launcher {
                let _ = cx.update_window(h, |_, window, _| {
                    apply_native_theme_chrome(window, is_dark);
                });
            }
            if let Some(h) = settings {
                let _ = cx.update_window(h, |_, window, _| {
                    apply_native_theme_chrome(window, is_dark);
                });
            }
            let mut dead_detached = Vec::new();
            for h in detached {
                if cx
                    .update_window(h, |_, window, _| {
                        apply_native_theme_chrome(window, is_dark);
                    })
                    .is_err()
                {
                    dead_detached.push(h);
                }
            }
            if !dead_detached.is_empty() {
                state
                    .windows
                    .lock()
                    .detached
                    .retain(|h| !dead_detached.contains(h));
            }
        }
        cx.refresh_windows();
    });
}

pub fn apply_native_chrome(window: &Window, is_dark: bool, round_corners: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        let raw = wh.as_raw();
        suntools_platform::apply_window_chrome(raw, is_dark, round_corners);
        suntools_platform::apply_window_icon(raw);
    }
}

fn apply_native_theme_chrome(window: &Window, is_dark: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::apply_window_chrome(wh.as_raw(), is_dark, true);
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
    let mut builder = auto_launch::AutoLaunchBuilder::new();
    builder
        .set_app_name("SunTools")
        .set_app_path(&exe_str)
        .set_args(&["--silent"]);
    #[cfg(target_os = "windows")]
    builder.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    let auto = builder.build()?;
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

/// Converts an owned straight RGBA image into a GPUI `RenderImage` in place with zero full-frame copy.
pub fn into_render_image(src: RgbaImage) -> Arc<RenderImage> {
    let bgra = suntools_capture::rgba_to_bgra_in_place(src);
    Arc::new(RenderImage::new(smallvec![Frame::new(bgra)]))
}

/// Wraps an owned top-down BGRA8 buffer directly into a GPUI `RenderImage` with zero copy or swap.
pub fn bgra_into_render_image(bgra: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(smallvec![Frame::new(bgra)]))
}

/// Converts a single-frame BGRA `RenderImage` back into a straight RGBA8 `RgbaImage` on demand
/// (for clipboard copy, file save, or OCR without retaining a duplicate uncompressed CPU copy).
pub fn render_image_to_rgba(src: &RenderImage) -> Result<RgbaImage> {
    let sz = src.size(0);
    let w = u32::try_from(sz.width.0).context("图像宽度无效")?;
    let h = u32::try_from(sz.height.0).context("图像高度无效")?;
    let bytes = src
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("图像帧缓冲区不可用"))?;
    suntools_capture::bgra_bytes_to_rgba(bytes, w, h)
}

/// Rotates a single-frame BGRA `RenderImage` 90° clockwise directly in BGRA pixel space
/// (zero RGBA<->BGRA swizzle and fresh independent `ImageId`).
pub fn rotate_render_image_90(src: &RenderImage) -> Result<Arc<RenderImage>> {
    let sz = src.size(0);
    let w = u32::try_from(sz.width.0).context("图像宽度无效")?;
    let h = u32::try_from(sz.height.0).context("图像高度无效")?;
    let bytes = src
        .as_bytes(0)
        .ok_or_else(|| anyhow::anyhow!("图像帧缓冲区不可用"))?;
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图像尺寸溢出"))?;
    anyhow::ensure!(bytes.len() >= expected, "图像帧缓冲区长度不足");
    let view = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(w, h, &bytes[..expected])
        .ok_or_else(|| anyhow::anyhow!("图像帧缓冲区尺寸不匹配"))?;
    let rotated = image::imageops::rotate90(&view);
    Ok(bgra_into_render_image(rotated))
}

/// Clones the BGRA pixels of a single-frame `RenderImage` into a fresh `RenderImage` with its own
/// independent `ImageId`, so releasing the original window's image never evicts a detached copy.
pub fn clone_render_image(src: &RenderImage) -> Option<Arc<RenderImage>> {
    let sz = src.size(0);
    let w = u32::try_from(sz.width.0).ok()?;
    let h = u32::try_from(sz.height.0).ok()?;
    let bytes = src.as_bytes(0)?;
    let buf = RgbaImage::from_raw(w, h, bytes.to_vec())?;
    Some(bgra_into_render_image(buf))
}

static LAST_SELF_COPIED: Mutex<Option<[u8; 32]>> = Mutex::new(None);

pub(crate) fn text_fingerprint(text: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes()).into()
}

fn record_self_copied(text: Option<&str>) {
    *LAST_SELF_COPIED.lock().unwrap_or_else(|e| e.into_inner()) = text.map(text_fingerprint);
}

/// Ignore the most recent text written to the clipboard by SunTools.
pub fn is_self_copied(fp: [u8; 32]) -> bool {
    let mut last = LAST_SELF_COPIED.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(fp) {
        return true;
    }
    // Seeing different text ends this copy. An external app may later copy
    // the same text again and should receive a new suggestion.
    *last = None;
    false
}

/// Writes UTF-8 text to the system clipboard and records its fingerprint to suppress self-echo.
pub fn copy_text_to_clipboard(text: &str) -> Result<()> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    cb.set_text(text.to_string())
        .context("写入剪贴板文本失败")?;
    record_self_copied(Some(text));
    Ok(())
}

/// Reads UTF-8 text from the system clipboard.
pub fn read_text_from_clipboard() -> Result<String> {
    let mut cb = arboard::Clipboard::new().context("无法访问系统剪贴板")?;
    cb.get_text().context("剪贴板中没有文本内容")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardTextResult {
    Text(String),
    Empty,
    TooLarge,
}

/// Reads UTF-8 text from the system clipboard, distinguishing empty/missing text from oversized text.
/// Uses a native zero-copy-oversized precheck on Windows before falling back to `arboard`.
pub fn read_clipboard_text_checked(max_bytes: usize) -> ClipboardTextResult {
    if let Some(native) = suntools_platform::read_clipboard_text_bounded_native(max_bytes) {
        return match native {
            suntools_platform::BoundedClipboardText::Text(txt) => ClipboardTextResult::Text(txt),
            suntools_platform::BoundedClipboardText::Empty => ClipboardTextResult::Empty,
            suntools_platform::BoundedClipboardText::TooLarge => ClipboardTextResult::TooLarge,
        };
    }
    let Ok(txt) = read_text_from_clipboard() else {
        return ClipboardTextResult::Empty;
    };
    if txt.trim().is_empty() {
        ClipboardTextResult::Empty
    } else if txt.len() > max_bytes {
        ClipboardTextResult::TooLarge
    } else {
        ClipboardTextResult::Text(txt)
    }
}

/// Reads UTF-8 text from the system clipboard only when non-empty and within `max_bytes`.
#[cfg_attr(test, allow(dead_code))]
pub fn read_clipboard_text_bounded(max_bytes: usize) -> Option<String> {
    match read_clipboard_text_checked(max_bytes) {
        ClipboardTextResult::Text(txt) => Some(txt),
        ClipboardTextResult::Empty | ClipboardTextResult::TooLarge => None,
    }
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
    record_self_copied(None);
    Ok(())
}

pub fn raw_window_handle_of(window: &Window) -> Option<raw_window_handle::RawWindowHandle> {
    HasWindowHandle::window_handle(window)
        .ok()
        .map(|wh| wh.as_raw())
}

/// Resolves a live `RawWindowHandle` from an `AnyWindowHandle` immediately before executing `f`
/// outside `App`'s mutable `RefCell` borrow. Returns `false` if the window was already closed,
/// ensuring a raw OS handle is never captured across `.await` points.
pub fn with_live_raw_handle(
    handle: AnyWindowHandle,
    cx: &mut AsyncApp,
    f: impl FnOnce(raw_window_handle::RawWindowHandle),
) -> bool {
    let raw = cx
        .update_window(handle, |_, window, _| raw_window_handle_of(window))
        .ok()
        .flatten();
    if let Some(raw) = raw {
        f(raw);
        true
    } else {
        false
    }
}

/// Runs a native OS window operation on GPUI's foreground executor *outside* `App`'s mutable
/// `RefCell` borrow, re-verifying window liveness via `AnyWindowHandle` right before the OS call.
pub fn run_native_deferred(
    window: &Window,
    cx: &App,
    f: impl FnOnce(raw_window_handle::RawWindowHandle) + 'static,
) {
    run_native_for_handle(window.window_handle(), cx, f);
}

/// Schedules a native OS window operation for `handle` on the foreground executor, skipping it
/// cleanly if `handle` was closed before the task runs.
pub fn run_native_for_handle(
    handle: AnyWindowHandle,
    cx: &App,
    f: impl FnOnce(raw_window_handle::RawWindowHandle) + 'static,
) {
    cx.spawn(async move |cx| {
        with_live_raw_handle(handle, cx, f);
    })
    .detach();
}

/// Configures a GPUI `Window`'s underlying OS handle as a floating launcher window.
pub fn apply_launcher_native_style(window: &Window, is_dark: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        let raw = wh.as_raw();
        suntools_platform::configure_launcher_window(raw);
        suntools_platform::apply_window_chrome(raw, is_dark, true);
        suntools_platform::apply_window_icon(raw);
    }
}

/// Configures a GPUI `Window` as an overlay (pin or screenshot).
#[cfg(not(target_os = "windows"))]
pub fn apply_overlay_native_style(window: &Window, screen_saver_level: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::configure_overlay_window(wh.as_raw(), screen_saver_level);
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

/// Runs a native file/folder dialog on a dedicated STA thread, temporarily dropping always-on-top
/// while embedded in the launcher and restoring it afterwards only when the launcher is still visible.
pub fn run_embedded_dialog<V, T, F, OnDone>(
    embedded: bool,
    window: &mut Window,
    cx: &mut gpui_kit::Context<V>,
    dialog: F,
    on_done: OnDone,
) where
    V: 'static,
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    OnDone: FnOnce(
            &mut V,
            std::result::Result<T, async_channel::RecvError>,
            &mut Window,
            &mut gpui_kit::Context<V>,
        ) + 'static,
{
    if embedded {
        set_native_topmost(window, false);
    }
    let rx = spawn_native_dialog(dialog);
    cx.spawn_in(window, async move |this, cx| {
        let result = rx.recv().await;
        let _ = this.update_in(cx, |view, window, cx| {
            if embedded && cx.global::<AppState>().windows.lock().launcher_visible {
                set_native_topmost(window, true);
            }
            on_done(view, result, window, cx);
        });
    })
    .detach();
}

/// Runs a blocking native shell or OS action on a dedicated OS thread (away from GPUI's UI thread
/// and mutable `App` borrow, and isolated from MTA worker pools so Windows COM STA initializes
/// cleanly) and returns a future resolving to its result.
pub fn spawn_shell_action<T, F>(
    f: F,
) -> impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    let spawn_err = std::thread::Builder::new()
        .name("suntools-shell-action".into())
        .spawn(move || {
            let _ = tx.send_blocking(f());
        })
        .err();
    async move {
        if let Some(err) = spawn_err {
            return Err(anyhow::anyhow!("无法启动后台操作：{err}"));
        }
        rx.recv()
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("后台操作意外中断")))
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
    use super::{is_self_copied, record_self_copied, save_with_auto_launch};
    use std::cell::Cell;

    #[test]
    fn self_copied_fingerprint_tracks_latest_text() {
        record_self_copied(None);
        assert!(!is_self_copied(super::text_fingerprint("hello")));
        record_self_copied(Some("hello"));
        assert!(is_self_copied(super::text_fingerprint("hello")));
        assert!(!is_self_copied(super::text_fingerprint("world")));
        assert!(!is_self_copied(super::text_fingerprint("hello")));
        record_self_copied(None);
        assert!(!is_self_copied(super::text_fingerprint("hello")));
    }

    #[test]
    fn shared_mutex_recovers_from_poison() {
        let mutex = super::SharedMutex::new(41usize);
        let cloned = mutex.clone();
        let _ = std::thread::spawn(move || {
            let mut guard = cloned.lock();
            *guard = 42;
            panic!("simulated callback panic");
        })
        .join();
        assert_eq!(*mutex.lock(), 42);
    }

    #[test]
    fn spawn_shell_action_runs_on_a_separate_os_thread() {
        let caller = std::thread::current().id();
        let fut = super::spawn_shell_action(|| Ok(std::thread::current().id()));
        let worker = smol::block_on(fut).unwrap();
        assert_ne!(worker, caller);

        let fut = super::spawn_shell_action::<(), _>(|| anyhow::bail!("shell failed"));
        let err = smol::block_on(fut).unwrap_err();
        assert!(err.to_string().contains("shell failed"));
    }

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

    #[test]
    fn render_image_rgba_roundtrip_and_90_deg_rotation_preserve_channels() {
        // 2x1 straight RGBA image: left pixel = red, right pixel = blue-green translucent.
        let mut src = image::RgbaImage::new(2, 1);
        src.put_pixel(0, 0, image::Rgba([220, 30, 10, 255]));
        src.put_pixel(1, 0, image::Rgba([10, 180, 240, 200]));

        let render = super::into_render_image(src);
        let back = super::render_image_to_rgba(&render).unwrap();
        assert_eq!(back.dimensions(), (2, 1));
        assert_eq!(back.get_pixel(0, 0).0, [220, 30, 10, 255]);
        assert_eq!(back.get_pixel(1, 0).0, [10, 180, 240, 200]);

        // Rotating 90° clockwise maps (0,0) -> (0,0) and (1,0) -> (0,1) on a 1x2 image.
        let rotated = super::rotate_render_image_90(&render).unwrap();
        let rot_rgba = super::render_image_to_rgba(&rotated).unwrap();
        assert_eq!(rot_rgba.dimensions(), (1, 2));
        assert_eq!(rot_rgba.get_pixel(0, 0).0, [220, 30, 10, 255]);
        assert_eq!(rot_rgba.get_pixel(0, 1).0, [10, 180, 240, 200]);
    }
}
