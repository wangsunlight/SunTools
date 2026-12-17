use crate::{AppEntry, FileEntry, PermissionStatus, SystemAction};
use anyhow::{Context, Result};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplicationActivationOptions, NSFloatingWindowLevel, NSRunningApplication,
    NSScreenSaverWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
};
use raw_window_handle::RawWindowHandle;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

static PREV_APP_PID: Mutex<Option<i32>> = Mutex::new(None);

fn ns_window_from_raw(handle: RawWindowHandle) -> Option<Retained<NSWindow>> {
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
        if pid != std::process::id() as i32
            && let Ok(mut guard) = PREV_APP_PID.lock()
        {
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

pub fn set_window_opacity(handle: RawWindowHandle, opacity: f32) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    win.setAlphaValue(opacity.clamp(0.2, 1.0) as f64);
}

pub fn set_window_visible(handle: RawWindowHandle, visible: bool, restore_previous_focus: bool) {
    let Some(win) = ns_window_from_raw(handle) else {
        return;
    };
    if visible {
        capture_previous_foreground();
        win.makeKeyAndOrderFront(None);
    } else {
        win.orderOut(None);
        if restore_previous_focus
            && let Ok(mut guard) = PREV_APP_PID.lock()
            && let Some(pid) = guard.take()
            && let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        {
            #[allow(deprecated)]
            let _ =
                app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
        }
    }
}

pub fn scan_applications(_icons_dir: &Path) -> Vec<AppEntry> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
    ];
    if let Some(home) = directories::BaseDirs::new() {
        roots.push(home.home_dir().join("Applications"));
    }

    let mut seen = HashSet::new();
    let mut apps = Vec::new();

    for root in roots {
        if !root.exists() {
            continue;
        }
        collect_bundles(&root, 0, &mut seen, &mut apps);
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn collect_bundles(dir: &Path, depth: usize, seen: &mut HashSet<String>, out: &mut Vec<AppEntry>) {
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
            let display_name = read_bundle_display_name(&path);
            out.push(AppEntry {
                id: format!("app:{}", path.to_string_lossy()),
                name: stem.to_string(),
                localized_name: display_name.filter(|d| d != stem),
                launch_path: path,
                icon_path: None,
            });
        } else if path.is_dir() && depth < 2 {
            collect_bundles(&path, depth + 1, seen, out);
        }
    }
}

fn read_bundle_display_name(app_path: &Path) -> Option<String> {
    let plist_path = app_path.join("Contents").join("Info.plist");
    let val = plist::Value::from_file(plist_path).ok()?;
    let dict = val.as_dictionary()?;
    dict.get("CFBundleDisplayName")
        .or_else(|| dict.get("CFBundleName"))
        .and_then(|v| v.as_string())
        .map(|s| s.to_string())
}

pub fn query_spotlight(
    query: &str,
    ext_filter: Option<&str>,
    max_results: usize,
    cancel: &AtomicBool,
) -> Option<Vec<FileEntry>> {
    let escaped = query.replace('\\', "\\\\").replace('"', "\\\"");
    let mut expr = format!(r#"kMDItemFSName == "*{escaped}*"cdw"#);
    if let Some(ext) = ext_filter {
        let ext_clean = ext.trim_start_matches('.').replace('"', "");
        if !ext_clean.is_empty() {
            expr = format!(r#"({expr}) && kMDItemFSName == "*.{ext_clean}"c"#);
        }
    }

    let mut child = Command::new("mdfind")
        .arg(&expr)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = BufReader::new(stdout);
    let mut out = Vec::with_capacity(max_results.min(128));

    for line in reader.lines().map_while(Result::ok) {
        if cancel.load(Ordering::Relaxed) || out.len() >= max_results {
            let _ = child.kill();
            break;
        }
        let path = PathBuf::from(line.trim());
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let meta = std::fs::metadata(&path).ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified_at = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let ext = if is_dir {
            String::new()
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default()
        };
        out.push(FileEntry {
            path,
            name: name.to_string(),
            ext,
            size,
            modified_at,
            is_dir,
        });
    }
    let _ = child.wait();
    Some(out)
}

pub fn open_target(target: &str) -> Result<()> {
    Command::new("open")
        .arg(target)
        .spawn()
        .with_context(|| format!("failed to open {target}"))?;
    Ok(())
}

pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    Command::new("open")
        .args(["-R", &path.to_string_lossy()])
        .spawn()
        .with_context(|| format!("failed to reveal {}", path.display()))?;
    Ok(())
}

pub fn execute_system_action(action: SystemAction) -> Result<()> {
    match action {
        SystemAction::LockScreen => {
            Command::new("pmset").arg("displaysleepnow").spawn()?;
        }
        SystemAction::Sleep => {
            Command::new("pmset").arg("sleepnow").spawn()?;
        }
        SystemAction::EmptyTrash => {
            Command::new("osascript")
                .args(["-e", r#"tell application "Finder" to empty trash"#])
                .spawn()?;
        }
        SystemAction::ToggleDarkMode => {
            Command::new("osascript")
                .args([
                    "-e",
                    r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#,
                ])
                .spawn()?;
        }
        SystemAction::ToggleHiddenFiles => {
            Command::new("sh")
                .args([
                    "-c",
                    r#"cur=$(defaults read com.apple.finder AppleShowAllFiles 2>/dev/null || echo false); if [ "$cur" = "true" ] || [ "$cur" = "1" ]; then defaults write com.apple.finder AppleShowAllFiles -bool false; else defaults write com.apple.finder AppleShowAllFiles -bool true; fi; killall Finder"#,
                ])
                .spawn()?;
        }
        SystemAction::Restart => {
            Command::new("osascript")
                .args(["-e", r#"tell application "System Events" to restart"#])
                .spawn()?;
        }
        SystemAction::Shutdown => {
            Command::new("osascript")
                .args(["-e", r#"tell application "System Events" to shut down"#])
                .spawn()?;
        }
    }
    Ok(())
}

pub fn check_permissions() -> PermissionStatus {
    let screen_recording = unsafe { CGPreflightScreenCaptureAccess() };
    PermissionStatus {
        screen_recording,
        accessibility: true,
    }
}

pub fn request_screen_recording_permission() {
    unsafe {
        let _ = CGRequestScreenCaptureAccess();
    }
}

pub fn open_screen_recording_settings() -> Result<()> {
    open_target("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
}
