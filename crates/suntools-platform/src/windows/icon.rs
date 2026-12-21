use super::to_wide;
use crate::fnv1a_hex;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder as _, RgbaImage};
use std::collections::HashSet;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use windows::Win32::Foundation::SIZE;
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY,
};
use windows::core::{Interface as _, PCWSTR};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC,
};
use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

static ICON_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
const ICON_SIZE_PX: i32 = 64;

fn save_icon_atomic(img: &RgbaImage, key: &str, icons_dir: &Path, dest: &Path) -> Option<PathBuf> {
    let seq = ICON_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = icons_dir.join(format!("{key}.{}.{seq}.tmp", std::process::id()));
    let write_ok = std::fs::File::create(&tmp).ok().is_some_and(|file| {
        let writer = BufWriter::new(file);
        let encoder = PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Sub);
        encoder
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                ColorType::Rgba8.into(),
            )
            .is_ok()
    });
    if !write_ok {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, dest).is_err() {
        let _ = std::fs::remove_file(&tmp);
        if !dest.exists() {
            return None;
        }
    }
    Some(dest.to_path_buf())
}

/// Computes the mtime-keyed cache hash for a filesystem shortcut/executable icon.
pub(super) fn file_icon_cache_key(path: &Path, mtime_secs: u64) -> String {
    fnv1a_hex(&format!(
        "v2|{}|{mtime_secs}",
        path.to_string_lossy().to_ascii_lowercase()
    ))
}

/// Extracts and caches a crisp 64×64 PNG icon for a filesystem shortcut/executable whose
/// cache file is not yet present on disk.
pub(super) fn extract_file_icon_to_dest(
    path: &Path,
    key: &str,
    icons_dir: &Path,
    dest: &Path,
) -> Option<PathBuf> {
    if dest.exists() {
        return Some(dest.to_path_buf());
    }
    let wide = to_wide(path);
    // Prefer IShellItemImageFactory for HiDPI 64×64 icons; fall back to SHGetFileInfoW.
    let img = extract_via_shell_item_path(&wide).or_else(|| extract_via_shgetfileinfo(&wide))?;
    save_icon_atomic(&img, key, icons_dir, dest)
}

/// Extracts and caches a crisp 64×64 PNG icon directly from an `IShellItem` (used for UWP/MSIX).
pub(super) fn extract_shell_item_icon_png(
    item: &IShellItem,
    cache_id: &str,
    icons_dir: &Path,
    existing_icons: &HashSet<String>,
) -> Option<PathBuf> {
    let key = fnv1a_hex(&format!("v2|uwp|{}", cache_id.to_ascii_lowercase()));
    let file_name = format!("{key}.png");
    let dest = icons_dir.join(&file_name);
    if existing_icons.contains(&file_name) || dest.exists() {
        return Some(dest);
    }
    let factory: IShellItemImageFactory = item.cast().ok()?;
    let img = extract_from_image_factory(&factory)?;
    save_icon_atomic(&img, &key, icons_dir, &dest)
}

pub(super) fn file_mtime_secs(metadata: Option<&std::fs::Metadata>) -> u64 {
    metadata
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn extract_via_shell_item_path(wide: &[u16]) -> Option<RgbaImage> {
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;
    extract_from_image_factory(&factory)
}

fn extract_from_image_factory(factory: &IShellItemImageFactory) -> Option<RgbaImage> {
    let size = SIZE {
        cx: ICON_SIZE_PX,
        cy: ICON_SIZE_PX,
    };
    let hbm = unsafe { factory.GetImage(size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK) }
        .or_else(|_| unsafe { factory.GetImage(size, SIIGBF_BIGGERSIZEOK) })
        .ok()?;
    let raw_hbm = hbm.0 as HBITMAP;
    let img = unsafe { read_hbitmap_rgba(raw_hbm, std::ptr::null_mut()) };
    unsafe { DeleteObject(raw_hbm as _) };
    img
}

fn extract_via_shgetfileinfo(wide: &[u16]) -> Option<RgbaImage> {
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
        result
    }
}

unsafe fn read_hbitmap_rgba(hbm_color: HBITMAP, hbm_mask: HBITMAP) -> Option<RgbaImage> {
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
