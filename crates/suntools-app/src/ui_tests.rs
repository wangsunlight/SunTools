//! Real GPUI views on the test platform. No tray, native dialogs, global
//! shortcuts, desktop clipboard, disk index or user configuration.
use crate::state::AppState;
use gpui_kit::{
    AppContext, Context, Entity, Render, TestAppContext, VisualTestContext, Window, base::Root,
};
use std::sync::Arc;
use suntools_core::{Database, SunToolsEngine};
use suntools_platform::AppPaths;
use suntools_search::{AppSearchProvider, FileSearchEngine};

pub fn app() -> TestAppContext {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_kit::init(cx);
        let db = Database::open_in_memory().unwrap();
        let engine = Arc::new(SunToolsEngine::new(db.clone()).unwrap());
        engine.register_provider(suntools_tools::diff_tool::DiffToolProvider::new());
        engine.register_provider(suntools_tools::json_tool::JsonToolProvider::new());
        let mut config = engine.config();
        config.onboarding_done = true;
        config.clipboard_smart_detect = false;
        engine.update_config(config).unwrap();
        cx.set_global(AppState {
            paths: Arc::new(AppPaths {
                data_dir: Default::default(),
                logs_dir: Default::default(),
                cache_dir: Default::default(),
                icons_dir: Default::default(),
                db_path: Default::default(),
            }),
            engine,
            apps: Arc::new(AppSearchProvider::new(Default::default())),
            files: FileSearchEngine::new(db, Vec::new(), false),
            windows: Default::default(),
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
