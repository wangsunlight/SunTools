#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hotkeys;
mod icons;
mod instance;
mod launcher;
mod state;
mod tray;
mod ui;
mod views;
mod window_manager;

use gpui_kit::*;
use std::sync::{Arc, Mutex};
use suntools_core::{Database, SunToolsEngine};
use suntools_platform::AppPaths;
use suntools_search::{AppSearchProvider, FileSearchEngine, FileSearchProvider};
use suntools_tools::{
    ScreenshotProvider, calculator::CalculatorProvider, crypto_tool::CryptoToolProvider,
    json_tool::JsonToolProvider, system_cmd::SystemCommandProvider, timestamp::TimestampProvider,
};

use crate::hotkeys::HotkeyController;
use crate::state::{AppEvent, AppState, WindowRegistry, apply_theme};
use crate::tray::TrayController;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "suntools=info,warn".into()),
        )
        .init();

    // Enforce single instance: wake existing launcher and exit cleanly.
    if instance::notify_existing_instance() {
        return;
    }

    let paths = Arc::new(AppPaths::resolve().expect("failed to resolve SunTools data directory"));
    let db = Database::open(&paths.db_path).expect("failed to open SunTools SQLite database");
    let engine = Arc::new(SunToolsEngine::new(db.clone()).expect("failed to initialize engine"));
    let cfg = engine.config();

    let apps = Arc::new(AppSearchProvider::new(paths.icons_dir.clone()));
    let files = FileSearchEngine::new(db, cfg.index_roots.clone(), cfg.use_everything_if_available);

    // Register all built-in tool providers via the unified PluginRegistry contract.
    engine.register_provider(JsonToolProvider::new());
    engine.register_provider(ScreenshotProvider::new());
    engine.register_provider(CryptoToolProvider::new());
    engine.register_provider(FileSearchProvider::new(Arc::clone(&files)));
    engine.register_provider(TimestampProvider::new());
    engine.register_provider(CalculatorProvider::new());
    engine.register_provider(SystemCommandProvider::new());
    engine.register_provider_arc(Arc::clone(&apps) as Arc<dyn suntools_plugin::ToolProvider>);

    // Refresh installed applications & start background file indexing off the UI thread.
    let apps_bg = Arc::clone(&apps);
    std::thread::Builder::new()
        .name("suntools-app-scanner".into())
        .spawn(move || {
            apps_bg.refresh();
        })
        .ok();
    files.start_background_index();

    let (events_tx, events_rx) = async_channel::unbounded::<AppEvent>();
    instance::start_instance_listener(events_tx.clone());

    let app_state = AppState {
        paths,
        engine,
        apps,
        files,
        windows: Arc::new(Mutex::new(WindowRegistry::default())),
        events_tx: events_tx.clone(),
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            apply_theme(app_state.config().theme, cx);
            cx.set_global(app_state.clone());

            // Must initialize global hotkey & tray icon on the main/UI thread.
            let mut hotkey_ctrl = match HotkeyController::new(events_tx.clone()) {
                Ok(mut ctrl) => {
                    ctrl.apply_config(&app_state.config());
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

            // Show the launcher on first boot so the user immediately sees SunTools is ready.
            window_manager::open_launcher_window(true, cx);

            // Event pump receiving OS hotkey, tray menu, and single-instance wake events.
            cx.spawn(async move |cx| {
                // Keep tray controller alive for the full lifetime of the app event loop.
                let _keep_tray = _tray_ctrl;
                while let Ok(event) = events_rx.recv().await {
                    cx.update(|cx| match event {
                        AppEvent::ToggleLauncher => window_manager::toggle_launcher(cx),
                        AppEvent::ShowLauncher => window_manager::show_launcher(cx),
                        AppEvent::StartScreenshot => window_manager::start_screenshot_session(cx),
                        AppEvent::OpenSettings => window_manager::open_settings_window(cx),
                        AppEvent::ReloadHotkeys => {
                            if let Some(ctrl) = hotkey_ctrl.as_mut() {
                                ctrl.apply_config(&cx.global::<AppState>().config());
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
