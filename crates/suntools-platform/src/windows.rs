use crate::{AppEntry, FileEntry, SystemAction};
use anyhow::{Context, Result};
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::UI::Shell::{
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, GWL_EXSTYLE, GetForegroundWindow,
    GetWindowLongPtrW, HWND_TOPMOST, LWA_ALPHA, RegisterClassW, SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_COPYDATA, WNDCLASSW, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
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
            PREV_HWND.store(fg as isize, Ordering::SeqCst);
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
        // Subtle DWM border matching SunTools dark/light hairline (COLORREF is 0x00BBGGRR).
        let border_color: u32 = if is_dark { 0x00332C28 } else { 0x00E0DCD8 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            &border_color as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

pub fn configure_overlay_window(handle: RawWindowHandle, _screen_saver_level: bool) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        ex |= (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED) as isize;
        ex &= !(WS_EX_APPWINDOW as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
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

pub fn set_window_opacity(handle: RawWindowHandle, opacity: f32) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    let alpha = (opacity.clamp(0.2, 1.0) * 255.0).round() as u8;
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if (ex & WS_EX_LAYERED as isize) == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED as isize);
        }
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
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

pub fn scan_applications(_icons_dir: &Path) -> Vec<AppEntry> {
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

    let mut seen = HashSet::new();
    let mut apps = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        collect_shortcuts(&root, 0, &mut seen, &mut apps);
    }

    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn collect_shortcuts(
    dir: &Path,
    depth: usize,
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
            collect_shortcuts(&path, depth + 1, seen, out);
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
        // Filter out noisy uninstall/help shortcuts.
        if lower.contains("uninstall")
            || lower.contains("卸载")
            || lower.starts_with("readme")
            || lower.ends_with("help")
            || lower.contains("documentation")
        {
            continue;
        }
        // Validate shortcut parses when possible (skip broken empty files).
        if ext == "lnk" && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == 0 {
            continue;
        }
        let key = lower.clone();
        if !seen.insert(key) {
            continue;
        }
        out.push(AppEntry {
            id: format!("app:{}", path.to_string_lossy().to_lowercase()),
            name: stem.to_string(),
            localized_name: None,
            launch_path: path,
            icon_path: None,
        });
    }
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
    Command::new("explorer.exe")
        .arg(format!("/select,{}", path.display()))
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
            let script = r#"
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
$cur = (Get-ItemProperty -Path $p -Name AppsUseLightTheme).AppsUseLightTheme
$next = if ($cur -eq 0) { 1 } else { 0 }
Set-ItemProperty -Path $p -Name AppsUseLightTheme -Value $next
Set-ItemProperty -Path $p -Name SystemUsesLightTheme -Value $next
"#;
            Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
                .spawn()
                .context("failed to toggle Windows dark mode")?;
        }
        SystemAction::ToggleHiddenFiles => {
            let script = r#"
$p = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$cur = (Get-ItemProperty -Path $p -Name Hidden).Hidden
$next = if ($cur -eq 1) { 2 } else { 1 }
Set-ItemProperty -Path $p -Name Hidden -Value $next
"#;
            Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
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
            reply_copydata_message: 0,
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
        DestroyWindow(reply_hwnd);

        if ok == 0 {
            return None;
        }
        EVERYTHING_REPLY.with(|slot| slot.borrow_mut().take())
    }
}
