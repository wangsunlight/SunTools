mod actions;
mod clipboard;
mod home;
mod search;
mod workspace;

pub(crate) use home::home_height;

use crate::icons::{
    kind_label, render_app_logo_tile, render_item_badge_sized, render_item_badge_with_path,
};
use crate::state::{
    ActiveTool, AppEvent, AppState, copy_text_to_clipboard, format_bytes, raw_window_handle_of,
    run_embedded_dialog, spawn_shell_action,
};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_ITEM, RADIUS_SHELL, SPACE_3,
    TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_XS, ToastKind, ToastState, apple_filled_btn, apple_icon_btn,
    apple_pill_chip, apple_primary_btn, floating_shadow, font_mono, font_sans,
    render_toast_overlay, status_badge, with_tip,
};
use crate::views;
use crate::views::onboarding::OnboardingDone;
use crate::window_manager::{self, TOOL_WIDTH};
use chrono::Local;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::time::Duration;
use suntools_core::AppConfig;
use suntools_platform::SystemAction;
use suntools_plugin::{ItemKind, SearchItem, SmartMatchKind, detect_smart_kind};
use suntools_tools::{
    calculator,
    crypto_tool::{EncodingKind, decode_jwt},
    timestamp,
};

const HOME_COLS: usize = 3;
const HEADER_HEIGHT: f32 = 56.;
const SHELL_BORDER: f32 = if cfg!(target_os = "macos") { 1. } else { 0. };
const SEARCH_SPLIT_HEIGHT: f32 = 408.0;
const ONBOARDING_HEIGHT: f32 = 516.0;
const SIDEBAR_WIDTH: f32 = 188.0;
const CLIPBOARD_MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipAction {
    OpenJson(String),
    OpenJwt(String),
    OpenTimestamp(String),
    OpenIp(String),
    OpenCurl(String),
    OpenUrlEncode(String),
    OpenUrl(String),
    Copy(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ClipboardSuggestion {
    title: String,
    badge: (&'static str, BadgeTone),
    preview: String,
    primary_label: &'static str,
    secondary_label: Option<&'static str>,
    icon_name: &'static str,
    source_fingerprint: [u8; 32],
    primary: ClipAction,
    secondary: Option<ClipAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadgeTone {
    Brand,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeFocus {
    Clipboard,
    Tile(usize),
}

impl HomeFocus {
    fn clamped(self, tiles: usize, has_clip: bool) -> Self {
        match self {
            Self::Clipboard if has_clip => Self::Clipboard,
            Self::Tile(i) if tiles > 0 => Self::Tile(i.min(tiles - 1)),
            _ if tiles == 0 && has_clip => Self::Clipboard,
            _ => Self::Tile(0),
        }
    }

    fn moved(self, key: &str, tiles: usize, has_clip: bool) -> Self {
        if tiles == 0 {
            return self;
        }
        let last_row = (tiles - 1) / HOME_COLS * HOME_COLS;
        match (key, self) {
            ("left", Self::Clipboard) => Self::Tile(tiles - 1),
            ("up", Self::Clipboard) => Self::Tile(last_row),
            ("right" | "down", Self::Clipboard) => Self::Tile(0),
            ("left", Self::Tile(i)) => Self::Tile((i + tiles - 1) % tiles),
            ("right", Self::Tile(i)) => Self::Tile((i + 1) % tiles),
            ("down", Self::Tile(i)) if i < last_row => Self::Tile((i + HOME_COLS).min(tiles - 1)),
            ("up", Self::Tile(i)) if i >= HOME_COLS => Self::Tile(i - HOME_COLS),
            ("up" | "down", _) if has_clip => Self::Clipboard,
            ("up", Self::Tile(i)) => Self::Tile((last_row + i).min(tiles - 1)),
            ("down", Self::Tile(i)) => Self::Tile(i % HOME_COLS),
            _ => self,
        }
    }
}

/// Returns `(pin_key, display_title)` for every enabled pinnable feature (built-in tools and
/// installed marketplace plugins) plus Settings, for Settings home-pin management.
pub(crate) fn pinnable_tool_items(cx: &App) -> Vec<(String, String)> {
    let mut items = cx.global::<AppState>().engine.pinnable_features();
    items.push(("tool:settings".into(), "设置".into()));
    items
}

/// Resolves a home pin key (`tool:*` / `app:*`) to its display title.
pub(crate) fn home_item_label(key: &str, cx: &App) -> Option<String> {
    resolve_home_tile(key, cx.global::<AppState>()).map(|tile| tile.title)
}

fn resolve_home_tile(key: &str, state: &AppState) -> Option<SearchItem> {
    if key == "tool:settings" {
        return Some(SearchItem {
            id: key.into(),
            plugin_id: "builtin.settings".into(),
            feature_code: "settings.open".into(),
            kind: ItemKind::Tool,
            title: "设置".into(),
            subtitle: Some("主题、热键与搜索".into()),
            icon: Some("settings".into()),
            icon_path: None,
            score: 0.,
            payload: serde_json::Value::Null,
        });
    }
    if key.starts_with("app:") {
        return state.apps.item_by_id(key);
    }
    state.engine.feature_item_by_id(key)
}

fn pin_key_for_item(item: &SearchItem) -> Option<String> {
    if (item.id == "tool:settings" && item.plugin_id.starts_with("builtin."))
        || item.plugin_id == "builtin.settings"
    {
        return Some("tool:settings".into());
    }
    if item.plugin_id == "builtin.apps" && item.kind == ItemKind::App {
        return Some(item.id.clone());
    }
    if !item.opens_tool_view() {
        return None;
    }
    if suntools_plugin::builtin::entry(&item.plugin_id, &item.feature_code).is_some()
        || (!item.plugin_id.starts_with("builtin.")
            && suntools_plugin::is_valid_plugin_id(&item.plugin_id)
            && suntools_plugin::is_valid_feature_code(&item.feature_code))
    {
        Some(suntools_plugin::pin_key(
            &item.plugin_id,
            &item.feature_code,
        ))
    } else {
        None
    }
}

#[derive(Clone)]
struct ActionOption {
    label: String,
    icon: LucideIcon,
    kind: ActionKind,
}

#[derive(Clone)]
enum ActionKind {
    Open,
    RunAsAdmin,
    RevealInFolder,
    CopyPath,
    OpenDetached(ActiveTool),
    TogglePin(String),
}

struct ActionMenuState {
    item: SearchItem,
    options: Vec<ActionOption>,
    selected: usize,
    anchor: Option<Point<Pixels>>,
}

/// Keeps embedded tool views alive across navigation so switching tools or pressing `Esc`
/// never discards unsaved user text, results, or scroll state.
#[derive(Default)]
struct ToolCache {
    json: Option<Entity<views::json::JsonView>>,
    crypto: views::crypto::CryptoTabs,
    timestamp: Option<Entity<views::timestamp::TimestampView>>,
    ip: Option<Entity<views::ip::IpView>>,
    qr: Option<Entity<views::qr::QrView>>,
}

struct PendingConfirmation {
    id: String,
    action: SystemAction,
    since: std::time::Instant,
}

const CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
const BLUR_GRACE: Duration = Duration::from_millis(180);

struct QrPreview {
    text: Arc<str>,
    result: Option<Result<views::qr::Preview, String>>,
    copy_on_ready: bool,
    _task: Task<()>,
}

struct HomeTilesCache {
    engine_version: u64,
    apps_version: u64,
    tiles: Arc<[Arc<SearchItem>]>,
}

pub struct LauncherView {
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    query: String,
    plugin_list_active: bool,
    results: suntools_core::engine::SearchResults,
    result_version: u64,
    selected: usize,
    active_tool: Option<(ActiveTool, AnyView)>,
    active_settings_view: Option<Entity<views::settings::SettingsView>>,
    onboarding: Option<Entity<views::OnboardingView>>,
    action_menu: Option<ActionMenuState>,
    qr_cache: Option<QrPreview>,
    tool_cache: ToolCache,
    was_tool_mode: bool,
    last_window_size: Option<(f32, f32)>,
    reposition_task: Option<Task<()>>,
    last_pointer_pos: Option<Point<Pixels>>,
    suppress_query_change: bool,
    clipboard_suggestion: Option<ClipboardSuggestion>,
    show_link_details: bool,
    dismissed_clipboard: Option<[u8; 32]>,
    home_focus: HomeFocus,
    home_tiles_cache: Option<HomeTilesCache>,
    clipboard_gen: u64,
    clipboard_task: Option<Task<()>>,
    pending_confirm: Option<PendingConfirmation>,
    enter_down: bool,
    #[cfg(test)]
    executed_actions: Vec<SystemAction>,
    #[cfg(test)]
    copied_qr: Option<Arc<image::RgbaImage>>,
    toast: ToastState,
    saving_qr: bool,
    detaching: bool,
    launching: bool,
    launch_gen: u64,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、工具，或输入算式…"));
        let focus_handle = cx.focus_handle();

        let sub_input = cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if !this.suppress_query_change {
                        let query = state.read(cx).value().to_string();
                        if query != this.query {
                            this.on_query_change(query, window, cx);
                        }
                    }
                }
                InputEvent::PressEnter { .. } if !state.read(cx).is_composing() => {
                    // Input bindings can dispatch PressEnter before raw key-down listeners.
                    if !std::mem::replace(&mut this.enter_down, true) {
                        if this.pending_confirm.is_some() {
                            this.confirm_selected(window, cx);
                        } else {
                            this.execute_selected(window, cx);
                        }
                    }
                }
                _ => {}
            },
        );

        let sub_active = cx.observe_window_activation(window, |this, window, cx| {
            let (visible, shown_at) = {
                let reg = cx.global::<AppState>().windows.lock();
                (reg.launcher_visible, reg.last_shown_at)
            };
            if window.is_window_active() {
                if visible && this.onboarding.is_some() {
                    this.focus_search(window, cx);
                    cx.notify();
                } else if visible && this.active_tool.is_none() {
                    let just_shown =
                        shown_at.is_some_and(|t| t.elapsed() < Duration::from_millis(320));
                    if !just_shown {
                        if this.is_home_mode() {
                            this.replace_results(Default::default());
                            this.selected = 0;
                            this.home_focus = HomeFocus::Tile(0);
                            this.refresh_clipboard(window, cx);
                        }
                        this.sync_window_size(window, false, cx);
                    }
                    this.focus_search(window, cx);
                    cx.notify();
                }
            } else {
                this.pending_confirm = None;
                this.enter_down = false;
                cx.notify();
                if visible && this.should_hide_on_blur(cx) {
                    this.hide_after_blur(shown_at, window, cx);
                }
            }
        });

        let sub_appearance = cx.observe_window_appearance(window, |_, window, cx| {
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
        });

        cx.on_release(|view, cx| {
            if let Some(prev) = view.qr_cache.take()
                && let Some(Ok(code)) = prev.result
            {
                cx.drop_image(code.image, None);
            }
        })
        .detach();

        let show_onboarding = !cx
            .global::<AppState>()
            .engine
            .with_config(|cfg| cfg.onboarding_done);
        let mut subscriptions = vec![sub_input, sub_active, sub_appearance];
        let onboarding = if show_onboarding {
            let ob = cx.new(views::OnboardingView::new);
            let sub_ob = cx.subscribe_in(&ob, window, |this, _, _: &OnboardingDone, w, cx| {
                this.onboarding = None;
                this.refresh_clipboard(w, cx);
                this.sync_window_size(w, true, cx);
                this.search_input.update(cx, |s, cx| s.focus(w, cx));
                cx.notify();
            });
            subscriptions.push(sub_ob);
            Some(ob)
        } else {
            None
        };

        let mut view = Self {
            search_input,
            focus_handle,
            scroll_handle: UniformListScrollHandle::new(),
            query: String::new(),
            plugin_list_active: false,
            results: Default::default(),
            result_version: 0,
            selected: 0,
            active_tool: None,
            active_settings_view: None,
            onboarding,
            action_menu: None,
            qr_cache: None,
            tool_cache: ToolCache::default(),
            was_tool_mode: false,
            last_window_size: None,
            reposition_task: None,
            last_pointer_pos: None,
            suppress_query_change: false,
            clipboard_suggestion: None,
            show_link_details: false,
            dismissed_clipboard: None,
            home_focus: HomeFocus::Tile(0),
            home_tiles_cache: None,
            clipboard_gen: 0,
            clipboard_task: None,
            pending_confirm: None,
            enter_down: false,
            #[cfg(test)]
            executed_actions: Vec::new(),
            #[cfg(test)]
            copied_qr: None,
            toast: ToastState::default(),
            saving_qr: false,
            detaching: false,
            launching: false,
            launch_gen: 0,
            _subscriptions: subscriptions,
        };

        view.sync_window_size(window, false, cx);
        view.focus_search(window, cx);
        view
    }

    pub(crate) fn show_toast(
        &mut self,
        kind: ToastKind,
        msg: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    pub(super) fn is_home_mode(&self) -> bool {
        self.query.trim().is_empty() && !self.plugin_list_active
    }

    pub(super) fn clear_qr_cache(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(prev) = self.qr_cache.take()
            && let Some(Ok(code)) = prev.result
        {
            cx.drop_image(code.image, window);
        }
    }

    fn reset_search_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.action_menu = None;
        self.enter_down = false;
        self.pending_confirm = None;
        self.launching = false;
        self.launch_gen = self.launch_gen.wrapping_add(1);
        self.selected = 0;
        self.home_focus = HomeFocus::Tile(0);
        self.last_pointer_pos = None;
        self.plugin_list_active = false;
        self.toast.clear();
        self.replace_results(Default::default());
        self.clear_qr_cache(Some(window), cx);
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        if !self.query.is_empty() || !self.search_input.read(cx).value().is_empty() {
            self.query.clear();
            self.suppress_query_change = true;
            self.search_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.suppress_query_change = false;
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ob) = &self.onboarding {
            let fh = ob.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        } else if self.active_tool.is_some() {
            self.focus_active_tool(window, cx);
        } else {
            self.search_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// Hiding the workspace only clears launcher state. Drafts stay in the
    /// in-memory views until explicitly cleared, detached or the app exits.
    pub fn prepare_for_hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reposition_task = None;
        self.clear_clipboard_suggestion();
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        self.dismissed_clipboard = None;
        self.set_cached_timestamp_active(false, cx);
        cx.notify();
    }

    /// Prepares the launcher before showing. When `preserve_tool` is true (e.g. bringing an
    /// already-visible obscured workspace back to front via the global hotkey) and an embedded
    /// tool or Settings view is active, keeps it intact and restores its focus instead of
    /// kicking the user back to Home.
    pub fn prepare_for_show(
        &mut self,
        preserve_tool: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.onboarding.is_some() {
            self.sync_window_size(window, false, cx);
            self.focus_search(window, cx);
            cx.notify();
            return;
        }
        if preserve_tool && self.active_tool.is_some() {
            let ts_active = matches!(self.active_tool, Some((ActiveTool::Timestamp { .. }, _)));
            self.set_cached_timestamp_active(ts_active, cx);
            self.sync_window_size(window, false, cx);
            self.focus_active_tool(window, cx);
            cx.notify();
            return;
        }
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        self.set_cached_timestamp_active(false, cx);
        self.refresh_clipboard(window, cx);
        self.sync_window_size(window, false, cx);
        cx.notify();
    }

    fn hide_self(
        &mut self,
        restore_prev_focus: bool,
        by_blur: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_for_hide(window, cx);
        window_manager::hide_launcher_current(window, restore_prev_focus, by_blur, cx);
    }

    fn should_hide_on_blur(&self, cx: &App) -> bool {
        // A picker, capture overlay, shell launch or new detached window temporarily takes focus.
        let transferring_focus = self.detaching
            || self.saving_qr
            || self.launching
            || self.tool_cache.crypto.is_picking_file(cx)
            || self
                .tool_cache
                .qr
                .as_ref()
                .is_some_and(|v| v.read(cx).has_external_dialog())
            || self
                .active_settings_view
                .as_ref()
                .is_some_and(|v| v.read(cx).is_picking_folder());
        self.onboarding.is_none()
            && !transferring_focus
            && cx
                .global::<AppState>()
                .engine
                .with_config(|cfg| cfg.hide_on_blur)
    }

    fn hide_after_blur(
        &mut self,
        shown_at: Option<std::time::Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The OS may briefly deactivate a window while showing it. If focus
        // stays outside, hide only the same presentation of the launcher.
        let Some(delay) = shown_at.and_then(|t| BLUR_GRACE.checked_sub(t.elapsed())) else {
            self.hide_self(false, true, window, cx);
            return;
        };
        let timer = cx.background_executor().timer(delay);
        cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, w, cx| {
                let still_visible = {
                    let reg = cx.global::<AppState>().windows.lock();
                    reg.launcher_visible && reg.last_shown_at == shown_at
                };
                if still_visible && !w.is_window_active() && this.should_hide_on_blur(cx) {
                    this.hide_self(false, true, w, cx);
                }
            });
        })
        .detach();
    }

    fn pointer_actually_moved(&mut self, pos: Point<Pixels>) -> bool {
        let moved = match self.last_pointer_pos {
            Some(prev) => {
                (f32::from(pos.x) - f32::from(prev.x)).hypot(f32::from(pos.y) - f32::from(prev.y))
                    >= 2.0
            }
            None => false,
        };
        if moved || self.last_pointer_pos.is_none() {
            self.last_pointer_pos = Some(pos);
        }
        moved
    }

    pub(crate) fn sync_window_size(
        &mut self,
        window: &mut Window,
        allow_reposition: bool,
        cx: &mut Context<Self>,
    ) {
        let (lw, tool_height) = cx
            .global::<AppState>()
            .engine
            .with_config(|cfg| (cfg.default_window_width, cfg.default_tool_height));
        let is_tool = self.active_tool.is_some();
        let mode_changed = is_tool != self.was_tool_mode;
        self.was_tool_mode = is_tool;

        let (w, h) = if self.onboarding.is_some() {
            (lw.max(660.0), ONBOARDING_HEIGHT)
        } else if is_tool {
            (TOOL_WIDTH, tool_height)
        } else if self.is_home_mode() {
            let tile_count = self.cached_home_tile_count(cx);
            (
                lw,
                home_height(tile_count, self.clipboard_suggestion.is_some()),
            )
        } else if self.results.is_empty() {
            (lw, 168.0)
        } else {
            (lw, SEARCH_SPLIT_HEIGHT)
        };
        let target = (w.round(), h.round());
        let resized = self.last_window_size != Some(target);
        if resized {
            self.last_window_size = Some(target);
            window.resize(size(px(w), px(h)));
        }
        if allow_reposition
            && (resized || mode_changed)
            && cx.global::<AppState>().windows.lock().launcher_visible
        {
            let center = mode_changed;
            let st = cx.global::<AppState>().clone();
            let handle = window.window_handle();
            self.reposition_task = Some(cx.spawn(async move |_, cx| {
                for step in 0..2 {
                    if step == 1 {
                        smol::Timer::after(Duration::from_millis(24)).await;
                    }
                    if !st.windows.lock().launcher_visible {
                        return;
                    }
                    let raw = cx
                        .update_window(handle, |_, w, _| raw_window_handle_of(w))
                        .ok()
                        .flatten();
                    if let Some(raw) = raw {
                        suntools_platform::position_window_in_work_area(raw, center);
                    }
                }
            }));
        }
    }

    fn is_composing(&self, cx: &App) -> bool {
        match self.active_tool.as_ref().map(|(tool, _)| tool) {
            None => self.search_input.read(cx).is_composing(),
            Some(ActiveTool::Json { .. }) => self
                .tool_cache
                .json
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Timestamp { .. }) => self
                .tool_cache
                .timestamp
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Crypto { initial_tab, .. }) => self
                .tool_cache
                .crypto
                .get(*initial_tab)
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Qr { .. }) => self
                .tool_cache
                .qr
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Ip { .. }) => self
                .tool_cache
                .ip
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Curl { .. }) => self
                .active_tool
                .as_ref()
                .and_then(|(_, view)| view.clone().downcast::<views::curl::CurlView>().ok())
                .is_some_and(|page| page.read(cx).is_composing(cx)),
            Some(ActiveTool::Password) => self
                .active_tool
                .as_ref()
                .and_then(|(_, view)| {
                    view.clone()
                        .downcast::<views::password::PasswordView>()
                        .ok()
                })
                .is_some_and(|page| page.read(cx).is_composing(cx)),
            Some(ActiveTool::Settings | ActiveTool::PluginDetail { .. }) => false,
        }
    }

    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            // Keep onboarding active instead of hiding the launcher under the user.
            return;
        }
        if self.search_input.read(cx).is_composing() {
            return;
        }
        if self.action_menu.is_some() {
            self.action_menu = None;
            cx.notify();
            return;
        }
        if self.pending_confirm.is_some() {
            self.pending_confirm = None;
            cx.notify();
            return;
        }
        if self.active_tool.is_some() {
            self.close_tool(window, cx);
            return;
        }
        if !self.query.trim().is_empty() || self.plugin_list_active {
            self.clear_query(window, cx);
            return;
        }
        self.hide_self(true, false, window, cx);
    }

    pub(super) fn clamp_home_focus(&mut self, cx: &App) {
        let tiles = self.cached_home_tile_count(cx);
        self.home_focus = self
            .home_focus
            .clamped(tiles, self.clipboard_suggestion.is_some());
    }

    fn tab_opens_selected_tool(&self) -> bool {
        // Tab can open the empty IP tool, but navigating must not submit an address.
        self.results.get(self.selected).is_some_and(|item| {
            item.opens_tool_view()
                && !(item.plugin_id == "builtin.ip" && item.kind == ItemKind::SmartTool)
        })
    }

    fn move_home_focus_tab(&mut self, reverse: bool, cx: &mut Context<Self>) {
        let tiles = self.cached_home_tile_count(cx);
        let count = tiles + usize::from(self.clipboard_suggestion.is_some());
        if count == 0 {
            return;
        }
        let pos = match self.home_focus {
            HomeFocus::Tile(i) => i.min(count - 1),
            HomeFocus::Clipboard => tiles,
        };
        let next = if reverse {
            (pos + count - 1) % count
        } else {
            (pos + 1) % count
        };
        self.home_focus = if next == tiles {
            HomeFocus::Clipboard
        } else {
            HomeFocus::Tile(next)
        };
        cx.notify();
    }

    fn move_selection(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.active_tool.is_some() || self.onboarding.is_some() {
            return;
        }
        if let Some(ref mut menu) = self.action_menu {
            let len = menu.options.len() as isize;
            if len > 0 {
                let delta = match key {
                    "up" => -1,
                    "down" => 1,
                    _ => return,
                };
                menu.selected = (menu.selected as isize + delta).rem_euclid(len) as usize;
                cx.notify();
            }
            return;
        }
        if self.is_home_mode() {
            let tiles = self.cached_home_tile_count(cx);
            let has_clip = self.clipboard_suggestion.is_some();
            let current = self.home_focus.clamped(tiles, has_clip);
            self.home_focus = current.moved(key, tiles, has_clip);
            cx.notify();
            return;
        }

        let height: f32 = self
            .scroll_handle
            .0
            .borrow()
            .base_handle
            .bounds()
            .size
            .height
            .into();
        let Some(next) = crate::ui::result_index(
            self.selected,
            self.results.len(),
            key,
            (height / 47.) as usize,
        ) else {
            return;
        };
        self.pending_confirm = None;
        self.selected = next;
        self.scroll_handle
            .scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let is_home = self.is_home_mode();
        let primary_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };

        let content: AnyElement = if let Some(ob) = &self.onboarding {
            ob.clone().into_any_element()
        } else if let Some((tool, tool_view)) = &self.active_tool {
            Self::render_workspace(tool, tool_view.clone(), &p, cx).into_any_element()
        } else {
            let state = cx.global::<AppState>();
            let update_label = state
                .engine
                .with_config(|cfg| state.updater.visible_badge(cfg.skipped_version.as_deref()));
            let update_hover = p.brand_soft;
            div()
                .flex()
                .flex_col()
                .size_full()
                    // Crisp 56px search header
                    .child(
                    crate::ui::window_drag_region()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(HEADER_HEIGHT))
                        .flex_shrink_0()
                        .px(px(16.))
                            .border_b_1()
                            .border_color(p.border_subtle)
                            .child(
                                Icon::new(LucideIcon::Search)
                                    .size(px(18.))
                                    .text_color(p.text_muted)
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .ml(px(-4.))
                                    .text_size(px(15.5))
                                    .id("launcher-query")
                                    .occlude()
                                    .child(
                                        Input::new(&self.search_input)
                                            .appearance(false)
                                            .cleanable(true),
                                    )
                                    .test_support(),
                            )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .occlude()
                                .when_some(update_label, |el, label| {
                                    el.child(
                                        with_tip(
                                            div()
                                                .id("quick-update")
                                                .relative()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(28.))
                                                .rounded(px(6.))
                                                .hover(move |s| s.bg(update_hover))
                                                .cursor_pointer()
                                                .flex_shrink_0()
                                                .child(
                                                    Icon::new(LucideIcon::Download)
                                                        .size(px(15.))
                                                        .text_color(p.brand_text),
                                                )
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .top(px(4.))
                                                        .right(px(4.))
                                                        .size(px(6.))
                                                        .rounded_full()
                                                        .bg(p.brand),
                                                ),
                                            format!("{label} · 点击查看更新"),
                                        )
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.open_tool(ActiveTool::Settings, w, cx);
                                            if let Some(settings) = &this.active_settings_view {
                                                settings.update(cx, |v, cx| {
                                                    v.reveal_update_section(cx)
                                                });
                                            }
                                        }))
                                        .test_support(),
                                    )
                                })
                                .child(
                                    with_tip(
                                        apple_icon_btn("quick-settings", LucideIcon::Settings, &p),
                                        format!("设置 ({primary_key}+,)"),
                                    )
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.open_tool(ActiveTool::Settings, w, cx);
                                    }))
                                    .test_support(),
                                ),
                        ),
                )
                .child(if is_home {
                    let tiles = self.cached_home_tiles(cx);
                    self.render_home_body(&tiles, &p, window, cx)
                } else {
                    self.render_search_body(&p, window, cx)
                })
                .into_any_element()
        };

        let toast_top = if self.active_tool.is_some() {
            60.0
        } else {
            66.0
        };
        let shell_radius = if cfg!(target_os = "macos") {
            RADIUS_SHELL
        } else {
            // Windows 11 DWMWCP_ROUND rounds the outer frame cleanly with native shadow.
            0.0
        };

        div()
            .id("suntools-launcher-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .font_family(font_sans())
            .rounded(px(shell_radius))
            .bg(p.shell_top)
            .border(px(SHELL_BORDER))
            .border_color(p.border_strong)
            .text_color(p.text)
            .overflow_hidden()
            // GPUI resolves text input bindings before raw key-down listeners.
            // Handle single-line navigation without stealing tabs from editors.
            .when(self.active_tool.is_none() && self.onboarding.is_none(), |el| {
                // Whitespace still displays the home grid. Don't let the input
                // consume horizontal navigation by moving through those spaces.
                el.when(is_home && self.action_menu.is_none(), |el| {
                    el.capture_action(cx.listener(
                        |t, _: &gpui_kit::base::input::MoveLeft, _, cx| {
                            if !t.is_composing(cx) {
                                t.move_selection("left", cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .capture_action(cx.listener(
                        |t, _: &gpui_kit::base::input::MoveRight, _, cx| {
                            if !t.is_composing(cx) {
                                t.move_selection("right", cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                })
                .capture_action(cx.listener(
                    |t, _: &gpui_kit::base::input::IndentInline, w, cx| {
                        if t.is_composing(cx) {
                            return;
                        }
                        if t.action_menu.is_some() {
                            t.move_selection("down", cx);
                        } else if t.is_home_mode() {
                            t.move_home_focus_tab(false, cx);
                        } else if t.tab_opens_selected_tool() {
                            t.execute_selected(w, cx);
                        } else {
                            return;
                        }
                        cx.stop_propagation();
                    },
                ))
                .capture_action(cx.listener(
                    |t, _: &gpui_kit::base::input::OutdentInline, _, cx| {
                        if t.is_composing(cx) {
                            return;
                        }
                        if t.action_menu.is_some() {
                            t.move_selection("up", cx);
                            cx.stop_propagation();
                        } else if t.is_home_mode() {
                            t.move_home_focus_tab(true, cx);
                            cx.stop_propagation();
                        }
                    },
                ))
                .capture_action(cx.listener(
                    |t, _: &gpui_kit::base::input::MovePageUp, _, cx| {
                        if !t.is_composing(cx) {
                            t.move_selection("pageup", cx);
                            cx.stop_propagation();
                        }
                    },
                ))
                .capture_action(cx.listener(
                    |t, _: &gpui_kit::base::input::MovePageDown, _, cx| {
                        if !t.is_composing(cx) {
                            t.move_selection("pagedown", cx);
                            cx.stop_propagation();
                        }
                    },
                ))
            })
            .capture_key_up(cx.listener(|this, ev: &KeyUpEvent, _, _| {
                if ev.keystroke.key == "enter" {
                    this.enter_down = false;
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                let mods = ev.keystroke.modifiers;
                let pure_secondary = mods.secondary(cx) && !mods.shift && !mods.alt;
                let shift_secondary = mods.secondary(cx) && mods.shift && !mods.alt;
                let pure_alt = mods.alt && !mods.control && !mods.platform && !mods.shift;

                // Recording and expanded lists handle Escape before the launcher.
                if let Some(settings) = &this.active_settings_view {
                    let settings = settings.read(cx);
                    if settings.is_recording() || (key == "escape" && settings.has_expanded_list()) {
                        return;
                    }
                }

                if this.is_composing(cx) {
                    return;
                }
                if this.onboarding.is_some() {
                    if key == "escape" {
                        cx.stop_propagation();
                    }
                    return;
                }
                if key == "escape" {
                    this.handle_escape(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if pure_secondary && key == "," {
                    if !matches!(this.active_tool, Some((ActiveTool::Settings, _))) {
                        this.open_tool(ActiveTool::Settings, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.active_tool.is_none() && pure_secondary && key.eq_ignore_ascii_case("k") {
                    if this.action_menu.is_some() {
                        this.action_menu = None;
                        cx.notify();
                    } else if this.is_home_mode() {
                        if let HomeFocus::Tile(idx) = this.home_focus
                            && let Some(tile) = this.cached_home_tile_at(idx, cx)
                        {
                            this.open_action_menu(tile, None, cx);
                        }
                    } else if let Some(item) = this.results.get(this.selected).cloned() {
                        this.open_action_menu(item, None, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.active_tool.is_some() {
                    // Use Ctrl/Cmd+Shift+P and Ctrl/Cmd+Shift+O so text editors inside
                    // JSON/Crypto keep Ctrl+D, Ctrl+K, and Ctrl+Shift+K unhijacked.
                    if shift_secondary && key.eq_ignore_ascii_case("p") {
                        this.close_tool(window, cx);
                        this.search_input
                            .update(cx, |s, cx| s.select_all(window, cx));
                        cx.stop_propagation();
                    } else if shift_secondary
                        && key.eq_ignore_ascii_case("o")
                        && !matches!(this.active_tool, Some((ActiveTool::Settings, _)))
                    {
                        this.detach_active_tool(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.action_menu.is_some() {
                    match key {
                        "tab" => this.move_selection(if mods.shift { "up" } else { "down" }, cx),
                        "up" | "down" => this.move_selection(key, cx),
                        "enter" if !ev.is_held => {
                            this.enter_down = true;
                            this.execute_selected(window, cx);
                        }
                        _ => {}
                    }
                    cx.stop_propagation();
                    return;
                }
                let is_home = this.is_home_mode();
                match key {
                    "up" | "down" | "pageup" | "pagedown" => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "left" | "right" if is_home => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "tab" => {
                        if is_home {
                            this.move_home_focus_tab(mods.shift, cx);
                            cx.stop_propagation();
                        } else if !mods.shift && this.tab_opens_selected_tool() {
                            this.execute_selected(window, cx);
                            cx.stop_propagation();
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" | "6" if pure_alt => {
                        if let Ok(n) = key.parse::<usize>() {
                            this.execute_index(n - 1, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(content)
            .when_some(self.action_menu.as_ref(), |el, menu| {
                let item_ref = menu.item.clone();
                let sel_idx = menu.selected;
                let opts = menu.options.clone();
                let menu_w = 236.0_f32;
                let win_size = window.viewport_size();
                // A single row of pins leaves just enough room for five actions.
                let full_height = 48. + opts.len() as f32 * 30.;
                let compact = full_height + 16. > f32::from(win_size.height);
                let (row_h, menu_h) = if compact {
                    (24., 12. + opts.len() as f32 * 24.)
                } else {
                    (30., full_height)
                };
                let anchored_pos = menu.anchor.map(|pos| {
                    let max_x = (f32::from(win_size.width) - menu_w - 8.0).max(8.0);
                    let max_y = (f32::from(win_size.height) - menu_h - 8.0).max(8.0);
                    // Keep a fractional click inside the panel when layout snaps to pixels.
                    (
                        f32::from(pos.x).floor().clamp(8.0, max_x),
                        f32::from(pos.y).floor().clamp(8.0, max_y),
                    )
                });
                el.child(
                    div()
                        .id("action-menu-layer")
                        .absolute()
                        // Mouse positions are window-relative, including the macOS border.
                        .inset(px(-SHELL_BORDER))
                        .child(
                            div()
                                .id("action-menu-panel")
                                .test_support()
                                .absolute()
                                .on_mouse_down_out(cx.listener(|t, ev: &MouseDownEvent, w, cx| {
                                    t.action_menu = None;
                                    t.focus_search(w, cx);
                                    cx.notify();
                                    // Let the next row or home tile handle this same right click.
                                    if ev.button != MouseButton::Right {
                                        cx.stop_propagation();
                                    }
                                }))
                                .on_mouse_down(MouseButton::Right, cx.listener(|t, _, w, cx| {
                                    t.action_menu = None;
                                    t.focus_search(w, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                                .when_some(anchored_pos, |el, (x, y)| el.left(px(x)).top(px(y)))
                                .when(anchored_pos.is_none(), |el| {
                                    el.right(px(16.)).bottom(px(8.))
                                })
                                .w(px(menu_w))
                                .flex()
                                .flex_col()
                                .p(px(5.))
                                .rounded(px(RADIUS_ITEM + 1.))
                                .bg(p.surface_raised)
                                .border_1()
                                .border_color(p.border_strong)
                                .shadow(floating_shadow(&p))
                                .occlude()
                                .when(!compact, |el| {
                                    el.child(
                                        div()
                                            .px(px(8.))
                                            .py(px(4.))
                                            .text_size(px(TEXT_2XS))
                                            .text_color(p.text_muted)
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(format!("操作 · {}", item_ref.title)),
                                    )
                                    .child(div().h(px(1.)).my(px(3.)).bg(p.border_subtle))
                                })
                                .children(opts.into_iter().enumerate().map(|(i, opt)| {
                                    let active = i == sel_idx;
                                    let hover_bg = p.surface_hover;
                                    let it_c = item_ref.clone();
                                    let kind_c = opt.kind.clone();
                                    div()
                                        .id(("act-opt", i))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .h(px(row_h))
                                        .px(px(8.))
                                        .rounded(px(6.))
                                        .bg(if active {
                                            p.row_selected_bg
                                        } else {
                                            Hsla::transparent_black()
                                        })
                                        .when(!active, |e| e.hover(move |s| s.bg(hover_bg)))
                                        .cursor_pointer()
                                        .on_mouse_move(cx.listener(
                                            move |t, ev: &MouseMoveEvent, _, cx| {
                                                if t.pointer_actually_moved(ev.position)
                                                    && let Some(ref mut m) = t.action_menu
                                                    && m.selected != i
                                                {
                                                    m.selected = i;
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .on_click(cx.listener(move |t, _, w, cx| {
                                            t.run_action_option(&it_c, kind_c.clone(), w, cx);
                                        }))
                                        .child(Icon::new(opt.icon).size(px(14.)).text_color(
                                            if active { p.brand_text } else { p.text_muted },
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(TEXT_BASE - 0.5))
                                                .text_color(p.text)
                                                .child(opt.label),
                                        )
                                        .test_support()
                                })),
                        ),
                )
            })
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, toast_top, &p))
            })
    }
}

impl Focusable for LauncherView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn compact_snippet(s: &str, max_chars: usize) -> String {
    let single: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() > max_chars {
        format!("{}…", single.chars().take(max_chars).collect::<String>())
    } else {
        single
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests;
