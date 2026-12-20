use crate::{AppEntry, SystemAction, fnv1a_hex};
use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_INSUFFICIENT_BUFFER, GetLastError, HWND, LPARAM, LocalFree,
    POINT, S_FALSE, S_OK, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, GetObjectW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, ReleaseDC,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Shutdown::LockWorkStation;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHChangeNotify, SHELLEXECUTEINFOW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
    SHEmptyRecycleBinW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW,
    SHParseDisplayName, ShellExecuteExW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DestroyIcon, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow,
    GetIconInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    HWND_BROADCAST, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, ICONINFO, IMAGE_ICON,
    IsWindow, LR_SHARED, LoadImageW, PostMessageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_SETICON, WM_SETTINGCHANGE, WS_BORDER,
    WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

static PREV_HWND: AtomicIsize = AtomicIsize::new(0);

fn to_wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

fn hwnd_from_raw(handle: RawWindowHandle) -> Option<HWND> {
    match handle {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

pub fn capture_previous_foreground() {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_null() {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(fg, &mut pid);
            if pid != 0 && pid != std::process::id() {
                PREV_HWND.store(fg as isize, Ordering::SeqCst);
            }
        }
    }
}

pub fn configure_launcher_window(handle: RawWindowHandle) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        ex |= (WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize;
        ex &= !(WS_EX_APPWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn apply_window_chrome(handle: RawWindowHandle, is_dark: bool, round_corners: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let dark_val: i32 = if is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            &dark_val as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        let corner_pref: i32 = if round_corners {
            DWMWCP_ROUND
        } else {
            DWMWCP_DEFAULT
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corner_pref as *const i32 as *const core::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        // Crisp neutral hairline border & unified titlebar caption color (COLORREF = 0x00BBGGRR).
        let border_color: u32 = if is_dark { 0x00342F2C } else { 0x00DDD9D4 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_color as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let caption_color: u32 = if is_dark { 0x00181514 } else { 0x00FFFFFF };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            &caption_color as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        // GPUI registers WNDCLASSW with only the large icon; post exact small/big icons from
        // resource ID 1 asynchronously so both titlebars and taskbar stay sharp without re-entry.
        apply_window_icon(hwnd);
    }
}

unsafe fn apply_window_icon(hwnd: HWND) {
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if module.is_null() {
            return;
        }
        // MAKEINTRESOURCEW(1): integer resource ID 1 embedded by suntools-app's build.rs.
        let icon_res = std::ptr::without_provenance::<u16>(1);
        let sm_cx = GetSystemMetrics(SM_CXSMICON);
        let sm_cy = GetSystemMetrics(SM_CYSMICON);
        let small = LoadImageW(module, icon_res, IMAGE_ICON, sm_cx, sm_cy, LR_SHARED);
        if !small.is_null() {
            let _ = PostMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, small as LPARAM);
        }
        let lg_cx = GetSystemMetrics(SM_CXICON);
        let lg_cy = GetSystemMetrics(SM_CYICON);
        let big = LoadImageW(module, icon_res, IMAGE_ICON, lg_cx, lg_cy, LR_SHARED);
        if !big.is_null() {
            let _ = PostMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, big as LPARAM);
        }
    }
}

pub fn configure_overlay_window(handle: RawWindowHandle, _screen_saver_level: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        // Do NOT set WS_EX_LAYERED / SetLayeredWindowAttributes on GPUI D3D11 DirectComposition
        // windows; it conflicts with swapchain rendering on Windows 10/11.
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        ex |= (WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize;
        ex &= !(WS_EX_APPWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED,
        );
    }
}

pub fn set_overlay_physical_bounds(
    handle: RawWindowHandle,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    activate: bool,
) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    let w = width.max(1);
    let h = height.max(1);
    unsafe {
        // Strip overlapped frame/caption bits that GPUI's `WindowKind::PopUp` (`WINDOW_STYLE(0)`)
        // inherits so `GetClientRect` matches `GetWindowRect` with zero border offset on all sides.
        let mut style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        style &= !(WS_CAPTION
            | WS_THICKFRAME
            | WS_BORDER
            | WS_DLGFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_SYSMENU);
        style |= WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN;
        SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);

        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex &= !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE);
        ex |= WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);

        // Apply twice: the first call moves onto the target monitor (which may trigger
        // `WM_DPICHANGED` and cause GPUI to apply Windows' suggested DPI-scaled RECT);
        // the second locks the exact physical rectangle once DPI has settled.
        let base_flags = SWP_NOACTIVATE | SWP_FRAMECHANGED;
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, base_flags);
        let final_flags = if activate {
            SWP_FRAMECHANGED
        } else {
            SWP_NOACTIVATE | SWP_FRAMECHANGED
        };
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, final_flags);
        if activate {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

pub fn cursor_screen_position() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

pub fn set_window_click_through(handle: RawWindowHandle, enabled: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        // Win32 requires both WS_EX_LAYERED and WS_EX_TRANSPARENT so mouse hit-testing passes
        // through to other processes' windows (without calling SetLayeredWindowAttributes so
        // DirectComposition rendering stays intact).
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let flags = (WS_EX_LAYERED | WS_EX_TRANSPARENT) as isize;
        if enabled {
            ex |= flags;
        } else {
            ex &= !flags;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn set_window_topmost(handle: RawWindowHandle, topmost: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let insert_after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        SetWindowPos(
            hwnd,
            insert_after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn position_window_in_work_area(handle: RawWindowHandle, center: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let mut wr = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon.is_null() {
            return;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return;
        }
        let wa = mi.rcWork;
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let pad = 16;
        let max_x = (wa.right - w - pad).max(wa.left + pad);
        let max_y = (wa.bottom - h - pad).max(wa.top + pad);
        let (target_x, target_y) = if center {
            (
                wa.left + ((wa.right - wa.left) - w) / 2,
                wa.top + ((wa.bottom - wa.top) - h) / 2,
            )
        } else {
            (wr.left, wr.top)
        };
        let nx = target_x.clamp(wa.left + pad, max_x);
        let ny = target_y.clamp(wa.top + pad, max_y);
        if nx != wr.left || ny != wr.top {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                nx,
                ny,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
}

pub fn set_window_visible(
    handle: RawWindowHandle,
    visible: bool,
    activate: bool,
    restore_previous_focus: bool,
) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        if visible {
            if activate {
                capture_previous_foreground();
                ShowWindow(hwnd, SW_SHOW);
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
            } else {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        } else {
            ShowWindow(hwnd, SW_HIDE);
            if restore_previous_focus {
                let prev = PREV_HWND.swap(0, Ordering::SeqCst);
                if prev != 0 && prev != hwnd as isize && IsWindow(prev as HWND) != 0 {
                    SetForegroundWindow(prev as HWND);
                }
            }
        }
    }
}

pub fn position_window_on_cursor_monitor(handle: RawWindowHandle, top_ratio: f32) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let mut wr = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut wr) == 0 {
            return;
        }
        let mut pt = POINT { x: 0, y: 0 };
        let mon = if GetCursorPos(&mut pt) != 0 {
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        };
        if mon.is_null() {
            return;
        }
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return;
        }
        let wa = mi.rcWork;
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let pad = 16;
        let max_x = (wa.right - w - pad).max(wa.left + pad);
        let max_y = (wa.bottom - h - pad).max(wa.top + pad);
        let target_x = wa.left + ((wa.right - wa.left) - w) / 2;
        let target_y = wa.top + (((wa.bottom - wa.top) as f32) * top_ratio).round() as i32;
        let nx = target_x.clamp(wa.left + pad, max_x);
        let ny = target_y.clamp(wa.top + pad, max_y);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            nx,
            ny,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_sta() -> Self {
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

static ICON_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn scan_applications(icons_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<AppEntry> {
    let _com = ComGuard::init_sta();
    let _ = std::fs::create_dir_all(icons_dir);
    let mut roots = Vec::new();
    if let Ok(program_data) = std::env::var("ProgramData") {
        roots.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        roots.push(
            PathBuf::from(app_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    for dir in extra_dirs {
        if dir.exists() {
            roots.push(dir.clone());
        }
    }

    let mut seen = HashSet::new();
    let mut apps = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        collect_shortcuts(&root, 0, icons_dir, &mut seen, &mut apps);
    }

    // Also include Microsoft Store / UWP / MSIX apps via `Get-StartApps`.
    collect_uwp_apps(&mut seen, &mut apps);

    apps
}

fn collect_shortcuts(
    dir: &Path,
    depth: usize,
    icons_dir: &Path,
    seen: &mut HashSet<String>,
    out: &mut Vec<AppEntry>,
) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts(&path, depth + 1, icons_dir, seen, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext != "lnk" && ext != "exe" && ext != "appref-ms" {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = stem.to_ascii_lowercase();
        if lower.contains("uninstall")
            || lower.contains("卸载")
            || lower.starts_with("readme")
            || lower.ends_with("help")
            || lower.contains("documentation")
        {
            continue;
        }
        if ext == "lnk" && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == 0 {
            continue;
        }
        if !seen.insert(lower) {
            continue;
        }
        let icon_path = extract_file_icon_png(&path, icons_dir);
        out.push(AppEntry {
            id: format!("app:{}", path.to_string_lossy().to_lowercase()),
            name: stem.to_string(),
            localized_name: None,
            launch_path: path,
            icon_path,
            is_virtual: false,
        });
    }
}

fn collect_uwp_apps(seen: &mut HashSet<String>, out: &mut Vec<AppEntry>) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(output) = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return;
    };
    let items: Vec<&serde_json::Value> = match &val {
        serde_json::Value::Array(arr) => arr.iter().collect(),
        obj @ serde_json::Value::Object(_) => vec![obj],
        _ => return,
    };
    for item in items {
        let Some(name) = item.get("Name").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        let Some(app_id) = item.get("AppID").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if name.is_empty() || app_id.is_empty() {
            continue;
        }
        // Only pull true AUMID/UWP entries (contain '!') to avoid duplicating filesystem links already scanned.
        if !app_id.contains('!') {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.contains("uninstall") || lower.contains("卸载") || !seen.insert(lower) {
            continue;
        }
        let shell_target = format!(r"shell:AppsFolder\{app_id}");
        out.push(AppEntry {
            id: format!("app:uwp:{}", app_id.to_ascii_lowercase()),
            name: name.to_string(),
            localized_name: None,
            launch_path: PathBuf::from(shell_target),
            icon_path: None,
            is_virtual: true,
        });
    }
}

fn extract_file_icon_png(path: &Path, icons_dir: &Path) -> Option<PathBuf> {
    let key = fnv1a_hex(&path.to_string_lossy().to_ascii_lowercase());
    let dest = icons_dir.join(format!("{key}.png"));
    if dest.exists() {
        return Some(dest);
    }
    let wide = to_wide(path);
    unsafe {
        let mut shfi: SHFILEINFOW = std::mem::zeroed();
        let rc = SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut shfi,
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if rc == 0 || shfi.hIcon.is_null() {
            return None;
        }
        let hicon = shfi.hIcon;
        let mut ii: ICONINFO = std::mem::zeroed();
        let got_info = GetIconInfo(hicon, &mut ii) != 0;
        if !got_info {
            DestroyIcon(hicon);
            return None;
        }
        let result = if !ii.hbmColor.is_null() {
            read_hbitmap_rgba(ii.hbmColor, ii.hbmMask)
        } else {
            None
        };
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor as _);
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask as _);
        }
        DestroyIcon(hicon);

        let img = result?;
        let seq = ICON_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = icons_dir.join(format!("{key}.{}.{seq}.tmp", std::process::id()));
        if img.save_with_format(&tmp, ImageFormat::Png).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        if std::fs::rename(&tmp, &dest).is_err() {
            let _ = std::fs::remove_file(&tmp);
            if !dest.exists() {
                return None;
            }
        }
        Some(dest)
    }
}

unsafe fn read_hbitmap_rgba(
    hbm_color: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    hbm_mask: windows_sys::Win32::Graphics::Gdi::HBITMAP,
) -> Option<RgbaImage> {
    let mut bmp: BITMAP = unsafe { std::mem::zeroed() };
    let got = unsafe {
        GetObjectW(
            hbm_color as _,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bmp as *mut BITMAP as *mut core::ffi::c_void,
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }
    let w = bmp.bmWidth as u32;
    let h = bmp.bmHeight as u32;
    if w > 512 || h > 512 {
        return None;
    }
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }],
    };
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    let hdc = unsafe { GetDC(std::ptr::null_mut()) };
    if hdc.is_null() {
        return None;
    }
    let lines = unsafe {
        GetDIBits(
            hdc,
            hbm_color,
            0,
            h,
            pixels.as_mut_ptr() as *mut core::ffi::c_void,
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    let mut any_alpha = pixels.as_chunks::<4>().0.iter().any(|c| c[3] != 0);
    if lines != 0 && !any_alpha && !hbm_mask.is_null() {
        let mut mask = vec![0u8; (w * h * 4) as usize];
        let mlines = unsafe {
            GetDIBits(
                hdc,
                hbm_mask,
                0,
                h,
                mask.as_mut_ptr() as *mut core::ffi::c_void,
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if mlines != 0 {
            for (px, mk) in pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask.as_chunks::<4>().0.iter())
            {
                px[3] = if mk[0] == 0 && mk[1] == 0 && mk[2] == 0 {
                    255
                } else {
                    0
                };
            }
            any_alpha = true;
        }
    }
    unsafe { ReleaseDC(std::ptr::null_mut(), hdc) };
    if lines == 0 {
        return None;
    }
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2); // BGRA -> RGBA
        if !any_alpha {
            px[3] = 255;
        }
    }
    RgbaImage::from_raw(w, h, pixels)
}

pub fn open_target_as_admin(target: &str) -> Result<()> {
    with_admin_request(target, |request| {
        if unsafe { ShellExecuteExW(request) } != 0 {
            return Ok(());
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_CANCELLED {
            anyhow::bail!("已取消以管理员身份打开");
        }
        anyhow::bail!("无法以管理员身份打开此应用（系统错误 {error}）");
    })
}

fn with_admin_request(
    target: &str,
    invoke: impl FnOnce(&mut SHELLEXECUTEINFOW) -> Result<()>,
) -> Result<()> {
    anyhow::ensure!(!target.is_empty() && !target.contains('\0'), "应用路径无效");
    let _com = ComGuard::init_sta();
    let file = to_wide(target);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        nShow: SW_SHOW,
        ..unsafe { std::mem::zeroed() }
    };
    if !target.starts_with(r"shell:AppsFolder\") {
        request.lpFile = file.as_ptr();
        return invoke(&mut request);
    }

    // Packaged apps expose runas through their Shell context menu, not a file path.
    let mut pidl = std::ptr::null_mut();
    let hr = unsafe {
        SHParseDisplayName(
            file.as_ptr(),
            std::ptr::null_mut(),
            &mut pidl,
            0,
            std::ptr::null_mut(),
        )
    };
    anyhow::ensure!(hr >= 0 && !pidl.is_null(), "无法找到此应用，请重新扫描应用");
    request.fMask |= SEE_MASK_INVOKEIDLIST;
    request.lpIDList = pidl.cast();
    let result = invoke(&mut request);
    unsafe { CoTaskMemFree(pidl.cast()) };
    result
}

pub fn recognize_text(rgba: &[u8], width: u32, height: u32) -> Result<String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

    struct WinRtGuard {
        should_uninit: bool,
    }
    impl Drop for WinRtGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { RoUninitialize() };
            }
        }
    }

    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        anyhow::bail!("图片尺寸无效");
    }
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图片尺寸溢出"))?;
    if rgba.len() < len {
        anyhow::bail!("图片像素缓冲区长度不足");
    }

    let _winrt = match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        Ok(()) => WinRtGuard {
            should_uninit: true,
        },
        Err(err) if err.code().0 == windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE => {
            WinRtGuard {
                should_uninit: false,
            }
        }
        Err(err) => anyhow::bail!("初始化 Windows OCR 运行时失败: {err}"),
    };

    let buf = CryptographicBuffer::CreateFromByteArray(&rgba[..len])
        .context("创建 OCR 图像缓冲区失败")?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buf,
        BitmapPixelFormat::Rgba8,
        width as i32,
        height as i32,
    )
    .context("创建 SoftwareBitmap 失败")?;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .context("未能初始化 Windows 离线 OCR 引擎（请在系统设置中安装对应语言包）")?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .context("启动 OCR 识别失败")?
        .get()
        .context("执行 OCR 识别失败")?;

    let lines = result.Lines().context("读取 OCR 行结果失败")?;
    let mut out = Vec::with_capacity(lines.Size().unwrap_or(0) as usize);
    for line in lines {
        if let Ok(t) = line.Text() {
            let s = t.to_string_lossy();
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    Ok(out.join("\n"))
}

pub fn open_target(target: &str) -> Result<()> {
    let op = to_wide("open");
    let file = to_wide(target);
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOW,
        )
    };
    if (rc as isize) <= 32 {
        anyhow::bail!("ShellExecuteW failed for '{target}' (code {})", rc as isize);
    }
    Ok(())
}

fn format_explorer_select_arg(path: &Path) -> Option<String> {
    let normalized = path.to_string_lossy().replace('"', "").replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\');
    if trimmed.is_empty() {
        return None;
    }
    // Drive roots like "C:\" become "C:" after trimming; Explorer cannot `/select` a root drive.
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return None;
    }
    Some(format!("/select,\"{trimmed}\""))
}

pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    // Explorer requires `/select,"C:\path with spaces"` — Rust's `Command::arg` would quote
    // the entire flag as `"/select,C:\path with spaces"`, which Explorer silently ignores.
    // A trailing backslash before `"` would escape the closing quote, so normalize `/` and
    // strip trailing `\`, falling back to opening bare drive roots directly.
    if let Some(arg) = format_explorer_select_arg(path) {
        Command::new("explorer.exe")
            .raw_arg(arg)
            .spawn()
            .with_context(|| format!("failed to reveal {}", path.display()))?;
    } else {
        let normalized = path.to_string_lossy().replace('/', "\\");
        Command::new("explorer.exe")
            .arg(normalized)
            .spawn()
            .with_context(|| format!("failed to open {}", path.display()))?;
    }
    Ok(())
}

pub fn execute_system_action(action: SystemAction) -> Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    match action {
        SystemAction::LockScreen => {
            let ok = unsafe { LockWorkStation() };
            anyhow::ensure!(
                ok != 0,
                "锁定屏幕失败 ({})",
                std::io::Error::last_os_error()
            );
        }
        SystemAction::Sleep => {
            let ok = unsafe { SetSuspendState(0, 0, 0) };
            anyhow::ensure!(
                ok != 0,
                "进入睡眠状态失败 ({})",
                std::io::Error::last_os_error()
            );
        }
        SystemAction::EmptyTrash => {
            // SHEmptyRecycleBinW returns E_UNEXPECTED (0x8000FFFF) when the recycle bin is already empty.
            const E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;
            let hr = unsafe {
                SHEmptyRecycleBinW(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
                )
            };
            anyhow::ensure!(
                hr >= 0 || hr == E_UNEXPECTED,
                "清空回收站失败 (HRESULT 0x{:08X})",
                hr as u32
            );
        }
        SystemAction::ToggleDarkMode => {
            let script = r#"
$ErrorActionPreference = 'Stop'
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$cur = (Get-ItemProperty -Path $p -Name AppsUseLightTheme -ErrorAction SilentlyContinue).AppsUseLightTheme
$next = if ($cur -eq 0) { 1 } else { 0 }
Set-ItemProperty -Path $p -Name AppsUseLightTheme -Value $next -Type DWord
Set-ItemProperty -Path $p -Name SystemUsesLightTheme -Value $next -Type DWord
"#;
            let status = Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("切换深浅色模式失败")?;
            anyhow::ensure!(
                status.success(),
                "切换深浅色模式失败（退出码 {:?}）",
                status.code()
            );
            let param = to_wide("ImmersiveColorSet");
            unsafe {
                let mut _res = 0usize;
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    param.as_ptr() as LPARAM,
                    SMTO_ABORTIFHUNG,
                    150,
                    &mut _res,
                );
            }
        }
        SystemAction::ToggleHiddenFiles => {
            let script = r#"
$ErrorActionPreference = 'Stop'
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$cur = (Get-ItemProperty -Path $p -Name Hidden -ErrorAction SilentlyContinue).Hidden
$next = if ($cur -eq 1) { 2 } else { 1 }
Set-ItemProperty -Path $p -Name Hidden -Value $next -Type DWord
"#;
            let status = Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("切换显示隐藏文件失败")?;
            anyhow::ensure!(
                status.success(),
                "切换显示隐藏文件失败（退出码 {:?}）",
                status.code()
            );
            let param = to_wide("ShellState");
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST,
                    std::ptr::null(),
                    std::ptr::null(),
                );
                let mut _res = 0usize;
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    param.as_ptr() as LPARAM,
                    SMTO_ABORTIFHUNG,
                    150,
                    &mut _res,
                );
            }
        }
        SystemAction::Restart => {
            let status = Command::new("shutdown.exe")
                .args(["/r", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("请求重启失败")?;
            anyhow::ensure!(
                status.success(),
                "请求重启失败（退出码 {:?}）",
                status.code()
            );
        }
        SystemAction::Shutdown => {
            let status = Command::new("shutdown.exe")
                .args(["/s", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("请求关机失败")?;
            anyhow::ensure!(
                status.success(),
                "请求关机失败（退出码 {:?}）",
                status.code()
            );
        }
    }
    Ok(())
}

// --- Windows per-user IPC isolation helpers ---

fn current_user_sid_string() -> Option<String> {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 || token.is_null() {
            return None;
        }
        struct HandleGuard(windows_sys::Win32::Foundation::HANDLE);
        impl Drop for HandleGuard {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
        let _token_guard = HandleGuard(token);

        let mut needed: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 || GetLastError() != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr() as *mut core::ffi::c_void,
            needed,
            &mut needed,
        ) == 0
        {
            return None;
        }
        let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_wide: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_wide) == 0 || sid_wide.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *sid_wide.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_wide, len));
        LocalFree(sid_wide as _);
        Some(sid)
    }
}

pub fn current_user_ipc_id() -> String {
    if let Some(sid) = current_user_sid_string() {
        return fnv1a_hex(&sid);
    }
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "unknown".into());
    fnv1a_hex(&format!("{domain}\\{user}").to_ascii_lowercase())
}

pub fn with_current_user_security_descriptor<R>(
    f: impl FnOnce(*const core::ffi::c_void) -> R,
) -> Option<R> {
    let sid = current_user_sid_string()?;
    let sddl = to_wide(format!("D:P(A;;GA;;;{sid})"));
    unsafe {
        let mut sd_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd_ptr,
            std::ptr::null_mut(),
        ) == 0
            || sd_ptr.is_null()
        {
            return None;
        }
        struct LocalFreeGuard(*mut core::ffi::c_void);
        impl Drop for LocalFreeGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        LocalFree(self.0 as _);
                    }
                }
            }
        }
        let _guard = LocalFreeGuard(sd_ptr);
        Some(f(sd_ptr as *const core::ffi::c_void))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_request_keeps_the_application_path_and_has_no_arguments() {
        let target = r"C:\Program Files\SunTools\工具.lnk";
        with_admin_request(target, |request| {
            let wide = to_wide(target);
            assert_eq!(
                unsafe { std::slice::from_raw_parts(request.lpFile, wide.len()) },
                wide
            );
            assert!(request.lpParameters.is_null());
            assert!(request.lpIDList.is_null());
            assert_eq!(request.fMask & SEE_MASK_INVOKEIDLIST, 0);
            Ok(())
        })
        .unwrap();
        assert!(with_admin_request("bad\0path", |_| panic!()).is_err());
    }

    #[test]
    #[ignore = "requires Windows Terminal installed"]
    fn terminal_admin_uses_the_shell_item_without_starting_a_process() {
        with_admin_request(
            r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            |request| {
                assert!(!request.lpIDList.is_null());
                assert!(request.lpFile.is_null() && request.lpParameters.is_null());
                assert_eq!(request.fMask & SEE_MASK_INVOKEIDLIST, SEE_MASK_INVOKEIDLIST);
                assert_eq!(
                    unsafe { std::slice::from_raw_parts(request.lpVerb, 6) },
                    to_wide("runas")
                );
                Ok(())
            },
        )
        .unwrap();
    }

    #[test]
    fn explorer_select_arg_normalizes_slashes_and_trailing_backslashes() {
        assert_eq!(
            format_explorer_select_arg(Path::new(r"C:\Users\demo\folder\")),
            Some(r#"/select,"C:\Users\demo\folder""#.into())
        );
        assert_eq!(
            format_explorer_select_arg(Path::new("C:/Users/demo/file.txt")),
            Some(r#"/select,"C:\Users\demo\file.txt""#.into())
        );
        assert_eq!(format_explorer_select_arg(Path::new(r"C:\")), None);
    }

    #[test]
    fn current_user_ipc_isolation_helpers_succeed() {
        let id = current_user_ipc_id();
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        let got_sd = with_current_user_security_descriptor(|ptr| !ptr.is_null());
        assert_eq!(got_sd, Some(true));
    }
}
