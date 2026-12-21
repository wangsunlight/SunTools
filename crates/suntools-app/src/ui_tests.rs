//! Real GPUI views on the test platform. No tray, native dialogs, global
//! shortcuts, desktop clipboard, disk index or user configuration.
use crate::state::{AppState, SharedMutex, WindowRegistry};
use gpui_kit::{
    AppContext, Bounds, ClipboardItem, Context, Entity, MouseButton, Pixels, Render,
    TestAppContext, VisualTestContext, Window, base::Root, point, px,
};
use std::sync::Arc;
use suntools_core::{SunToolsEngine, ThemeMode};
use suntools_platform::AppPaths;
use suntools_plugin::ToolProvider;
use suntools_search::AppSearchProvider;

struct TestData(tempfile::TempDir);
impl gpui_kit::Global for TestData {}

pub struct TestAppOptions {
    pub visible: bool,
    pub onboarding_done: bool,
    pub theme: ThemeMode,
    pub register_builtins: bool,
    pub extra_providers: Vec<Arc<dyn ToolProvider>>,
}

impl Default for TestAppOptions {
    fn default() -> Self {
        Self {
            visible: false,
            onboarding_done: true,
            theme: ThemeMode::Dark,
            register_builtins: true,
            extra_providers: Vec::new(),
        }
    }
}

pub fn app() -> TestAppContext {
    app_with(TestAppOptions::default())
}

#[test]
fn scanner_coalesces_queued_requests_and_reports_unavailability() {
    app().update(|cx| {
        let state = cx.global_mut::<AppState>();
        assert!(state.rescan_apps().is_err());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        state.scanner = Some(tx);
        state.rescan_apps().unwrap();
        state.rescan_apps().unwrap();
        assert_eq!(rx.try_iter().count(), 1);
        drop(rx);
        assert!(state.rescan_apps().is_err());
    });
}

pub fn app_with(opts: TestAppOptions) -> TestAppContext {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::ui::apply_suntools_theme(opts.theme, cx);
        cx.set_global(TestData(tempfile::tempdir().unwrap()));
        let data_dir = cx.global::<TestData>().0.path().to_path_buf();
        let engine = Arc::new(SunToolsEngine::open(&data_dir).unwrap());
        let apps = Arc::new(AppSearchProvider::new(Default::default()));
        if opts.register_builtins {
            crate::register_builtin_providers(&engine, &apps);
        }
        for provider in opts.extra_providers {
            engine.register_provider_arc(provider);
        }
        let mut config = engine.config();
        config.onboarding_done = opts.onboarding_done;
        let mut hotkeys = crate::hotkeys::HotkeyController::simulated();
        hotkeys.apply_config(None, &config, || Ok(())).unwrap();
        cx.set_global(hotkeys);
        engine.update_config(config).unwrap();
        let windows = WindowRegistry {
            launcher_visible: opts.visible,
            ..Default::default()
        };
        cx.set_global(AppState {
            paths: Arc::new(AppPaths {
                data_dir,
                logs_dir: Default::default(),
                cache_dir: Default::default(),
                icons_dir: Default::default(),
                plugins_dir: Default::default(),
            }),
            engine,
            apps,
            scanner: None,
            windows: SharedMutex::new(windows),
            hotkey_warnings: Default::default(),
            updater: crate::updater::UpdateManager::new(),
            events_tx: async_channel::unbounded().0,
        });
    });
    cx
}

pub fn render<V: Render + 'static>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, &mut VisualTestContext) {
    let mut view = None;
    let (_, window) = cx.add_window_view(|w, cx| {
        let entity = cx.new(|cx| build(w, cx));
        view = Some(entity.clone());
        Root::new(entity, w, cx)
    });
    (view.unwrap(), window)
}

pub fn check_readonly_result(cx: &mut VisualTestContext, bounds: Bounds<Pixels>, expected: &str) {
    let start = bounds.origin + point(px(15.), px(15.).min(bounds.size.height / 2.));
    check_readonly_at(cx, start, expected);
}

pub fn check_readonly_at(
    cx: &mut VisualTestContext,
    start: gpui_kit::Point<Pixels>,
    expected: &str,
) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let end = start + point(px(28.), px(0.));
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("unchanged".into())));
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
    cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
    let clipboard = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap()
        })
    };
    assert_eq!(clipboard(cx), "unchanged");
    cx.simulate_keystrokes(&format!("{modifier}-c"));
    let part = clipboard(cx);
    assert!(
        !part.is_empty() && part.len() < expected.len() && expected.contains(&part),
        "Drag did not select part of the result ({} bytes, start {start:?})",
        expected.len()
    );
    cx.simulate_keystrokes(&format!("{modifier}-a {modifier}-v backspace delete"));
    cx.simulate_input("edit");
    cx.simulate_keystrokes(&format!("{modifier}-a {modifier}-x"));
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("after cut".into())));
    cx.simulate_keystrokes(&format!("{modifier}-a {modifier}-c"));
    assert_eq!(clipboard(cx), expected);
}
