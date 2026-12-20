#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use anyhow::Result;
use directories::ProjectDirs;
use raw_window_handle::RawWindowHandle;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

/// Resolves standard per-user data, logs, and cache directories for SunTools.
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub icons_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let proj = ProjectDirs::from("dev", "suntools", "SunTools")
            .ok_or_else(|| anyhow::anyhow!("unable to determine standard user data directory"))?;
        let data_dir = proj.data_dir().to_path_buf();
        let logs_dir = data_dir.join("logs");
        let cache_dir = proj.cache_dir().to_path_buf();
        let icons_dir = cache_dir.join("icons");
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(&logs_dir)?;
        std::fs::create_dir_all(&icons_dir)?;
        Ok(Self {
            data_dir,
            logs_dir,
            cache_dir,
            icons_dir,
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

/// Configures a native window to behave as a floating launcher overlay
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

/// Returns the mouse cursor position in physical virtual-screen coordinates on Windows,
/// or CoreGraphics logical display coordinates on macOS (matching `xcap` display bounds).
pub fn cursor_screen_position() -> Option<(i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        windows::cursor_screen_position()
    }
    #[cfg(target_os = "macos")]
    {
        macos::cursor_screen_position()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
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

/// Toggles always-on-top window level (temporarily dropped while native file dialogs run).
pub fn set_window_topmost(handle: RawWindowHandle, topmost: bool) {
    #[cfg(target_os = "windows")]
    windows::set_window_topmost(handle, topmost);
    #[cfg(target_os = "macos")]
    macos::set_window_topmost(handle, topmost);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, topmost);
}

/// Keeps a window inside its nearest monitor's work area, optionally centering it.
pub fn position_window_in_work_area(handle: RawWindowHandle, center: bool) {
    #[cfg(target_os = "windows")]
    windows::position_window_in_work_area(handle, center);
    #[cfg(target_os = "macos")]
    macos::position_window_in_work_area(handle, center);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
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

/// Shows or hides a native window. When `visible` is true, `activate` controls whether the window
/// is focused (and captures the previous external foreground window); pass `false` for pins/overlays.
/// When `visible` is false, `restore_previous_focus` restores the previously active external app.
pub fn set_window_visible(
    handle: RawWindowHandle,
    visible: bool,
    activate: bool,
    restore_previous_focus: bool,
) {
    #[cfg(target_os = "windows")]
    windows::set_window_visible(handle, visible, activate, restore_previous_focus);
    #[cfg(target_os = "macos")]
    macos::set_window_visible(handle, visible, activate, restore_previous_focus);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (handle, visible, activate, restore_previous_focus);
}

/// Remembers the currently active external window/app right before showing the launcher.
pub fn capture_previous_foreground() {
    #[cfg(target_os = "windows")]
    windows::capture_previous_foreground();
    #[cfg(target_os = "macos")]
    macos::capture_previous_foreground();
}

/// Returns a deterministic per-user identifier for isolating Windows IPC named pipes.
#[cfg(target_os = "windows")]
pub fn current_user_ipc_id() -> String {
    windows::current_user_ipc_id()
}

/// Constructs a Windows self-relative `SECURITY_DESCRIPTOR` restricting access to the current user
/// SID, passes its pointer to `f`, and frees the underlying OS allocation before returning.
#[cfg(target_os = "windows")]
pub fn with_current_user_security_descriptor<R>(
    f: impl FnOnce(*const core::ffi::c_void) -> R,
) -> Option<R> {
    windows::with_current_user_security_descriptor(f)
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
    let Some(expected_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        anyhow::bail!("图片尺寸溢出");
    };
    if width == 0
        || height == 0
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || rgba.len() < expected_len
    {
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

/// Screen capture needs explicit permission on macOS.
pub fn has_screen_recording_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::has_screen_recording_permission()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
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
mod tests {
    use super::recognize_text;

    #[test]
    fn recognize_text_rejects_overflow_and_invalid_dimensions() {
        assert!(recognize_text(&[], 0, 10).is_err());
        assert!(recognize_text(&[0; 16], u32::MAX, u32::MAX).is_err());
        assert!(recognize_text(&[0; 16], (i32::MAX as u32) + 1, 1).is_err());
    }
}
