mod apps;
mod capture;
mod clipboard;
mod icon;
mod ocr;
mod shell;
mod window;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::Foundation::{S_FALSE, S_OK};
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

pub use apps::scan_applications;
pub use capture::{
    capture_monitors_bgra, collect_visible_window_rects, wait_for_compositor_settle,
};
pub use clipboard::read_clipboard_text_bounded;
pub use ocr::recognize_text;
pub use shell::{
    current_user_ipc_id, execute_system_action, open_target, open_target_as_admin,
    reveal_in_file_manager, with_current_user_security_descriptor,
};
pub use window::{
    apply_window_chrome, apply_window_icon, capture_previous_foreground,
    clear_overlay_window_props, configure_launcher_window, configure_overlay_window,
    cursor_screen_position, position_window_in_work_area, position_window_on_cursor_monitor,
    set_overlay_physical_bounds, set_window_topmost, set_window_visible, trim_working_set_cold,
};

pub(super) fn to_wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub(super) struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub(super) fn init_sta() -> Self {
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
