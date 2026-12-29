use raw_window_handle::RawWindowHandle;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, S_OK, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_CLOAKED, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmGetWindowAttribute,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, SetProcessWorkingSetSize,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST,
    HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsWindow, IsWindowVisible, LR_SHARED,
    LoadImageW, PostMessageW, RemovePropW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetForegroundWindow, SetPropW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WM_SETICON, WS_BORDER, WS_CAPTION, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DLGFRAME,
    WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_WINDOWEDGE,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

static PREV_HWND: AtomicIsize = AtomicIsize::new(0);

struct ThreadInputAttachGuard {
    cur_tid: u32,
    fg_tid: u32,
}

impl Drop for ThreadInputAttachGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = AttachThreadInput(self.cur_tid, self.fg_tid, 0);
        }
    }
}

/// Brings `hwnd` to the foreground, falling back to a strictly paired `AttachThreadInput`
/// probe only when Windows' foreground lock rejects normal `SetForegroundWindow`.
unsafe fn activate_foreground_window(hwnd: HWND) {
    unsafe {
        BringWindowToTop(hwnd);
        if SetForegroundWindow(hwnd) != 0 || GetForegroundWindow() == hwnd {
            return;
        }
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return;
        }
        let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let cur_tid = GetCurrentThreadId();
        if fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0 {
            let _guard = ThreadInputAttachGuard { cur_tid, fg_tid };
            BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn hwnd_from_raw(handle: RawWindowHandle) -> Option<HWND> {
    match handle {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as HWND),
        _ => None,
    }
}

fn is_transient_shell_class(class_name: &[u16]) -> bool {
    const TRANSIENT_SHELL: [&str; 5] = [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TaskListThumbnailWnd",
        "XamlExplorerHostIslandWindow",
    ];
    TRANSIENT_SHELL.iter().any(|name| {
        class_name.len() == name.len()
            && class_name
                .iter()
                .zip(name.bytes())
                .all(|(&w, b)| w == u16::from(b))
    })
}

pub fn capture_previous_foreground() {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || IsWindowVisible(fg) == 0 || IsIconic(fg) != 0 {
            return;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(fg, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return;
        }
        // Skip cloaked (other virtual desktop / hidden UWP) windows and transient taskbar/Start
        // shell surfaces so hiding the launcher never hands focus back to a dismissed menu.
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if hr == S_OK && cloaked != 0 {
            return;
        }
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(fg, class_buf.as_mut_ptr(), class_buf.len() as i32).max(0) as usize;
        if is_transient_shell_class(&class_buf[..len.min(class_buf.len())]) {
            return;
        }
        PREV_HWND.store(fg as isize, Ordering::SeqCst);
    }
}

/// Removes custom Win32 properties attached to overlay/pin windows before destruction per MSDN
/// `SetPropW` cleanup requirements.
pub fn clear_overlay_window_props(handle: RawWindowHandle) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
    unsafe {
        let prop = super::to_wide("NonRudeHWND");
        let _ = RemovePropW(hwnd, prop.as_ptr());
    }
}

/// Hints Windows to release unused pages from the process working set on cold paths
/// (for example after a fullscreen screenshot session finishes and settles).
/// Never call on interactive render or input hot paths.
pub fn trim_working_set_cold() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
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
    }
}

/// Posts exact small/big icons from embedded resource ID 1 once on window creation so titlebars
/// and taskbar stay sharp without re-posting `WM_SETICON` on every theme toggle.
pub fn apply_window_icon(handle: RawWindowHandle) {
    let Some(hwnd) = hwnd_from_raw(handle) else {
        return;
    };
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
        // Tell Windows Explorer (`CRudeAppManager`) this fullscreen/pin overlay is not a rude
        // exclusive fullscreen app so activating it does not drop the taskbar out of Z-order.
        let prop = super::to_wide("NonRudeHWND");
        let _ = SetPropW(hwnd, prop.as_ptr(), std::ptr::without_provenance_mut(1));

        // Strip overlapped frame/caption bits that GPUI's `WindowKind::PopUp` (`WINDOW_STYLE(0)`)
        // inherits so `GetClientRect` matches `GetWindowRect` with zero border offset on all sides.
        let prev_style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let mut style = prev_style;
        style &= !(WS_CAPTION
            | WS_THICKFRAME
            | WS_BORDER
            | WS_DLGFRAME
            | WS_MINIMIZEBOX
            | WS_MAXIMIZEBOX
            | WS_SYSMENU);
        style |= WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN;
        let style_changed = style != prev_style;
        if style_changed {
            SetWindowLongPtrW(hwnd, GWL_STYLE, style as isize);
        }

        let prev_ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut ex = prev_ex;
        ex &= !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE);
        ex |= WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let ex_changed = ex != prev_ex;
        if ex_changed {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        }

        let mut cur = windows_sys::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let bounds_match = GetWindowRect(hwnd, &mut cur) != 0
            && cur.left == x
            && cur.top == y
            && (cur.right - cur.left) == w
            && (cur.bottom - cur.top) == h;

        if bounds_match {
            // Window already matches exact physical bounds (e.g. `WindowBounds::Fullscreen`):
            // avoid a redundant resize so GPUI does not recreate its D3D11 swapchain and paint twice.
            let mut flags = SWP_NOMOVE | SWP_NOSIZE;
            if !activate {
                flags |= SWP_NOACTIVATE;
            }
            if style_changed || ex_changed {
                flags |= SWP_FRAMECHANGED;
            }
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        } else {
            // Move/size once; re-apply only if Windows drifted the rect (e.g. moving across
            // mixed-DPI monitors triggered `WM_DPICHANGED` and GPUI applied the suggested RECT).
            let flags = if activate {
                SWP_FRAMECHANGED
            } else {
                SWP_NOACTIVATE | SWP_FRAMECHANGED
            };
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
            let mut after = windows_sys::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let settled = GetWindowRect(hwnd, &mut after) != 0
                && after.left == x
                && after.top == y
                && (after.right - after.left) == w
                && (after.bottom - after.top) == h;
            if !settled {
                SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
            }
        }
        if activate {
            activate_foreground_window(hwnd);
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
            // Preserve the window's configured topmost state so launcher/overlay/pin windows
            // stay always-on-top without forcing normal standalone windows to HWND_TOPMOST.
            let is_topmost = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
            if activate {
                capture_previous_foreground();
                ShowWindow(hwnd, SW_SHOW);
                if is_topmost {
                    SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
                }
                activate_foreground_window(hwnd);
            } else {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                if is_topmost {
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
            }
        } else {
            ShowWindow(hwnd, SW_HIDE);
            if restore_previous_focus {
                let prev = PREV_HWND.swap(0, Ordering::SeqCst);
                let prev_hwnd = prev as HWND;
                if prev != 0
                    && prev != hwnd as isize
                    && IsWindow(prev_hwnd) != 0
                    && IsWindowVisible(prev_hwnd) != 0
                    && IsIconic(prev_hwnd) == 0
                {
                    SetForegroundWindow(prev_hwnd);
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
            // Moving across mixed-DPI monitors may synchronously rescale the window via
            // `WM_DPICHANGED`; if the physical dimensions changed, re-center before showing.
            let mut wr2 = windows_sys::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut wr2) != 0 {
                let w2 = wr2.right - wr2.left;
                let h2 = wr2.bottom - wr2.top;
                if w2 != w || h2 != h {
                    let max_x2 = (wa.right - w2 - pad).max(wa.left + pad);
                    let max_y2 = (wa.bottom - h2 - pad).max(wa.top + pad);
                    let nx2 =
                        (wa.left + ((wa.right - wa.left) - w2) / 2).clamp(wa.left + pad, max_x2);
                    let ny2 = (wa.top + (((wa.bottom - wa.top) as f32) * top_ratio).round() as i32)
                        .clamp(wa.top + pad, max_y2);
                    if nx2 != wr2.left || ny2 != wr2.top {
                        SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            nx2,
                            ny2,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                }
            }
        }
    }
}
