use crate::ui;
use anyhow::{Context, Result};
use async_channel::Sender;
use gpui_kit::*;
use image::{Frame, RgbaImage};
use raw_window_handle::HasWindowHandle;
use serde_json::Value;
use smallvec::smallvec;
use std::sync::{Arc, Mutex};
use suntools_capture::CapturedMonitor;
use suntools_core::{AppConfig, SunToolsEngine, ThemeMode};
use suntools_platform::AppPaths;
use suntools_search::{AppSearchProvider, FileSearchEngine};

/// Events sent from background OS hooks (hotkeys, tray menu, second instance) to GPUI's main loop.
#[derive(Debug, Clone)]
pub enum AppEvent {
    ToggleLauncher,
    ShowLauncher,
    StartScreenshot,
    OpenSettings,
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
    },
    Files {
        initial_query: Option<String>,
    },
    Timestamp,
}

impl ActiveTool {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Json { .. } => "JSON 工具",
            Self::Crypto { .. } => "加密解密与编解码",
            Self::Files { .. } => "极速文件搜索",
            Self::Timestamp => "时间戳转换",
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
                let tab = match payload.get("tab").and_then(|v| v.as_str()) {
                    Some("hash") => 1,
                    Some("cipher") => 2,
                    Some("jwt") => 3,
                    _ => 0,
                };
                Some(Self::Crypto {
                    initial_tab: tab,
                    initial: payload
                        .get("input")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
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
            "builtin.timestamp" => Some(Self::Timestamp),
            _ => None,
        }
    }
}

/// Shared mutable handles to open GPUI windows.
#[derive(Default)]
pub struct WindowRegistry {
    pub launcher: Option<AnyWindowHandle>,
    pub launcher_visible: bool,
    pub settings: Option<AnyWindowHandle>,
    pub screenshots: Vec<AnyWindowHandle>,
    /// Cached pending monitor frames for active screenshot session.
    pub captured_monitors: Vec<CapturedMonitor>,
}

/// Global application state accessible from any GPUI view via `cx.global::<AppState>()`.
#[derive(Clone)]
pub struct AppState {
    pub paths: Arc<AppPaths>,
    pub engine: Arc<SunToolsEngine>,
    pub apps: Arc<AppSearchProvider>,
    pub files: Arc<FileSearchEngine>,
    pub windows: Arc<Mutex<WindowRegistry>>,
    pub events_tx: Sender<AppEvent>,
}

impl Global for AppState {}

impl AppState {
    pub fn config(&self) -> AppConfig {
        self.engine.config()
    }

    pub fn save_config(&self, cfg: AppConfig, cx: &mut App) -> Result<()> {
        let prev = self.engine.config();
        self.engine.update_config(cfg.clone())?;
        apply_theme(cfg.theme, cx);
        self.files
            .set_use_everything(cfg.use_everything_if_available);
        if prev.index_roots != cfg.index_roots {
            self.files.set_roots(cfg.index_roots.clone());
        }
        if prev.auto_start != cfg.auto_start {
            let _ = sync_auto_launch(cfg.auto_start);
        }
        if prev.launcher_hotkey != cfg.launcher_hotkey
            || prev.screenshot_hotkey != cfg.screenshot_hotkey
        {
            let _ = self.events_tx.try_send(AppEvent::ReloadHotkeys);
        }
        Ok(())
    }

    pub fn emit(&self, ev: AppEvent) {
        let _ = self.events_tx.try_send(ev);
    }
}

pub fn apply_theme(mode: ThemeMode, cx: &mut App) {
    let is_dark = ui::apply_suntools_theme(mode, cx);
    if let Some(state) = cx.try_global::<AppState>().cloned() {
        let reg = state.windows.lock().unwrap();
        let launcher = reg.launcher;
        let settings = reg.settings;
        drop(reg);
        if let Some(h) = launcher {
            let _ = cx.update_window(h, |_, window, _| {
                apply_native_chrome(window, is_dark, true);
            });
        }
        if let Some(h) = settings {
            let _ = cx.update_window(h, |_, window, _| {
                apply_native_chrome(window, is_dark, true);
            });
        }
    }
    cx.refresh_windows();
}

pub fn apply_native_chrome(window: &Window, is_dark: bool, round_corners: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::apply_window_chrome(wh.as_raw(), is_dark, round_corners);
    }
}

pub fn sync_auto_launch(enabled: bool) -> Result<()> {
    let exe = std::env::current_exe().context("cannot resolve current executable")?;
    let exe_str = exe.to_string_lossy().to_string();
    let auto = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("SunTools")
        .set_app_path(&exe_str)
        .build()?;
    if enabled {
        auto.enable()?;
    } else if auto.is_enabled().unwrap_or(false) {
        auto.disable()?;
    }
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

/// Configures a GPUI `Window`'s underlying OS handle as a floating launcher window.
pub fn apply_launcher_native_style(window: &Window, is_dark: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        let raw = wh.as_raw();
        suntools_platform::configure_launcher_window(raw);
        suntools_platform::apply_window_chrome(raw, is_dark, true);
    }
}

/// Configures a GPUI `Window` as an overlay (pin or screenshot).
pub fn apply_overlay_native_style(window: &Window, screen_saver_level: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::configure_overlay_window(wh.as_raw(), screen_saver_level);
    }
}

pub fn set_native_visible(window: &Window, visible: bool, restore_prev: bool) {
    if let Ok(wh) = HasWindowHandle::window_handle(window) {
        suntools_platform::set_window_visible(wh.as_raw(), visible, restore_prev);
    }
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
