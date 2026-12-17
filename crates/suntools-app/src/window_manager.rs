use crate::launcher::LauncherView;
use crate::state::{
    ActiveTool, AppEvent, AppState, apply_launcher_native_style, apply_native_chrome,
    apply_overlay_native_style, set_native_visible,
};
use crate::views::{self, PinView, ScreenshotOverlayView, SettingsView};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::*;
use image::RgbaImage;
use std::time::Duration;

pub const LAUNCHER_WIDTH: f32 = 688.0;
pub const TOOL_WIDTH: f32 = 896.0;
pub const LAUNCHER_EMPTY_HEIGHT: f32 = 384.0;

pub fn launcher_background() -> WindowBackgroundAppearance {
    if cfg!(target_os = "macos") {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// Opens the persistent floating launcher window.
pub fn open_launcher_window(show_immediately: bool, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(LAUNCHER_WIDTH), px(LAUNCHER_EMPTY_HEIGHT)),
            cx,
        )),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        window_background: launcher_background(),
        kind: WindowKind::PopUp,
        focus: show_immediately,
        show: show_immediately,
        is_movable: true,
        is_resizable: false,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let state = cx.global::<AppState>().clone();
    let is_dark = cx.theme().is_dark();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        apply_launcher_native_style(window, is_dark);
        if !show_immediately {
            set_native_visible(window, false, false);
        }
        cx.new(|cx| LauncherView::new(window, cx))
    });
    cx.spawn(async move |_| match task.await {
        Ok((handle, _view)) => {
            let mut reg = state.windows.lock().unwrap();
            reg.launcher = Some(handle);
            reg.launcher_visible = show_immediately;
        }
        Err(err) => tracing::error!("failed to open launcher window: {err:#}"),
    })
    .detach();
}

pub fn toggle_launcher(cx: &mut App) {
    let visible = cx
        .global::<AppState>()
        .windows
        .lock()
        .unwrap()
        .launcher_visible;
    if visible {
        hide_launcher(true, cx);
    } else {
        show_launcher(cx);
    }
}

pub fn show_launcher(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let handle = state.windows.lock().unwrap().launcher;
    let Some(handle) = handle else {
        open_launcher_window(true, cx);
        return;
    };

    let updated = cx.update_window(handle, |_, window, cx| {
        set_native_visible(window, true, false);
        window.activate_window();
        cx.activate(true);
    });
    if updated.is_ok() {
        state.windows.lock().unwrap().launcher_visible = true;
        // Focus is reclaimed by LauncherView's window activation observer.
    } else {
        state.windows.lock().unwrap().launcher = None;
        open_launcher_window(true, cx);
    }
}

pub fn hide_launcher(restore_prev_focus: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let handle = state.windows.lock().unwrap().launcher;
    state.windows.lock().unwrap().launcher_visible = false;
    if let Some(handle) = handle {
        let _ = cx.update_window(handle, |_, window, _cx| {
            set_native_visible(window, false, restore_prev_focus);
        });
    }
}

/// Opens a built-in tool inside its own standard resizable window (like uTools detach).
pub fn open_detached_tool(tool: ActiveTool, cx: &mut App) {
    let title = format!("SunTools — {}", tool.title());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(960.), px(640.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: false,
            ..Default::default()
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };

    let is_dark = cx.theme().is_dark();
    gpui_kit::open_window(options, cx, move |window, cx| {
        apply_native_chrome(window, is_dark, true);
        cx.new(|cx| views::DetachedToolShell::new(tool, window, cx))
    })
    .detach_and_log_err(cx);
}

/// Opens (or focuses) the Settings window.
pub fn open_settings_window(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    if let Some(existing) = state.windows.lock().unwrap().settings {
        let ok = cx.update_window(existing, |_, window, cx| {
            window.activate_window();
            cx.activate(true);
        });
        if ok.is_ok() {
            return;
        }
    }

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(640.), px(540.)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("SunTools 设置".into()),
            appears_transparent: false,
            ..Default::default()
        }),
        window_background: WindowBackgroundAppearance::Opaque,
        kind: WindowKind::Normal,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };

    let is_dark = cx.theme().is_dark();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        apply_native_chrome(window, is_dark, true);
        cx.new(|cx| SettingsView::new(window, cx))
    });
    cx.spawn(async move |_| {
        if let Ok((handle, _)) = task.await {
            state.windows.lock().unwrap().settings = Some(handle);
        }
    })
    .detach();
}

/// Closes all open screenshot overlay windows and clears cached frozen frames.
pub fn close_all_screenshots(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let handles: Vec<AnyWindowHandle> = {
        let mut reg = state.windows.lock().unwrap();
        reg.captured_monitors.clear();
        std::mem::take(&mut reg.screenshots)
    };
    for h in handles {
        let _ = cx.update_window(h, |_, window, _| {
            window.remove_window();
        });
    }
}

/// Hides the launcher, captures all monitors after a brief compositor settle delay,
/// and opens one fullscreen overlay window per monitor.
pub fn start_screenshot_session(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    if !state.windows.lock().unwrap().screenshots.is_empty() {
        close_all_screenshots(cx);
        return;
    }

    let perms = suntools_platform::check_permissions();
    if !perms.screen_recording {
        suntools_platform::request_screen_recording_permission();
        open_settings_window(cx);
        return;
    }

    hide_launcher(false, cx);

    cx.spawn(async move |cx| {
        // Let the OS compositor finish hiding the launcher before freezing the screen.
        smol::Timer::after(Duration::from_millis(90)).await;

        let captured = cx
            .background_executor()
            .spawn(async { suntools_capture::capture_all_monitors() })
            .await;

        let monitors = match captured {
            Ok(m) => m,
            Err(err) => {
                tracing::error!("screenshot capture failed: {err:#}");
                cx.update(|cx| {
                    state.emit(AppEvent::OpenSettings);
                    let _ = cx;
                });
                return;
            }
        };

        cx.update(|cx| {
            let displays = cx.displays();
            for (idx, monitor) in monitors.into_iter().enumerate() {
                // Prefer matching GPUI display bounds for exact mixed-DPI logical coordinates.
                let matched_display = displays
                    .iter()
                    .find(|d| {
                        let b = d.bounds();
                        let dx = (f32::from(b.origin.x) - monitor.x as f32).abs();
                        let dy = (f32::from(b.origin.y) - monitor.y as f32).abs();
                        dx < 4.0 && dy < 4.0
                    })
                    .or_else(|| displays.get(idx));

                let (bounds, display_id) = if let Some(d) = matched_display {
                    (d.bounds(), Some(d.id()))
                } else {
                    (
                        Bounds {
                            origin: point(px(monitor.x as f32), px(monitor.y as f32)),
                            size: size(
                                px(monitor.logical_width as f32),
                                px(monitor.logical_height as f32),
                            ),
                        },
                        None,
                    )
                };

                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    titlebar: None,
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    focus: monitor.is_primary || idx == 0,
                    show: true,
                    is_movable: false,
                    is_resizable: false,
                    ..Default::default()
                };

                let st = state.clone();
                let is_primary = monitor.is_primary || idx == 0;
                let task = gpui_kit::open_window(options, cx, move |window, cx| {
                    apply_overlay_native_style(window, true);
                    if is_primary {
                        window.activate_window();
                        cx.activate(true);
                    }
                    cx.new(|cx| ScreenshotOverlayView::new(monitor, window, cx))
                });
                cx.spawn(async move |_| {
                    if let Ok((handle, _)) = task.await {
                        st.windows.lock().unwrap().screenshots.push(handle);
                    }
                })
                .detach();
            }
        });
    })
    .detach();
}

/// Opens a borderless always-on-top pinned screenshot window.
pub fn open_pin_window(image: RgbaImage, logical_w: f32, logical_h: f32, cx: &mut App) {
    let w = logical_w.clamp(80.0, 1400.0);
    let h = logical_h.clamp(60.0, 900.0);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(w), px(h)), cx)),
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Opaque,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        apply_overlay_native_style(window, false);
        cx.new(|cx| PinView::new(image, w, h, window, cx))
    })
    .detach_and_log_err(cx);
}
