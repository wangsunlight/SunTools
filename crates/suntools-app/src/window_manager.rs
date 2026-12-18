use crate::launcher::LauncherView;
#[cfg(not(target_os = "windows"))]
use crate::state::apply_overlay_native_style;
use crate::state::{
    ActiveTool, AppEvent, AppState, apply_launcher_native_style, apply_native_chrome,
    raw_window_handle_of, read_clipboard_text_bounded, read_image_from_clipboard,
    run_native_deferred,
};
use crate::views::{self, PinView, ScreenshotOverlayView, SettingsView};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::*;
use image::RgbaImage;
use std::time::{Duration, Instant};

pub const TOOL_WIDTH: f32 = 940.0;
pub const TOOL_DEFAULT_HEIGHT: f32 = 590.0;
pub const LAUNCHER_EMPTY_HEIGHT: f32 = 244.0;

pub fn launcher_width(cx: &App) -> f32 {
    cx.global::<AppState>()
        .config()
        .default_window_width
        .clamp(600.0, 960.0)
}

pub fn launcher_background() -> WindowBackgroundAppearance {
    WindowBackgroundAppearance::Opaque
}

/// Opens the persistent floating launcher window.
pub fn open_launcher_window(
    show_immediately: bool,
    initial_tool: Option<ActiveTool>,
    cx: &mut App,
) {
    let lw = launcher_width(cx);
    let init_size = if initial_tool.is_some() {
        size(px(TOOL_WIDTH), px(TOOL_DEFAULT_HEIGHT))
    } else {
        size(px(lw), px(LAUNCHER_EMPTY_HEIGHT))
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, init_size, cx)),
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
    let state_for_open = state.clone();
    let is_dark = cx.theme().is_dark();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        apply_launcher_native_style(window, is_dark);
        let lv = cx.new(|cx| LauncherView::new(initial_tool, window, cx));
        state_for_open.windows.lock().unwrap().launcher_view = Some(lv.clone());
        if show_immediately {
            run_native_deferred(window, cx, |raw| {
                suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
            });
        } else {
            run_native_deferred(window, cx, |raw| {
                suntools_platform::set_window_visible(raw, false, false);
            });
        }
        lv
    });
    cx.spawn(async move |_| match task.await {
        Ok((handle, _view)) => {
            let mut reg = state.windows.lock().unwrap();
            reg.launcher = Some(handle);
            reg.launcher_visible = show_immediately;
            if show_immediately {
                reg.last_shown_at = Some(Instant::now());
            }
        }
        Err(err) => tracing::error!("failed to open launcher window: {err:#}"),
    })
    .detach();
}

pub fn toggle_launcher(cx: &mut App) {
    let (handle, visible, recently_hidden) = {
        let reg = cx.global::<AppState>().windows.lock().unwrap();
        let recent = reg
            .last_hidden_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(240));
        (reg.launcher, reg.launcher_visible, recent)
    };
    if let Some(h) = handle {
        match cx.update_window(h, |_, window, _| window.is_window_active()) {
            Ok(is_active) if visible && is_active => {
                hide_launcher(true, cx);
                return;
            }
            Ok(_) if visible => {
                // Visible but buried behind other windows: bring forward cleanly instead of hiding.
                show_launcher(cx);
                return;
            }
            Ok(_) => {}
            Err(_) => {
                // Window was closed externally (e.g. Alt+F4): clear stale handle so it reopens immediately.
                let mut reg = cx.global::<AppState>().windows.lock().unwrap();
                reg.launcher = None;
                reg.launcher_view = None;
                reg.launcher_visible = false;
            }
        }
    }
    if !recently_hidden {
        show_launcher(cx);
    }
}

pub fn show_launcher(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (handle, view) = {
        let reg = state.windows.lock().unwrap();
        (reg.launcher, reg.launcher_view.clone())
    };
    let Some(handle) = handle else {
        open_launcher_window(true, None, cx);
        return;
    };

    // Capture the real external foreground app before inspecting clipboard or showing our window.
    suntools_platform::capture_previous_foreground();

    let mut raw_opt = None;
    let updated = cx.update_window(handle, |_, window, cx| {
        if let Some(ref v) = view {
            v.update(cx, |lv, cx| lv.prepare_for_show(window, cx));
        }
        raw_opt = raw_window_handle_of(window);
    });
    if updated.is_ok() {
        {
            let mut reg = state.windows.lock().unwrap();
            reg.launcher_visible = true;
            reg.last_hidden_at = None;
            reg.last_shown_at = Some(Instant::now());
        }
        let st = state.clone();
        let view_focus = view;
        cx.spawn(async move |cx| {
            if !st.windows.lock().unwrap().launcher_visible {
                return;
            }
            // Run Win32 positioning/show outside any `cx.update` borrow to avoid `WM_MOVE` re-entrancy.
            if let Some(raw) = raw_opt {
                suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
                suntools_platform::set_window_visible(raw, true, false);
            }
            let _ = cx.update_window(handle, |_, window, cx| {
                window.activate_window();
                cx.activate(true);
                if let Some(ref v) = view_focus {
                    v.update(cx, |lv, cx| lv.focus_search(window, cx));
                }
            });
            // Re-align once after Win32 commits an asynchronous resize.
            smol::Timer::after(Duration::from_millis(28)).await;
            if st.windows.lock().unwrap().launcher_visible
                && let Some(raw) = raw_opt
            {
                suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
            }
        })
        .detach();
    } else {
        let mut reg = state.windows.lock().unwrap();
        reg.launcher = None;
        reg.launcher_view = None;
        reg.launcher_visible = false;
        drop(reg);
        open_launcher_window(true, None, cx);
    }
}

/// Hides the launcher directly from INSIDE `LauncherView` (avoids re-entrant `cx.update_window`).
pub fn hide_launcher_current(window: &mut Window, restore_prev_focus: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    {
        let mut reg = state.windows.lock().unwrap();
        reg.launcher_visible = false;
        reg.last_hidden_at = Some(Instant::now());
    }
    run_native_deferred(window, cx, move |raw| {
        if !state.windows.lock().unwrap().launcher_visible {
            suntools_platform::set_window_visible(raw, false, restore_prev_focus);
        }
    });
}

/// Hides the launcher from OUTSIDE the launcher window (e.g. hotkey, tray, or screenshot trigger),
/// resetting transient search state and closing any embedded tool pane so the next open is clean.
pub fn hide_launcher(restore_prev_focus: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (handle, view) = {
        let mut reg = state.windows.lock().unwrap();
        reg.launcher_visible = false;
        reg.last_hidden_at = Some(Instant::now());
        (reg.launcher, reg.launcher_view.clone())
    };
    if let Some(handle) = handle {
        let mut raw_opt = None;
        let _ = cx.update_window(handle, |_, window, cx| {
            if let Some(ref v) = view {
                v.update(cx, |lv, cx| lv.prepare_for_hide(false, window, cx));
            }
            raw_opt = raw_window_handle_of(window);
        });
        if let Some(raw) = raw_opt {
            cx.foreground_executor()
                .spawn(async move {
                    if !state.windows.lock().unwrap().launcher_visible {
                        suntools_platform::set_window_visible(raw, false, restore_prev_focus);
                    }
                })
                .detach();
        }
    }
}

/// Opens a built-in tool inside its own standard resizable window.
pub fn open_detached_tool(tool: ActiveTool, cx: &mut App) {
    open_detached_with(
        tool.title(),
        Box::new(move |window, cx| views::build_tool_view(&tool, false, window, cx)),
        cx,
    )
    .detach_and_log_err(cx);
}

pub fn open_detached_with(
    title: &str,
    build: views::ToolBuilder,
    cx: &mut App,
) -> Task<anyhow::Result<()>> {
    let title = format!("SunTools — {title}");
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(1020.), px(680.)), cx)),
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

    let state = cx.global::<AppState>().clone();
    let is_dark = cx.theme().is_dark();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        apply_native_chrome(window, is_dark, true);
        cx.new(|cx| views::DetachedToolShell::new(build, window, cx))
    });
    cx.spawn(async move |_| {
        let (handle, _) = task.await?;
        state.windows.lock().unwrap().detached.push(handle);
        Ok(())
    })
}

/// Opens (or focuses) the Settings window.
pub fn open_settings_window(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (existing, existing_view) = {
        let reg = state.windows.lock().unwrap();
        (reg.settings, reg.settings_view.clone())
    };
    if let Some(existing) = existing {
        let ok = cx.update_window(existing, |_, window, cx| {
            if let Some(view) = existing_view {
                view.update(cx, |v, cx| {
                    v.select_page(views::settings::SettingsPage::General, cx)
                });
            }
            window.activate_window();
            cx.activate(true);
        });
        if ok.is_ok() {
            return;
        }
    }

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(720.), px(640.)), cx)),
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
        cx.new(|cx| SettingsView::new(false, window, cx))
    });
    cx.spawn(async move |_| {
        if let Ok((handle, view)) = task.await {
            let mut reg = state.windows.lock().unwrap();
            reg.settings = Some(handle);
            reg.settings_view = Some(view);
        }
    })
    .detach();
}

/// Closes all open screenshot overlay windows from OUTSIDE any screenshot window.
pub fn close_all_screenshots(cx: &mut App) {
    let handles: Vec<AnyWindowHandle> = {
        let mut reg = cx.global::<AppState>().windows.lock().unwrap();
        std::mem::take(&mut reg.screenshots)
    };
    for h in handles {
        let _ = cx.update_window(h, |_, window, _| {
            window.remove_window();
        });
    }
}

/// Keep the current crop and annotations alive while the native dialog runs.
/// Show the active monitor last so keyboard focus returns to the selection.
pub fn show_screenshot_overlays(current: &Window, visible: bool, cx: &mut App) {
    let handles = cx
        .global::<AppState>()
        .windows
        .lock()
        .unwrap()
        .screenshots
        .clone();
    let toggle = move |raw| suntools_platform::set_window_visible(raw, visible, false);
    for handle in handles {
        if handle != current.window_handle() {
            let _ = cx.update_window(handle, |_, window, cx| {
                run_native_deferred(window, cx, toggle)
            });
        }
    }
    run_native_deferred(current, cx, toggle);
}

/// Closes all screenshot overlays safely from INSIDE `ScreenshotOverlayView`.
pub fn close_screenshots_from(current: &mut Window, cx: &mut App) {
    let current_handle = current.window_handle();
    let mut all: Vec<AnyWindowHandle> = {
        let mut reg = cx.global::<AppState>().windows.lock().unwrap();
        std::mem::take(&mut reg.screenshots)
    };
    if !all.contains(&current_handle) {
        all.push(current_handle);
    }
    // Defer removal until after the current input event dispatch completes so GPUI does not log
    // "dispatching input for window ...: window not found".
    cx.defer(move |cx| {
        for h in all {
            let _ = cx.update_window(h, |_, window, _| {
                window.remove_window();
            });
        }
    });
}

/// Hides the launcher, captures all monitors after a brief compositor settle delay,
/// and opens one fullscreen overlay window per monitor.
pub fn start_screenshot_session(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let existing = state.windows.lock().unwrap().screenshots.clone();
    if !existing.is_empty() {
        let any_live = existing
            .iter()
            .any(|h| cx.update_window(*h, |_, _, _| {}).is_ok());
        close_all_screenshots(cx);
        if any_live {
            return;
        }
    }

    let perms = suntools_platform::check_permissions();
    if !perms.screen_recording {
        suntools_platform::request_screen_recording_permission();
        open_settings_window(cx);
        return;
    }

    hide_launcher(false, cx);

    cx.spawn(async move |cx| {
        smol::Timer::after(Duration::from_millis(120)).await;

        let captured = cx
            .background_executor()
            .spawn(async { suntools_capture::capture_all_monitors() })
            .await;

        let monitors = match captured {
            Ok(m) => m,
            Err(err) => {
                tracing::error!("screenshot capture failed: {err:#}");
                cx.update(|_| {
                    state.emit(AppEvent::OpenSettings);
                });
                return;
            }
        };

        cx.update(|cx| {
            let displays = cx.displays();
            let primary_display = cx.primary_display();
            let cursor_pos = suntools_platform::cursor_screen_position();
            let cursor_monitor_idx = cursor_pos.and_then(|(mx, my)| {
                monitors.iter().position(|m| {
                    mx >= m.x
                        && mx < m.x + m.physical_width() as i32
                        && my >= m.y
                        && my < m.y + m.physical_height() as i32
                })
            });
            for (idx, monitor) in monitors.into_iter().enumerate() {
                let sf = monitor.scale_factor.max(1.0);
                let matched_display = if monitor.is_primary {
                    primary_display
                        .as_ref()
                        .and_then(|pd| displays.iter().find(|d| d.id() == pd.id()))
                } else {
                    None
                }
                .or_else(|| {
                    displays.iter().find(|d| {
                        let b = d.bounds();
                        let bx = f32::from(b.origin.x);
                        let by = f32::from(b.origin.y);
                        let direct = (bx - monitor.x as f32).abs() < 6.0
                            && (by - monitor.y as f32).abs() < 6.0;
                        let scaled = (bx - monitor.x as f32 / sf).abs() < 6.0
                            && (by - monitor.y as f32 / sf).abs() < 6.0;
                        direct || scaled
                    })
                })
                .or_else(|| displays.get(idx));

                let (bounds, display_id) = if let Some(d) = matched_display {
                    (d.bounds(), Some(d.id()))
                } else {
                    #[cfg(target_os = "windows")]
                    let fallback = Bounds {
                        origin: point(px(monitor.x as f32 / sf), px(monitor.y as f32 / sf)),
                        size: size(
                            px(monitor.physical_width() as f32 / sf),
                            px(monitor.physical_height() as f32 / sf),
                        ),
                    };
                    #[cfg(not(target_os = "windows"))]
                    let fallback = Bounds {
                        origin: point(px(monitor.x as f32), px(monitor.y as f32)),
                        size: size(
                            px(monitor.logical_width as f32),
                            px(monitor.logical_height as f32),
                        ),
                    };
                    (fallback, None)
                };

                let origin_xy = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                let should_focus = match cursor_monitor_idx {
                    Some(ci) => idx == ci,
                    None => monitor.is_primary || idx == 0,
                };
                let phys_x = monitor.x;
                let phys_y = monitor.y;
                let phys_w = monitor.physical_width() as i32;
                let phys_h = monitor.physical_height() as i32;
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    titlebar: None,
                    window_decorations: Some(WindowDecorations::Client),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    focus: should_focus,
                    show: true,
                    is_movable: false,
                    is_resizable: false,
                    ..Default::default()
                };

                let st = state.clone();
                let task = gpui_kit::open_window(options, cx, move |window, cx| {
                    #[cfg(target_os = "windows")]
                    run_native_deferred(window, cx, move |raw| {
                        suntools_platform::set_overlay_physical_bounds(
                            raw,
                            phys_x,
                            phys_y,
                            phys_w,
                            phys_h,
                            should_focus,
                        );
                    });
                    #[cfg(not(target_os = "windows"))]
                    {
                        let _ = (phys_x, phys_y, phys_w, phys_h);
                        apply_overlay_native_style(window, true);
                        if should_focus {
                            window.activate_window();
                            cx.activate(true);
                        }
                    }
                    cx.new(|cx| {
                        ScreenshotOverlayView::new(monitor, display_id, origin_xy, window, cx)
                    })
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

/// Opens a borderless always-on-top pinned window centered on the active display.
pub fn open_pin_window(image: RgbaImage, logical_w: f32, logical_h: f32, cx: &mut App) {
    open_pin_window_at(image, logical_w, logical_h, None, None, None, cx);
}

/// Opens a borderless always-on-top pinned window at an optional exact logical origin (V03-06),
/// plus optional exact physical virtual-screen bounds on Windows to avoid DPI/frame shift.
pub fn open_pin_window_at(
    image: RgbaImage,
    logical_w: f32,
    logical_h: f32,
    origin: Option<(f32, f32)>,
    physical_rect: Option<(i32, i32, i32, i32)>,
    display_id: Option<DisplayId>,
    cx: &mut App,
) {
    let (w, h) = if origin.is_some() {
        (logical_w.clamp(40.0, 4096.0), logical_h.clamp(40.0, 4096.0))
    } else {
        (logical_w.clamp(80.0, 1400.0), logical_h.clamp(60.0, 900.0))
    };
    let window_bounds = match origin {
        Some((ox, oy)) => WindowBounds::Windowed(Bounds {
            origin: point(px(ox), px(oy)),
            size: size(px(w), px(h)),
        }),
        None => WindowBounds::centered(display_id, size(px(w), px(h)), cx),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        window_background: WindowBackgroundAppearance::Transparent,
        kind: WindowKind::PopUp,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        app_owns_titlebar_drag: true,
        ..Default::default()
    };

    let state = cx.global::<AppState>().clone();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        #[cfg(target_os = "windows")]
        run_native_deferred(window, cx, move |raw| {
            if let Some((px_x, px_y, px_w, px_h)) = physical_rect {
                suntools_platform::set_overlay_physical_bounds(raw, px_x, px_y, px_w, px_h, true);
            } else {
                suntools_platform::configure_overlay_window(raw, false);
                if origin.is_none() {
                    suntools_platform::position_window_on_cursor_monitor(raw, 0.2);
                }
            }
        });
        #[cfg(not(target_os = "windows"))]
        {
            let _ = physical_rect;
            apply_overlay_native_style(window, false);
            if origin.is_none() {
                run_native_deferred(window, cx, |raw| {
                    suntools_platform::position_window_on_cursor_monitor(raw, 0.2);
                });
            }
        }
        cx.new(|cx| PinView::new(image, w, h, window, cx))
    });
    cx.spawn(async move |_| {
        if let Ok((handle, _)) = task.await {
            let mut reg = state.windows.lock().unwrap();
            reg.pins.push(handle);
            reg.pins_hidden = false;
        }
    })
    .detach();
}

/// Pins the current clipboard image or plain text directly onto the screen (V03-06).
pub fn pin_clipboard_content(cx: &mut App) {
    let is_dark = cx.theme().is_dark();
    if let Ok(img) = read_image_from_clipboard() {
        let w = (img.width() as f32).min(1200.0);
        let h = (img.height() as f32).min(800.0);
        open_pin_window(img, w, h, cx);
        return;
    }
    if let Some(txt) = read_clipboard_text_bounded(16 * 1024) {
        let card = suntools_capture::render_text_card_rgba(&txt, is_dark);
        let w = card.width() as f32;
        let h = card.height() as f32;
        open_pin_window(card, w, h, cx);
    }
}

/// Toggles visibility of all open pin windows (V03-08).
pub fn toggle_all_pins(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (handles, next_hidden) = {
        let mut reg = state.windows.lock().unwrap();
        reg.pins_hidden = !reg.pins_hidden;
        (reg.pins.clone(), reg.pins_hidden)
    };
    let mut alive = Vec::new();
    let mut raws = Vec::new();
    for h in handles {
        let ok = cx.update_window(h, |_, window, _| raw_window_handle_of(window));
        if let Ok(raw) = ok {
            alive.push(h);
            if let Some(r) = raw {
                raws.push(r);
            }
        }
    }
    if !raws.is_empty() {
        cx.foreground_executor()
            .spawn(async move {
                for raw in raws {
                    suntools_platform::set_window_visible(raw, !next_hidden, false);
                }
            })
            .detach();
    }
    let mut reg = state.windows.lock().unwrap();
    reg.pins = alive;
    if reg.pins.is_empty() {
        reg.pins_hidden = false;
    }
}

/// Disables click-through on all open pin windows so the user can always reclaim them (V03-08).
pub fn restore_all_pins_click_through(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let handles = state.windows.lock().unwrap().pins.clone();
    let mut alive = Vec::new();
    let mut raws = Vec::new();
    for h in handles {
        let ok = cx.update_window(h, |_, window, _| raw_window_handle_of(window));
        if let Ok(raw) = ok {
            alive.push(h);
            if let Some(r) = raw {
                raws.push(r);
            }
        }
    }
    if !raws.is_empty() {
        cx.foreground_executor()
            .spawn(async move {
                for raw in raws {
                    suntools_platform::set_window_click_through(raw, false);
                    suntools_platform::set_window_visible(raw, true, false);
                }
            })
            .detach();
    }
    let mut reg = state.windows.lock().unwrap();
    reg.pins = alive;
    reg.pins_hidden = false;
}
