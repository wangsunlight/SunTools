use super::*;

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
        if self.active_tool.is_some() || self.onboarding.is_some() {
            return;
        }
        if let Some(menu) = self.action_menu.take() {
            if let Some(opt) = menu.options.get(menu.selected).cloned() {
                self.run_action_option(&menu.item, opt.kind, window, cx);
            }
            return;
        }
        if self.query.trim().is_empty() {
            match self.home_focus {
                HomeFocus::Clipboard => {
                    if let Some(s) = &self.clipboard_suggestion {
                        self.run_clipboard_action(s.source_fingerprint, false, window, cx);
                    }
                }
                HomeFocus::Tile(idx) => {
                    let state = cx.global::<AppState>();
                    if let Some(tile) = state.home_tile_at(idx).or_else(|| {
                        // The previous selection may have disappeared during a rescan.
                        state.home_tile_at(state.home_tile_count().checked_sub(1)?)
                    }) {
                        self.execute_item(tile, window, cx);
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
        if self.active_tool.is_some() || self.onboarding.is_some() {
            return;
        }
        if self.query.trim().is_empty() {
            if let Some(tile) = cx.global::<AppState>().home_tile_at(idx) {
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

        if item.id == "tool:settings" || item.plugin_id == "builtin.settings" {
            self.open_tool(ActiveTool::Settings, window, cx);
            return;
        }

        if let Some(qr_text) = item.qr_text() {
            Self::ensure_qr_preview(&mut self.qr_cache, qr_text, cx);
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
            self.hide_self(false, window, cx);
            state.emit(AppEvent::StartScreenshot);
            return;
        }

        if let Some(tool) = self.tool_for_item(&item) {
            state.engine.record_use(&item.id);
            self.open_tool(tool, window, cx);
            return;
        }

        if let Some(action_val) = item.payload.get("system_action") {
            let Ok(action) = serde_json::from_value::<SystemAction>(action_val.clone()) else {
                return;
            };
            if item.payload.get("confirm").and_then(|v| v.as_bool()) == Some(true)
                || matches!(
                    action,
                    SystemAction::Shutdown | SystemAction::Restart | SystemAction::EmptyTrash
                )
            {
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

        if let Some(target) = item.open_target() {
            self.finish_launch(
                &item.id,
                suntools_platform::open_target(target),
                "启动失败",
                window,
                cx,
            );
        }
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
        let result: anyhow::Result<()> = {
            self.executed_actions.push(action);
            Ok(())
        };
        #[cfg(not(test))]
        let result = suntools_platform::execute_system_action(action);
        self.finish_launch(id, result, "执行失败", window, cx);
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
                self.hide_self(false, window, cx);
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

        if item.kind == ItemKind::App && item.open_target().is_some() {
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
        } else if let Some(text) = item.qr_text() {
            options.push(ActionOption {
                label: "在独立窗口中打开".into(),
                icon: LucideIcon::ExternalLink,
                kind: ActionKind::OpenDetached(ActiveTool::Qr {
                    initial: Some(text.into()),
                    scan: false,
                }),
            });
        } else if item.id == "tool:settings" || item.plugin_id == "builtin.settings" {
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
        self.action_menu = None;
        match kind {
            ActionKind::Open => self.execute_item(item.clone(), window, cx),
            ActionKind::RunAsAdmin => {
                let Some(target) = item.open_target() else {
                    return;
                };
                self.finish_launch(
                    &item.id,
                    suntools_platform::open_target_as_admin(target),
                    "管理员启动失败",
                    window,
                    cx,
                );
            }
            ActionKind::RevealInFolder => {
                let Some(target) = item.open_target() else {
                    return;
                };
                match suntools_platform::reveal_in_file_manager(std::path::Path::new(target)) {
                    Ok(()) => self.hide_self(false, window, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("定位失败：{err}"), cx),
                }
            }
            ActionKind::CopyPath => {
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
                    self.hide_self(false, window, cx);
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
}
