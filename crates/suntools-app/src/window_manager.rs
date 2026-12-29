use crate::launcher::LauncherView;
#[cfg(not(target_os = "windows"))]
use crate::state::apply_overlay_native_style;
use crate::state::{
    ActiveTool, AppEvent, AppState, ClipboardTextResult, QrCaptureResult,
    apply_launcher_native_style, apply_native_chrome, into_render_image,
    read_clipboard_text_checked, read_image_from_clipboard, run_native_deferred,
    run_native_for_handle, spawn_shell_action, with_live_raw_handle,
};
use crate::ui::ToastKind;
use crate::views::{self, PinView, ScreenshotOverlayView, SettingsView};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const TOOL_WIDTH: f32 = 940.0;

fn observe_system_appearance(window: &Window) {
    window
        .observe_window_appearance(|window, cx| {
            let Some(state) = cx.try_global::<AppState>().cloned() else {
                return;
            };
            if state.config().theme == suntools_core::ThemeMode::System {
                let appearance = window.appearance();
                let is_dark = matches!(
                    appearance,
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                );
                if cx.theme().is_dark() != is_dark {
                    crate::state::apply_theme_with_appearance(
                        suntools_core::ThemeMode::System,
                        Some(appearance),
                        cx,
                    );
                }
            }
        })
        .detach();
}

pub fn launcher_width(cx: &App) -> f32 {
    cx.global::<AppState>()
        .engine
        .with_config(|cfg| cfg.default_window_width)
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
        window_background: WindowBackgroundAppearance::Opaque,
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
    let (handle, visible, recently_hidden_by_blur) = {
        let reg = cx.global::<AppState>().windows.lock();
        let recent = reg.last_hidden_by_blur
            && reg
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
    if !recently_hidden_by_blur {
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
            v.update(cx, |lv, cx| lv.prepare_for_show(was_visible, window, cx))
        } else {
            false
        }
    });
    if let Ok(resized) = updated {
        {
            let mut reg = state.windows.lock();
            reg.last_hidden_at = None;
            reg.last_hidden_by_blur = false;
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
            if !was_visible && resized {
                // Re-align once only when dimensions actually changed so Win32 async resize
                // settles centered without introducing a post-show jump on steady-size reopens.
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
pub fn hide_launcher_current(
    window: &mut Window,
    restore_prev_focus: bool,
    by_blur: bool,
    cx: &mut App,
) {
    let state = cx.global::<AppState>().clone();
    {
        let mut reg = state.windows.lock();
        reg.launcher_visible = false;
        reg.last_hidden_at = Some(Instant::now());
        reg.last_hidden_by_blur = by_blur;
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
        reg.last_hidden_by_blur = false;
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
        observe_system_appearance(window);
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
        observe_system_appearance(window);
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

/// Schedules a cold-path working-set trim shortly after all screenshot overlays close so
/// interactive paste latency is unaffected while idle physical RAM is returned promptly.
fn schedule_cold_screenshot_trim(epoch: u64, cx: &mut App) {
    #[cfg(not(test))]
    {
        let windows = cx.global::<AppState>().windows.clone();
        cx.spawn(async move |cx| {
            smol::Timer::after(Duration::from_millis(1200)).await;
            let still_idle = {
                let reg = windows.lock();
                reg.screenshot_epoch == epoch
                    && reg.screenshots.is_empty()
                    && reg.pending_screenshots == 0
            };
            if still_idle {
                cx.background_executor()
                    .spawn(async {
                        suntools_platform::trim_working_set_cold();
                    })
                    .await;
            }
        })
        .detach();
    }
    #[cfg(test)]
    let _ = (epoch, cx);
}

/// Schedules a cold-path working-set trim shortly after the last pin window closes.
pub(crate) fn schedule_cold_pin_trim(cx: &mut App) {
    #[cfg(not(test))]
    {
        let windows = cx.global::<AppState>().windows.clone();
        cx.spawn(async move |cx| {
            smol::Timer::after(Duration::from_millis(1200)).await;
            let still_idle = {
                let reg = windows.lock();
                reg.pins.is_empty() && reg.screenshots.is_empty() && reg.pending_screenshots == 0
            };
            if still_idle {
                cx.background_executor()
                    .spawn(async {
                        suntools_platform::trim_working_set_cold();
                    })
                    .await;
            }
        })
        .detach();
    }
    #[cfg(test)]
    let _ = cx;
}

/// Closes all open screenshot overlay windows from OUTSIDE any screenshot window.
pub fn close_all_screenshots(cx: &mut App) {
    let (handles, epoch): (Vec<AnyWindowHandle>, u64) = {
        let mut reg = cx.global::<AppState>().windows.lock();
        let handles = reg.invalidate_screenshots();
        (handles, reg.screenshot_epoch)
    };
    let had_any = !handles.is_empty();
    for h in handles {
        let _ = cx.update_window(h, |_, window, _| {
            if let Some(raw) = crate::state::raw_window_handle_of(window) {
                suntools_platform::clear_overlay_window_props(raw);
            }
            window.remove_window();
        });
    }
    if had_any {
        schedule_cold_screenshot_trim(epoch, cx);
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
    let (mut all, epoch): (Vec<AnyWindowHandle>, u64) = {
        let mut reg = cx.global::<AppState>().windows.lock();
        let all = reg.invalidate_screenshots();
        (all, reg.screenshot_epoch)
    };
    if !all.contains(&current_handle) {
        all.push(current_handle);
    }
    // Defer removal until after the current input event dispatch completes so GPUI does not log
    // "dispatching input for window ...: window not found".
    cx.defer(move |cx| {
        for h in all {
            let _ = cx.update_window(h, |_, window, _| {
                if let Some(raw) = crate::state::raw_window_handle_of(window) {
                    suntools_platform::clear_overlay_window_props(raw);
                }
                window.remove_window();
            });
        }
        schedule_cold_screenshot_trim(epoch, cx);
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
        let (was_visible, recently_hidden) = {
            let reg = state.windows.lock();
            (
                reg.launcher_visible,
                reg.last_hidden_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(250)),
            )
        };
        if was_visible {
            hide_launcher(false, cx);
        }
        was_visible || recently_hidden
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
            let display_entries: Vec<(DisplayId, Bounds<Pixels>)> =
                displays.iter().map(|d| (d.id(), d.bounds())).collect();
            let primary_display_id = cx.primary_display().map(|d| d.id());
            let primary_scale = monitors
                .iter()
                .find(|f| f.monitor.is_primary)
                .map(|f| f.monitor.scale_factor.max(1.0))
                .unwrap_or(1.0);
            let mut used_displays: Vec<DisplayId> = Vec::with_capacity(monitors.len());
            let mut monitors = monitors;
            let cursor_pos = suntools_platform::cursor_screen_position();
            let focus_idx = cursor_pos
                .and_then(|(mx, my)| {
                    monitors.iter().position(|frame| {
                        let m = &frame.monitor;
                        #[cfg(target_os = "windows")]
                        let (mw, mh) = (m.physical_width() as i32, m.physical_height() as i32);
                        #[cfg(not(target_os = "windows"))]
                        let (mw, mh) = (m.logical_width as i32, m.logical_height as i32);
                        mx >= m.x && mx < m.x + mw && my >= m.y && my < m.y + mh
                    })
                })
                .or_else(|| monitors.iter().position(|f| f.monitor.is_primary))
                .unwrap_or(0);
            // Open the active monitor (under the user's cursor) first so it becomes visible and
            // interactive immediately instead of waiting behind secondary displays.
            if focus_idx > 0 && focus_idx < monitors.len() {
                monitors.swap(0, focus_idx);
            }
            for (idx, frame) in monitors.into_iter().enumerate() {
                let monitor = &frame.monitor;
                let matched_display = match_display_for_monitor(
                    monitor,
                    primary_scale,
                    &display_entries,
                    primary_display_id,
                    &used_displays,
                );
                if let Some((id, _)) = matched_display {
                    used_displays.push(id);
                }

                let (bounds, display_id) = if let Some((id, b)) = matched_display {
                    (b, Some(id))
                } else {
                    #[cfg(target_os = "windows")]
                    let fallback = {
                        let sf = monitor.scale_factor.max(1.0);
                        Bounds {
                            origin: point(px(monitor.x as f32 / sf), px(monitor.y as f32 / sf)),
                            size: size(
                                px(monitor.physical_width() as f32 / sf),
                                px(monitor.physical_height() as f32 / sf),
                            ),
                        }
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
                let should_focus = idx == 0;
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
                    window.on_window_should_close(cx, move |window, cx| {
                        let active =
                            cx.global::<AppState>().windows.lock().screenshot_epoch == epoch;
                        if active {
                            close_screenshots_from(window, cx);
                        }
                        !active
                    });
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
pub fn open_pin_window(image: Arc<RenderImage>, logical_w: f32, logical_h: f32, cx: &mut App) {
    open_pin_window_at(image, logical_w, logical_h, None, None, None, cx);
}

/// Opens a clipboard bitmap image pin, scaling its physical pixel dimensions by the target
/// monitor's `scale_factor` so HiDPI screenshots open at crisp 1:1 visual size instead of 2x.
fn open_clipboard_image_pin(image: Arc<RenderImage>, cx: &mut App) {
    let sz = image.size(0);
    let img_w = sz.width.0.max(1) as f32;
    let img_h = sz.height.0.max(1) as f32;
    let launcher_handle = cx.global::<AppState>().windows.lock().launcher;
    let est_sf = launcher_handle
        .and_then(|h| cx.update_window(h, |_, w, _| w.scale_factor()).ok())
        .unwrap_or(1.0)
        .max(1.0);
    let (init_w, init_h) = crate::views::pin::scaled_size(
        (img_w / est_sf, img_h / est_sf),
        1.,
        (80., 60.),
        (1200., 800.),
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(init_w), px(init_h)),
            cx,
        )),
        display_id: None,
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
        let actual_sf = window.scale_factor().max(1.0);
        let (w, h) = crate::views::pin::scaled_size(
            (img_w / actual_sf, img_h / actual_sf),
            1.,
            (80., 60.),
            (1200., 800.),
        );
        if (w - init_w).abs() > 1.0 || (h - init_h).abs() > 1.0 {
            window.resize(size(px(w), px(h)));
        }
        #[cfg(target_os = "windows")]
        run_native_deferred(window, cx, |raw| {
            suntools_platform::configure_overlay_window(raw, false);
            suntools_platform::position_window_on_cursor_monitor(raw, 0.2);
        });
        #[cfg(not(target_os = "windows"))]
        {
            apply_overlay_native_style(window, false);
            run_native_deferred(window, cx, |raw| {
                suntools_platform::position_window_on_cursor_monitor(raw, 0.2);
            });
        }
        cx.new(|cx| PinView::from_render_image(image, w, h, window, cx))
    })
    .detach();
}

/// Opens a borderless always-on-top pinned window at an optional exact logical origin (V03-06),
/// plus optional exact physical virtual-screen bounds on Windows to avoid DPI/frame shift.
pub fn open_pin_window_at(
    image: Arc<RenderImage>,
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
        cx.new(|cx| PinView::from_render_image(image, w, h, window, cx))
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

enum PinClipboardOutcome {
    Image(Arc<RenderImage>),
    TextCard(Arc<RenderImage>),
    Empty,
    TooLarge,
}

fn show_launcher_toast(kind: ToastKind, msg: impl Into<String>, cx: &mut App) {
    let target = {
        let reg = cx.global::<AppState>().windows.lock();
        if reg.launcher_visible {
            reg.launcher.zip(reg.launcher_view.clone())
        } else {
            None
        }
    };
    let msg = msg.into();
    if let Some((handle, view)) = target {
        let _ = cx.update_window(handle, |_, _, cx| {
            view.update(cx, |v, cx| v.show_toast(kind, msg, cx));
        });
    } else {
        tracing::info!("pin clipboard notice: {msg}");
    }
}

/// Pins the active screenshot selection if a screenshot overlay is open;
/// otherwise reads the clipboard and renders any text card on a background thread before pinning.
pub fn pin_clipboard_content(cx: &mut App) {
    if pin_active_screenshot(cx) {
        return;
    }
    const MAX_PIN_TEXT_BYTES: usize = 16 * 1024;
    let is_dark = cx.theme().is_dark();
    let pending = spawn_shell_action(move || {
        if let Ok(img) = read_image_from_clipboard() {
            return Ok(PinClipboardOutcome::Image(into_render_image(img)));
        }
        match read_clipboard_text_checked(MAX_PIN_TEXT_BYTES) {
            ClipboardTextResult::Text(txt) => {
                let card = suntools_capture::render_text_card_rgba(&txt, is_dark)?;
                Ok(PinClipboardOutcome::TextCard(into_render_image(card)))
            }
            ClipboardTextResult::TooLarge => Ok(PinClipboardOutcome::TooLarge),
            ClipboardTextResult::Empty => Ok(PinClipboardOutcome::Empty),
        }
    });
    cx.spawn(async move |cx| {
        let result = pending.await;
        cx.update(|cx| match result {
            Ok(PinClipboardOutcome::Image(img)) => open_clipboard_image_pin(img, cx),
            Ok(PinClipboardOutcome::TextCard(card)) => {
                let sz = card.size(0);
                open_pin_window(
                    card,
                    sz.width.0.max(1) as f32,
                    sz.height.0.max(1) as f32,
                    cx,
                );
            }
            Ok(PinClipboardOutcome::Empty) => {
                show_launcher_toast(ToastKind::Info, "剪贴板中没有可贴图的图片或文本", cx);
            }
            Ok(PinClipboardOutcome::TooLarge) => {
                show_launcher_toast(ToastKind::Info, "剪贴板文本超过 16 KB，暂不支持贴图", cx);
            }
            Err(err) => {
                tracing::warn!("failed to render pinned clipboard content: {err:#}");
                show_launcher_toast(ToastKind::Error, format!("贴图失败：{err}"), cx);
            }
        });
    })
    .detach();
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

/// Matches a captured monitor against GPUI's display list without blindly falling back to array
/// index order (which breaks under mixed DPI or divergent enumeration orders).
fn match_display_for_monitor(
    monitor: &suntools_capture::MonitorMeta,
    primary_scale: f32,
    displays: &[(DisplayId, Bounds<Pixels>)],
    primary_id: Option<DisplayId>,
    used: &[DisplayId],
) -> Option<(DisplayId, Bounds<Pixels>)> {
    let available = |id: DisplayId| !used.contains(&id);

    // Tier 1: Primary monitor maps directly to GPUI's primary display.
    if monitor.is_primary
        && let Some(pid) = primary_id
        && available(pid)
        && let Some(entry) = displays.iter().find(|(id, _)| *id == pid)
    {
        return Some(*entry);
    }

    let sf = monitor.scale_factor.max(1.0);
    let psf = primary_scale.max(1.0);
    let log_w = monitor.logical_width as f32;
    let log_h = monitor.logical_height as f32;
    let phys_w = monitor.physical_width() as f32;
    let phys_h = monitor.physical_height() as f32;

    let origin_distance = |b: Bounds<Pixels>| -> f32 {
        let bx = f32::from(b.origin.x);
        let by = f32::from(b.origin.y);
        let direct = (bx - monitor.x as f32).abs() + (by - monitor.y as f32).abs();
        let own_scaled = (bx - monitor.x as f32 / sf).abs() + (by - monitor.y as f32 / sf).abs();
        let pri_scaled = (bx - monitor.x as f32 / psf).abs() + (by - monitor.y as f32 / psf).abs();
        direct.min(own_scaled).min(pri_scaled)
    };

    let size_distance = |b: Bounds<Pixels>| -> f32 {
        let bw = f32::from(b.size.width);
        let bh = f32::from(b.size.height);
        let log_err = (bw - log_w).abs() + (bh - log_h).abs();
        let phys_err = (bw - phys_w).abs() + (bh - phys_h).abs();
        log_err.min(phys_err)
    };

    // Tier 2: Origin AND size both match within tight tolerances (handles mixed-DPI coordinates).
    let best_origin_and_size = displays
        .iter()
        .copied()
        .filter(|(id, b)| available(*id) && origin_distance(*b) <= 12.0 && size_distance(*b) <= 8.0)
        .min_by(|(_, a), (_, b)| {
            (origin_distance(*a) + size_distance(*a))
                .total_cmp(&(origin_distance(*b) + size_distance(*b)))
        });
    if best_origin_and_size.is_some() {
        return best_origin_and_size;
    }

    // Tier 3: Origin matches closely (direct, own DPI scale, or primary DPI scale).
    let best_origin = displays
        .iter()
        .copied()
        .filter(|(id, b)| available(*id) && origin_distance(*b) <= 12.0)
        .min_by(|(_, a), (_, b)| origin_distance(*a).total_cmp(&origin_distance(*b)));
    if best_origin.is_some() {
        return best_origin;
    }

    // Tier 4: Size matches closely and lies on the same side (left/right/above/below) of origin.
    let same_side = |b: Bounds<Pixels>| -> bool {
        let bx = f32::from(b.origin.x);
        let by = f32::from(b.origin.y);
        let x_ok = (monitor.x == 0 && bx.abs() <= 8.0)
            || (monitor.x > 0 && bx > 0.0)
            || (monitor.x < 0 && bx < 0.0);
        let y_ok = (monitor.y == 0 && by.abs() <= 8.0)
            || (monitor.y > 0 && by > 0.0)
            || (monitor.y < 0 && by < 0.0);
        x_ok || y_ok
    };
    let size_matches: Vec<(DisplayId, Bounds<Pixels>)> = displays
        .iter()
        .copied()
        .filter(|(id, b)| available(*id) && size_distance(*b) <= 8.0 && same_side(*b))
        .collect();
    if size_matches.len() == 1 {
        return Some(size_matches[0]);
    }

    // Do NOT blindly fall back to `displays.get(idx)`: returning `None` lets the caller build
    // explicit fallback bounds (and Windows pins exact physical bounds via Win32).
    None
}

#[cfg(test)]
mod tests {
    use super::match_display_for_monitor;
    use gpui_kit::{Bounds, DisplayId, point, px, size};
    use suntools_capture::MonitorMeta;

    fn make_monitor(
        x: i32,
        y: i32,
        logical_w: u32,
        logical_h: u32,
        scale_factor: f32,
        is_primary: bool,
    ) -> MonitorMeta {
        MonitorMeta {
            x,
            y,
            logical_width: logical_w,
            logical_height: logical_h,
            physical_width: (logical_w as f32 * scale_factor).round() as u32,
            physical_height: (logical_h as f32 * scale_factor).round() as u32,
            scale_factor,
            is_primary,
            snap_rects: Vec::new(),
        }
    }

    #[test]
    fn mixed_dpi_display_matching_avoids_index_fallback_and_duplicates() {
        let d0 = DisplayId::from(10);
        let d1 = DisplayId::from(20);
        // Primary monitor is 3840x2160 @ 1.5x (logical 2560x1440 at 0,0).
        // Secondary monitor is 1920x1080 @ 1.0x placed to the right at physical x=3840.
        // GPUI lists secondary FIRST in swapped order, with origin scaled by primary DPI (2560, 0).
        let displays = vec![
            (
                d1,
                Bounds {
                    origin: point(px(2560.0), px(0.0)),
                    size: size(px(1920.0), px(1080.0)),
                },
            ),
            (
                d0,
                Bounds {
                    origin: point(px(0.0), px(0.0)),
                    size: size(px(2560.0), px(1440.0)),
                },
            ),
        ];

        let primary = make_monitor(0, 0, 2560, 1440, 1.5, true);
        let secondary = make_monitor(3840, 0, 1920, 1080, 1.0, false);

        let mut used = Vec::new();
        let m0 = match_display_for_monitor(&primary, 1.5, &displays, Some(d0), &used).unwrap();
        assert_eq!(m0.0, d0);
        used.push(m0.0);

        let m1 = match_display_for_monitor(&secondary, 1.5, &displays, Some(d0), &used).unwrap();
        assert_eq!(m1.0, d1);
        used.push(m1.0);

        // An unmatched third virtual monitor must return None instead of stealing an existing display.
        let ghost = make_monitor(-9000, -9000, 800, 600, 1.0, false);
        assert!(match_display_for_monitor(&ghost, 1.5, &displays, Some(d0), &used).is_none());
    }
}
