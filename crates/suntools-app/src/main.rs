#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hotkeys;
mod icons;
mod instance;
mod launcher;
mod state;
mod tray;
mod ui;
#[cfg(all(test, feature = "ui-tests"))]
mod ui_tests;
mod updater;
mod views;
mod window_manager;

use gpui_kit::*;
use std::sync::Arc;
use suntools_core::{SunToolsEngine, ThemeMode};
use suntools_platform::AppPaths;
use suntools_search::AppSearchProvider;
use suntools_tools::{
    ScreenshotProvider, calculator::CalculatorProvider, cron::CronProvider,
    crypto_tool::CryptoToolProvider, curl_tool::CurlProvider, generator::GeneratorProvider,
    ip_tool::IpProvider, json_tool::JsonToolProvider, password::PasswordProvider,
    qr_tool::QrToolProvider, system_cmd::SystemCommandProvider, timestamp::TimestampProvider,
};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::hotkeys::HotkeyController;
use crate::state::{AppEvent, AppState, apply_theme};
use crate::tray::TrayController;

use instance::LaunchAction;

#[derive(Default)]
struct LaunchArgs {
    action: LaunchAction,
    theme_override: Option<ThemeMode>,
    skip_single_instance: bool,
}

fn parse_launch_args(args: impl IntoIterator<Item = String>) -> LaunchArgs {
    let mut out = LaunchArgs::default();
    for arg in args {
        if let Some(val) = arg.strip_prefix("--open=") {
            if let Some(tool) = LaunchAction::tool(val)
                && !matches!(
                    out.action,
                    LaunchAction::Screenshot | LaunchAction::Settings | LaunchAction::Silent
                )
            {
                out.action = tool;
            }
        } else if let Some(val) = arg.strip_prefix("--theme=") {
            out.theme_override = match val.to_ascii_lowercase().as_str() {
                "light" => Some(ThemeMode::Light),
                "dark" => Some(ThemeMode::Dark),
                "system" => Some(ThemeMode::System),
                _ => None,
            };
        } else if arg == "--settings" && out.action != LaunchAction::Screenshot {
            out.action = LaunchAction::Settings;
        } else if arg == "--screenshot" {
            out.action = LaunchAction::Screenshot;
        } else if arg == "--silent"
            && !matches!(
                out.action,
                LaunchAction::Screenshot | LaunchAction::Settings
            )
        {
            out.action = LaunchAction::Silent;
        } else if arg == "--allow-multi" {
            out.skip_single_instance = true;
        }
    }
    out
}

fn init_logging(logs_dir: &std::path::Path) -> Option<WorkerGuard> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "suntools=info,warn".into());
    let file_appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("suntools")
        .filename_suffix("log")
        .max_log_files(7)
        .build(logs_dir)
        .ok();

    if let Some(appender) = file_appender {
        let (non_blocking, guard) = tracing_appender::non_blocking(appender);
        let file_layer = tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(non_blocking);
        #[cfg(debug_assertions)]
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .with(tracing_subscriber::fmt::layer())
            .try_init();
        #[cfg(not(debug_assertions))]
        let _ = tracing_subscriber::registry()
            .with(filter)
            .with(file_layer)
            .try_init();
        install_panic_hook();
        Some(guard)
    } else {
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
        install_panic_hook();
        None
    }
}

fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        tracing::error!("PANIC: {info}\n{bt}");
        prev(info);
    }));
}

fn register_builtin_providers(engine: &SunToolsEngine, apps: &Arc<AppSearchProvider>) {
    engine.register_provider(JsonToolProvider::new());
    engine.register_provider(ScreenshotProvider::new());
    engine.register_provider(CryptoToolProvider::new());
    engine.register_provider(TimestampProvider::new());
    engine.register_provider(CronProvider::new());
    engine.register_provider(CalculatorProvider::new());
    engine.register_provider(GeneratorProvider::new());
    engine.register_provider(PasswordProvider::default());
    engine.register_provider(IpProvider::default());
    engine.register_provider(CurlProvider::default());
    engine.register_provider(QrToolProvider::new());
    engine.register_provider(SystemCommandProvider::new());
    engine.register_provider_arc(Arc::clone(apps) as Arc<dyn suntools_plugin::ToolProvider>);
}

fn main() {
    let args = parse_launch_args(std::env::args().skip(1));
    let (events_tx, events_rx) = async_channel::unbounded::<AppEvent>();
    let instance_guard = if args.skip_single_instance {
        None
    } else {
        match instance::forward_or_listen(args.action, events_tx.clone()) {
            instance::InstanceRole::Forwarded => return,
            instance::InstanceRole::Primary(guard) => guard,
        }
    };

    let paths = match AppPaths::resolve() {
        Ok(paths) => Arc::new(paths),
        Err(err) => {
            eprintln!("failed to resolve SunTools data directory: {err:#}");
            if !matches!(args.action, LaunchAction::Silent) {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("SunTools 无法初始化数据目录")
                    .set_description(format!(
                        "无法创建或访问本地数据目录，请检查用户目录权限与磁盘空间后重试。\n\n详细信息：{err}"
                    ))
                    .show();
            }
            return;
        }
    };
    let log_guard = init_logging(&paths.logs_dir);
    tracing::info!(
        "starting SunTools v{} on {}",
        env!("CARGO_PKG_VERSION"),
        suntools_platform::os_version_summary()
    );
    {
        let updates_dir = paths.cache_dir.join("updates");
        let _ = std::thread::Builder::new()
            .name("suntools-update-cleanup".into())
            .spawn(move || {
                updater::cleanup_stale_files(&updates_dir);
            });
    }

    let engine = match SunToolsEngine::open(&paths.data_dir) {
        Ok(engine) => Arc::new(engine),
        Err(err) => {
            tracing::error!("cannot initialize SunTools storage: {err:#}");
            if !matches!(args.action, LaunchAction::Silent) {
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("SunTools 无法读取本地数据")
                    .set_description(format!(
                        "请检查数据目录的权限、磁盘空间和应用版本，保留原文件后重试。\n\n数据目录  {}\n日志目录  {}",
                        paths.data_dir.display(), paths.logs_dir.display()
                    ))
                    .show();
            }
            return;
        }
    };
    let cfg = engine.config();

    let apps = Arc::new(AppSearchProvider::with_cache(
        paths.icons_dir.clone(),
        paths.cache_dir.join("apps_cache.json"),
        cfg.extra_app_dirs,
    ));

    register_builtin_providers(&engine, &apps);

    let scan_events = events_tx.clone();
    let scanner = apps
        .start_scanner(move || {
            let _ = scan_events.try_send(AppEvent::AppsRefreshed);
        })
        .map_err(|err| tracing::warn!("failed to start application scanner: {err}"))
        .ok();

    let app_state = AppState {
        scanner,
        paths,
        engine,
        apps,
        windows: state::SharedMutex::default(),
        hotkey_warnings: state::SharedMutex::default(),
        updater: updater::UpdateManager::new(),
        events_tx: events_tx.clone(),
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            ui::init_fonts(cx);
            apply_theme(
                args.theme_override
                    .unwrap_or_else(|| app_state.config().theme),
                cx,
            );
            cx.set_global(app_state.clone());

            // Must initialize global hotkey & tray icon on the main/UI thread.
            match HotkeyController::new(events_tx.clone()) {
                Ok(mut ctrl) => {
                    let warns = ctrl
                        .apply_config(None, &app_state.config(), || Ok(()))
                        .unwrap_or_else(|err| vec![err.to_string()]);
                    *app_state.hotkey_warnings.lock() = warns;
                    cx.set_global(ctrl);
                }
                Err(err) => {
                    tracing::error!("global hotkeys unavailable: {err:#}");
                    *app_state.hotkey_warnings.lock() = vec!["全局热键不可用，请重启后重试".into()];
                }
            }

            let tray_ctrl = match TrayController::new(events_tx.clone()) {
                Ok(ctrl) => Some(ctrl),
                Err(err) => {
                    tracing::error!("system tray unavailable: {err:#}");
                    None
                }
            };

            // Open requested initial surface (respects `--silent` for quiet auto-start).
            match args.action.event() {
                Some(AppEvent::ShowLauncher) => window_manager::open_launcher_window(true, cx),
                event => {
                    window_manager::open_launcher_window(false, cx);
                    if let Some(event) = event {
                        app_state.emit(event);
                    }
                }
            }

            // Event pump receiving OS hotkey, tray menu, and single-instance wake events.
            if app_state.config().auto_check_updates {
                let updater = app_state.updater.clone();
                let engine = app_state.engine.clone();
                let tx = events_tx.clone();
                cx.spawn(async move |_| {
                    smol::Timer::after(std::time::Duration::from_secs(6)).await;
                    if engine.config().auto_check_updates {
                        updater.check(tx, true);
                    }
                })
                .detach();
            }

            cx.spawn(async move |cx| {
                let mut keep_tray = tray_ctrl;
                let mut keep_instance = instance_guard;
                let mut keep_log = log_guard;
                while let Ok(event) = events_rx.recv().await {
                    let mut should_quit = false;
                    cx.update(|cx| match event {
                        AppEvent::ToggleLauncher => window_manager::toggle_launcher(cx),
                        AppEvent::ShowLauncher => window_manager::show_launcher(cx),
                        AppEvent::StartScreenshot => window_manager::start_screenshot_session(cx),
                        AppEvent::PinClipboard => window_manager::pin_clipboard_content(cx),
                        AppEvent::PinCommand(id, command) => {
                            window_manager::run_pin_command(id, command, cx)
                        }
                        AppEvent::ToggleAllPins => window_manager::toggle_all_pins(cx),
                        AppEvent::AppsRefreshed => window_manager::apps_refreshed(cx),
                        AppEvent::OpenTool(tool) => window_manager::open_detached_tool(tool, cx),
                        AppEvent::OpenSettings => window_manager::open_settings_window(cx),
                        AppEvent::CheckForUpdates => {
                            window_manager::open_settings_window(cx);
                            let st = cx.global::<AppState>().clone();
                            st.updater.check(st.events_tx.clone(), false);
                        }
                        AppEvent::UpdateStatusChanged => cx.refresh_windows(),
                        AppEvent::LaunchInstallerAndQuit {
                            path,
                            expected_sha256,
                        } => {
                            let updates_dir =
                                cx.global::<AppState>().paths.cache_dir.join("updates");
                            if let Err(err) = cx.global::<AppState>().engine.flush_usage() {
                                tracing::warn!("failed to save usage before update: {err:#}");
                            }
                            window_manager::close_all_screenshots(cx);
                            // Release single-instance guard, global hotkeys, tray icon, and log
                            // handles BEFORE spawning the Windows NSIS installer to avoid file locks.
                            if cx.has_global::<HotkeyController>() {
                                drop(cx.remove_global::<HotkeyController>());
                            }
                            drop(keep_tray.take());
                            drop(keep_instance.take());
                            drop(keep_log.take());
                            match updater::launch_installer(&path, &expected_sha256, &updates_dir) {
                                Ok(_) => {
                                    cx.quit();
                                    should_quit = true;
                                }
                                Err(err) => {
                                    eprintln!("failed to launch installer: {err:#}");
                                    rfd::MessageDialog::new()
                                        .set_level(rfd::MessageLevel::Error)
                                        .set_title("SunTools 更新启动失败")
                                        .set_description(format!(
                                            "安装程序未能启动，请手动打开更新目录或重新下载。\n\n{err}"
                                        ))
                                        .show();
                                    cx.quit();
                                    should_quit = true;
                                }
                            }
                        }
                        AppEvent::Quit => {
                            if let Err(err) = cx.global::<AppState>().engine.flush_usage() {
                                tracing::warn!("failed to save usage on exit: {err:#}");
                            }
                            window_manager::close_all_screenshots(cx);
                            if cx.has_global::<HotkeyController>() {
                                drop(cx.remove_global::<HotkeyController>());
                            }
                            drop(keep_tray.take());
                            drop(keep_instance.take());
                            drop(keep_log.take());
                            cx.quit();
                            should_quit = true;
                        }
                    });
                    if should_quit {
                        break;
                    }
                }
            })
            .detach();
        });
}
