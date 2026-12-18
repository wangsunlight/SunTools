use super::*;

impl LauncherView {
    pub(super) fn execute_home_action(
        &mut self,
        action: HomeAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            HomeAction::Json => self.open_tool(ActiveTool::Json { initial: None }, window, cx),
            HomeAction::Screenshot => {
                let state = cx.global::<AppState>().clone();
                self.hide_self(false, false, window, cx);
                state.emit(AppEvent::StartScreenshot);
            }
            HomeAction::Files => self.open_tool(
                ActiveTool::Files {
                    initial_query: None,
                },
                window,
                cx,
            ),
            HomeAction::Timestamp => {
                self.open_tool(ActiveTool::Timestamp { initial: None }, window, cx)
            }
            HomeAction::Crypto => self.open_tool(
                ActiveTool::Crypto {
                    initial_tab: 0,
                    initial: None,
                    initial_enc: None,
                },
                window,
                cx,
            ),
            HomeAction::Regex => self.open_tool(
                ActiveTool::Regex {
                    pattern: None,
                    text: None,
                },
                window,
                cx,
            ),
            HomeAction::Diff => self.open_tool(
                ActiveTool::Diff {
                    left: None,
                    right: None,
                    json_mode: false,
                },
                window,
                cx,
            ),
            HomeAction::QrHint => {
                self.search_input
                    .update(cx, |s, cx| s.set_value("qr ", window, cx));
                self.on_query_change("qr ".into(), window, cx);
                self.search_input.update(cx, |s, cx| s.focus(window, cx));
            }
            HomeAction::ColorHint => {
                self.search_input
                    .update(cx, |s, cx| s.set_value("#2563EB", window, cx));
                self.on_query_change("#2563EB".into(), window, cx);
                self.search_input.update(cx, |s, cx| s.focus(window, cx));
            }
            HomeAction::Settings => self.open_tool(ActiveTool::Settings, window, cx),
            HomeAction::App(item) => self.execute_item(*item, false, window, cx),
        }
    }

    pub(super) fn execute_selected(
        &mut self,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            if self.clip_selected
                && let Some(s) = self.clipboard_suggestion.clone()
            {
                self.run_clipboard_action(s.primary, s.raw_text, window, cx);
                return;
            }
            let tiles = self.home_tiles(cx);
            if let Some(tile) = tiles.get(self.selected.min(tiles.len().saturating_sub(1))) {
                self.execute_home_action(tile.action.clone(), window, cx);
            }
            return;
        }
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        self.execute_item(item, secondary, window, cx);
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
            let tiles = self.home_tiles(cx);
            if let Some(tile) = tiles.get(idx) {
                self.clip_selected = false;
                self.selected = idx;
                self.execute_home_action(tile.action.clone(), window, cx);
            }
            return;
        }
        if let Some(item) = self.results.get(idx).cloned() {
            self.selected = idx;
            self.execute_item(item, false, window, cx);
        }
    }

    pub(super) fn execute_item(
        &mut self,
        item: SearchItem,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<AppState>().clone();
        self.action_menu = None;

        if let Some(qr_text) = item.payload.get("qr_text").and_then(|v| v.as_str()) {
            match suntools_tools::qr_tool::generate_qr_rgba(qr_text, 8, 2) {
                Ok(img) => match copy_image_to_clipboard(&img) {
                    Ok(()) => {
                        state.engine.record_use(&item.id);
                        self.show_toast(ToastKind::Success, "已复制二维码图片", cx);
                    }
                    Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
                },
                Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
            }
            return;
        }

        if let Some(val) = item.inline_result.clone() {
            match copy_text_to_clipboard(&val) {
                Ok(()) => {
                    self.dismissed_clipboard = Some(val.clone());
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

        if item.plugin_id == "builtin.screenshot" {
            state.engine.record_use(&item.id);
            self.hide_self(false, false, window, cx);
            state.emit(AppEvent::StartScreenshot);
            return;
        }

        if item.opens_tool_view()
            && let Some(tool) = ActiveTool::from_feature(&item.plugin_id, &item.payload)
        {
            state.engine.record_use(&item.id);
            self.open_tool(tool, window, cx);
            return;
        }

        if item.kind == ItemKind::File {
            if let Some(path_str) = item.payload.get("path").and_then(|v| v.as_str()) {
                state.engine.record_use(&item.id);
                let res = if secondary {
                    suntools_platform::reveal_in_file_manager(std::path::Path::new(path_str))
                } else {
                    suntools_platform::open_target(path_str)
                };
                match res {
                    Ok(()) => self.hide_self(false, false, window, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("打开失败：{err}"), cx),
                }
            }
            return;
        }

        if let Some(action_val) = item.payload.get("system_action") {
            let needs_confirm = item
                .payload
                .get("confirm")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if needs_confirm && self.pending_confirm_id.as_deref() != Some(&item.id) {
                self.pending_confirm_id = Some(item.id.clone());
                cx.notify();
                return;
            }
            self.pending_confirm_id = None;
            if let Ok(action) = serde_json::from_value::<SystemAction>(action_val.clone()) {
                state.engine.record_use(&item.id);
                match suntools_platform::execute_system_action(action) {
                    Ok(()) => self.hide_self(false, false, window, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("执行失败：{err}"), cx),
                }
            }
            return;
        }

        if let Some(target) = item.payload.get("open").and_then(|v| v.as_str()) {
            state.engine.record_use(&item.id);
            match suntools_platform::open_target(target) {
                Ok(()) => self.hide_self(false, false, window, cx),
                Err(err) => self.show_toast(ToastKind::Error, format!("启动失败：{err}"), cx),
            }
        }
    }

    pub(super) fn open_action_menu(&mut self, item: SearchItem, cx: &mut Context<Self>) {
        let cfg = cx.global::<AppState>().config();
        let mut options = Vec::new();
        options.push(ActionOption {
            label: if item.kind == ItemKind::Inline {
                "复制结果".into()
            } else if item.kind == ItemKind::System {
                "执行命令".into()
            } else {
                "打开".into()
            },
            icon: LucideIcon::ArrowRight,
            kind: ActionKind::Open,
        });

        let is_virtual = item
            .payload
            .get("is_virtual")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let path_str = item
            .payload
            .get("path")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let open_str = item
            .payload
            .get("open")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);

        if item.kind == ItemKind::App && !is_virtual {
            if cfg!(target_os = "windows")
                && let Some(target) = open_str.clone()
            {
                options.push(ActionOption {
                    label: "以管理员身份运行".into(),
                    icon: LucideIcon::Shield,
                    kind: ActionKind::RunAsAdmin(target),
                });
            }
            if let Some(p) = path_str.clone() {
                options.push(ActionOption {
                    label: "打开所在目录".into(),
                    icon: LucideIcon::FolderOpen,
                    kind: ActionKind::RevealInFolder(p.clone()),
                });
                options.push(ActionOption {
                    label: "复制路径".into(),
                    icon: LucideIcon::Copy,
                    kind: ActionKind::CopyText(p),
                });
            }
        } else if item.kind == ItemKind::File
            && let Some(p) = path_str
        {
            options.push(ActionOption {
                label: "在文件管理器中定位".into(),
                icon: LucideIcon::FolderOpen,
                kind: ActionKind::RevealInFolder(p.clone()),
            });
            options.push(ActionOption {
                label: "复制路径".into(),
                icon: LucideIcon::Copy,
                kind: ActionKind::CopyText(p.clone()),
            });
            if !item
                .payload
                .get("is_dir")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                options.push(ActionOption {
                    label: "复制文件内容（文本/图片）".into(),
                    icon: LucideIcon::ClipboardCopy,
                    kind: ActionKind::CopyFileContent(p),
                });
            }
        } else if item.opens_tool_view()
            && let Some(tool) = ActiveTool::from_feature(&item.plugin_id, &item.payload)
        {
            options.push(ActionOption {
                label: "在独立窗口中打开".into(),
                icon: LucideIcon::ExternalLink,
                kind: ActionKind::OpenDetached(tool),
            });
        }

        if let Some(pk) = pin_key_for_item(&item) {
            let is_pinned = cfg.pinned_home_items.contains(&pk);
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

        self.selection_moved = true;
        self.pending_confirm_id = None;
        self.action_menu = Some(ActionMenuState {
            item,
            options,
            selected: 0,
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
            ActionKind::Open => self.execute_item(item.clone(), false, window, cx),
            ActionKind::RunAsAdmin(target) => {
                match suntools_platform::open_target_as_admin(&target) {
                    Ok(()) => self.hide_self(false, false, window, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
                }
            }
            ActionKind::RevealInFolder(p) => {
                match suntools_platform::reveal_in_file_manager(std::path::Path::new(&p)) {
                    Ok(()) => self.hide_self(false, false, window, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("定位失败：{err}"), cx),
                }
            }
            ActionKind::CopyText(txt) => match copy_text_to_clipboard(&txt) {
                Ok(()) => self.show_toast(ToastKind::Success, "已复制", cx),
                Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
            },
            ActionKind::CopyFileContent(p) => {
                let path = std::path::Path::new(&p);
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .unwrap_or_default();
                if matches!(
                    ext.as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
                ) {
                    match image::open(path).map(|i| i.to_rgba8()) {
                        Ok(img) => match copy_image_to_clipboard(&img) {
                            Ok(()) => self.show_toast(ToastKind::Success, "已复制图片内容", cx),
                            Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
                        },
                        Err(err) => {
                            self.show_toast(ToastKind::Error, format!("读取图片失败：{err}"), cx)
                        }
                    }
                } else {
                    match std::fs::metadata(path) {
                        Ok(m) if m.len() <= 2 * 1024 * 1024 => {
                            match std::fs::read_to_string(path) {
                                Ok(txt) => match copy_text_to_clipboard(&txt) {
                                    Ok(()) => {
                                        self.show_toast(ToastKind::Success, "已复制文本内容", cx)
                                    }
                                    Err(err) => {
                                        self.show_toast(ToastKind::Error, format!("{err}"), cx)
                                    }
                                },
                                Err(_) => {
                                    self.show_toast(ToastKind::Info, "该文件不是纯 UTF-8 文本", cx)
                                }
                            }
                        }
                        Ok(_) => self.show_toast(ToastKind::Info, "文件超过 2 MB，请先打开", cx),
                        Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
                    }
                }
            }
            ActionKind::OpenDetached(tool) => {
                window_manager::open_detached_tool(tool, cx);
                self.hide_self(false, false, window, cx);
            }
            ActionKind::TogglePin(pk) => {
                let st = cx.global::<AppState>().clone();
                let mut cfg = st.config();
                let msg = if let Some(pos) = cfg.pinned_home_items.iter().position(|x| x == &pk) {
                    cfg.pinned_home_items.remove(pos);
                    "已取消固定到首页"
                } else {
                    if cfg.pinned_home_items.len() >= 12 {
                        cfg.pinned_home_items.pop();
                    }
                    cfg.pinned_home_items.push(pk);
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
