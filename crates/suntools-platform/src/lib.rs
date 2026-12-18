#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use anyhow::Result;
use directories::ProjectDirs;
use raw_window_handle::RawWindowHandle;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Represents an installed desktop application discovered on the host OS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub localized_name: Option<String>,
    pub launch_path: PathBuf,
    pub icon_path: Option<PathBuf>,
    /// True for virtual shell apps (e.g. Windows UWP/MSIX `shell:AppsFolder\...`) without a direct file path.
    #[serde(default)]
    pub is_virtual: bool,
}

/// Represents a file or directory returned by the file search engine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub ext: String,
    pub size: u64,
    pub modified_at: i64,
    pub is_dir: bool,
}

/// Built-in OS-level quick commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemAction {
    LockScreen,
    Sleep,
    EmptyTrash,
    ToggleDarkMode,
    ToggleHiddenFiles,
    Restart,
    Shutdown,
}

/// Status of OS privacy permissions required by advanced features (mainly macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionStatus {
    pub screen_recording: bool,
    pub accessibility: bool,
}

/// Resolves standard per-user data, logs, and cache directories for SunTools.
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub db_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let proj = ProjectDirs::from("dev", "suntools", "SunTools")
            .ok_or_else(|| anyhow::anyhow!("unable to determine standard user data directory"))?;
        let data_dir = proj.data_dir().to_path_buf();
        let logs_dir = data_dir.join("logs");
        let cache_dir = proj.cache_dir().to_path_buf();
        let icons_dir = cache_dir.join("icons");
        let db_path = data_dir.join("suntools.db");
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(&logs_dir)?;
        std::fs::create_dir_all(&icons_dir)?;
        Ok(Self {
            data_dir,
            logs_dir,
            cache_dir,
            icons_dir,
            db_path,
        })
    }
}

/// Computes a deterministic 64-bit FNV-1a hash for icon cache filenames.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Returns default directories indexed by the built-in Windows file indexer.
pub fn default_index_roots() -> Vec<PathBuf> {
    let Some(user_dirs) = directories::UserDirs::new() else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for dir in [
        user_dirs.desktop_dir(),
        user_dirs.document_dir(),
        user_dirs.download_dir(),
        user_dirs.picture_dir(),
    ]
    .into_iter()
    .flatten()
    {
        if dir.exists() {
            roots.push(dir.to_path_buf());
        }
    }
    roots
}

/// Configures a native window to behave as a floating Spotlight-like overlay
/// (hidden from taskbar/Dock, always-on-top, visible over full-screen spaces on macOS).
pub fn configure_launcher_window(handle: RawWindowHandle) {
    #[cfg(target_os = "windows")]
    windows::configure_launcher_window(handle);
    #[cfg(target_os = "macos")]
    macos::configure_launcher_window(handle);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = handle;
}

/// Applies native dark-mode titlebar and Windows 11 DWM rounded corners (no-op on macOS).
pub fn apply_window_chrome(handle: RawWindowHandle, is_dark: bool, round_corners: bool) {
    #[cfg(target_os = "windows")]
    windows::apply_window_chrome(handle, is_dark, round_corners);
    #[cfg(not(target_os = "windows"))]
    let _ = (handle, is_dark, round_corners);
}

/// Configures a window as an always-on-top pin window or fullscreen screenshot overlay.
pub fn configure_overlay_window(handle: RawWindowHandle, screen_saver_level: bool) {
    #[cfg(target_os = "windows")]
    windows::configure_overlay_window(handle, screen_saver_level);
    #[cfg(target_os = "macos")]
    macos::configure_overlay_window(handle, screen_saver_level);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, screen_saver_level);
}

/// Switches a Windows overlay/pin window to a frameless `WS_POPUP` and pins it to exact physical
/// virtual-screen coordinates (bypassing `SetWindowPlacement` workspace clamping and mixed-DPI
/// `WM_DPICHANGED` resizing). Must be called outside GPUI's mutable `App` borrow.
pub fn set_overlay_physical_bounds(
    handle: RawWindowHandle,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    activate: bool,
) {
    #[cfg(target_os = "windows")]
    windows::set_overlay_physical_bounds(handle, x, y, width, height, activate);
    #[cfg(not(target_os = "windows"))]
    let _ = (handle, x, y, width, height, activate);
}

/// Returns the mouse cursor position in physical virtual-screen coordinates on Windows.
pub fn cursor_screen_position() -> Option<(i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        windows::cursor_screen_position()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Enables or disables mouse click-through on an overlay/pin window.
pub fn set_window_click_through(handle: RawWindowHandle, enabled: bool) {
    #[cfg(target_os = "windows")]
    windows::set_window_click_through(handle, enabled);
    #[cfg(target_os = "macos")]
    macos::set_window_click_through(handle, enabled);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, enabled);
}

/// Sets native window opacity in `[0.2, 1.0]` (used by pinned screenshot windows).
pub fn set_window_opacity(handle: RawWindowHandle, opacity: f32) {
    let clamped = opacity.clamp(0.2, 1.0);
    #[cfg(target_os = "windows")]
    windows::set_window_opacity(handle, clamped);
    #[cfg(target_os = "macos")]
    macos::set_window_opacity(handle, clamped);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, clamped);
}

/// Toggles always-on-top window flag on Windows (temporarily dropped while native file dialogs run).
pub fn set_window_topmost(handle: RawWindowHandle, topmost: bool) {
    #[cfg(target_os = "windows")]
    windows::set_window_topmost(handle, topmost);
    #[cfg(not(target_os = "windows"))]
    let _ = (handle, topmost);
}

/// Keeps a window inside its nearest monitor's work area, optionally centering it.
pub fn position_window_in_work_area(handle: RawWindowHandle, center: bool) {
    #[cfg(target_os = "windows")]
    windows::position_window_in_work_area(handle, center);
    #[cfg(not(target_os = "windows"))]
    let _ = (handle, center);
}

/// Moves a window horizontally centered onto the monitor currently holding the mouse cursor,
/// placed at `top_ratio` (e.g. `0.26`) down from the top of that monitor's work area.
pub fn position_window_on_cursor_monitor(handle: RawWindowHandle, top_ratio: f32) {
    let ratio = top_ratio.clamp(0.05, 0.5);
    #[cfg(target_os = "windows")]
    windows::position_window_on_cursor_monitor(handle, ratio);
    #[cfg(target_os = "macos")]
    macos::position_window_on_cursor_monitor(handle, ratio);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, ratio);
}

/// Shows or hides a native window and focuses/restores the previous foreground app when appropriate.
pub fn set_window_visible(handle: RawWindowHandle, visible: bool, restore_previous_focus: bool) {
    #[cfg(target_os = "windows")]
    windows::set_window_visible(handle, visible, restore_previous_focus);
    #[cfg(target_os = "macos")]
    macos::set_window_visible(handle, visible, restore_previous_focus);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, visible, restore_previous_focus);
}

/// Remembers the currently active external window/app right before showing the launcher.
pub fn capture_previous_foreground() {
    #[cfg(target_os = "windows")]
    windows::capture_previous_foreground();
    #[cfg(target_os = "macos")]
    macos::capture_previous_foreground();
}

/// Returns the executable/application name of the previously active external foreground window.
pub fn previous_foreground_app_name() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows::previous_foreground_app_name()
    }
    #[cfg(target_os = "macos")]
    {
        macos::previous_foreground_app_name()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

/// Returns true if the current system clipboard is marked sensitive/excluded by a password manager.
pub fn is_clipboard_concealed() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_clipboard_concealed()
    }
    #[cfg(target_os = "macos")]
    {
        macos::is_clipboard_concealed()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

fn ignored_source(sources: impl IntoIterator<Item = String>, ignored: &[String]) -> bool {
    sources.into_iter().any(|source| {
        let name = source.to_lowercase();
        ignored.iter().any(|rule| {
            let rule = rule.trim().to_lowercase();
            let rule = rule.strip_suffix(".exe").unwrap_or(&rule);
            !rule.is_empty() && name.contains(rule)
        })
    })
}

/// Use both the last foreground app and the actual clipboard owner when available.
pub fn clipboard_source_ignored(ignored: &[String]) -> bool {
    if ignored.is_empty() {
        return false;
    }
    #[cfg(target_os = "windows")]
    let owner = windows::clipboard_owner_app_name();
    #[cfg(not(target_os = "windows"))]
    let owner = None;
    ignored_source(
        [owner, previous_foreground_app_name()]
            .into_iter()
            .flatten(),
        ignored,
    )
}

/// Discovers installed desktop applications using default locations only.
pub fn scan_applications(icons_dir: &Path) -> Vec<AppEntry> {
    scan_applications_with_dirs(icons_dir, &[])
}

/// Discovers installed desktop applications plus user-specified extra directories,
/// caching extracted PNG icons into `icons_dir`.
pub fn scan_applications_with_dirs(icons_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<AppEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::scan_applications(icons_dir, extra_dirs)
    }
    #[cfg(target_os = "macos")]
    {
        macos::scan_applications(icons_dir, extra_dirs)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (icons_dir, extra_dirs);
        Vec::new()
    }
}

/// Returns true if Voidtools Everything is currently running on Windows.
pub fn is_everything_available() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_everything_available()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Queries Voidtools Everything via IPC on Windows (`None` if unavailable or failed).
pub fn query_everything(query: &str, max_results: usize) -> Option<Vec<FileEntry>> {
    #[cfg(target_os = "windows")]
    {
        windows::query_everything(query, max_results)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (query, max_results);
        None
    }
}

/// Queries macOS Spotlight (`mdfind`). Returns `None` on other platforms.
pub fn query_spotlight(
    query: &str,
    ext_filter: Option<&str>,
    max_results: usize,
    cancel: &AtomicBool,
) -> Option<Vec<FileEntry>> {
    #[cfg(target_os = "macos")]
    {
        macos::query_spotlight(query, ext_filter, max_results, cancel)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (query, ext_filter, max_results, cancel);
        None
    }
}

/// Opens a file, application, or URL using the OS default handler.
pub fn open_target(target: &str) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::open_target(target)
    }
    #[cfg(target_os = "macos")]
    {
        macos::open_target(target)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        anyhow::bail!("open_target unsupported on this platform: {target}")
    }
}

/// Launches an application with elevated privileges on Windows (falls back to `open_target` elsewhere).
pub fn open_target_as_admin(target: &str) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::open_target_as_admin(target)
    }
    #[cfg(not(target_os = "windows"))]
    {
        open_target(target)
    }
}

/// Reveals a file or directory in Explorer (Windows) or Finder (macOS).
pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::reveal_in_file_manager(path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::reveal_in_file_manager(path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        anyhow::bail!(
            "reveal_in_file_manager unsupported on this platform: {}",
            path.display()
        )
    }
}

/// Executes a system-level quick command.
pub fn execute_system_action(action: SystemAction) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::execute_system_action(action)
    }
    #[cfg(target_os = "macos")]
    {
        macos::execute_system_action(action)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        anyhow::bail!("system action {action:?} unsupported on this platform")
    }
}

/// Runs offline OS-native OCR on a straight RGBA8 image buffer.
pub fn recognize_text(rgba: &[u8], width: u32, height: u32) -> Result<String> {
    if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
        anyhow::bail!("图片尺寸无效");
    }
    #[cfg(target_os = "windows")]
    {
        windows::recognize_text(rgba, width, height)
    }
    #[cfg(target_os = "macos")]
    {
        macos::recognize_text(rgba, width, height)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (rgba, width, height);
        anyhow::bail!("当前平台暂不支持离线 OCR")
    }
}

/// Returns a concise OS & architecture descriptor for diagnostics.
pub fn os_version_summary() -> String {
    format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
}

/// Checks OS privacy permissions (always granted on Windows).
pub fn check_permissions() -> PermissionStatus {
    #[cfg(target_os = "macos")]
    {
        macos::check_permissions()
    }
    #[cfg(not(target_os = "macos"))]
    {
        PermissionStatus {
            screen_recording: true,
            accessibility: true,
        }
    }
}

/// Prompts for or opens system privacy settings for screen recording (no-op on Windows).
pub fn request_screen_recording_permission() {
    #[cfg(target_os = "macos")]
    macos::request_screen_recording_permission();
}

/// Opens system settings pane for screen recording on macOS.
pub fn open_screen_recording_settings() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::open_screen_recording_settings()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}

#[cfg(test)]
mod clipboard_tests {
    use super::ignored_source;
    #[test]
    fn clipboard_owner_and_previous_window_are_both_checked() {
        let ignored = vec![" PasswordTool.exe ".into(), String::new()];
        assert!(ignored_source(
            ["passwordtool".into(), "editor".into()],
            &ignored
        ));
        assert!(ignored_source(
            ["editor".into(), "PasswordTool".into()],
            &ignored
        ));
        assert!(!ignored_source(["editor".into()], &ignored));
    }
}
