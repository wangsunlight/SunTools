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

/// Resolves standard per-user data and cache directories for SunTools.
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub db_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let proj = ProjectDirs::from("dev", "suntools", "SunTools")
            .ok_or_else(|| anyhow::anyhow!("unable to determine standard user data directory"))?;
        let data_dir = proj.data_dir().to_path_buf();
        let cache_dir = proj.cache_dir().to_path_buf();
        let icons_dir = cache_dir.join("icons");
        let db_path = data_dir.join("suntools.db");
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(&icons_dir)?;
        Ok(Self {
            data_dir,
            cache_dir,
            icons_dir,
            db_path,
        })
    }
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

/// Discovers installed desktop applications and optionally caches extracted icons into `icons_dir`.
pub fn scan_applications(icons_dir: &Path) -> Vec<AppEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::scan_applications(icons_dir)
    }
    #[cfg(target_os = "macos")]
    {
        macos::scan_applications(icons_dir)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = icons_dir;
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
