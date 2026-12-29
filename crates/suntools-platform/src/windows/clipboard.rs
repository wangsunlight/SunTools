use crate::{BoundedClipboardText, scan_utf16_bounded};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

const CF_UNICODETEXT: u32 = 13;

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct GlobalLockGuard(*mut core::ffi::c_void);

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalUnlock(self.0);
        }
    }
}

/// Reads UTF-16 clipboard text directly from Win32 `CF_UNICODETEXT` and stops scanning as soon
/// as the UTF-8 byte length exceeds `max_bytes`, avoiding allocating or transcoding oversized
/// clipboard payloads. Returns `None` if the clipboard is transiently locked or unreadable so
/// the caller can fall back to `arboard`.
pub fn read_clipboard_text_bounded(max_bytes: usize) -> Option<BoundedClipboardText> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Some(BoundedClipboardText::Empty);
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let _cb = ClipboardGuard;
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Some(BoundedClipboardText::Empty);
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return None;
        }
        let raw_bytes = GlobalSize(handle);
        if raw_bytes < 2 {
            return Some(BoundedClipboardText::Empty);
        }
        let ptr = GlobalLock(handle);
        if ptr.is_null() {
            return None;
        }
        let _lock = GlobalLockGuard(handle);
        if !(ptr as usize).is_multiple_of(std::mem::align_of::<u16>()) {
            return None;
        }
        let units = std::slice::from_raw_parts(ptr.cast::<u16>(), raw_bytes / 2);
        Some(scan_utf16_bounded(units, max_bytes))
    }
}
