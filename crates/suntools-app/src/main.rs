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
use std::sync::{Arc, Mutex};
use suntools_core::{Database, SunToolsEngine, ThemeMode};
use suntools_platform::AppPaths;
use suntools_search::{AppSearchProvider, FileSearchEngine, FileSearchProvider};
use suntools_tools::{
    ScreenshotProvider, calculator::CalculatorProvider, color_tool::ColorToolProvider,
    crypto_tool::CryptoToolProvider, diff_tool::DiffToolProvider, generator::GeneratorProvider,
    json_tool::JsonToolProvider, qr_tool::QrToolProvider, regex_tool::RegexToolProvider,
    system_cmd::SystemCommandProvider, timestamp::TimestampProvider,
};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::hotkeys::HotkeyController;
use crate::state::{AppEvent, AppState, WindowRegistry, apply_theme};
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

fn main() {
    let args = parse_launch_args(std::env::args().skip(1));
    let (events_tx, events_rx) = async_channel::unbounded::<AppEvent>();
    if !args.skip_single_instance && instance::forward_or_listen(args.action, events_tx.clone()) {
        return;
    }

    let paths = Arc::new(AppPaths::resolve().expect("failed to resolve SunTools data directory"));
    let _log_guard = init_logging(&paths.logs_dir);
    tracing::info!(
        "starting SunTools v{} on {}",
        env!("CARGO_PKG_VERSION"),
        suntools_platform::os_version_summary()
    );

    let db = Database::open(&paths.db_path).expect("failed to open SunTools SQLite database");
    let engine = Arc::new(SunToolsEngine::new(db.clone()).expect("failed to initialize engine"));
    let cfg = engine.config();

    let apps = Arc::new(AppSearchProvider::with_extra_dirs(
        paths.icons_dir.clone(),
        cfg.extra_app_dirs.clone(),
    ));
    let files = FileSearchEngine::with_options(
        db,
        cfg.index_roots.clone(),
        cfg.ignored_index_dirs.clone(),
        cfg.use_everything_if_available,
        cfg.max_file_results,
    );

    // Register all built-in tool providers via the unified PluginRegistry contract.
    engine.register_provider(JsonToolProvider::new());
    engine.register_provider(ScreenshotProvider::new());
    engine.register_provider(CryptoToolProvider::new());
    engine.register_provider(FileSearchProvider::new(Arc::clone(&files)));
    engine.register_provider(TimestampProvider::new());
    engine.register_provider(CalculatorProvider::new());
    engine.register_provider(GeneratorProvider::new());
    engine.register_provider(RegexToolProvider::new());
    engine.register_provider(DiffToolProvider::new());
    engine.register_provider(ColorToolProvider::new());
    engine.register_provider(QrToolProvider::new());
    engine.register_provider(SystemCommandProvider::new());
    engine.register_provider_arc(Arc::clone(&apps) as Arc<dyn suntools_plugin::ToolProvider>);

    // Refresh installed applications & start background file indexing off the UI thread.
    spawn_app_scan(Arc::clone(&apps));
    files.start_watcher_or_initial_index();

    let app_state = AppState {
        paths,
        engine,
        apps,
        files,
        windows: Arc::new(Mutex::new(WindowRegistry::default())),
        hotkey_warnings: Arc::new(Mutex::new(Vec::new())),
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
            let mut hotkey_ctrl = match HotkeyController::new(events_tx.clone()) {
                Ok(mut ctrl) => {
                    let warns = ctrl.apply_config(&app_state.config());
                    *app_state.hotkey_warnings.lock().unwrap() = warns;
                    Some(ctrl)
                }
                Err(err) => {
                    tracing::error!("global hotkeys unavailable: {err:#}");
                    None
                }
            };

            let _tray_ctrl = match TrayController::new(events_tx.clone()) {
                Ok(ctrl) => Some(ctrl),
                Err(err) => {
                    tracing::error!("system tray unavailable: {err:#}");
                    None
                }
            };

            // Open requested initial surface (respects `--silent` for quiet auto-start).
            match args.action.event() {
                Some(AppEvent::ShowLauncher) => {
                    window_manager::open_launcher_window(true, None, cx)
                }
                Some(AppEvent::OpenTool(tool)) => {
                    window_manager::open_launcher_window(true, Some(tool), cx)
                }
                event => {
                    window_manager::open_launcher_window(false, None, cx);
                    if let Some(event) = event {
                        app_state.emit(event);
                    }
                }
            }

            // Event pump receiving OS hotkey, tray menu, and single-instance wake events.
            if app_state.config().auto_check_updates {
                let updater = app_state.updater.clone();
                let tx = events_tx.clone();
                cx.spawn(async move |_| {
                    smol::Timer::after(std::time::Duration::from_secs(6)).await;
                    updater.check(tx, true);
                })
                .detach();
            }

            cx.spawn(async move |cx| {
                let _keep_tray = _tray_ctrl;
                let _keep_log = _log_guard;
                while let Ok(event) = events_rx.recv().await {
                    cx.update(|cx| match event {
                        AppEvent::ToggleLauncher => window_manager::toggle_launcher(cx),
                        AppEvent::ShowLauncher => window_manager::show_launcher(cx),
                        AppEvent::StartScreenshot => window_manager::start_screenshot_session(cx),
                        AppEvent::PinClipboard => window_manager::pin_clipboard_content(cx),
                        AppEvent::ToggleAllPins => window_manager::toggle_all_pins(cx),
                        AppEvent::RestoreAllPinsClickThrough => {
                            window_manager::restore_all_pins_click_through(cx)
                        }
                        AppEvent::RescanApps => {
                            let apps = Arc::clone(&cx.global::<AppState>().apps);
                            spawn_app_scan(apps);
                        }
                        AppEvent::OpenTool(tool) => window_manager::open_detached_tool(tool, cx),
                        AppEvent::OpenSettings => window_manager::open_settings_window(cx),
                        AppEvent::CheckForUpdates => {
                            window_manager::open_settings_window(cx);
                            let st = cx.global::<AppState>().clone();
                            st.updater.check(st.events_tx.clone(), false);
                        }
                        AppEvent::UpdateStatusChanged => cx.refresh_windows(),
                        AppEvent::ReloadHotkeys => {
                            if let Some(ctrl) = hotkey_ctrl.as_mut() {
                                let st = cx.global::<AppState>().clone();
                                let warns = ctrl.apply_config(&st.config());
                                *st.hotkey_warnings.lock().unwrap() = warns;
                                cx.refresh_windows();
                            }
                        }
                        AppEvent::Quit => {
                            window_manager::close_all_screenshots(cx);
                            cx.quit();
                        }
                    });
                }
            })
            .detach();
        });
}

fn spawn_app_scan(apps: Arc<AppSearchProvider>) {
    std::thread::Builder::new()
        .name("suntools-app-scanner".into())
        .spawn(move || {
            apps.refresh();
        })
        .ok();
}
