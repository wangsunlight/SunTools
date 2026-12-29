use super::*;
use crate::icons::icon_accent;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::separator::Separator;
use suntools_plugin::builtin::{self, ToolRoute};

#[derive(Clone, Copy)]
enum ToolSlot {
    Json,
    Crypto,
    Timestamp,
    Cron,
    Ip,
    Curl,
    Qr,
    Password,
    PluginDetail,
}

fn record_route_use(route: ToolRoute, cx: &App) {
    if let Some(spec) = builtin::by_route(route) {
        cx.global::<AppState>()
            .engine
            .record_use(&spec.feature_id());
    }
}

impl LauncherView {
    pub(super) fn resolve_cached_tool(
        &mut self,
        tool: &ActiveTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyView {
        match tool.clone() {
            ActiveTool::Json { initial } => {
                if let Some(existing) = &self.tool_cache.json {
                    existing.update(cx, |j, cx| {
                        if let Some(txt) = initial {
                            j.load_text(txt, window, cx);
                        } else {
                            j.focus_editor(window, cx);
                        }
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| views::json::JsonView::new(initial, true, window, cx));
                    self.tool_cache.json = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Crypto {
                initial_tab,
                initial,
                initial_enc,
            } => self
                .tool_cache
                .crypto
                .activate(initial_tab, initial, initial_enc, true, window, cx)
                .into(),
            ActiveTool::Timestamp { initial } => {
                if let Some(existing) = &self.tool_cache.timestamp {
                    existing.update(cx, |t, cx| {
                        if let Some(val) = initial {
                            t.set_value(&val, window, cx);
                        }
                        t.focus_input(window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity = cx
                        .new(|cx| views::timestamp::TimestampView::new(initial, true, window, cx));
                    self.tool_cache.timestamp = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Cron { initial } => {
                if let Some(existing) = &self.tool_cache.cron {
                    existing.update(cx, |c, cx| {
                        if let Some(val) = initial {
                            c.set_expression(&val, window, cx);
                        } else {
                            c.focus_input(window, cx);
                        }
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| views::cron::CronView::new(initial, true, window, cx));
                    self.tool_cache.cron = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Ip { initial } => {
                if initial.is_none()
                    && let Some(page) = &self.tool_cache.ip
                {
                    page.update(cx, |v, cx| v.focus_input(window, cx));
                    return page.clone().into();
                }
                let page = cx.new(|cx| views::ip::IpView::new(initial, true, window, cx));
                self.tool_cache.ip = Some(page.clone());
                page.into()
            }
            ActiveTool::Qr { initial, scan } => {
                if let Some(existing) = &self.tool_cache.qr {
                    existing.update(cx, |v, cx| {
                        if let Some(text) = initial {
                            v.set_text(text, window, cx);
                        }
                        v.select_scan(scan, window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity =
                        cx.new(|cx| views::qr::QrView::open(initial, scan, true, window, cx));
                    self.tool_cache.qr = Some(entity.clone());
                    entity.into()
                }
            }
            // Embedded cURL sessions, generated passwords, and one-shot external plugin views live only while open.
            ActiveTool::Curl { .. } | ActiveTool::Password | ActiveTool::PluginDetail { .. } => {
                views::build_tool_view(tool, true, window, cx)
            }
            ActiveTool::Settings => {
                if let Some(existing) = &self.active_settings_view {
                    let fh = existing.read(cx).focus_handle(cx);
                    window.focus(&fh, cx);
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| views::settings::SettingsView::new(true, window, cx));
                    self.active_settings_view = Some(entity.clone());
                    entity.into()
                }
            }
        }
    }

    pub(super) fn focus_active_tool(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tool, active)) = &self.active_tool else {
            return;
        };
        match tool {
            ActiveTool::Json { .. } => {
                if let Some(e) = &self.tool_cache.json {
                    e.update(cx, |j, cx| j.focus_editor(window, cx));
                }
            }
            ActiveTool::Crypto { initial_tab, .. } => {
                if let Some(e) = self.tool_cache.crypto.get(*initial_tab) {
                    e.update(cx, |c, cx| c.focus_input(window, cx));
                }
            }
            ActiveTool::Timestamp { .. } => {
                if let Some(e) = &self.tool_cache.timestamp {
                    e.update(cx, |t, cx| t.focus_input(window, cx));
                }
            }
            ActiveTool::Cron { .. } => {
                if let Some(e) = &self.tool_cache.cron {
                    e.update(cx, |c, cx| c.focus_input(window, cx));
                }
            }
            ActiveTool::Qr { .. } => {
                if let Some(e) = &self.tool_cache.qr {
                    e.update(cx, |v, cx| v.focus_input(window, cx));
                }
            }
            ActiveTool::Ip { .. } => {
                if let Some(e) = &self.tool_cache.ip {
                    e.update(cx, |v, cx| v.focus_input(window, cx));
                }
            }
            ActiveTool::Curl { .. } => {
                if let Ok(page) = active.clone().downcast::<views::curl::CurlView>() {
                    page.update(cx, |v, cx| v.focus_input(window, cx));
                }
            }
            ActiveTool::Password => {
                if let Ok(page) = active.clone().downcast::<views::password::PasswordView>() {
                    window.focus(&page.read(cx).focus_handle(cx), cx);
                }
            }
            ActiveTool::Settings => {
                if let Some(e) = &self.active_settings_view {
                    let fh = e.read(cx).focus_handle(cx);
                    window.focus(&fh, cx);
                }
            }
            ActiveTool::PluginDetail { .. } => {
                if let Ok(page) = active
                    .clone()
                    .downcast::<views::plugin_detail::PluginDetailView>()
                {
                    window.focus(&page.read(cx).focus_handle(cx), cx);
                }
            }
        }
    }

    pub(super) fn set_cached_timestamp_active(&self, active: bool, cx: &mut Context<Self>) {
        if let Some(ts) = &self.tool_cache.timestamp {
            ts.update(cx, |t, cx| t.set_active(active, cx));
        }
    }

    pub(super) fn open_tool(
        &mut self,
        tool: ActiveTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(tool, ActiveTool::Settings) {
            self.active_settings_view = None;
        }
        self.action_menu = None;
        self.pending_confirm = None;
        self.clear_clipboard_suggestion();
        let is_timestamp = matches!(tool, ActiveTool::Timestamp { .. });
        let view = self.resolve_cached_tool(&tool, window, cx);
        self.active_tool = Some((tool, view));
        self.set_cached_timestamp_active(is_timestamp, cx);
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    pub(super) fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tool = None;
        self.active_settings_view = None;
        self.set_cached_timestamp_active(false, cx);
        if self.is_home_mode() {
            self.refresh_clipboard(window, cx);
            self.clamp_home_focus(cx);
        } else {
            self.scroll_handle
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
        self.sync_window_size(window, true, cx);
        self.focus_search(window, cx);
        cx.notify();
    }

    fn clear_tool_slot_if_id(&mut self, slot: ToolSlot, id: EntityId) {
        match slot {
            ToolSlot::Json => {
                if self
                    .tool_cache
                    .json
                    .as_ref()
                    .is_some_and(|e| e.entity_id() == id)
                {
                    self.tool_cache.json = None;
                }
            }
            ToolSlot::Crypto => self.tool_cache.crypto.release(id),
            ToolSlot::Curl | ToolSlot::Password | ToolSlot::PluginDetail => {}
            ToolSlot::Ip => {
                if self
                    .tool_cache
                    .ip
                    .as_ref()
                    .is_some_and(|e| e.entity_id() == id)
                {
                    self.tool_cache.ip = None;
                }
            }
            ToolSlot::Timestamp => {
                if self
                    .tool_cache
                    .timestamp
                    .as_ref()
                    .is_some_and(|e| e.entity_id() == id)
                {
                    self.tool_cache.timestamp = None;
                }
            }
            ToolSlot::Cron => {
                if self
                    .tool_cache
                    .cron
                    .as_ref()
                    .is_some_and(|e| e.entity_id() == id)
                {
                    self.tool_cache.cron = None;
                }
            }
            ToolSlot::Qr => {
                if self
                    .tool_cache
                    .qr
                    .as_ref()
                    .is_some_and(|e| e.entity_id() == id)
                {
                    self.tool_cache.qr = None;
                }
            }
        }
    }

    fn spawn_detach(
        &mut self,
        title: &str,
        source: (ToolSlot, EntityId),
        hide_if_not_active: bool,
        build: views::ToolBuilder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (slot, id) = source;
        self.detaching = true;
        let task = window_manager::open_detached_with(title, build, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |t, window, cx| {
                t.detaching = false;
                if let Err(err) = result {
                    tracing::warn!("could not detach tool: {err:#}");
                    t.show_toast(ToastKind::Error, "无法打开独立窗口，内容已保留", cx);
                    return;
                }
                // Always release the specific source cache slot so state (e.g. Crypto keys)
                // never lingers in both the detached window and tool_cache, even if the user
                // switched tools or pressed Esc while the window was opening.
                t.clear_tool_slot_if_id(slot, id);
                let still_showing_source = t
                    .active_tool
                    .as_ref()
                    .is_some_and(|(_, active)| active.entity_id() == id);
                if still_showing_source || (hide_if_not_active && t.active_tool.is_none()) {
                    t.hide_self(false, false, window, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn detach_active_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detaching {
            return;
        }
        let Some((tool, active)) = &self.active_tool else {
            return;
        };
        let title = tool.title().to_owned();
        let id = active.entity_id();
        let extracted = match tool {
            ActiveTool::Json { .. } => self
                .tool_cache
                .json
                .as_ref()
                .map(|e| (ToolSlot::Json, e.read(cx).detach(cx))),
            ActiveTool::Crypto { initial_tab, .. } => self
                .tool_cache
                .crypto
                .get(*initial_tab)
                .map(|e| (ToolSlot::Crypto, e.read(cx).detach(cx))),
            ActiveTool::Timestamp { .. } => self
                .tool_cache
                .timestamp
                .as_ref()
                .map(|e| (ToolSlot::Timestamp, e.read(cx).detach(cx))),
            ActiveTool::Cron { .. } => self
                .tool_cache
                .cron
                .as_ref()
                .map(|e| (ToolSlot::Cron, e.read(cx).detach(cx))),
            ActiveTool::Qr { .. } => self
                .tool_cache
                .qr
                .as_ref()
                .map(|e| (ToolSlot::Qr, e.read(cx).detach(cx))),
            ActiveTool::Ip { .. } => self
                .tool_cache
                .ip
                .as_ref()
                .map(|e| (ToolSlot::Ip, e.read(cx).detach(cx))),
            ActiveTool::Curl { .. } => active
                .clone()
                .downcast::<views::curl::CurlView>()
                .ok()
                .map(|page| (ToolSlot::Curl, page.read(cx).detach(cx))),
            ActiveTool::Password => active
                .clone()
                .downcast::<views::password::PasswordView>()
                .ok()
                .map(|page| (ToolSlot::Password, page.read(cx).detach(cx))),
            ActiveTool::PluginDetail { .. } => active
                .clone()
                .downcast::<views::plugin_detail::PluginDetailView>()
                .ok()
                .map(|page| (ToolSlot::PluginDetail, page.read(cx).detach())),
            ActiveTool::Settings => None,
        };
        if let Some((slot, build)) = extracted {
            self.spawn_detach(&title, (slot, id), false, build, window, cx);
        }
    }

    /// Action-menu "在独立窗口中打开": reuses & releases any matching cached tool view so
    /// unsaved work carries over instead of opening a blank duplicate alongside the cache.
    pub(super) fn open_or_detach_tool(
        &mut self,
        tool: ActiveTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.detaching {
            return;
        }
        let title = tool.title().to_owned();
        let cached = match &tool {
            ActiveTool::Json { initial: None } => self
                .tool_cache
                .json
                .as_ref()
                .map(|e| (ToolSlot::Json, e.entity_id(), e.read(cx).detach(cx))),
            ActiveTool::Crypto {
                initial_tab,
                initial: None,
                initial_enc: None,
            } => self
                .tool_cache
                .crypto
                .get(*initial_tab)
                .map(|e| (ToolSlot::Crypto, e.entity_id(), e.read(cx).detach(cx))),
            ActiveTool::Timestamp { initial: None } => self
                .tool_cache
                .timestamp
                .as_ref()
                .map(|e| (ToolSlot::Timestamp, e.entity_id(), e.read(cx).detach(cx))),
            ActiveTool::Cron { initial: None } => self
                .tool_cache
                .cron
                .as_ref()
                .map(|e| (ToolSlot::Cron, e.entity_id(), e.read(cx).detach(cx))),
            ActiveTool::Ip { initial: None } => self
                .tool_cache
                .ip
                .as_ref()
                .map(|e| (ToolSlot::Ip, e.entity_id(), e.read(cx).detach(cx))),
            ActiveTool::Qr {
                initial: None,
                scan: false,
            } => self
                .tool_cache
                .qr
                .as_ref()
                .map(|e| (ToolSlot::Qr, e.entity_id(), e.read(cx).detach(cx))),
            _ => None,
        };
        if let Some((slot, id, build)) = cached {
            self.spawn_detach(&title, (slot, id), true, build, window, cx);
        } else {
            window_manager::open_detached_tool(tool, cx);
            self.hide_self(false, false, window, cx);
        }
    }

    #[inline(never)]
    pub(super) fn render_workspace(
        tool: &ActiveTool,
        tool_view: AnyView,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_key = match tool {
            ActiveTool::Json { .. } => "json",
            ActiveTool::Crypto { initial_tab: 0, .. } => "encode",
            ActiveTool::Crypto { initial_tab: 1, .. } => "hash",
            ActiveTool::Crypto { initial_tab: 2, .. } => "cipher",
            ActiveTool::Crypto { .. } => "jwt",
            ActiveTool::Timestamp { .. } => "timestamp",
            ActiveTool::Cron { .. } => "cron",
            ActiveTool::Ip { .. } => "ip",
            ActiveTool::Curl { .. } => "curl",
            ActiveTool::Qr { .. } => "qr",
            ActiveTool::Password => "password",
            ActiveTool::Settings => "settings",
            ActiveTool::PluginDetail { .. } => "plugin",
        };
        let is_settings = matches!(tool, ActiveTool::Settings);
        let mod_key = if cfg!(target_os = "macos") {
            "⌘⇧P"
        } else {
            "Ctrl+Shift+P"
        };

        let nav_item = |id: &'static str,
                        key: &'static str,
                        label: &'static str,
                        icon: LucideIcon,
                        accent_name: &'static str,
                        badge: Option<String>| {
            let active = active_key == key;
            let (dark_fg, light_fg) = icon_accent(ItemKind::Tool, Some(accent_name));
            let active_tint = Hsla::from(rgb(if p.is_dark { dark_fg } else { light_fg }));
            Button::new(id)
                .ghost()
                .xsmall()
                .accessibility_label(label)
                .aria_selected(active)
                .w_full()
                .h(px(29.))
                .px(px(10.))
                .rounded(px(6.))
                .when(active, |el| el.bg(p.sidebar_active))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .gap(px(9.))
                                .child(
                                    Icon::new(icon).size(px(15.)).flex_shrink_0().text_color(
                                        if active { active_tint } else { p.text_muted },
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(TEXT_BASE))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if active { p.text } else { p.text_secondary })
                                        .child(label),
                                ),
                        )
                        .when_some(badge, |el, b| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .ml(px(4.))
                                    .font_family(font_mono())
                                    .text_size(px(10.))
                                    .text_color(p.text_placeholder)
                                    .child(b),
                            )
                        }),
                )
        };

        let section = |title: &'static str, top_mt: f32| {
            div()
                .px(px(10.))
                .mt(px(top_mt))
                .mb(px(4.))
                .text_size(px(TEXT_2XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child(title)
        };

        let shot_short = cx
            .global::<AppState>()
            .engine
            .with_config(|cfg| AppConfig::display_hotkey(&cfg.screenshot_hotkey))
            .replace(" + ", "+");

        div()
            .flex()
            .size_full()
            // Left sidebar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(SIDEBAR_WIDTH))
                    .flex_shrink_0()
                    .h_full()
                    .bg(p.sidebar)
                    .border_r_1()
                    .border_color(p.border_subtle)
                    // Clean draggable brand header (52px)
                    .child(
                        crate::ui::window_drag_region()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(52.))
                            .px(px(14.))
                            .child(render_app_logo_tile(20.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("SunTools"),
                            ),
                    )
                    // Quick return-to-search jump bar
                    .child(
                        div().px(px(10.)).pb(px(8.)).child(
                            Button::new("sb-search-jump")
                                .xsmall()
                                .accessibility_label("快速搜索")
                                .tooltip(format!("返回启动器搜索 ({mod_key})"))
                                .w_full()
                                .h(px(28.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .bg(p.field_bg)
                                .border_color(p.border)
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.close_tool(w, cx);
                                    this.search_input.update(cx, |s, cx| s.select_all(w, cx));
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    Icon::new(LucideIcon::Search)
                                                        .size(px(13.))
                                                        .text_color(p.text_muted),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(TEXT_XS))
                                                        .text_color(p.text_muted)
                                                        .child("快速搜索"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .font_family(font_mono())
                                                .text_size(px(10.))
                                                .text_color(p.text_placeholder)
                                                .child(mod_key),
                                        ),
                                ),
                        ),
                    )
                    // Grouped navigation
                    .child(
                        div()
                            .id("sb-nav-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(10.))
                            .gap(px(2.))
                            .child(section("常用", 4.0))
                            .child(
                                nav_item(
                                    "nav-json",
                                    "json",
                                    "JSON 格式化",
                                    LucideIcon::Braces,
                                    "braces",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "json" {
                                        record_route_use(ToolRoute::Json, cx);
                                        t.open_tool(ActiveTool::Json { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-shot",
                                    "shot",
                                    "屏幕截图",
                                    LucideIcon::Scissors,
                                    "scissors",
                                    Some(shot_short),
                                )
                                .on_click(cx.listener(move |_this, _, _w, cx| {
                                    record_route_use(ToolRoute::Screenshot, cx);
                                    cx.global::<AppState>().emit(AppEvent::StartScreenshot);
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-ts",
                                    "timestamp",
                                    "时间戳",
                                    LucideIcon::Clock,
                                    "clock",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "timestamp" {
                                        record_route_use(ToolRoute::Timestamp, cx);
                                        t.open_tool(ActiveTool::Timestamp { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-cron",
                                    "cron",
                                    "Cron 表达式",
                                    LucideIcon::CalendarClock,
                                    "calendar-clock",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "cron" {
                                        record_route_use(ToolRoute::Cron, cx);
                                        t.open_tool(ActiveTool::Cron { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(
                                nav_item("nav-qr", "qr", "二维码", LucideIcon::QrCode, "qr-code", None)
                                    .on_click(cx.listener(move |t, _, w, cx| {
                                        if active_key != "qr" {
                                            record_route_use(ToolRoute::Qr, cx);
                                            t.open_tool(ActiveTool::Qr { initial: None, scan: false }, w, cx);
                                        }
                                    })),
                            )
                            .child(
                                nav_item("nav-password", "password", "密码生成", LucideIcon::Dices, "dices", None)
                                    .on_click(cx.listener(move |t, _, w, cx| {
                                        if active_key != "password" {
                                            record_route_use(ToolRoute::Password, cx);
                                            t.open_tool(ActiveTool::Password, w, cx);
                                        }
                                    })),
                            )
                            .child(
                                nav_item("nav-ip", "ip", "IP 地址查询", LucideIcon::Globe, "globe", None)
                                    .on_click(cx.listener(move |t, _, w, cx| {
                                        if active_key != "ip" {
                                            record_route_use(ToolRoute::Ip, cx);
                                            t.open_tool(ActiveTool::Ip { initial: None }, w, cx);
                                        }
                                    })),
                            )
                            .child(
                                nav_item("nav-curl", "curl", "cURL 请求", LucideIcon::Send, "send", None)
                                    .on_click(cx.listener(move |t, _, w, cx| {
                                        if active_key != "curl" {
                                            record_route_use(ToolRoute::Curl, cx);
                                            t.open_tool(ActiveTool::Curl { initial: None }, w, cx);
                                        }
                                    })),
                            )
                            .child(section("加解密", 10.0))
                            .child(
                                nav_item(
                                    "nav-enc",
                                    "encode",
                                    "编解码",
                                    LucideIcon::KeyRound,
                                    "key-round",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "encode" {
                                        record_route_use(ToolRoute::Crypto, cx);
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 0,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-hash",
                                    "hash",
                                    "哈希校验",
                                    LucideIcon::Hash,
                                    "key-round",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "hash" {
                                        record_route_use(ToolRoute::Hash, cx);
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 1,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-cipher",
                                    "cipher",
                                    "对称加密",
                                    LucideIcon::Lock,
                                    "key-round",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "cipher" {
                                        record_route_use(ToolRoute::Cipher, cx);
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 2,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-jwt",
                                    "jwt",
                                    "JWT 解析",
                                    LucideIcon::Terminal,
                                    "key-round",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "jwt" {
                                        record_route_use(ToolRoute::Jwt, cx);
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 3,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(crate::ui::window_drag_region().flex_1()),
                    )
                    // Bottom pinned settings item
                    .child(
                        div()
                            .p(px(10.))
                            .border_t_1()
                            .border_color(p.border_subtle)
                            .child(
                                nav_item(
                                    "nav-set",
                                    "settings",
                                    "设置",
                                    LucideIcon::Settings,
                                    "settings",
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "settings" {
                                        t.open_tool(ActiveTool::Settings, w, cx);
                                    }
                                })),
                            ),
                    ),
            )
            // Right content stage
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(p.stage)
                    .overflow_hidden()
                    .child(tool_view)
                    // Top-right window controls aligned inside the single 52px header
                    .child(
                        div()
                            .absolute()
                            .top(px(13.))
                            .right(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .occlude()
                            .when(!is_settings, |el| {
                                el.child(
                                    Separator::vertical()
                                        .w(px(1.))
                                        .h(px(16.))
                                        .mr(px(4.))
                                        .color(p.border_subtle),
                                )
                                .child(
                                    apple_icon_btn("stage-detach", LucideIcon::ExternalLink)
                                        .tooltip(if cfg!(target_os = "macos") {
                                            "独立窗口打开  ⌘⇧O"
                                        } else {
                                            "独立窗口打开  Ctrl+Shift+O"
                                        })
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.detach_active_tool(w, cx);
                                        })),
                                )
                            })
                            .child(
                                apple_icon_btn("stage-hide", LucideIcon::X)
                                    .tooltip("隐藏窗口并保留草稿，按 Esc 返回启动器")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.hide_self(false, false, w, cx);
                                    })),
                            ),
                    ),
            )
    }
}
