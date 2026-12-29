use crate::NativeMonitorBgra;
use anyhow::{Context, Result};
use image::RgbaImage;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{FreeLibrary, HWND, LPARAM, RECT, S_OK};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DEVMODEW,
    DIB_RGB_COLORS, DM_POSITION, DeleteDC, DeleteObject, ENUM_CURRENT_SETTINGS,
    EnumDisplayMonitors, EnumDisplaySettingsW, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC,
    HGDIOBJ, HMONITOR, MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowRect, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, MONITORINFOF_PRIMARY, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SendMessageTimeoutW, WM_GETTEXTLENGTH,
};

type GetDpiForMonitorFn = unsafe extern "system" fn(
    h_monitor: HMONITOR,
    dpi_type: u32,
    dpi_x: *mut u32,
    dpi_y: *mut u32,
) -> i32;

fn get_dpi_for_monitor_fn() -> Option<GetDpiForMonitorFn> {
    static PROC: OnceLock<Option<GetDpiForMonitorFn>> = OnceLock::new();
    *PROC.get_or_init(|| {
        let dll = super::to_wide("Shcore.dll");
        // Load strictly from System32 to avoid DLL hijacking; keep loaded only if resolved.
        let module = unsafe {
            LoadLibraryExW(
                dll.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        let Some(proc) = (unsafe { GetProcAddress(module, c"GetDpiForMonitor".as_ptr().cast()) })
        else {
            unsafe {
                FreeLibrary(module);
            }
            return None;
        };
        // SAFETY: `GetDpiForMonitor` in Shcore.dll matches the documented stdcall signature.
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, GetDpiForMonitorFn>(proc)
        })
    })
}

fn monitor_scale_factor(h_monitor: HMONITOR) -> f32 {
    if let Some(get_dpi) = get_dpi_for_monitor_fn() {
        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        if unsafe { get_dpi(h_monitor, 0, &mut dpi_x, &mut dpi_y) } == S_OK && dpi_x > 0 {
            return dpi_x as f32 / 96.0;
        }
    }
    1.0
}

#[derive(Clone, Copy)]
struct MonitorSpec {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_factor: f32,
    is_primary: bool,
}

unsafe extern "system" fn enum_monitors_proc(
    h_monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> i32 {
    // SAFETY: `lparam` points to the live `Vec<HMONITOR>` owned by `enumerate_monitors`.
    let out = unsafe { &mut *(lparam as *mut Vec<HMONITOR>) };
    out.push(h_monitor);
    1
}

fn enumerate_monitors() -> Result<Vec<MonitorSpec>> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_monitors_proc),
            (&mut handles as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    anyhow::ensure!(ok != 0, "EnumDisplayMonitors failed");

    let mut specs = Vec::with_capacity(handles.len());
    for h_monitor in handles {
        let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(h_monitor, (&mut info as *mut MONITORINFOEXW).cast()) } == 0 {
            continue;
        }
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

        let mut dev_mode: DEVMODEW = unsafe { std::mem::zeroed() };
        dev_mode.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        let (x, y, width, height) = if unsafe {
            EnumDisplaySettingsW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dev_mode)
        } != 0
            && (dev_mode.dmFields & DM_POSITION) != 0
            && dev_mode.dmPelsWidth > 0
            && dev_mode.dmPelsHeight > 0
        {
            let pos = unsafe { dev_mode.Anonymous1.Anonymous2.dmPosition };
            (pos.x, pos.y, dev_mode.dmPelsWidth, dev_mode.dmPelsHeight)
        } else {
            let rc = info.monitorInfo.rcMonitor;
            let w = rc.right.saturating_sub(rc.left).max(0) as u32;
            let h = rc.bottom.saturating_sub(rc.top).max(0) as u32;
            if w == 0 || h == 0 {
                continue;
            }
            (rc.left, rc.top, w, h)
        };

        specs.push(MonitorSpec {
            x,
            y,
            width,
            height,
            scale_factor: monitor_scale_factor(h_monitor),
            is_primary,
        });
    }
    Ok(specs)
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ReleaseDC(std::ptr::null_mut(), self.0);
            }
        }
    }
}

struct CompatDc(HDC);
impl Drop for CompatDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

struct SelectGuard {
    dc: HDC,
    prev: HGDIOBJ,
}

impl Drop for SelectGuard {
    fn drop(&mut self) {
        if !self.dc.is_null() && !self.prev.is_null() {
            unsafe {
                SelectObject(self.dc, self.prev);
            }
        }
    }
}

/// Copies top-down BGRA8 pixels while forcing alpha = 255 in a single pass using 64-bit word
/// operations (LLVM auto-vectorizes to SSE2/AVX2/NEON). Desktop framebuffers captured via GDI
/// `BitBlt` are always opaque, but mixed GDI/RDP/DirectComposition surfaces can leave alpha == 0.
fn copy_bgra_opaque_slice(src: &[u8], dst: &mut [u8]) {
    debug_assert_eq!(src.len(), dst.len());
    const ALPHA_MASK_U64: u64 = u64::from_le_bytes([0, 0, 0, 255, 0, 0, 0, 255]);
    let (src8, src_rem) = src.as_chunks::<8>();
    let (dst8, dst_rem) = dst.as_chunks_mut::<8>();
    for (s, d) in src8.iter().zip(dst8.iter_mut()) {
        *d = (u64::from_le_bytes(*s) | ALPHA_MASK_U64).to_le_bytes();
    }
    let (src4, src_tail) = src_rem.as_chunks::<4>();
    let (dst4, dst_tail) = dst_rem.as_chunks_mut::<4>();
    for (s, d) in src4.iter().zip(dst4.iter_mut()) {
        *d = [s[0], s[1], s[2], 255];
    }
    dst_tail.copy_from_slice(src_tail);
}

/// Copies a full monitor BGRA buffer while forcing alpha = 255, splitting across worker threads
/// for large displays (>= 1 MP) so 4K captures finish in sub-millisecond time.
fn copy_bgra_opaque(src: &[u8]) -> Vec<u8> {
    const PARALLEL_THRESHOLD_BYTES: usize = 1024 * 1024 * 4;
    let len = src.len();
    let mut dst: Vec<u8> = Vec::with_capacity(len);
    let spare = &mut dst.spare_capacity_mut()[..len];

    if len >= PARALLEL_THRESHOLD_BYTES {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(1);
        if threads > 1 {
            // Split on 4-byte pixel boundaries so worker count never exceeds `threads` and
            // every chunk (including any trailing partial bytes) is initialized completely.
            let pixels = len.div_ceil(4);
            let chunk_bytes = pixels.div_ceil(threads) * 4;
            std::thread::scope(|scope| {
                for (s_chunk, d_chunk) in src.chunks(chunk_bytes).zip(spare.chunks_mut(chunk_bytes))
                {
                    scope.spawn(move || {
                        // SAFETY: `d_chunk` is exclusively borrowed and `copy_bgra_opaque_slice`
                        // writes every byte in `0..d_chunk.len()` before `set_len(len)`.
                        let d_bytes = unsafe {
                            std::slice::from_raw_parts_mut(
                                d_chunk.as_mut_ptr().cast::<u8>(),
                                d_chunk.len(),
                            )
                        };
                        copy_bgra_opaque_slice(s_chunk, d_bytes);
                    });
                }
            });
            // SAFETY: every byte in `0..len` was initialized above.
            unsafe {
                dst.set_len(len);
            }
            return dst;
        }
    }

    // SAFETY: `spare` covers `0..len` and `copy_bgra_opaque_slice` initializes every byte.
    let d_bytes = unsafe { std::slice::from_raw_parts_mut(spare.as_mut_ptr().cast::<u8>(), len) };
    copy_bgra_opaque_slice(src, d_bytes);
    unsafe {
        dst.set_len(len);
    }
    dst
}

fn capture_single_monitor_bgra(spec: MonitorSpec) -> Result<NativeMonitorBgra> {
    let w = i32::try_from(spec.width).context("monitor width exceeds i32")?;
    let h = i32::try_from(spec.height).context("monitor height exceeds i32")?;
    let byte_len = (spec.width as usize)
        .checked_mul(spec.height as usize)
        .and_then(|px| px.checked_mul(4))
        .context("monitor buffer size overflow")?;
    let byte_len_u32 = u32::try_from(byte_len).context("monitor buffer size exceeds u32")?;

    let screen_dc = ScreenDc(unsafe { GetDC(std::ptr::null_mut()) });
    anyhow::ensure!(!screen_dc.0.is_null(), "GetDC(NULL) failed");

    let mem_dc = CompatDc(unsafe { CreateCompatibleDC(screen_dc.0) });
    anyhow::ensure!(!mem_dc.0.is_null(), "CreateCompatibleDC failed");

    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h, // top-down BGRA8
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: byte_len_u32,
        ..unsafe { std::mem::zeroed() }
    };

    // Allocate a top-down 32-bit DIB section so `BitBlt` writes directly into CPU-readable
    // BGRA memory, skipping the `CreateCompatibleBitmap` + `GetDIBits` extra full-frame copy.
    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let bitmap = BitmapGuard(unsafe {
        CreateDIBSection(
            screen_dc.0,
            &bmi,
            DIB_RGB_COLORS,
            &mut bits_ptr,
            std::ptr::null_mut(),
            0,
        )
    });
    anyhow::ensure!(
        !bitmap.0.is_null() && !bits_ptr.is_null(),
        "CreateDIBSection failed"
    );

    let buf = {
        let prev_obj = unsafe { SelectObject(mem_dc.0, bitmap.0) };
        let hgdi_error = (-1isize) as HGDIOBJ;
        anyhow::ensure!(
            !prev_obj.is_null() && prev_obj != hgdi_error,
            "SelectObject failed for monitor at ({}, {})",
            spec.x,
            spec.y
        );
        let _selected = SelectGuard {
            dc: mem_dc.0,
            prev: prev_obj,
        };
        // Use plain `SRCCOPY` on DWM-composited Windows 10/11 desktops to avoid `CAPTUREBLT`'s
        // hardware cursor flicker and extra layered-window rasterization overhead.
        let blt_ok = unsafe { BitBlt(mem_dc.0, 0, 0, w, h, screen_dc.0, spec.x, spec.y, SRCCOPY) };
        anyhow::ensure!(
            blt_ok != 0,
            "BitBlt failed for monitor at ({}, {})",
            spec.x,
            spec.y
        );
        // Ensure GDI batch queue has flushed into the DIB section before reading `bits_ptr`.
        unsafe {
            let _ = GdiFlush();
        }
        // SAFETY: `CreateDIBSection` allocated `w * h * 4` contiguous bytes owned by `bitmap`,
        // which stays alive until after `copy_bgra_opaque` completes.
        let dib_slice = unsafe { std::slice::from_raw_parts(bits_ptr.cast::<u8>(), byte_len) };
        copy_bgra_opaque(dib_slice)
    };

    let bgra = RgbaImage::from_raw(spec.width, spec.height, buf)
        .context("captured BGRA buffer dimensions mismatch")?;

    Ok(NativeMonitorBgra {
        x: spec.x,
        y: spec.y,
        logical_width: spec.width,
        logical_height: spec.height,
        scale_factor: spec.scale_factor,
        is_primary: spec.is_primary,
        bgra,
    })
}

/// Captures every active display straight into top-down BGRA8 buffers (parallel across monitors),
/// avoiding xcap's BGRA -> RGBA -> BGRA double swizzle and zero-fill overhead.
pub fn capture_monitors_bgra() -> Result<Vec<NativeMonitorBgra>> {
    let specs = enumerate_monitors()?;
    if specs.is_empty() {
        anyhow::bail!("no displays available to capture");
    }

    if specs.len() == 1 {
        return Ok(vec![capture_single_monitor_bgra(specs[0])?]);
    }

    let results: Vec<Result<NativeMonitorBgra>> = std::thread::scope(|scope| {
        let handles: Vec<_> = specs
            .into_iter()
            .map(|spec| scope.spawn(move || capture_single_monitor_bgra(spec)))
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("monitor capture thread panicked")))
            })
            .collect()
    });

    let mut out = Vec::with_capacity(results.len());
    let mut last_err = None;
    for res in results {
        match res {
            Ok(m) => out.push(m),
            Err(err) => last_err = Some(err),
        }
    }
    if out.is_empty() {
        if let Some(err) = last_err {
            return Err(err);
        }
        anyhow::bail!("no displays available to capture");
    }
    Ok(out)
}

struct EnumWindowsCtx {
    cur_pid: u32,
    rects: Vec<(i32, i32, u32, u32)>,
}

fn utf16_eq_ascii(slice: &[u16], ascii: &str) -> bool {
    slice.len() == ascii.len()
        && slice
            .iter()
            .zip(ascii.bytes())
            .all(|(&w, b)| w == u16::from(b))
}

unsafe extern "system" fn enum_visible_windows_proc(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: `lparam` points to the stack-local `EnumWindowsCtx` in `collect_visible_window_rects`.
    let ctx = unsafe { &mut *(lparam as *mut EnumWindowsCtx) };

    if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
        return 1;
    }

    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };

    // Launcher, screenshot overlays, and pin windows all have empty titles, so filtering
    // on non-empty title skips them while keeping titled SunTools tool/settings windows.
    // For our own process, use SendMessageTimeoutW so a busy UI thread can never stall capture.
    let title_len = if pid == ctx.cur_pid {
        let mut res: usize = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETTEXTLENGTH,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                &mut res,
            )
        };
        if sent == 0 { 0 } else { res as i32 }
    } else {
        unsafe { GetWindowTextLengthW(hwnd) }
    };
    if title_len <= 0 {
        return 1;
    }

    let mut class_buf = [0u16; 64];
    let class_len = unsafe { GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32) }
        .max(0) as usize;
    let class_slice = &class_buf[..class_len.min(class_buf.len())];
    if class_slice.is_empty()
        || utf16_eq_ascii(class_slice, "Progman")
        || utf16_eq_ascii(class_slice, "Button")
    {
        return 1;
    }

    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    };
    if hr == S_OK && cloaked != 0 {
        return 1;
    }

    let mut rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let bounds_hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut rc as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if bounds_hr != S_OK && unsafe { GetWindowRect(hwnd, &mut rc) } == 0 {
        return 1;
    }

    let width = rc.right.saturating_sub(rc.left);
    let height = rc.bottom.saturating_sub(rc.top);
    if width >= 32 && height >= 32 {
        ctx.rects
            .push((rc.left, rc.top, width as u32, height as u32));
    }
    1
}

/// Collects visible, non-minimized, non-cloaked top-level window bounds in front-to-back Z order
/// using a single zero-allocation `EnumWindows` pass.
pub fn collect_visible_window_rects() -> Vec<(i32, i32, u32, u32)> {
    let mut ctx = EnumWindowsCtx {
        cur_pid: unsafe { GetCurrentProcessId() },
        rects: Vec::with_capacity(32),
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_visible_windows_proc),
            (&mut ctx as *mut EnumWindowsCtx) as LPARAM,
        );
    }
    ctx.rects
}

/// Waits for DWM to finish compositing a just-hidden SunTools window before capturing the desktop.
/// Two `DwmFlush` calls typically take ~16–33 ms (vs. a 120 ms fixed timer).
pub fn wait_for_compositor_settle() {
    let start = Instant::now();
    let ok1 = unsafe { DwmFlush() } == S_OK;
    let ok2 = unsafe { DwmFlush() } == S_OK;
    let elapsed = start.elapsed();
    // On headless/disconnected sessions `DwmFlush` may return immediately; keep a brief floor.
    if (!ok1 || !ok2) || elapsed < Duration::from_millis(12) {
        let floor = Duration::from_millis(45);
        if let Some(rem) = floor.checked_sub(elapsed) {
            std::thread::sleep(rem);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::copy_bgra_opaque;

    #[test]
    fn opaque_copy_forces_every_pixel_opaque_including_odd_pixel_counts() {
        let mixed = vec![
            10, 20, 30, 255, 40, 50, 60, 0, 70, 80, 90, 128, 1, 2, 3, 0, 9, 8, 7, 17,
        ];
        let out = copy_bgra_opaque(&mixed);
        assert_eq!(out.len(), mixed.len());
        assert!(out.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        assert_eq!(&out[0..3], &[10, 20, 30]);
        assert_eq!(&out[4..7], &[40, 50, 60]);
        assert_eq!(&out[16..19], &[9, 8, 7]);

        let blank = vec![10, 20, 30, 0, 40, 50, 60, 0, 70, 80, 90, 0];
        let out_blank = copy_bgra_opaque(&blank);
        assert!(out_blank.as_chunks::<4>().0.iter().all(|px| px[3] == 255));

        // Parallel branch (> 4 MiB) with an odd pixel count (1027 * 1025).
        let pixel_count = 1027usize * 1025;
        let mut big = Vec::with_capacity(pixel_count * 4);
        for i in 0..pixel_count {
            big.push((i & 0xFF) as u8);
            big.push(((i >> 8) & 0xFF) as u8);
            big.push(((i.wrapping_mul(13)) & 0xFF) as u8);
            big.push(0);
        }
        let out_big = copy_bgra_opaque(&big);
        assert_eq!(out_big.len(), big.len());
        assert!(out_big.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        assert_eq!(&out_big[0..3], &big[0..3]);
        let last = (pixel_count - 1) * 4;
        assert_eq!(&out_big[last..last + 3], &big[last..last + 3]);
    }
}
