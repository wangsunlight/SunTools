use super::*;

/// Authoritative confirmation policy for built-in system commands (never trusts `payload["confirm"]`).
/// Kept strictly in sync with `suntools_tools::system_cmd`.
fn system_action_requires_confirm(action: SystemAction) -> bool {
    matches!(
        action,
        SystemAction::Shutdown
            | SystemAction::Restart
            | SystemAction::EmptyTrash
            | SystemAction::Sleep
    ) || (cfg!(target_os = "macos") && action == SystemAction::ToggleHiddenFiles)
}

/// Only built-in app entries and validated HTTP(S) URL smart items may consume `payload["open"]`.
fn allows_direct_open(item: &SearchItem, target: &str) -> bool {
    (item.plugin_id == "builtin.apps" && item.kind == ItemKind::App)
        || (item.plugin_id == "builtin.inline"
            && item.feature_code == "url.open"
            && item.kind == ItemKind::System
            && suntools_plugin::matcher::parse_http_url(target).is_some())
}

impl LauncherView {
    fn tool_for_item(&self, item: &SearchItem) -> Option<ActiveTool> {
        if !item.opens_tool_view() {
            return None;
        }
        let mut tool = ActiveTool::from_feature(item)?;
        // Restore the last tab only for the generic entry, never an explicit route.
        if item.plugin_id == "builtin.crypto"
            && item.feature_code == "crypto.main"
            && let ActiveTool::Crypto {
                initial_tab,
                initial: None,
                initial_enc: None,
            } = &mut tool
        {
            *initial_tab = self.tool_cache.crypto.current();
        }
        Some(tool)
    }

    pub(super) fn execute_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tool.is_some() || self.onboarding.is_some() || self.launching {
            return;
        }
        if let Some(menu) = self.action_menu.take() {
            if let Some(opt) = menu.options.get(menu.selected).cloned() {
                self.run_action_option(&menu.item, opt.kind, window, cx);
            }
            return;
        }
        if self.is_home_mode() {
            match self.home_focus {
                HomeFocus::Clipboard => {
                    if let Some(s) = &self.clipboard_suggestion {
                        self.run_clipboard_action(s.source_fingerprint, false, window, cx);
                    }
                }
                HomeFocus::Tile(idx) => {
                    let tiles = self.cached_home_tiles(cx);
                    if let Some(tile) = tiles.get(idx).or_else(|| tiles.last()) {
                        self.execute_item((**tile).clone(), window, cx);
                    }
                }
            }
            return;
        }
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        self.execute_item(item, window, cx);
    }

    pub(super) fn execute_index(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_tool.is_some() || self.onboarding.is_some() || self.launching {
            return;
        }
        if self.is_home_mode() {
            if let Some(tile) = self.cached_home_tile_at(idx, cx) {
                self.home_focus = HomeFocus::Tile(idx);
                self.execute_item(tile, window, cx);
            }
            return;
        }
        if let Some(item) = self.results.get(idx).cloned() {
            self.selected = idx;
            self.execute_item(item, window, cx);
        }
    }

    pub(super) fn execute_item(
        &mut self,
        item: SearchItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<AppState>().clone();
        self.action_menu = None;

        if (item.id == "tool:settings" && item.plugin_id.starts_with("builtin."))
            || item.plugin_id == "builtin.settings"
        {
            self.open_tool(ActiveTool::Settings, window, cx);
            return;
        }

        if item.plugin_id == "builtin.qr"
            && let Some(qr_text) = item.qr_text()
        {
            Self::ensure_qr_preview(&mut self.qr_cache, qr_text, Some(window), cx);
            self.copy_ready_qr(&item.id, cx);
            return;
        }

        if item.kind == ItemKind::Inline {
            let val = item.title;
            match copy_text_to_clipboard(&val) {
                Ok(()) => {
                    state.engine.record_use(&item.id);
                    let short: String = if val.chars().count() > 28 {
                        format!("{}…", val.chars().take(28).collect::<String>())
                    } else {
                        val
                    };
                    self.show_toast(ToastKind::Success, format!("已复制 {short}"), cx);
                }
                Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
            }
            return;
        }

        if item.opens_tool_view()
            && let Some(spec) = suntools_plugin::builtin::entry(&item.plugin_id, &item.feature_code)
            && spec.route == suntools_plugin::builtin::ToolRoute::Color
        {
            state.engine.record_use(&item.id);
            self.fill_query_prefix("#2563EB", window, cx);
            return;
        }
        if item.plugin_id == "builtin.screenshot" {
            state.engine.record_use(&item.id);
            state.emit(AppEvent::StartScreenshot);
            return;
        }

        if let Some(tool) = self.tool_for_item(&item) {
            state.engine.record_use(&item.id);
            self.open_tool(tool, window, cx);
            return;
        }

        if item.plugin_id == "builtin.system"
            && item.kind == ItemKind::System
            && let Some(action_val) = item.payload.get("system_action")
        {
            let Ok(action) = serde_json::from_value::<SystemAction>(action_val.clone()) else {
                return;
            };
            if system_action_requires_confirm(action) {
                // Only a separate confirmation gesture can execute this action.
                let since = std::time::Instant::now();
                self.pending_confirm = Some(PendingConfirmation {
                    id: item.id,
                    action,
                    since,
                });
                cx.spawn(async move |this, cx| {
                    smol::Timer::after(CONFIRM_TIMEOUT).await;
                    let _ = this.update(cx, |this, cx| {
                        if this
                            .pending_confirm
                            .as_ref()
                            .is_some_and(|p| p.since == since)
                        {
                            this.pending_confirm = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            } else {
                self.run_system_action(&item.id, action, window, cx);
            }
            return;
        }

        if let Some(target) = item.open_target().map(str::to_owned)
            && allows_direct_open(&item, &target)
        {
            self.spawn_launch_action(
                Some(item.id),
                "启动失败",
                false,
                move || suntools_platform::open_target(&target),
                window,
                cx,
            );
            return;
        }

        if !item.plugin_id.starts_with("builtin.") {
            self.run_external_plugin(item, window, cx);
        }
    }

    fn run_external_plugin(
        &mut self,
        item: SearchItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launching {
            return;
        }
        self.launching = true;
        self.launch_gen = self.launch_gen.wrapping_add(1);
        let generation = self.launch_gen;
        let engine = cx.global::<AppState>().engine.clone();
        let item_id = item.id.clone();
        let plugin_id = item.plugin_id.clone();
        let caller_plugin_id = plugin_id.clone();
        let feature_code = item.feature_code.clone();
        let payload = item.payload.clone();
        let pending = spawn_shell_action(move || {
            engine
                .execute_plugin(&plugin_id, &feature_code, &payload)
                .map_err(|msg| anyhow::anyhow!("{msg}"))
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = pending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let current = this.launch_gen == generation;
                if current {
                    this.launching = false;
                }
                match outcome {
                    Ok(result) => {
                        cx.global::<AppState>().engine.record_use(&item_id);
                        if !current {
                            return;
                        }
                        match result {
                            suntools_plugin::ExecuteResult::None => {}
                            suntools_plugin::ExecuteResult::CopyText { text, toast } => {
                                match copy_text_to_clipboard(&text) {
                                    Ok(()) => this.show_toast(
                                        ToastKind::Success,
                                        toast.unwrap_or_else(|| "已复制插件结果".into()),
                                        cx,
                                    ),
                                    Err(err) => this.show_toast(
                                        ToastKind::Error,
                                        format!("复制失败：{err}"),
                                        cx,
                                    ),
                                }
                            }
                            suntools_plugin::ExecuteResult::OpenUrl { url } => {
                                if suntools_plugin::matcher::parse_http_url(&url).is_some() {
                                    this.spawn_launch_action(
                                        None,
                                        "打开链接失败",
                                        true,
                                        move || suntools_platform::open_target(&url),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.show_toast(
                                        ToastKind::Error,
                                        "插件返回了不受支持的链接协议",
                                        cx,
                                    );
                                }
                            }
                            suntools_plugin::ExecuteResult::ShowToast { error, message } => {
                                this.show_toast(
                                    if error {
                                        ToastKind::Error
                                    } else {
                                        ToastKind::Success
                                    },
                                    message,
                                    cx,
                                );
                            }
                            suntools_plugin::ExecuteResult::ShowDetail {
                                title,
                                content,
                                copy_text,
                            } => {
                                this.open_tool(
                                    ActiveTool::PluginDetail {
                                        title,
                                        content,
                                        copy_text,
                                    },
                                    window,
                                    cx,
                                );
                            }
                            suntools_plugin::ExecuteResult::ShowList { items } => {
                                // Pin every returned item to the calling external plugin and strip
                                // privileged kinds so ShowList cannot spoof builtin.system/apps.
                                let items: Vec<SearchItem> = items
                                    .into_iter()
                                    .map(|mut sub| {
                                        sub.plugin_id = caller_plugin_id.clone();
                                        if matches!(sub.kind, ItemKind::System | ItemKind::App) {
                                            sub.kind = ItemKind::Tool;
                                        }
                                        sub
                                    })
                                    .collect();
                                this.plugin_list_active = true;
                                this.clear_clipboard_suggestion();
                                this.replace_results(
                                    suntools_core::engine::SearchResults::from_items(items),
                                );
                                this.selected = 0;
                                this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                                this.sync_window_size(window, true, cx);
                                cx.notify();
                            }
                        }
                    }
                    Err(err) if current => {
                        this.show_toast(ToastKind::Error, format!("插件执行失败：{err}"), cx);
                    }
                    Err(err) => tracing::warn!("stale external plugin execution failed: {err:#}"),
                }
            });
        })
        .detach();
    }

    fn fill_query_prefix(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.suppress_query_change = true;
        self.search_input
            .update(cx, |s, cx| s.set_value(value, window, cx));
        self.suppress_query_change = false;
        self.on_query_change(value.into(), window, cx);
        self.focus_search(window, cx);
    }

    pub(super) fn confirm_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_confirm.take() {
            cx.notify();
            if pending.since.elapsed() < CONFIRM_TIMEOUT
                && self
                    .results
                    .get(self.selected)
                    .is_some_and(|item| item.id == pending.id)
            {
                self.run_system_action(&pending.id, pending.action, window, cx);
            }
        }
    }

    fn run_system_action(
        &mut self,
        id: &str,
        action: SystemAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        {
            self.executed_actions.push(action);
            self.finish_launch(id, Ok(()), "执行失败", window, cx);
        }
        #[cfg(not(test))]
        {
            self.spawn_launch_action(
                Some(id.to_owned()),
                "执行失败",
                false,
                move || suntools_platform::execute_system_action(action),
                window,
                cx,
            );
        }
    }

    pub(super) fn spawn_launch_action(
        &mut self,
        record_id: Option<String>,
        failure: &'static str,
        resize_on_err: bool,
        action: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launching {
            return;
        }
        self.launching = true;
        self.launch_gen = self.launch_gen.wrapping_add(1);
        let launch_gen = self.launch_gen;
        let state = cx.global::<AppState>().clone();
        let pending = spawn_shell_action(action);
        cx.spawn_in(window, async move |this, cx| {
            let result = pending.await;
            let succeeded = result.is_ok();
            let updated = this.update_in(cx, |this, window, cx| {
                if this.launch_gen != launch_gen {
                    if succeeded && let Some(id) = record_id.as_deref() {
                        state.engine.record_use(id);
                    }
                    return;
                }
                this.launching = false;
                if let Some(id) = record_id.as_deref() {
                    this.finish_launch(id, result, failure, window, cx);
                } else {
                    match result {
                        Ok(()) => this.hide_self(false, false, window, cx),
                        Err(err) => {
                            if resize_on_err {
                                this.sync_window_size(window, true, cx);
                            }
                            this.show_toast(ToastKind::Error, format!("{failure}：{err}"), cx);
                        }
                    }
                }
            });
            if updated.is_err()
                && succeeded
                && let Some(id) = record_id.as_deref()
            {
                state.engine.record_use(id);
            }
        })
        .detach();
    }

    fn finish_launch(
        &mut self,
        id: &str,
        result: anyhow::Result<()>,
        failure: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                cx.global::<AppState>().engine.record_use(id);
                self.hide_self(false, false, window, cx);
            }
            Err(err) => self.show_toast(ToastKind::Error, format!("{failure}：{err}"), cx),
        }
    }

    pub(super) fn open_action_menu(
        &mut self,
        item: SearchItem,
        anchor: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let mut options = Vec::new();
        let open_label = if item.kind == ItemKind::Inline {
            "复制结果"
        } else if item.kind == ItemKind::System {
            "执行命令"
        } else {
            "打开"
        };
        options.push(ActionOption {
            label: open_label.into(),
            icon: LucideIcon::ArrowRight,
            kind: ActionKind::Open,
        });

        if item.plugin_id == "builtin.apps"
            && item.kind == ItemKind::App
            && item.open_target().is_some()
        {
            if cfg!(target_os = "windows") {
                options.push(ActionOption {
                    label: "以管理员身份打开".into(),
                    icon: LucideIcon::Shield,
                    kind: ActionKind::RunAsAdmin,
                });
            }
            if item.payload.get("is_virtual").and_then(|v| v.as_bool()) != Some(true) {
                options.push(ActionOption {
                    label: "在文件管理器中定位".into(),
                    icon: LucideIcon::FolderOpen,
                    kind: ActionKind::RevealInFolder,
                });
                options.push(ActionOption {
                    label: "复制路径".into(),
                    icon: LucideIcon::Copy,
                    kind: ActionKind::CopyPath,
                });
            }
        } else if item.plugin_id == "builtin.qr"
            && let Some(text) = item.qr_text()
        {
            options.push(ActionOption {
                label: "在独立窗口中打开".into(),
                icon: LucideIcon::ExternalLink,
                kind: ActionKind::OpenDetached(ActiveTool::Qr {
                    initial: Some(text.into()),
                    scan: false,
                }),
            });
        } else if (item.id == "tool:settings" && item.plugin_id.starts_with("builtin."))
            || item.plugin_id == "builtin.settings"
        {
            options.push(ActionOption {
                label: "在独立窗口中打开".into(),
                icon: LucideIcon::ExternalLink,
                kind: ActionKind::OpenDetached(ActiveTool::Settings),
            });
        } else if let Some(tool) = self.tool_for_item(&item) {
            options.push(ActionOption {
                label: "在独立窗口中打开".into(),
                icon: LucideIcon::ExternalLink,
                kind: ActionKind::OpenDetached(tool),
            });
        }

        if let Some(pk) = pin_key_for_item(&item) {
            let is_pinned = cx
                .global::<AppState>()
                .engine
                .with_config(|cfg| cfg.pinned_home_items.contains(&pk));
            options.push(ActionOption {
                label: if is_pinned {
                    "取消固定到首页".into()
                } else {
                    "固定到首页".into()
                },
                icon: if is_pinned {
                    LucideIcon::PinOff
                } else {
                    LucideIcon::Pin
                },
                kind: ActionKind::TogglePin(pk),
            });
        }

        self.pending_confirm = None;
        self.action_menu = Some(ActionMenuState {
            item,
            options,
            selected: 0,
            anchor,
        });
        cx.notify();
    }

    pub(super) fn run_action_option(
        &mut self,
        item: &SearchItem,
        kind: ActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launching {
            return;
        }
        self.action_menu = None;
        match kind {
            ActionKind::Open => self.execute_item(item.clone(), window, cx),
            ActionKind::RunAsAdmin => {
                if item.plugin_id != "builtin.apps" || item.kind != ItemKind::App {
                    return;
                }
                let Some(target) = item.open_target().map(str::to_owned) else {
                    return;
                };
                self.spawn_launch_action(
                    Some(item.id.clone()),
                    "管理员启动失败",
                    false,
                    move || suntools_platform::open_target_as_admin(&target),
                    window,
                    cx,
                );
            }
            ActionKind::RevealInFolder => {
                if item.plugin_id != "builtin.apps" || item.kind != ItemKind::App {
                    return;
                }
                let Some(target) = item.open_target().map(std::path::PathBuf::from) else {
                    return;
                };
                self.spawn_launch_action(
                    None,
                    "定位失败",
                    false,
                    move || suntools_platform::reveal_in_file_manager(&target),
                    window,
                    cx,
                );
            }
            ActionKind::CopyPath => {
                if item.plugin_id != "builtin.apps" || item.kind != ItemKind::App {
                    return;
                }
                let Some(target) = item.open_target() else {
                    return;
                };
                match copy_text_to_clipboard(target) {
                    Ok(()) => {
                        self.show_toast(ToastKind::Success, "已复制", cx);
                    }
                    Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
                }
            }
            ActionKind::OpenDetached(tool) => {
                if matches!(tool, ActiveTool::Settings) {
                    window_manager::open_settings_window(cx);
                    self.hide_self(false, false, window, cx);
                } else {
                    self.open_or_detach_tool(tool, window, cx);
                }
            }
            ActionKind::TogglePin(pk) => {
                let st = cx.global::<AppState>().clone();
                let mut cfg = st.config();
                let msg = if let Some(pos) = cfg.pinned_home_items.iter().position(|x| x == &pk) {
                    cfg.pinned_home_items.remove(pos);
                    "已取消固定到首页"
                } else {
                    if let Err(err) = cfg.pin_home_item(&pk) {
                        self.show_toast(ToastKind::Error, err.to_string(), cx);
                        return;
                    }
                    "已固定到首页"
                };
                if let Err(err) = st.save_config(cfg, cx) {
                    self.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx);
                } else {
                    self.show_toast(ToastKind::Success, msg, cx);
                }
            }
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{AppState, LauncherView};
    use crate::ui_tests::{app, render};

    #[test]
    fn failed_launch_does_not_increase_search_score() {
        let mut app = app();
        let (view, cx) = render(&mut app, LauncherView::new);
        cx.update(|w, cx| {
            let engine = cx.global::<AppState>().engine.clone();
            let item = engine.search_fast("json").items.remove(0);
            let score = || {
                engine
                    .search_fast("json")
                    .iter()
                    .find(|r| r.id == item.id)
                    .unwrap()
                    .score
            };
            view.update(cx, |v, cx| {
                v.finish_launch(
                    &item.id,
                    Err(anyhow::anyhow!("失效路径")),
                    "启动失败",
                    w,
                    cx,
                );
                assert_eq!(score(), item.score);
                v.finish_launch(&item.id, Ok(()), "启动失败", w, cx);
                assert!(score() > item.score);
            });
        });
    }

    #[test]
    fn async_launch_runs_off_ui_thread_and_guards_duplicate_triggers() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut app = app();
        let (view, cx) = render(&mut app, LauncherView::new);
        let ui_thread = std::thread::current().id();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<std::thread::ThreadId>();
        let calls = Arc::new(AtomicUsize::new(0));
        let item_id = cx.update(|w, cx| {
            let engine = cx.global::<AppState>().engine.clone();
            let item = engine.search_fast("json").items.remove(0);
            let id = item.id.clone();
            let calls_first = calls.clone();
            let calls_second = calls.clone();
            view.update(cx, |v, cx| {
                assert!(v.should_hide_on_blur(cx));
                v.spawn_launch_action(
                    Some(id.clone()),
                    "启动失败",
                    false,
                    move || {
                        calls_first.fetch_add(1, Ordering::SeqCst);
                        let _ = started_tx.send(std::thread::current().id());
                        let _ = gate_rx.recv();
                        Ok(())
                    },
                    w,
                    cx,
                );
                assert!(v.launching);
                assert!(!v.should_hide_on_blur(cx));
                // A second trigger while launching must be ignored.
                v.spawn_launch_action(
                    Some(id.clone()),
                    "启动失败",
                    false,
                    move || {
                        calls_second.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                    w,
                    cx,
                );
            });
            id
        });
        let worker_thread = started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("launch action should start on background thread");
        assert_ne!(worker_thread, ui_thread);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let before_score = cx.update(|_, cx| {
            cx.global::<AppState>()
                .engine
                .search_fast("json")
                .iter()
                .find(|r| r.id == item_id)
                .unwrap()
                .score
        });
        gate_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if !cx.update(|_, cx| view.read(cx).launching) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update(|_, cx| {
            assert!(!view.read(cx).launching);
            let after_score = cx
                .global::<AppState>()
                .engine
                .search_fast("json")
                .iter()
                .find(|r| r.id == item_id)
                .unwrap()
                .score;
            assert!(after_score > before_score);
        });
    }

    #[test]
    fn stale_async_launch_still_records_usage_without_clobbering_new_session() {
        let mut app = app();
        let (view, cx) = render(&mut app, LauncherView::new);
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (item_id, before_score) = cx.update(|w, cx| {
            let engine = cx.global::<AppState>().engine.clone();
            let item = engine.search_fast("json").items.remove(0);
            let id = item.id.clone();
            let score = item.score;
            view.update(cx, |v, cx| {
                v.spawn_launch_action(
                    Some(id.clone()),
                    "启动失败",
                    false,
                    move || {
                        let _ = started_tx.send(());
                        let _ = gate_rx.recv();
                        Ok(())
                    },
                    w,
                    cx,
                );
                // User dismisses and re-opens launcher before the slow shell call returns.
                v.prepare_for_hide(w, cx);
                assert!(!v.launching);
                v.on_query_change("json".into(), w, cx);
            });
            (id, score)
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        gate_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            let score = cx.update(|_, cx| {
                cx.global::<AppState>()
                    .engine
                    .search_fast("json")
                    .iter()
                    .find(|r| r.id == item_id)
                    .unwrap()
                    .score
            });
            if score > before_score {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update(|_, cx| {
            let v = view.read(cx);
            // The new session's query must remain intact (not hidden/cleared by the stale launch).
            assert_eq!(v.query, "json");
            let score = cx
                .global::<AppState>()
                .engine
                .search_fast("json")
                .iter()
                .find(|r| r.id == item_id)
                .unwrap()
                .score;
            assert!(score > before_score);
        });
    }
}
