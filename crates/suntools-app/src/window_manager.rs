use crate::launcher::LauncherView;
#[cfg(not(target_os = "windows"))]
use crate::state::apply_overlay_native_style;
use crate::state::{
    ActiveTool, AppEvent, AppState, QrCaptureResult, apply_launcher_native_style,
    apply_native_chrome, read_clipboard_text_bounded, read_image_from_clipboard,
    run_native_deferred, run_native_for_handle, with_live_raw_handle,
};
use crate::views::{self, PinView, ScreenshotOverlayView, SettingsView};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::*;
use image::RgbaImage;
use std::time::{Duration, Instant};

pub const TOOL_WIDTH: f32 = 940.0;

pub fn launcher_width(cx: &App) -> f32 {
    cx.global::<AppState>()
        .engine
        .with_config(|cfg| cfg.default_window_width)
}

pub fn launcher_background() -> WindowBackgroundAppearance {
    WindowBackgroundAppearance::Opaque
}

/// Recompute the current search and the home layout after the index is swapped.
pub fn apps_refreshed(cx: &mut App) {
    let launcher = {
        let reg = cx.global::<AppState>().windows.lock();
        reg.launcher.zip(reg.launcher_view.clone())
    };
    if let Some((handle, view)) = launcher {
        let _ = cx.update_window(handle, |_, window, cx| {
            view.update(cx, |v, cx| v.apps_refreshed(window, cx));
        });
    }
    // Settings also shows the indexed app count and names of pinned apps.
    cx.refresh_windows();
}

/// Opens the persistent floating launcher window.
pub fn open_launcher_window(show_immediately: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    {
        let mut reg = state.windows.lock();
        if reg.launcher_opening {
            if show_immediately {
                reg.launcher_visible = true;
            }
            return;
        }
        reg.launcher_opening = true;
        reg.launcher_visible = show_immediately;
    }

    let height = crate::launcher::home_height(state.home_tile_count(), false);
    let init_size = size(px(launcher_width(cx)), px(height));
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

    let state_for_open = state.clone();
    let is_dark = cx.theme().is_dark();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        apply_launcher_native_style(window, is_dark);
        let lv = cx.new(|cx| LauncherView::new(window, cx));
        state_for_open.windows.lock().launcher_view = Some(lv.clone());
        if show_immediately {
            state_for_open.windows.lock().launcher_visible = true;
            lv.update(cx, |v, cx| v.prepare_for_show(false, window, cx));
            run_native_deferred(window, cx, |raw| {
                suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
            });
        } else {
            run_native_deferred(window, cx, |raw| {
                suntools_platform::set_window_visible(raw, false, false, false);
            });
        }
        lv
    });
    cx.spawn(async move |cx| match task.await {
        Ok((handle, _view)) => {
            let need_show = {
                let mut reg = state.windows.lock();
                reg.launcher_opening = false;
                reg.launcher = Some(handle);
                let want_visible = reg.launcher_visible;
                if want_visible {
                    reg.last_shown_at = Some(Instant::now());
                }
                want_visible && !show_immediately
            };
            if need_show {
                cx.update(show_launcher);
            }
        }
        Err(err) => {
            let mut reg = state.windows.lock();
            reg.launcher_opening = false;
            reg.launcher_visible = false;
            tracing::error!("failed to open launcher window: {err:#}");
        }
    })
    .detach();
}

pub fn toggle_launcher(cx: &mut App) {
    let (handle, visible, recently_hidden) = {
        let reg = cx.global::<AppState>().windows.lock();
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
                let mut reg = cx.global::<AppState>().windows.lock();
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
    let (handle, view, was_visible) = {
        let reg = state.windows.lock();
        (
            reg.launcher,
            reg.launcher_view.clone(),
            reg.launcher_visible,
        )
    };
    let Some(handle) = handle else {
        open_launcher_window(true, cx);
        return;
    };

    // Capture the real external foreground app before inspecting clipboard or showing our window.
    suntools_platform::capture_previous_foreground();

    state.windows.lock().launcher_visible = true;
    let updated = cx.update_window(handle, |_, window, cx| {
        if let Some(ref v) = view {
            v.update(cx, |lv, cx| lv.prepare_for_show(was_visible, window, cx));
        }
    });
    if updated.is_ok() {
        {
            let mut reg = state.windows.lock();
            reg.last_hidden_at = None;
            reg.last_shown_at = Some(Instant::now());
        }
        let st = state;
        let view_focus = view;
        cx.spawn(async move |cx| {
            if !st.windows.lock().launcher_visible {
                return;
            }
            // Fetch the raw handle right before OS calls so a closed window is never dereferenced.
            if !with_live_raw_handle(handle, cx, |raw| {
                if !was_visible {
                    suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
                }
                suntools_platform::set_window_visible(raw, true, true, false);
            }) {
                return;
            }
            let _ = cx.update_window(handle, |_, window, cx| {
                window.activate_window();
                cx.activate(true);
                if let Some(ref v) = view_focus {
                    v.update(cx, |lv, cx| lv.focus_search(window, cx));
                }
            });
            if !was_visible {
                // Re-align once after Win32 commits an asynchronous resize, re-checking liveness.
                smol::Timer::after(Duration::from_millis(28)).await;
                if st.windows.lock().launcher_visible {
                    with_live_raw_handle(handle, cx, |raw| {
                        suntools_platform::position_window_on_cursor_monitor(raw, 0.22);
                    });
                }
            }
        })
        .detach();
    } else {
        let mut reg = state.windows.lock();
        reg.launcher = None;
        reg.launcher_view = None;
        reg.launcher_visible = false;
        drop(reg);
        open_launcher_window(true, cx);
    }
}

/// Hides the launcher directly from INSIDE `LauncherView` (avoids re-entrant `cx.update_window`).
pub fn hide_launcher_current(window: &mut Window, restore_prev_focus: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    {
        let mut reg = state.windows.lock();
        reg.launcher_visible = false;
        reg.last_hidden_at = Some(Instant::now());
    }
    run_native_deferred(window, cx, move |raw| {
        if !state.windows.lock().launcher_visible {
            suntools_platform::set_window_visible(raw, false, false, restore_prev_focus);
        }
    });
}

/// Hides the launcher from OUTSIDE the launcher window (e.g. hotkey, tray, or screenshot trigger),
/// resetting transient search state and closing any embedded tool pane so the next open is clean.
pub fn hide_launcher(restore_prev_focus: bool, cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (handle, view) = {
        let mut reg = state.windows.lock();
        reg.launcher_visible = false;
        reg.last_hidden_at = Some(Instant::now());
        (reg.launcher, reg.launcher_view.clone())
    };
    if let Some(handle) = handle {
        let ok = cx.update_window(handle, |_, window, cx| {
            if let Some(ref v) = view {
                v.update(cx, |lv, cx| lv.prepare_for_hide(window, cx));
            }
        });
        if ok.is_ok() {
            run_native_for_handle(handle, cx, move |raw| {
                if !state.windows.lock().launcher_visible {
                    suntools_platform::set_window_visible(raw, false, false, restore_prev_focus);
                }
            });
        } else {
            let mut reg = state.windows.lock();
            if reg.launcher == Some(handle) {
                reg.launcher = None;
                reg.launcher_view = None;
            }
        }
    }
}

/// Opens a built-in tool inside its own standard resizable window.
pub fn open_detached_tool(tool: ActiveTool, cx: &mut App) {
    let title = tool.title().to_owned();
    open_detached_with(
        &title,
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
    cx.spawn(async move |cx| {
        let (handle, _) = task.await?;
        let existing = state.windows.lock().detached.clone();
        let dead: Vec<AnyWindowHandle> = existing
            .into_iter()
            .filter(|h| cx.update_window(*h, |_, _, _| {}).is_err())
            .collect();
        let mut reg = state.windows.lock();
        if !dead.is_empty() {
            reg.detached.retain(|h| !dead.contains(h));
        }
        reg.detached.push(handle);
        Ok(())
    })
}

/// Opens (or focuses) the Settings window.
pub fn open_settings_window(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let existing = state.windows.lock().settings;
    if let Some(existing) = existing {
        let ok = cx.update_window(existing, |_, window, cx| {
            window.activate_window();
            cx.activate(true);
        });
        if ok.is_ok() {
            return;
        }
        let mut reg = state.windows.lock();
        if reg.settings == Some(existing) {
            reg.settings = None;
        }
    }
    {
        let mut reg = state.windows.lock();
        if reg.settings_opening {
            return;
        }
        reg.settings_opening = true;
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
        let opened = task.await;
        let mut reg = state.windows.lock();
        reg.settings_opening = false;
        if let Ok((handle, _)) = opened {
            reg.settings = Some(handle);
        }
    })
    .detach();
}

/// Closes all open screenshot overlay windows from OUTSIDE any screenshot window.
pub fn close_all_screenshots(cx: &mut App) {
    let handles: Vec<AnyWindowHandle> = {
        let mut reg = cx.global::<AppState>().windows.lock();
        reg.invalidate_screenshots()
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
    let handles: Vec<AnyWindowHandle> = cx
        .global::<AppState>()
        .windows
        .lock()
        .screenshots
        .iter()
        .map(|(h, _)| *h)
        .collect();
    let current_handle = current.window_handle();
    for handle in handles {
        if handle != current_handle {
            run_native_for_handle(handle, cx, move |raw| {
                suntools_platform::set_window_visible(raw, visible, false, false);
            });
        }
    }
    run_native_for_handle(current_handle, cx, move |raw| {
        suntools_platform::set_window_visible(raw, visible, visible, false);
    });
}

/// Closes all screenshot overlays safely from INSIDE `ScreenshotOverlayView`.
pub fn close_screenshots_from(current: &mut Window, cx: &mut App) {
    let current_handle = current.window_handle();
    let mut all: Vec<AnyWindowHandle> = {
        let mut reg = cx.global::<AppState>().windows.lock();
        reg.invalidate_screenshots()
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
    let _ = begin_capture(None, cx);
}

pub(crate) fn start_qr_capture(
    window: &Window,
    cx: &mut App,
) -> Result<async_channel::Receiver<QrCaptureResult>, &'static str> {
    let (tx, rx) = async_channel::bounded(1);
    begin_capture(Some((window.window_handle(), tx)), cx)?;
    Ok(rx)
}

fn begin_capture(
    qr: Option<(AnyWindowHandle, async_channel::Sender<QrCaptureResult>)>,
    cx: &mut App,
) -> Result<(), &'static str> {
    const BUSY: &str = "已有截图进行中，请先结束当前截图";
    let state = cx.global::<AppState>().clone();
    let existing: Vec<AnyWindowHandle> = {
        let reg = state.windows.lock();
        if reg.pending_screenshots > 0 && reg.screenshots.is_empty() {
            return Err(BUSY);
        }
        reg.screenshots.iter().map(|(h, _)| *h).collect()
    };
    if !existing.is_empty() {
        let any_live = existing
            .iter()
            .any(|h| cx.update_window(*h, |_, _, _| {}).is_ok());
        if any_live && qr.is_some() {
            return Err(BUSY);
        }
        close_all_screenshots(cx);
        if any_live {
            return Ok(());
        }
    }

    if !suntools_platform::has_screen_recording_permission() {
        suntools_platform::request_screen_recording_permission();
        if qr.is_none() {
            open_settings_window(cx);
        }
        return Err("请允许 SunTools 录制屏幕后重试");
    }

    // Hide just the requesting window, keeping its view and existing results intact.
    let qr_mode = qr.is_some();
    let need_settle = if let Some((origin, _)) = &qr {
        run_native_for_handle(*origin, cx, |raw| {
            suntools_platform::set_window_visible(raw, false, false, false);
        });
        true
    } else {
        let was_visible = state.windows.lock().launcher_visible;
        if was_visible {
            hide_launcher(false, cx);
        }
        was_visible
    };
    let epoch = {
        let mut reg = state.windows.lock();
        reg.qr_capture = qr.map(|(_, tx)| tx);
        reg.screenshot_epoch = reg.screenshot_epoch.wrapping_add(1);
        reg.pending_screenshots = 1;
        reg.screenshot_epoch
    };

    cx.spawn(async move |cx| {
        if need_settle {
            cx.background_executor()
                .spawn(async { suntools_platform::wait_for_compositor_settle() })
                .await;
        }

        if state.windows.lock().screenshot_epoch != epoch {
            return;
        }
        let captured = cx
            .background_executor()
            .spawn(async {
                suntools_capture::capture_all_monitors_bgra().map(|monitors| {
                    monitors
                        .into_iter()
                        .map(views::screenshot::OverlayFrame::from_bgra)
                        .collect::<Vec<_>>()
                })
            })
            .await;

        {
            let mut reg = state.windows.lock();
            if reg.screenshot_epoch != epoch {
                return;
            }
            reg.pending_screenshots = captured.as_ref().map_or(0, |list| list.len());
            if reg.pending_screenshots == 0 && qr_mode {
                reg.finish_qr_capture(Err("无法截取屏幕，请检查录屏权限后重试"));
                return;
            }
        }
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
            if state.windows.lock().screenshot_epoch != epoch {
                return;
            }
            let displays = cx.displays();
            let primary_display = cx.primary_display();
            let cursor_pos = suntools_platform::cursor_screen_position();
            let cursor_monitor_idx = cursor_pos.and_then(|(mx, my)| {
                monitors.iter().position(|frame| {
                    let m = &frame.monitor;
                    #[cfg(target_os = "windows")]
                    let (mw, mh) = (m.physical_width() as i32, m.physical_height() as i32);
                    #[cfg(not(target_os = "windows"))]
                    let (mw, mh) = (m.logical_width as i32, m.logical_height as i32);
                    mx >= m.x && mx < m.x + mw && my >= m.y && my < m.y + mh
                })
            });
            for (idx, frame) in monitors.into_iter().enumerate() {
                let monitor = &frame.monitor;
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
                #[cfg(target_os = "windows")]
                let window_bounds = if display_id.is_some() {
                    // Creates a frameless `WS_POPUP` directly at `display.physical_bounds()`,
                    // avoiding a redundant D3D11 swapchain resize on open and skipping per-mouse-move
                    // `WM_NCHITTEST` GPUI callbacks.
                    WindowBounds::Fullscreen(bounds)
                } else {
                    WindowBounds::Windowed(bounds)
                };
                #[cfg(not(target_os = "windows"))]
                let window_bounds = WindowBounds::Windowed(bounds);

                let options = WindowOptions {
                    window_bounds: Some(window_bounds),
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
                    if qr_mode {
                        window.on_window_should_close(cx, move |window, cx| {
                            let active =
                                cx.global::<AppState>().windows.lock().screenshot_epoch == epoch;
                            if active {
                                close_screenshots_from(window, cx);
                            }
                            !active
                        });
                    }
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
                        ScreenshotOverlayView::new(
                            frame,
                            display_id,
                            origin_xy,
                            qr_mode.then_some(epoch),
                            window,
                            cx,
                        )
                    })
                });
                cx.spawn(async move |cx| {
                    let opened = task.await;
                    let stale = {
                        let mut reg = st.windows.lock();
                        if reg.screenshot_epoch == epoch {
                            reg.pending_screenshots = reg.pending_screenshots.saturating_sub(1);
                            if let Ok((handle, view)) = opened {
                                reg.screenshots.push((handle, view.downgrade()));
                            } else if reg.pending_screenshots == 0 && reg.screenshots.is_empty() {
                                reg.finish_qr_capture(Err("无法打开截图窗口，请重试"));
                            }
                            return;
                        }
                        opened.ok().map(|(handle, _)| handle)
                    };
                    if let Some(handle) = stale {
                        let _ = cx.update_window(handle, |_, window, _| window.remove_window());
                    }
                })
                .detach();
            }
        });
    })
    .detach();
    Ok(())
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
        (logical_w.max(1.), logical_h.max(1.))
    } else {
        crate::views::pin::scaled_size((logical_w, logical_h), 1., (80., 60.), (1200., 800.))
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

    gpui_kit::open_window(options, cx, move |window, cx| {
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
    })
    .detach();
}

/// If a screenshot overlay session is active, pins the current screenshot selection
/// (or active monitor) instead of pinning clipboard content.
/// Returns `true` when an active screenshot session handled or suppressed the request.
pub(crate) fn pin_active_screenshot(cx: &mut App) -> bool {
    let state = cx.global::<AppState>().clone();
    let (overlays, pending, is_qr) = {
        let reg = state.windows.lock();
        (
            reg.screenshots.clone(),
            reg.pending_screenshots,
            reg.qr_capture.is_some(),
        )
    };
    if overlays.is_empty() {
        return pending > 0;
    }

    let mut live = Vec::with_capacity(overlays.len());
    let mut dead = Vec::new();
    let mut suppress = is_qr;

    for (handle, weak) in overlays {
        let status = cx
            .update_window(handle, |_, window, cx| {
                let view = weak.upgrade()?;
                let v = view.read(cx);
                Some((
                    view,
                    window.is_window_active(),
                    v.is_qr_mode(),
                    v.is_closing(),
                    v.has_valid_selection(),
                ))
            })
            .ok()
            .flatten();
        match status {
            Some((view, is_active, qr_mode, closing, has_selection)) => {
                if qr_mode || closing {
                    suppress = true;
                }
                live.push((handle, view, is_active, has_selection));
            }
            None => dead.push(handle),
        }
    }

    if !dead.is_empty() {
        let mut reg = state.windows.lock();
        reg.screenshots.retain(|(h, _)| !dead.contains(h));
    }

    if live.is_empty() {
        return pending > 0;
    }
    if suppress {
        return true;
    }

    let target = live
        .iter()
        .find(|(_, _, is_active, has_selection)| *has_selection && *is_active)
        .or_else(|| live.iter().find(|(_, _, _, has_selection)| *has_selection))
        .or_else(|| live.iter().find(|(_, _, is_active, _)| *is_active))
        .unwrap_or(&live[0]);
    let (handle, view) = (target.0, target.1.clone());
    let _ = cx.update_window(handle, |_, window, cx| {
        view.update(cx, |v, cx| v.finish_pin(window, cx));
    });
    true
}

/// Pins the active screenshot selection if a screenshot overlay is open;
/// otherwise pins the current clipboard image or plain text directly onto the screen (V03-06).
pub fn pin_clipboard_content(cx: &mut App) {
    if pin_active_screenshot(cx) {
        return;
    }
    let is_dark = cx.theme().is_dark();
    if let Ok(img) = read_image_from_clipboard() {
        let (w, h) = (img.width() as f32, img.height() as f32);
        open_pin_window(img, w, h, cx);
        return;
    }
    if let Some(txt) = read_clipboard_text_bounded(16 * 1024) {
        let card = match suntools_capture::render_text_card_rgba(&txt, is_dark) {
            Ok(card) => card,
            Err(err) => {
                tracing::warn!("failed to render pinned text: {err:#}");
                return;
            }
        };
        let w = card.width() as f32;
        let h = card.height() as f32;
        open_pin_window(card, w, h, cx);
    }
}

/// Toggles visibility of all open pin windows (V03-08).
pub fn toggle_all_pins(cx: &mut App) {
    let state = cx.global::<AppState>().clone();
    let (handles, next_hidden) = {
        let mut reg = state.windows.lock();
        reg.pins_hidden = !reg.pins_hidden;
        (reg.pins.clone(), reg.pins_hidden)
    };
    cx.spawn(async move |cx| {
        let mut dead = Vec::new();
        for (h, _) in handles {
            let alive = with_live_raw_handle(h, cx, |raw| {
                suntools_platform::set_window_visible(raw, !next_hidden, false, false);
            });
            if !alive {
                dead.push(h);
            }
        }
        let mut reg = state.windows.lock();
        if !dead.is_empty() {
            reg.pins.retain(|(h, _)| !dead.contains(h));
        }
        if reg.pins.is_empty() {
            reg.pins_hidden = false;
        }
    })
    .detach();
}

/// A native menu may outlive its owner. Never apply its action to another pin.
pub fn run_pin_command(id: u64, command: views::pin::PinCommand, cx: &mut App) {
    let target = cx
        .global::<AppState>()
        .windows
        .lock()
        .pins
        .iter()
        .find(|(_, pin)| pin.entity_id().as_u64() == id)
        .cloned();
    if let Some((handle, pin)) = target {
        let _ = cx.update_window(handle, |_, w, cx| {
            let _ = pin.update(cx, |pin, cx| pin.run_command(command, w, cx));
        });
    }
}
