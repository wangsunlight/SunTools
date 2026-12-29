#[cfg(any(target_os = "macos", test))]
mod icns;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use anyhow::Result;
use directories::ProjectDirs;
use image::RgbaImage;
use raw_window_handle::RawWindowHandle;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Raw display capture already in top-down BGRA8 order (matching GPUI's `RenderImage`).
pub struct NativeMonitorBgra {
    pub x: i32,
    pub y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    pub bgra: RgbaImage,
}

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

/// Resolves standard per-user data, logs, cache, and plugin directories for SunTools.
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub icons_dir: PathBuf,
    pub plugins_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self> {
        let proj = ProjectDirs::from("dev", "suntools", "SunTools")
            .ok_or_else(|| anyhow::anyhow!("unable to determine standard user data directory"))?;
        let data_dir = proj.data_dir().to_path_buf();
        let logs_dir = data_dir.join("logs");
        let cache_dir = proj.cache_dir().to_path_buf();
        let icons_dir = cache_dir.join("icons");
        let plugins_dir = data_dir.join("plugins");
        std::fs::create_dir_all(&data_dir)?;
        std::fs::create_dir_all(&logs_dir)?;
        std::fs::create_dir_all(&icons_dir)?;
        Ok(Self {
            data_dir,
            logs_dir,
            cache_dir,
            icons_dir,
            plugins_dir,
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

/// Returns true if `target` starts with a syntactically valid RFC 3986 URL scheme (`scheme:...`).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn has_url_scheme(target: &str) -> bool {
    let Some((scheme, _)) = target.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Parses `defaults read com.apple.finder AppleShowAllFiles` boolean output case-insensitively.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn parse_apple_show_all_files(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes"
    )
}

/// Removes cached icon files in `icons_dir` that are no longer referenced by any discovered app.
/// Skipped when `apps` is empty so a transient scan failure never wipes the icon cache.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub(crate) fn prune_orphan_icons(icons_dir: &Path, apps: &[AppEntry]) {
    if apps.is_empty() {
        return;
    }
    let active: std::collections::HashSet<&std::ffi::OsStr> = apps
        .iter()
        .filter_map(|app| app.icon_path.as_deref()?.file_name())
        .collect();
    let Ok(entries) = std::fs::read_dir(icons_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let name = entry.file_name();
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if matches!(ext.as_deref(), Some("png" | "tmp")) && !active.contains(name.as_os_str()) {
            let _ = std::fs::remove_file(path);
        }
    }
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

/// Result of a bounded native clipboard text read that rejects oversized payloads before
/// copying or transcoding them into heap memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedClipboardText {
    Text(String),
    Empty,
    TooLarge,
}

/// Scans a UTF-16 slice (stopping at the first NUL terminator) and rejects payloads whose UTF-8
/// byte length exceeds `max_bytes` before allocating or transcoding the string.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn scan_utf16_bounded(units: &[u16], max_bytes: usize) -> BoundedClipboardText {
    let mut utf8_bytes = 0usize;
    let mut has_non_ws = false;
    let mut i = 0usize;
    let mut end = units.len();
    while i < units.len() {
        let u = units[i];
        if u == 0 {
            end = i;
            break;
        }
        let (char_utf8_len, step, is_ws) = if (0xD800..=0xDBFF).contains(&u)
            && i + 1 < units.len()
            && (0xDC00..=0xDFFF).contains(&units[i + 1])
        {
            // Valid UTF-16 surrogate pair -> 4-byte UTF-8 astral scalar (none are whitespace).
            (4usize, 2usize, false)
        } else if u < 0x80 {
            (1usize, 1usize, (u as u8 as char).is_whitespace())
        } else if u <= 0x7FF {
            (
                2usize,
                1usize,
                char::from_u32(u as u32).is_some_and(char::is_whitespace),
            )
        } else if (0xD800..=0xDFFF).contains(&u) {
            // Lone surrogate decodes via `String::from_utf16_lossy` to U+FFFD (3 UTF-8 bytes).
            (3usize, 1usize, false)
        } else {
            (
                3usize,
                1usize,
                char::from_u32(u as u32).is_some_and(char::is_whitespace),
            )
        };
        utf8_bytes = utf8_bytes.saturating_add(char_utf8_len);
        if utf8_bytes > max_bytes {
            return BoundedClipboardText::TooLarge;
        }
        if !is_ws {
            has_non_ws = true;
        }
        i += step;
    }
    if !has_non_ws {
        return BoundedClipboardText::Empty;
    }
    BoundedClipboardText::Text(String::from_utf16_lossy(&units[..end]))
}

/// Attempts a native bounded clipboard text read that avoids copying oversized payloads.
/// Returns `None` when the platform has no native precheck or the clipboard is transiently busy,
/// allowing callers to fall back cleanly to `arboard`.
pub fn read_clipboard_text_bounded_native(max_bytes: usize) -> Option<BoundedClipboardText> {
    #[cfg(target_os = "windows")]
    {
        windows::read_clipboard_text_bounded(max_bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = max_bytes;
        None
    }
}

/// Applies native dark-mode titlebar and Windows 11 DWM rounded corners (no-op on macOS).
pub fn apply_window_chrome(handle: RawWindowHandle, is_dark: bool, round_corners: bool) {
    #[cfg(target_os = "windows")]
    windows::apply_window_chrome(handle, is_dark, round_corners);
    #[cfg(not(target_os = "windows"))]
    let _ = (handle, is_dark, round_corners);
}

/// Applies the embedded application icon to a native window once on creation (no-op on macOS).
pub fn apply_window_icon(handle: RawWindowHandle) {
    #[cfg(target_os = "windows")]
    windows::apply_window_icon(handle);
    #[cfg(not(target_os = "windows"))]
    let _ = handle;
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

/// Captures all connected displays directly into BGRA8 buffers on platforms with a fast native
/// BGRA path (Windows GDI), returning `None` when the caller should fall back to `xcap`.
pub fn capture_monitors_bgra() -> Option<Result<Vec<NativeMonitorBgra>>> {
    #[cfg(target_os = "windows")]
    {
        Some(windows::capture_monitors_bgra())
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Fast native enumeration of visible, non-minimized, non-cloaked top-level window rects in
/// front-to-back Z order (`(x, y, width, height)`), returning `None` to fall back to `xcap`.
pub fn collect_visible_window_rects() -> Option<Vec<(i32, i32, u32, u32)>> {
    #[cfg(target_os = "windows")]
    {
        Some(windows::collect_visible_window_rects())
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Waits briefly for the OS compositor to finish hiding a SunTools window before capturing.
pub fn wait_for_compositor_settle() {
    #[cfg(target_os = "windows")]
    {
        windows::wait_for_compositor_settle();
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::thread::sleep(std::time::Duration::from_millis(70));
    }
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

/// Removes custom OS properties added to overlay/pin windows before destroying them.
pub fn clear_overlay_window_props(handle: RawWindowHandle) {
    #[cfg(target_os = "windows")]
    windows::clear_overlay_window_props(handle);
    #[cfg(not(target_os = "windows"))]
    let _ = handle;
}

/// Releases idle physical working-set pages on cold paths (e.g. shortly after a screenshot session
/// closes). No-op on platforms that manage resident memory automatically.
pub fn trim_working_set_cold() {
    #[cfg(target_os = "windows")]
    windows::trim_working_set_cold();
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
///
/// May block and (on Windows) pump COM/Shell messages; call off the GPUI UI thread.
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
///
/// May block on elevation prompts and pump COM/Shell messages; call off the GPUI UI thread.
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
///
/// May block while invoking the OS file manager; call off the GPUI UI thread.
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
///
/// May block or pump OS/Shell messages; call off the GPUI UI thread.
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
    use super::{
        BoundedClipboardText, has_url_scheme, parse_apple_show_all_files, recognize_text,
        scan_utf16_bounded,
    };

    #[test]
    fn scan_utf16_bounded_rejects_oversized_without_allocating_and_handles_unicode() {
        let to_u16 = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };

        assert_eq!(scan_utf16_bounded(&[], 16), BoundedClipboardText::Empty);
        assert_eq!(scan_utf16_bounded(&[0], 16), BoundedClipboardText::Empty);
        assert_eq!(
            scan_utf16_bounded(&to_u16("  \t\r\n\u{3000} "), 16),
            BoundedClipboardText::Empty
        );

        // Exact UTF-8 boundary with ASCII (1B), Latin (2B), CJK (3B), Emoji surrogate pair (4B).
        let mixed = "aé中🚀";
        assert_eq!(mixed.len(), 1 + 2 + 3 + 4);
        assert_eq!(
            scan_utf16_bounded(&to_u16(mixed), mixed.len()),
            BoundedClipboardText::Text(mixed.to_owned())
        );
        assert_eq!(
            scan_utf16_bounded(&to_u16(mixed), mixed.len() - 1),
            BoundedClipboardText::TooLarge
        );

        // Trailing garbage after NUL terminator must be ignored.
        let mut with_tail = to_u16("ok");
        with_tail.extend(std::iter::repeat_n(b'x' as u16, 1024));
        assert_eq!(
            scan_utf16_bounded(&with_tail, 4),
            BoundedClipboardText::Text("ok".into())
        );

        // Lone surrogate counts as U+FFFD (3 UTF-8 bytes) and stays consistent with from_utf16_lossy.
        let lone = [0xD800u16, 0];
        assert_eq!(
            scan_utf16_bounded(&lone, 3),
            BoundedClipboardText::Text("\u{FFFD}".into())
        );
        assert_eq!(scan_utf16_bounded(&lone, 2), BoundedClipboardText::TooLarge);
    }

    #[test]
    fn recognize_text_rejects_overflow_and_invalid_dimensions() {
        assert!(recognize_text(&[], 0, 10).is_err());
        assert!(recognize_text(&[0; 16], u32::MAX, u32::MAX).is_err());
        assert!(recognize_text(&[0; 16], (i32::MAX as u32) + 1, 1).is_err());
    }

    #[test]
    fn macos_helpers_parse_booleans_and_url_schemes() {
        for truthy in ["true", "TRUE", "True", "1", "yes", "YES", "  YeS \n"] {
            assert!(parse_apple_show_all_files(truthy), "{truthy:?}");
        }
        for falsy in ["false", "0", "no", "NO", "", "invalid"] {
            assert!(!parse_apple_show_all_files(falsy), "{falsy:?}");
        }

        assert!(has_url_scheme("https://example.com"));
        assert!(has_url_scheme(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        ));
        assert!(has_url_scheme("file:///Applications/Safari.app"));
        assert!(!has_url_scheme("-a"));
        assert!(!has_url_scheme("-flag:value"));
        assert!(!has_url_scheme("/Applications/Safari.app"));
        assert!(!has_url_scheme(""));
    }
}
