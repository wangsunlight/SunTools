use crate::{AppEntry, FileEntry, SystemAction, fnv1a_hex};
use anyhow::{Context, Result};
use image::{ImageFormat, RgbaImage};
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetMonitorInfoW, GetObjectW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, ReleaseDC,
};
use windows_sys::Win32::System::DataExchange::{
    COPYDATASTRUCT, GetClipboardOwner, IsClipboardFormatAvailable, RegisterClipboardFormatW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Shell::{
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHFILEINFOW,
    SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow,
    GetIconInfo, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    HWND_BROADCAST, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, ICONINFO, IMAGE_ICON,
    LR_SHARED, LoadImageW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassW, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_COPYDATA, WM_SETICON, WM_SETTINGCHANGE,
    WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DLGFRAME,
    WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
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
    apply_window_chrome(handle, true, true);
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
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if enabled {
            ex |= WS_EX_TRANSPARENT as isize;
        } else {
            ex &= !(WS_EX_TRANSPARENT as isize);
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

pub fn set_window_opacity(_handle: RawWindowHandle, _opacity: f32) {
    // Handled via GPUI native WindowBackgroundAppearance::Transparent + element opacity on Windows.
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
                SWP_NOSIZE | SWP_NOACTIVATE | 0x0004,
            );
        }
    }
}

pub fn set_window_visible(handle: RawWindowHandle, visible: bool, restore_previous_focus: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        if visible {
            capture_previous_foreground();
            ShowWindow(hwnd, SW_SHOW);
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
        } else {
            ShowWindow(hwnd, SW_HIDE);
            if restore_previous_focus {
                let prev = PREV_HWND.swap(0, Ordering::SeqCst);
                if prev != 0 && prev != hwnd as isize {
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

pub fn previous_foreground_app_name() -> Option<String> {
    let raw = PREV_HWND.load(Ordering::SeqCst);
    let hwnd = if raw != 0 {
        raw as HWND
    } else {
        unsafe { GetForegroundWindow() }
    };
    window_application_name(hwnd)
}

pub fn clipboard_owner_app_name() -> Option<String> {
    window_application_name(unsafe { GetClipboardOwner() })
}

fn window_application_name(hwnd: HWND) -> Option<String> {
    if hwnd.is_null() {
        return None;
    }
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(proc);
        if ok == 0 || len == 0 {
            return None;
        }
        let path_str = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&path_str)
            .file_stem()
            .and_then(|s| s.to_str())
            .map(ToString::to_string)
    }
}

pub fn is_clipboard_concealed() -> bool {
    const MARKERS: [&str; 2] = [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
    ];
    for name in MARKERS {
        let wide = to_wide(name);
        unsafe {
            let fmt = RegisterClipboardFormatW(wide.as_ptr());
            if fmt != 0 && IsClipboardFormatAvailable(fmt) != 0 {
                return true;
            }
        }
    }
    false
}

pub fn scan_applications(icons_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<AppEntry> {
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

    apps.sort_by_key(|a| a.name.to_lowercase());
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
        img.save_with_format(&dest, ImageFormat::Png).ok()?;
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
    let op = to_wide("runas");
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
        anyhow::bail!("以管理员身份启动 '{target}' 失败 (code {})", rc as isize);
    }
    Ok(())
}

pub fn recognize_text(rgba: &[u8], width: u32, height: u32) -> Result<String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let len = (width as usize) * (height as usize) * 4;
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

pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    // Explorer requires `/select,"C:\path with spaces"` — Rust's `Command::arg` would quote
    // the entire flag as `"/select,C:\path with spaces"`, which Explorer silently ignores.
    let cleaned = path.to_string_lossy().replace('"', "");
    Command::new("explorer.exe")
        .raw_arg(format!("/select,\"{cleaned}\""))
        .spawn()
        .with_context(|| format!("failed to reveal {}", path.display()))?;
    Ok(())
}

pub fn execute_system_action(action: SystemAction) -> Result<()> {
    match action {
        SystemAction::LockScreen => {
            Command::new("rundll32.exe")
                .args(["user32.dll,LockWorkStation"])
                .spawn()
                .context("failed to lock workstation")?;
        }
        SystemAction::Sleep => unsafe {
            SetSuspendState(0, 0, 0);
        },
        SystemAction::EmptyTrash => unsafe {
            SHEmptyRecycleBinW(
                std::ptr::null_mut(),
                std::ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            );
        },
        SystemAction::ToggleDarkMode => {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let script = r#"
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$cur = (Get-ItemProperty -Path $p -Name AppsUseLightTheme -ErrorAction SilentlyContinue).AppsUseLightTheme
$next = if ($cur -eq 0) { 1 } else { 0 }
Set-ItemProperty -Path $p -Name AppsUseLightTheme -Value $next -Type DWord
Set-ItemProperty -Path $p -Name SystemUsesLightTheme -Value $next -Type DWord
"#;
            let _ = Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .status()
                .context("failed to toggle Windows dark mode")?;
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
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let script = r#"
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$cur = (Get-ItemProperty -Path $p -Name Hidden -ErrorAction SilentlyContinue).Hidden
$next = if ($cur -eq 1) { 2 } else { 1 }
Set-ItemProperty -Path $p -Name Hidden -Value $next -Type DWord
"#;
            Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .context("failed to toggle hidden files")?;
        }
        SystemAction::Restart => {
            Command::new("shutdown.exe")
                .args(["/r", "/t", "0"])
                .spawn()
                .context("failed to restart")?;
        }
        SystemAction::Shutdown => {
            Command::new("shutdown.exe")
                .args(["/s", "/t", "0"])
                .spawn()
                .context("failed to shut down")?;
        }
    }
    Ok(())
}

// --- Voidtools Everything IPC bridge (WM_COPYDATA, version 1/2) ---

const EVERYTHING_IPC_COPYDATAQUERYW: usize = 2;
const EVERYTHING_IPC_COPYDATA_QUERYREPLYW: usize = 1;
const EVERYTHING_IPC_FOLDER: u32 = 0x0000_0001;
const EVERYTHING_IPC_DRIVE: u32 = 0x0000_0002;

#[repr(C, packed)]
struct EverythingIpcQueryW {
    reply_hwnd: u32,
    reply_copydata_message: u32,
    search_flags: u32,
    offset: u32,
    max_results: u32,
}

#[repr(C, packed)]
struct EverythingIpcListW {
    totfolders: u32,
    totfiles: u32,
    totitems: u32,
    numfolders: u32,
    numfiles: u32,
    numitems: u32,
    offset: u32,
}

#[repr(C, packed)]
struct EverythingIpcItemW {
    flags: u32,
    filename_offset: u32,
    path_offset: u32,
}

std::thread_local! {
    static EVERYTHING_REPLY: std::cell::RefCell<Option<Vec<FileEntry>>> = const { std::cell::RefCell::new(None) };
}

pub fn is_everything_available() -> bool {
    let class = to_wide("EVERYTHING_TASKBAR_NOTIFICATION");
    unsafe { !FindWindowW(class.as_ptr(), std::ptr::null()).is_null() }
}

unsafe extern "system" fn everything_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA && lparam != 0 {
        let cds = unsafe { &*(lparam as *const COPYDATASTRUCT) };
        if cds.dwData == EVERYTHING_IPC_COPYDATA_QUERYREPLYW && !cds.lpData.is_null() {
            let entries =
                unsafe { parse_everything_reply(cds.lpData as *const u8, cds.cbData as usize) };
            EVERYTHING_REPLY.with(|slot| *slot.borrow_mut() = Some(entries));
            return 1;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn read_wide_cstr(base: *const u8, total_len: usize, offset: usize) -> Option<String> {
    if offset >= total_len || !offset.is_multiple_of(2) {
        return None;
    }
    let ptr = unsafe { base.add(offset) as *const u16 };
    let max_units = (total_len - offset) / 2;
    let mut len = 0usize;
    while len < max_units {
        if unsafe { *ptr.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(String::from_utf16_lossy(slice))
}

unsafe fn parse_everything_reply(base: *const u8, total_len: usize) -> Vec<FileEntry> {
    let header_size = std::mem::size_of::<EverythingIpcListW>();
    let item_size = std::mem::size_of::<EverythingIpcItemW>();
    if total_len < header_size {
        return Vec::new();
    }
    let list = unsafe { std::ptr::read_unaligned(base as *const EverythingIpcListW) };
    let count = list.numitems as usize;
    let mut results = Vec::with_capacity(count.min(256));

    for i in 0..count.min(256) {
        let item_off = header_size + i * item_size;
        if item_off + item_size > total_len {
            break;
        }
        let item =
            unsafe { std::ptr::read_unaligned(base.add(item_off) as *const EverythingIpcItemW) };
        let Some(name) =
            (unsafe { read_wide_cstr(base, total_len, item.filename_offset as usize) })
        else {
            continue;
        };
        let Some(dir) = (unsafe { read_wide_cstr(base, total_len, item.path_offset as usize) })
        else {
            continue;
        };
        let path = if dir.is_empty() {
            PathBuf::from(&name)
        } else {
            PathBuf::from(&dir).join(&name)
        };
        let is_dir = (item.flags & (EVERYTHING_IPC_FOLDER | EVERYTHING_IPC_DRIVE)) != 0;
        let ext = if is_dir {
            String::new()
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default()
        };
        let (size, modified_at) = std::fs::metadata(&path)
            .map(|m| {
                let ts = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                (m.len(), ts)
            })
            .unwrap_or((0, 0));
        results.push(FileEntry {
            path,
            name,
            ext,
            size,
            modified_at,
            is_dir,
        });
    }
    results
}

pub fn query_everything(query: &str, max_results: usize) -> Option<Vec<FileEntry>> {
    let target_class = to_wide("EVERYTHING_TASKBAR_NOTIFICATION");
    let target_hwnd = unsafe { FindWindowW(target_class.as_ptr(), std::ptr::null()) };
    if target_hwnd.is_null() {
        return None;
    }

    let reply_class = to_wide("SunToolsEverythingReplyWnd");
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(everything_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: std::ptr::null_mut(),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: reply_class.as_ptr(),
        };
        let _ = RegisterClassW(&wc);

        let reply_hwnd = CreateWindowExW(
            0,
            reply_class.as_ptr(),
            reply_class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            -3isize as HWND, // HWND_MESSAGE
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        );
        if reply_hwnd.is_null() {
            return None;
        }

        let wide_query = to_wide(query);
        let query_bytes =
            std::slice::from_raw_parts(wide_query.as_ptr() as *const u8, wide_query.len() * 2);
        let header = EverythingIpcQueryW {
            reply_hwnd: (reply_hwnd as usize) as u32,
            reply_copydata_message: EVERYTHING_IPC_COPYDATA_QUERYREPLYW as u32,
            search_flags: 0,
            offset: 0,
            max_results: max_results.min(256) as u32,
        };
        let header_bytes = std::slice::from_raw_parts(
            &header as *const EverythingIpcQueryW as *const u8,
            std::mem::size_of::<EverythingIpcQueryW>(),
        );
        let mut payload = Vec::with_capacity(header_bytes.len() + query_bytes.len());
        payload.extend_from_slice(header_bytes);
        payload.extend_from_slice(query_bytes);

        let cds = COPYDATASTRUCT {
            dwData: EVERYTHING_IPC_COPYDATAQUERYW,
            cbData: payload.len() as u32,
            lpData: payload.as_mut_ptr() as *mut core::ffi::c_void,
        };

        EVERYTHING_REPLY.with(|slot| *slot.borrow_mut() = None);
        let mut _result = 0usize;
        let ok = SendMessageTimeoutW(
            target_hwnd,
            WM_COPYDATA,
            reply_hwnd as WPARAM,
            &cds as *const COPYDATASTRUCT as LPARAM,
            SMTO_ABORTIFHUNG,
            200,
            &mut _result,
        );
        // Everything may reply synchronously during SendMessageTimeoutW or shortly after;
        // pump incoming messages briefly if the reply hasn't arrived yet.
        let mut reply = if ok != 0 {
            EVERYTHING_REPLY.with(|slot| slot.borrow_mut().take())
        } else {
            None
        };
        if ok != 0 && reply.is_none() {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
            let mut msg: MSG = std::mem::zeroed();
            while std::time::Instant::now() < deadline {
                while PeekMessageW(&mut msg, reply_hwnd, 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                reply = EVERYTHING_REPLY.with(|slot| slot.borrow_mut().take());
                if reply.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
        }
        DestroyWindow(reply_hwnd);
        reply
    }
}
