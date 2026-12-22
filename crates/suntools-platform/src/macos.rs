use crate::icns::{extract_icns_file_to_png, normalize_icns_filename};
use crate::{AppEntry, SystemAction, fnv1a_hex, has_url_scheme, parse_apple_show_all_files};
use anyhow::{Context, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder as _};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSBitmapImageFileType, NSBitmapImageRep, NSEvent,
    NSFloatingWindowLevel, NSNormalWindowLevel, NSRunningApplication, NSScreen,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSPoint, NSString, NSURL};
use objc2_vision::{
    VNImageOption, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
    VNRequestTextRecognitionLevel,
};
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

static PREV_APP_PID: Mutex<Option<i32>> = Mutex::new(None);

fn ns_window_from_raw(handle: RawWindowHandle) -> Option<Retained<NSWindow>> {
    let _mtm = MainThreadMarker::new()?;
    match handle {
        RawWindowHandle::AppKit(h) => unsafe {
            let view = h.ns_view.cast::<NSView>().as_ref();
            view.window()
        },
        _ => None,
    }
}

pub fn capture_previous_foreground() {
    let ws = NSWorkspace::sharedWorkspace();
    if let Some(front) = ws.frontmostApplication() {
        let pid = front.processIdentifier();
        if pid != std::process::id() as i32 {
            let mut guard = PREV_APP_PID.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(pid);
        }
    }
}

pub fn configure_launcher_window(handle: RawWindowHandle) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    win.setLevel(NSFloatingWindowLevel);
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
    win.setHasShadow(true);
}

pub fn configure_overlay_window(handle: RawWindowHandle, screen_saver_level: bool) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    if screen_saver_level {
        win.setLevel(NSScreenSaverWindowLevel);
    } else {
        win.setLevel(NSFloatingWindowLevel);
    }
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
}

pub fn cursor_screen_position() -> Option<(i32, i32)> {
    let mtm = MainThreadMarker::new()?;
    let primary = NSScreen::screens(mtm).firstObject()?;
    let primary_h = primary.frame().size.height;
    let mouse = NSEvent::mouseLocation();
    // Convert AppKit bottom-left coordinates into CoreGraphics top-left display coordinates
    // matching `xcap::Monitor::{x, y, width, height}` on macOS.
    Some((mouse.x.round() as i32, (primary_h - mouse.y).round() as i32))
}

pub fn set_window_topmost(handle: RawWindowHandle, topmost: bool) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    win.setLevel(if topmost {
        NSFloatingWindowLevel
    } else {
        NSNormalWindowLevel
    });
}

pub fn position_window_in_work_area(handle: RawWindowHandle, center: bool) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(screen) = win.screen().or_else(|| NSScreen::mainScreen(mtm)) else {
        return;
    };
    let vf = screen.visibleFrame();
    let wf = win.frame();
    let pad = 16.0;
    let max_x = (vf.origin.x + vf.size.width - wf.size.width - pad).max(vf.origin.x + pad);
    let max_y = (vf.origin.y + vf.size.height - wf.size.height - pad).max(vf.origin.y + pad);
    let (target_x, target_y) = if center {
        (
            vf.origin.x + (vf.size.width - wf.size.width) * 0.5,
            vf.origin.y + (vf.size.height - wf.size.height) * 0.5,
        )
    } else {
        (wf.origin.x, wf.origin.y)
    };
    let nx = target_x.clamp(vf.origin.x + pad, max_x);
    let ny = target_y.clamp(vf.origin.y + pad, max_y);
    if (nx - wf.origin.x).abs() > 0.5 || (ny - wf.origin.y).abs() > 0.5 {
        win.setFrameOrigin(NSPoint::new(nx, ny));
    }
}

pub fn position_window_on_cursor_monitor(handle: RawWindowHandle, top_ratio: f32) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let mut target = None;
    for screen in screens.iter() {
        let f = screen.frame();
        if mouse.x >= f.origin.x
            && mouse.x <= f.origin.x + f.size.width
            && mouse.y >= f.origin.y
            && mouse.y <= f.origin.y + f.size.height
        {
            target = Some(screen.visibleFrame());
            break;
        }
    }
    let Some(vf) = target.or_else(|| {
        NSScreen::mainScreen(mtm)
            .or_else(|| screens.firstObject())
            .map(|s| s.visibleFrame())
    }) else {
        return;
    };
    let wf = win.frame();
    let x = vf.origin.x + (vf.size.width - wf.size.width) * 0.5;
    let y = vf.origin.y + vf.size.height - wf.size.height - vf.size.height * (top_ratio as f64);
    let clamped_x = x.clamp(
        vf.origin.x + 16.0,
        (vf.origin.x + vf.size.width - wf.size.width - 16.0).max(vf.origin.x + 16.0),
    );
    let clamped_y = y.clamp(
        vf.origin.y + 16.0,
        (vf.origin.y + vf.size.height - wf.size.height - 16.0).max(vf.origin.y + 16.0),
    );
    win.setFrameOrigin(NSPoint::new(clamped_x, clamped_y));
}

pub fn set_window_visible(
    handle: RawWindowHandle,
    visible: bool,
    activate: bool,
    restore_previous_focus: bool,
) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    if visible {
        if activate {
            capture_previous_foreground();
            win.makeKeyAndOrderFront(None);
        } else {
            win.orderFront(None);
        }
    } else {
        win.orderOut(None);
        if restore_previous_focus {
            let pid = PREV_APP_PID
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(pid) = pid
                && let Some(app) =
                    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            {
                #[allow(deprecated)]
                let _ = app
                    .activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
            }
        }
    }
}

pub fn scan_applications(icons_dir: &Path, extra_dirs: &[PathBuf]) -> Vec<AppEntry> {
    let _ = std::fs::create_dir_all(icons_dir);
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = directories::BaseDirs::new() {
        roots.push(home.home_dir().join("Applications"));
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
        collect_bundles(&root, 0, icons_dir, &mut seen, &mut apps);
    }

    crate::prune_orphan_icons(icons_dir, &apps);
    apps
}

fn collect_bundles(
    dir: &Path,
    depth: usize,
    icons_dir: &Path,
    seen: &mut HashSet<String>,
    out: &mut Vec<AppEntry>,
) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("app") {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let key = stem.to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let meta = read_bundle_metadata(&path);
            let icon_path = extract_app_icon_png(&path, icons_dir, meta.icon_file.as_deref());
            out.push(AppEntry {
                id: format!("app:{}", path.to_string_lossy()),
                name: stem.to_string(),
                localized_name: meta.display_name.filter(|d| d != stem),
                launch_path: path,
                icon_path,
                is_virtual: false,
            });
        } else if entry.file_type().is_ok_and(|ft| ft.is_dir()) && depth < 2 {
            collect_bundles(&path, depth + 1, icons_dir, seen, out);
        }
    }
}

fn path_mtime_secs(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn extract_app_icon_png(
    app_path: &Path,
    icons_dir: &Path,
    icon_file: Option<&str>,
) -> Option<PathBuf> {
    let app_mtime = path_mtime_secs(app_path);
    let plist_mtime = path_mtime_secs(&app_path.join("Contents").join("Info.plist"));
    let key = fnv1a_hex(&format!(
        "v2|{}|{app_mtime}|{plist_mtime}",
        app_path.to_string_lossy()
    ));
    let dest = icons_dir.join(format!("{key}.png"));
    if dest.exists() {
        return Some(dest);
    }

    // Prefer pure-Rust `.icns` extraction so background scanner threads never trigger
    // AppKit graphics-context rasterization (`setSize` / `TIFFRepresentation`).
    if let Some(icon_name) = icon_file.and_then(normalize_icns_filename) {
        let icns_path = app_path.join("Contents").join("Resources").join(icon_name);
        if let Some(saved) = extract_icns_file_to_png(&icns_path, icons_dir, &dest) {
            return Some(saved);
        }
    }

    autoreleasepool(|_| {
        let path_ns = NSString::from_str(&app_path.to_string_lossy());
        let ws = NSWorkspace::sharedWorkspace();
        let img = ws.iconForFile(&path_ns);

        // Only inspect pre-existing `NSBitmapImageRep` instances; never call `setSize` or
        // `TIFFRepresentation` on a background thread.
        let mut best_rep: Option<(isize, Retained<NSBitmapImageRep>)> = None;
        for rep in img.representations().iter() {
            if let Ok(bmp) = rep.downcast::<NSBitmapImageRep>() {
                let dim = bmp.pixelsWide().min(bmp.pixelsHigh());
                if dim <= 0 {
                    continue;
                }
                let replace = match &best_rep {
                    None => true,
                    Some((cur, _)) => {
                        (*cur < 64 && dim > *cur) || (*cur >= 64 && dim >= 64 && dim < *cur)
                    }
                };
                if replace {
                    best_rep = Some((dim, bmp));
                }
            }
        }

        let (_, rep) = best_rep?;
        let props: Retained<NSDictionary<_, AnyObject>> = NSDictionary::new();
        let png =
            unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
        let dest_ns = NSString::from_str(&dest.to_string_lossy());
        if png.writeToFile_atomically(&dest_ns, true) {
            Some(dest)
        } else {
            None
        }
    })
}

pub fn recognize_text(rgba: &[u8], width: u32, height: u32) -> Result<String> {
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图片尺寸溢出"))?;
    anyhow::ensure!(rgba.len() >= expected_len, "图片像素缓冲区尺寸不匹配");

    let mut png_bytes = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png_bytes, CompressionType::Fast, FilterType::NoFilter);
    encoder
        .write_image(
            &rgba[..expected_len],
            width,
            height,
            ColorType::Rgba8.into(),
        )
        .context("编码 OCR 图像失败")?;

    autoreleasepool(|_| {
        let data = NSData::with_bytes(&png_bytes);
        let options: Retained<NSDictionary<VNImageOption, AnyObject>> = NSDictionary::new();
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &data,
            &options,
        );
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel(0)); // Accurate
        request.setUsesLanguageCorrection(true);
        let langs = NSArray::from_retained_slice(&[
            NSString::from_str("zh-Hans"),
            NSString::from_str("zh-Hant"),
            NSString::from_str("en-US"),
        ]);
        request.setRecognitionLanguages(&langs);
        let req_ref: &VNRequest = &request;
        let requests = NSArray::from_slice(&[req_ref]);
        handler
            .performRequests_error(&requests)
            .map_err(|e| anyhow::anyhow!("macOS Vision OCR 失败: {e:?}"))?;

        let mut lines = Vec::new();
        if let Some(obs_list) = request.results() {
            for obs in obs_list.iter() {
                let candidates = obs.topCandidates(1);
                if let Some(best) = candidates.firstObject() {
                    let s = best.string().to_string();
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        lines.push(trimmed.to_string());
                    }
                }
            }
        }
        Ok(lines.join("\n"))
    })
}

#[derive(Default)]
struct BundleMetadata {
    display_name: Option<String>,
    icon_file: Option<String>,
}

fn read_bundle_metadata(app_path: &Path) -> BundleMetadata {
    let plist_path = app_path.join("Contents").join("Info.plist");
    let Ok(val) = plist::Value::from_file(plist_path) else {
        return BundleMetadata::default();
    };
    let Some(dict) = val.as_dictionary() else {
        return BundleMetadata::default();
    };
    let display_name = dict
        .get("CFBundleDisplayName")
        .or_else(|| dict.get("CFBundleName"))
        .and_then(|v| v.as_string())
        .map(str::to_owned);
    let icon_file = dict
        .get("CFBundleIconFile")
        .or_else(|| dict.get("CFBundleIconName"))
        .and_then(|v| v.as_string())
        .map(str::to_owned);
    BundleMetadata {
        display_name,
        icon_file,
    }
}

fn ensure_command_ok(output: Output, action_desc: &str) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        anyhow::bail!("{action_desc}失败（退出码 {:?}）", output.status.code());
    }
    anyhow::bail!("{action_desc}失败：{detail}");
}

fn resolve_local_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

pub fn open_target(target: &str) -> Result<()> {
    anyhow::ensure!(!target.is_empty() && !target.contains('\0'), "目标路径无效");
    autoreleasepool(|_| {
        let path = Path::new(target);
        let url = if !path.exists() && has_url_scheme(target) {
            let ns = NSString::from_str(target);
            NSURL::URLWithString(&ns)
                .ok_or_else(|| anyhow::anyhow!("无法解析打开目标：'{target}'"))?
        } else {
            let resolved = resolve_local_path(path);
            let ns = NSString::from_str(&resolved.to_string_lossy());
            NSURL::fileURLWithPath(&ns)
        };
        let ws = NSWorkspace::sharedWorkspace();
        anyhow::ensure!(ws.openURL(&url), "打开 '{target}' 失败");
        Ok(())
    })
}

pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    anyhow::ensure!(
        !path.as_os_str().is_empty(),
        "在 Finder 中定位失败：路径为空"
    );
    let resolved = resolve_local_path(path);
    anyhow::ensure!(
        resolved.exists(),
        "在 Finder 中定位失败：路径不存在 {}",
        path.display()
    );
    autoreleasepool(|_| {
        let ns = NSString::from_str(&resolved.to_string_lossy());
        let url = NSURL::fileURLWithPath(&ns);
        let urls = NSArray::from_retained_slice(&[url]);
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
        Ok(())
    })
}

pub fn execute_system_action(action: SystemAction) -> Result<()> {
    match action {
        SystemAction::LockScreen => {
            // Send the macOS Lock Screen shortcut. Display sleep alone respects
            // the user's password delay and may leave the session unlocked.
            let output = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    r#"tell application "System Events" to keystroke "q" using {control down, command down}"#,
                ])
                .output()
                .context("无法请求锁屏")?;
            anyhow::ensure!(
                output.status.success(),
                "锁屏请求失败，请检查系统设置中的辅助功能和自动化权限"
            );
        }
        SystemAction::Sleep => {
            let output = Command::new("/usr/bin/pmset")
                .arg("sleepnow")
                .output()
                .context("无法请求系统睡眠")?;
            ensure_command_ok(output, "系统睡眠")?;
        }
        SystemAction::EmptyTrash => {
            let output = Command::new("/usr/bin/osascript")
                .args(["-e", r#"tell application "Finder" to empty trash"#])
                .output()
                .context("无法清空废纸篓")?;
            ensure_command_ok(output, "清空废纸篓（请检查 Finder 自动化权限）")?;
        }
        SystemAction::ToggleDarkMode => {
            let output = Command::new("/usr/bin/osascript")
                .args([
                    "-e",
                    r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#,
                ])
                .output()
                .context("无法切换深浅色模式")?;
            ensure_command_ok(output, "切换深浅色模式（请检查自动化权限）")?;
        }
        SystemAction::ToggleHiddenFiles => {
            let currently_shown = Command::new("/usr/bin/defaults")
                .args(["read", "com.apple.finder", "AppleShowAllFiles"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .is_some_and(|out| {
                    parse_apple_show_all_files(&String::from_utf8_lossy(&out.stdout))
                });
            let next_val = if currently_shown { "false" } else { "true" };
            let output = Command::new("/usr/bin/defaults")
                .args([
                    "write",
                    "com.apple.finder",
                    "AppleShowAllFiles",
                    "-bool",
                    next_val,
                ])
                .output()
                .context("无法切换显示隐藏文件")?;
            ensure_command_ok(output, "切换显示隐藏文件")?;
            let _ = Command::new("/usr/bin/killall").arg("Finder").output();
        }
        SystemAction::Restart => {
            let output = Command::new("/usr/bin/osascript")
                .args(["-e", r#"tell application "System Events" to restart"#])
                .output()
                .context("无法请求重启")?;
            ensure_command_ok(output, "重启（请检查自动化权限）")?;
        }
        SystemAction::Shutdown => {
            let output = Command::new("/usr/bin/osascript")
                .args(["-e", r#"tell application "System Events" to shut down"#])
                .output()
                .context("无法请求关机")?;
            ensure_command_ok(output, "关机（请检查自动化权限）")?;
        }
    }
    Ok(())
}

pub fn has_screen_recording_permission() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn request_screen_recording_permission() {
    unsafe {
        let _ = CGRequestScreenCaptureAccess();
    }
}

pub fn open_screen_recording_settings() -> Result<()> {
    open_target("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
}
