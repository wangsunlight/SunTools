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
    set_native_topmost,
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
    swatch_hex: Option<String>,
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

/// Primary built-in tool pin keys exposed for Settings home-pin management.
pub(crate) const PINNABLE_TOOL_KEYS: &[&str] = &[
    "tool:json",
    "tool:screenshot",
    "tool:timestamp",
    "tool:ip",
    "tool:crypto",
    "tool:qr",
    "tool:color",
    "tool:settings",
];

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
    if item.id == "tool:settings" || item.plugin_id == "builtin.settings" {
        return Some("tool:settings".into());
    }
    if item.kind == ItemKind::App {
        return Some(item.id.clone());
    }
    if !item.opens_tool_view() {
        return None;
    }
    suntools_plugin::builtin::entry(&item.plugin_id, &item.feature_code).map(|spec| spec.pin())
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

pub struct LauncherView {
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    query: String,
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
    last_pointer_pos: Option<Point<Pixels>>,
    suppress_query_change: bool,
    clipboard_suggestion: Option<ClipboardSuggestion>,
    show_link_details: bool,
    dismissed_clipboard: Option<[u8; 32]>,
    home_focus: HomeFocus,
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
                let reg = cx.global::<AppState>().windows.lock().unwrap();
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
                        if this.query.trim().is_empty() {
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

        let show_onboarding = !cx
            .global::<AppState>()
            .engine
            .with_config(|cfg| cfg.onboarding_done);
        let mut subscriptions = vec![sub_input, sub_active];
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
            scroll_handle: ScrollHandle::new(),
            query: String::new(),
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
            last_pointer_pos: None,
            suppress_query_change: false,
            clipboard_suggestion: None,
            show_link_details: false,
            dismissed_clipboard: None,
            home_focus: HomeFocus::Tile(0),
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
            _subscriptions: subscriptions,
        };

        view.sync_window_size(window, false, cx);
        view.focus_search(window, cx);
        view
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn reset_search_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.action_menu = None;
        self.enter_down = false;
        self.pending_confirm = None;
        self.selected = 0;
        self.home_focus = HomeFocus::Tile(0);
        self.last_pointer_pos = None;
        self.toast.clear();
        self.replace_results(Default::default());
        self.qr_cache = None;
        self.scroll_handle.scroll_to_item(0);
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
        self.clear_clipboard_suggestion();
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        self.dismissed_clipboard = None;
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
            self.sync_window_size(window, false, cx);
            self.focus_active_tool(window, cx);
            cx.notify();
            return;
        }
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        self.refresh_clipboard(window, cx);
        self.sync_window_size(window, false, cx);
        cx.notify();
    }

    fn hide_self(&mut self, restore_prev_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_for_hide(window, cx);
        window_manager::hide_launcher_current(window, restore_prev_focus, cx);
    }

    fn should_hide_on_blur(&self, cx: &App) -> bool {
        // A picker, capture overlay or new detached window temporarily takes focus.
        let transferring_focus = self.detaching
            || self.saving_qr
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
            self.hide_self(false, window, cx);
            return;
        };
        let timer = cx.background_executor().timer(delay);
        cx.spawn_in(window, async move |view, cx| {
            timer.await;
            let _ = view.update_in(cx, |this, w, cx| {
                let still_visible = {
                    let reg = cx.global::<AppState>().windows.lock().unwrap();
                    reg.launcher_visible && reg.last_shown_at == shown_at
                };
                if still_visible && !w.is_window_active() && this.should_hide_on_blur(cx) {
                    this.hide_self(false, w, cx);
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
        } else if self.query.trim().is_empty() {
            let tile_count = cx.global::<AppState>().home_tile_count();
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
            && cx
                .global::<AppState>()
                .windows
                .lock()
                .unwrap()
                .launcher_visible
        {
            let center = mode_changed;
            let st = cx.global::<AppState>().clone();
            let handle = window.window_handle();
            cx.spawn(async move |_, cx| {
                for step in 0..2 {
                    if step == 1 {
                        smol::Timer::after(Duration::from_millis(24)).await;
                    }
                    if !st.windows.lock().unwrap().launcher_visible {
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
            })
            .detach();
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
            Some(ActiveTool::Settings | ActiveTool::Password) => false,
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
        if !self.query.trim().is_empty() {
            self.clear_query(window, cx);
            return;
        }
        self.hide_self(true, window, cx);
    }

    pub(super) fn clamp_home_focus(&mut self, cx: &App) {
        let tiles = cx.global::<AppState>().home_tile_count();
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
        let tiles = cx.global::<AppState>().home_tile_count();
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
        if self.query.trim().is_empty() {
            let tiles = cx.global::<AppState>().home_tile_count();
            let has_clip = self.clipboard_suggestion.is_some();
            let current = self.home_focus.clamped(tiles, has_clip);
            self.home_focus = current.moved(key, tiles, has_clip);
            cx.notify();
            return;
        }

        let height: f32 = self.scroll_handle.bounds().size.height.into();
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
        self.scroll_handle.scroll_to_item(next);
        cx.notify();
    }
}

impl Render for LauncherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let is_home = self.query.trim().is_empty();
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
                            div().flex().items_center().gap(px(4.)).occlude().child(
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
                        self.render_home_body(cx.global::<AppState>().home_tiles(), &p, window, cx)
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
                        } else if t.query.trim().is_empty() {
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
                        } else if t.query.trim().is_empty() {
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
                    } else if this.query.trim().is_empty() {
                        if let HomeFocus::Tile(idx) = this.home_focus
                            && let Some(tile) = cx.global::<AppState>().home_tile_at(idx)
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
                let empty_query = this.query.trim().is_empty();
                match key {
                    "up" | "down" | "pageup" | "pagedown" => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "left" | "right" if empty_query => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "tab" => {
                        if empty_query {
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
mod interaction_tests {
    use crate::ui_tests::{app, render};

    #[test]
    fn reopening_does_not_reuse_the_previous_toast_id() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.show_toast(super::ToastKind::Info, "before", cx);
                let old = v.toast.active().unwrap().id;
                v.prepare_for_hide(w, cx);
                assert!(v.toast.active().is_none());
                v.prepare_for_show(false, w, cx);
                v.show_toast(super::ToastKind::Info, "after", cx);
                assert!(v.toast.active().unwrap().id > old);
            });
        });
    }

    #[test]
    fn scan_completion_updates_the_current_query_without_changing_generated_values() {
        use super::{AppState, ItemKind, SearchItem};
        use suntools_plugin::{PluginManifest, ToolProvider};
        struct ScannedApp(PluginManifest);
        impl ToolProvider for ScannedApp {
            fn manifest(&self) -> &PluginManifest {
                &self.0
            }
            fn query(&self, query: &suntools_plugin::SearchQuery<'_>) -> Vec<SearchItem> {
                let input = query.text;
                if input != "NewlyIndexedApp" {
                    return vec![];
                }
                vec![SearchItem {
                    id: "app:NewlyIndexedApp".into(),
                    plugin_id: self.0.id.clone(),
                    feature_code: "apps.launch".into(),
                    kind: ItemKind::App,
                    title: input.into(),
                    subtitle: None,
                    icon: None,
                    icon_path: None,
                    score: 1000.,
                    payload: serde_json::json!({"open": "test.exe"}),
                }]
            }
        }
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.on_query_change("NewlyIndexedApp".into(), w, cx)
            });
            assert!(view.read(cx).results.is_empty());
            let state = cx.global::<AppState>();
            state
                .engine
                .register_provider(ScannedApp(state.apps.manifest().clone()));
            let mut reg = state.windows.lock().unwrap();
            reg.launcher = Some(w.window_handle());
            reg.launcher_view = Some(view.clone());
            drop(reg);
            cx.defer(crate::window_manager::apps_refreshed);
        });
        let uuid = cx.update(|w, cx| {
            let v = view.read(cx);
            assert_eq!(v.results[0].title, v.query);
            assert_eq!(v.results[0].kind, ItemKind::App);
            cx.defer(crate::window_manager::apps_refreshed);
            view.update(cx, |v, cx| {
                v.on_query_change("uuid".into(), w, cx);
                v.selected = 1;
                v.results[1].title.clone()
            })
        });
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.selected, 1);
            assert_eq!(v.results[1].title, uuid);
        });
    }

    #[test]
    fn internal_and_unicode_urls_open_in_browser_before_qr_preview() {
        let app = app();
        app.update(|cx| {
            let state = cx.global::<super::AppState>();
            for url in [
                "http://wiki/docs",
                "https://例子.测试/项目",
                "https://example.com.",
            ] {
                let rows = state.engine.search_fast(url);
                assert_eq!(rows[0].feature_code, "url.open");
                assert_eq!(rows[0].open_target(), Some(url));
                assert_eq!(rows[0].display_subtitle(), Some(url));
                assert_eq!(rows[1].feature_code, "qr.generate");
            }
        });
    }

    #[test]
    fn preview_results_are_readonly_and_keep_the_query_intact() {
        use crate::ui_tests::{check_readonly_at, check_readonly_result};
        use gpui_kit::{point, px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(720.), px(408.)));
        for query in ["12345678+1", "#2563EB", "uuid", "qr SunTools preview text"] {
            let item = cx.update(|w, cx| {
                view.update(cx, |v, cx| {
                    v.focus_search(w, cx);
                    v.search_input.update(cx, |s, cx| s.set_value(query, w, cx));
                    v.on_query_change(query.into(), w, cx);
                });
                w.render_frame(cx);
                view.read(cx).results[0].clone()
            });
            if let Some(text) = item.qr_text() {
                cx.run_until_parked();
                let bounds = cx.update(|w, cx| {
                    w.render_frame(cx);
                    w.find("qr-preview-text").bounds()
                });
                check_readonly_result(cx, bounds, text);
            } else {
                let result = item.title;
                let bounds = cx.update(|w, _| w.find("inline-output").bounds());
                if result.len() > 24 {
                    check_readonly_result(cx, bounds, &result);
                } else {
                    check_readonly_at(cx, bounds.center(), &result);
                }
            }
            if query == "#2563EB" {
                cx.update(|w, _| {
                    assert!(w.find("color-results").bounds().bottom() <= w.viewport_size().height);
                });
                for (idx, key) in ["hex", "rgb", "hsl", "tailwind"].into_iter().enumerate() {
                    let bounds = cx.update(|w, cx| {
                        w.render_frame(cx);
                        w.find(("color-output", idx)).bounds()
                    });
                    let start = point(bounds.right() - px(35.), bounds.center().y);
                    check_readonly_at(cx, start, item.payload[key].as_str().unwrap());
                }
            }
            cx.update(|_, cx| {
                assert_eq!(view.read(cx).query, query);
                assert_eq!(view.read(cx).search_input.read(cx).value().as_str(), query);
            });
        }
    }

    #[test]
    fn closing_settings_preserves_other_tool_drafts_and_uses_configured_height() {
        use super::{ActiveTool, AppState};
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(940.), px(540.)));
        let before = cx.update(|w, cx| {
            let app = cx.global::<AppState>();
            let mut cfg = app.config();
            cfg.default_tool_height = 540.;
            app.engine.update_config(cfg).unwrap();
            view.update(cx, |v, cx| {
                v.open_tool(
                    ActiveTool::Json {
                        initial: Some(r#"{"keep":true}"#.into()),
                    },
                    w,
                    cx,
                );
                assert_eq!(v.last_window_size, Some((940., 540.)));
                let draft = v
                    .tool_cache
                    .json
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .current_text(cx);
                v.open_tool(ActiveTool::Settings, w, cx);
                draft
            })
        });
        let close = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("stage-hide").bounds().center()
        });
        cx.simulate_click(close, Default::default());
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                assert!(v.active_tool.is_none());
                v.open_tool(ActiveTool::Json { initial: None }, w, cx);
                assert!(before.contains("keep"));
                assert_eq!(
                    v.tool_cache
                        .json
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .current_text(cx),
                    before
                );
            })
        });
    }

    #[test]
    fn an_open_launcher_tracks_changes_to_both_window_sizes() {
        use super::{ActiveTool, AppState};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            {
                let mut reg = state.windows.lock().unwrap();
                reg.launcher = Some(w.window_handle());
                reg.launcher_view = Some(view.clone());
            }
            let mut cfg = state.config();
            cfg.default_window_width = 600.;
            state.save_config(cfg, cx).unwrap();
        });
        cx.update(|w, cx| {
            assert_eq!(view.read(cx).last_window_size.unwrap().0, 600.);
            view.update(cx, |v, cx| v.open_tool(ActiveTool::Settings, w, cx));
            let state = cx.global::<AppState>().clone();
            let mut cfg = state.config();
            cfg.default_tool_height = 540.;
            state.save_config(cfg, cx).unwrap();
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).last_window_size, Some((940., 540.))));
    }

    #[test]
    fn restore_empty_home_uses_the_active_preset() {
        use super::AppState;
        use gpui_kit::test::TestWindowExt;
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            let mut cfg = state.config();
            cfg.switch_home_preset(suntools_core::config::HomePreset::General);
            cfg.pinned_home_items.clear();
            state.save_config(cfg, cx).unwrap();
            assert!(cx.global::<super::AppState>().home_tiles().is_empty());
            w.render_frame(cx);
            w.click("restore-home", cx);
            let cfg = state.config();
            assert_eq!(cfg.pinned_home_items, cfg.home_preset.default_pins());
            assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6);
            assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
        });
    }

    #[test]
    fn sixth_shortcut_opens_the_last_tile_of_each_preset() {
        use suntools_core::HomePreset;
        for preset in [HomePreset::Developer, HomePreset::General] {
            let mut app = app();
            app.update(|cx| {
                let state = cx.global::<super::AppState>();
                let mut cfg = state.config();
                cfg.switch_home_preset(preset);
                state.engine.update_config(cfg).unwrap();
            });
            let (view, cx) = render(&mut app, super::LauncherView::new);
            cx.update(|_, cx| assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6));
            cx.simulate_keystrokes("alt-6");
            cx.update(|_, cx| match preset {
                HomePreset::Developer => assert!(matches!(
                    view.read(cx).active_tool,
                    Some((
                        super::ActiveTool::Qr {
                            initial: None,
                            scan: false
                        },
                        _
                    ))
                )),
                HomePreset::General => assert!(matches!(
                    view.read(cx).active_tool,
                    Some((super::ActiveTool::Settings, _))
                )),
            });
        }
    }

    #[test]
    fn home_search_fills_the_header_up_to_settings_and_keeps_the_screenshot_tile() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(600.), px(super::home_height(6, false))));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let query = w.find("launcher-query").bounds();
            let settings = w.find("quick-settings").bounds();
            assert_eq!(settings.left() - query.right(), px(10.));
            assert!(
                cx.global::<super::AppState>()
                    .home_tiles()
                    .iter()
                    .any(|item| item.plugin_id == "builtin.screenshot")
            );
            w.click("quick-settings", cx);
            assert!(matches!(
                view.read(cx).active_tool,
                Some((super::ActiveTool::Settings, _))
            ));
        });
    }

    #[test]
    fn removed_file_tool_has_no_entry_point() {
        use super::AppState;
        let app = app();
        app.update(|cx| {
            let state = cx.global::<AppState>();
            assert!(super::resolve_home_tile("tool:files", state).is_none());
            assert!(
                state
                    .engine
                    .feature_item_by_id("feat:builtin.files:files.search")
                    .is_none()
            );
            for alias in ["files", "file", "文件搜索", "*.txt"] {
                assert!(crate::LaunchAction::tool(alias).is_none());
                let hits = state.engine.search_fast(alias);
                assert!(hits.iter().all(|hit| hit.plugin_id != "builtin.files"));
            }
        });
    }

    #[test]
    fn link_details_collapse_when_the_clipboard_changes() {
        use crate::ui_tests::{TestAppOptions, app_with};
        use gpui_kit::test::TestWindowExt;
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        for path in ["first", "second"] {
            cx.update(|w, cx| {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(format!(
                    "https://example.org/{path}"
                )));
                view.update(cx, |v, cx| v.refresh_clipboard(w, cx));
            });
            cx.run_until_parked();
            cx.update(|w, cx| {
                assert!(!view.read(cx).show_link_details);
                w.render_frame(cx);
                w.click("clip-details", cx);
                assert!(view.read(cx).show_link_details);
                assert!(view.read(cx).executed_actions.is_empty());
            });
        }
    }

    #[test]
    fn qr_preview_shares_pixels_and_releases_them_on_hide() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.on_query_change("qr sample".into(), w, cx);
                v.execute_selected(w, cx);
                assert!(v.qr_cache.as_ref().unwrap().copy_on_ready);
            })
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                let pixels = &v
                    .qr_cache
                    .as_ref()
                    .unwrap()
                    .result
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .pixels;
                assert!(std::sync::Arc::ptr_eq(
                    pixels,
                    v.copied_qr.as_ref().unwrap()
                ));
                v.prepare_for_hide(w, cx);
                assert!(v.qr_cache.is_none());
            })
        });
    }

    #[test]
    fn pending_qr_copy_does_not_follow_a_new_query_or_selection() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.on_query_change("qr old query".into(), w, cx);
                v.execute_selected(w, cx);
                v.on_query_change("https://example.com".into(), w, cx);
                v.selected = 1;
                v.execute_selected(w, cx);
                v.selected = 0;
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).copied_qr.is_none()));
    }

    #[test]
    fn slow_mouse_moves_accumulate_after_keyboard_navigation() {
        use gpui_kit::{point, px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(720.), px(super::home_height(6, false))));
        cx.update(|w, cx| w.render_frame(cx));
        let pointer = |x| point(px(x), px(95.));
        cx.simulate_mouse_move(pointer(85.), None, Default::default());
        cx.simulate_keystrokes("right");
        cx.simulate_mouse_move(pointer(86.), None, Default::default());
        cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(1)));
        cx.simulate_mouse_move(pointer(87.), None, Default::default());
        cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0)));
    }

    #[test]
    fn dangerous_commands_require_enter_release_and_another_press() {
        use gpui_kit::{KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput};
        for query in ["restart", "shutdown", "trash"] {
            let mut app = app();
            let (view, cx) = render(&mut app, super::LauncherView::new);
            cx.simulate_input(query);
            let enter = |is_held| {
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke::parse("enter").unwrap(),
                    is_held,
                    prefer_character_input: false,
                })
            };
            cx.update(|w, cx| {
                w.dispatch_event(enter(false), cx);
            });
            for _ in 0..3 {
                cx.update(|w, cx| {
                    w.dispatch_event(enter(true), cx);
                });
            }
            cx.update(|w, cx| {
                assert!(view.read(cx).pending_confirm.is_some(), "{query}");
                assert!(view.read(cx).executed_actions.is_empty());
                w.dispatch_event(
                    PlatformInput::KeyUp(KeyUpEvent {
                        keystroke: Keystroke::parse("enter").unwrap(),
                    }),
                    cx,
                );
            });
            cx.update(|w, cx| {
                w.dispatch_event(enter(false), cx);
            });
            cx.update(|_, cx| assert_eq!(view.read(cx).executed_actions.len(), 1, "{query}"));
        }
    }

    #[test]
    fn expired_and_cancelled_requests_cannot_execute_a_system_action() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("restart");
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                let item = v.results[0].clone();
                for _ in 0..2 {
                    v.execute_item(item.clone(), window, cx);
                }
                assert!(v.executed_actions.is_empty());
                v.pending_confirm.as_mut().unwrap().since -= super::CONFIRM_TIMEOUT;
                v.confirm_selected(window, cx);
                assert!(v.executed_actions.is_empty());
                v.execute_item(item, window, cx);
                v.handle_escape(window, cx);
                assert!(v.pending_confirm.is_none());
                v.confirm_selected(window, cx);
                assert!(v.executed_actions.is_empty());
            })
        });
    }

    #[test]
    fn feature_aliases_pins_and_cli_route_to_the_same_page() {
        use super::{ActiveTool, AppState, EncodingKind, pin_key_for_item, resolve_home_tile};
        let app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>();
            let search = |q| st.engine.search_fast(q).items.remove(0);
            for (q, tab, encoding, key) in [
                ("hash", 1, None, "hash"),
                ("sha256", 1, None, "hash"),
                ("cipher", 2, None, "cipher"),
                ("jwt", 3, None, "jwt"),
                ("unicode", 0, Some(EncodingKind::Unicode), "unicode"),
                ("html", 0, Some(EncodingKind::Html), "html"),
                ("hex", 0, Some(EncodingKind::Hex), "hex"),
            ] {
                let result = search(q);
                let tool = Some(ActiveTool::Crypto {
                    initial_tab: tab,
                    initial: None,
                    initial_enc: encoding,
                });
                assert_eq!(ActiveTool::from_feature(&result), tool, "{q}");
                let pin = pin_key_for_item(&result).unwrap();
                assert_eq!(pin, format!("tool:{key}"));
                let item = resolve_home_tile(&pin, st).unwrap();
                assert_eq!(ActiveTool::from_feature(&item), tool);
                st.engine.record_use(&result.id);
                assert_eq!(ActiveTool::from_feature(&search(q)), tool);
                if let Some(cli) = crate::LaunchAction::tool(key) {
                    let Some(crate::AppEvent::OpenTool(panel)) = cli.event() else {
                        panic!()
                    };
                    assert_eq!(Some(panel), tool);
                }
            }
            for key in [
                "color",
                "颜色",
                "qr",
                "二维码",
                "密码",
                "密码生成",
                "password",
            ] {
                let result = search(key);
                assert!(result.opens_tool_view());
                assert!(pin_key_for_item(&result).is_some());
            }
            for key in ["扫码", "二维码解析", "二维码图片解析", "图片解析", "qrscan"]
            {
                assert_eq!(
                    ActiveTool::from_feature(&search(key)),
                    Some(ActiveTool::Qr {
                        initial: None,
                        scan: true
                    }),
                    "{key}"
                );
            }
            for key in ["ip", "归属地", "IP 地址查询", "ipv6"] {
                let item = search(key);
                assert_eq!(pin_key_for_item(&item).as_deref(), Some("tool:ip"), "{key}");
                assert_eq!(
                    ActiveTool::from_feature(&item),
                    Some(ActiveTool::Ip { initial: None })
                );
            }
            for query in ["ip 8.8.8.8", "8.8.8.8"] {
                let item = search(query);
                assert_eq!(
                    ActiveTool::from_feature(&item),
                    Some(ActiveTool::Ip {
                        initial: Some("8.8.8.8".into())
                    })
                );
                let pin = pin_key_for_item(&item).unwrap();
                let tile = resolve_home_tile(&pin, st).unwrap();
                assert_eq!(
                    ActiveTool::from_feature(&tile),
                    Some(ActiveTool::Ip { initial: None })
                );
            }
            let password = search("密码生成");
            assert_eq!(
                ActiveTool::from_feature(&password),
                Some(ActiveTool::Password)
            );
            assert_eq!(
                pin_key_for_item(&password).as_deref(),
                Some("tool:password")
            );
            assert_eq!(search("pwd 20").title.len(), 20);
            for _ in 0..20 {
                st.engine.record_use("qr:url:https://example.org/first");
            }
            assert_eq!(search("https://example.net/new").feature_code, "url.open");
            assert_eq!(search("HTTPS://example.com").feature_code, "url.open");
            let mut cfg = st.config();
            cfg.pinned_home_items.clear();
            st.engine.update_config(cfg).unwrap();
            assert!(st.home_tiles().is_empty());
        });
    }

    #[test]
    fn full_home_rejects_new_pin_without_evicting_existing_items() {
        use super::{ActionKind, AppState};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            let st = cx.global::<AppState>().clone();
            let mut cfg = st.config();
            cfg.pinned_home_items = (0..12).map(|n| format!("app:{n}")).collect();
            st.engine.update_config(cfg.clone()).unwrap();
            let item = st
                .engine
                .feature_item_by_id("feat:builtin.json:json.format")
                .unwrap();
            view.update(cx, |v, cx| {
                v.run_action_option(&item, ActionKind::TogglePin("tool:json".into()), w, cx)
            });
            assert_eq!(st.config().pinned_home_items, cfg.pinned_home_items);
        });
    }

    #[test]
    fn tab_navigation_does_not_submit_an_ip_address() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("ip 8.8.8.8");
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.results[v.selected].plugin_id, "builtin.ip");
            assert!(!v.tab_opens_selected_tool());
        });
        cx.simulate_keystrokes("tab");
        cx.update(|_, cx| assert!(view.read(cx).active_tool.is_none()));
    }

    #[test]
    fn ip_search_opens_a_result_and_sidebar_restores_it() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("ip 192.168.1.9");
        cx.simulate_keystrokes("enter");
        cx.simulate_resize(size(px(940.), px(540.)));
        cx.run_until_parked();
        let original = cx.update(|w, cx| {
            w.render_frame(cx);
            let result = w.find(("ip-row", 1usize)).bounds();
            assert!(result.size.width > px(100.));
            let page = view.read(cx).tool_cache.ip.clone().unwrap();
            w.click("nav-json", cx);
            page
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("nav-ip", cx);
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            let (tool, active) = view.read(cx).active_tool.as_ref().unwrap();
            assert_eq!(tool, &super::ActiveTool::Ip { initial: None });
            assert_eq!(active.entity_id(), original.entity_id());
            assert!(w.find(("ip-row", 1usize)).bounds().size.width > px(100.));
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(view.read(cx).active_tool.is_none());
            assert_eq!(view.read(cx).query, "ip 192.168.1.9");
        });
    }

    #[test]
    fn keyboard_opens_tool_and_escape_restores_query() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("json");
        cx.update(|_, cx| assert_eq!(view.read(cx).query, "json"));
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(matches!(
                view.read(cx).active_tool,
                Some((crate::state::ActiveTool::Json { .. }, _))
            ))
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(view.read(cx).active_tool.is_none());
            assert_eq!(view.read(cx).query, "json");
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).query.is_empty()));
    }

    #[test]
    fn right_click_retargets_the_open_menu_and_dismisses_on_blank_space() {
        use super::{ActionKind, ItemKind, SearchItem};
        use gpui_kit::{MouseButton, point, px, size, test::TestWindowExt};
        const TERMINAL: &str = r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App";
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(720.), px(408.)));
        let (first, second) = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.on_query_change("终端".into(), w, cx);
                v.results.items = ["终端", "备用终端"]
                    .into_iter()
                    .map(|title| SearchItem {
                        id: format!("app:{title}"),
                        plugin_id: "builtin.apps".into(),
                        feature_code: "apps.launch".into(),
                        kind: ItemKind::App,
                        title: title.into(),
                        subtitle: Some("Microsoft Store / 系统应用".into()),
                        icon: None,
                        icon_path: None,
                        score: 0.,
                        payload: serde_json::json!({"open": TERMINAL, "is_virtual": true}),
                    })
                    .collect();
            });
            w.render_frame(cx);
            let first = w.find(("result-row", 0usize)).bounds();
            let second = w.find(("result-row", 1usize)).bounds();
            (
                first.center(),
                point(second.left() + px(18.), second.center().y),
            )
        });
        for (position, title) in [(first, "终端"), (second, "备用终端"), (first, "终端")] {
            cx.simulate_mouse_down(position, MouseButton::Right, Default::default());
            cx.simulate_mouse_up(position, MouseButton::Right, Default::default());
            cx.update(|w, cx| {
                w.render_frame(cx);
                let menu = view.read(cx).action_menu.as_ref().unwrap();
                assert_eq!(menu.item.title, title);
                assert_eq!(menu.anchor, Some(position));
                assert_eq!(menu.item.open_target(), Some(TERMINAL));
                assert_eq!(
                    menu.item.display_subtitle(),
                    Some("Microsoft Store / 系统应用")
                );
                let has_admin = menu
                    .options
                    .iter()
                    .any(|o| matches!(o.kind, ActionKind::RunAsAdmin));
                assert_eq!(has_admin, cfg!(target_os = "windows"));
                assert!(!menu.options.iter().any(|o| {
                    matches!(o.kind, ActionKind::RevealInFolder | ActionKind::CopyPath)
                }));
            });
        }
        let blank = point(px(24.), px(360.));
        cx.simulate_mouse_down(blank, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(blank, MouseButton::Right, Default::default());
        cx.update(|_, cx| assert!(view.read(cx).action_menu.is_none()));
    }

    #[test]
    fn home_menu_handles_repeat_and_click_away_without_launching_a_tile() {
        use gpui_kit::{MouseButton, point, px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(720.), px(super::home_height(6, false))));
        let (qr, json) = cx.update(|w, cx| {
            w.render_frame(cx);
            (
                w.find(("home-tile", 5usize)).bounds().center(),
                w.find(("home-tile", 0usize)).bounds().center(),
            )
        });
        let fractional = point(px(f32::from(json.x).floor() + 0.75), json.y);
        for (position, button, expected) in [
            (qr, MouseButton::Right, Some("builtin.qr")),
            (json, MouseButton::Right, Some("builtin.json")),
            (json, MouseButton::Right, None),
            (fractional, MouseButton::Right, Some("builtin.json")),
            (fractional, MouseButton::Right, None),
            (qr, MouseButton::Right, Some("builtin.qr")),
            (json, MouseButton::Left, None),
        ] {
            cx.simulate_mouse_down(position, button, Default::default());
            cx.simulate_mouse_up(position, button, Default::default());
            cx.update(|w, cx| {
                w.render_frame(cx);
                let v = view.read(cx);
                if v.action_menu.is_some() {
                    let panel = w.find("action-menu-panel").bounds();
                    assert!(panel.contains(&position), "{panel:?} missed {position:?}");
                }
                assert_eq!(
                    v.action_menu.as_ref().map(|m| m.item.plugin_id.as_str()),
                    expected
                );
                assert!(v.active_tool.is_none());
            });
        }
    }

    #[test]
    fn qr_scan_search_and_password_sidebar_open_the_requested_views() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(940.), px(590.)));
        cx.simulate_input("二维码图片解析");
        cx.simulate_keystrokes("enter");
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("qr-open-image").visible());
            w.click("nav-password", cx);
            w.render_frame(cx);
            assert!(w.find("pw-copy").visible());
            let first = view.read(cx).active_tool.as_ref().unwrap().1.entity_id();
            w.click("nav-qr", cx);
            w.render_frame(cx);
            assert!(w.find("qr-save-png").visible());
            w.click("nav-password", cx);
            w.render_frame(cx);
            assert_ne!(
                view.read(cx).active_tool.as_ref().unwrap().1.entity_id(),
                first
            );
        });
    }

    #[test]
    fn qr_entry_opens_an_editor_while_prefixed_text_keeps_the_inline_result() {
        use super::{ActionKind, ActiveTool, ItemKind};
        use gpui_kit::test::TestWindowExt;
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("二维码");
        cx.simulate_keystrokes("enter");
        let id = cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(matches!(v.active_tool, Some((ActiveTool::Qr { .. }, _))));
            v.tool_cache.qr.as_ref().unwrap().entity_id()
        });
        cx.simulate_input("draft");
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(ActiveTool::Json { initial: None }, w, cx)
            });
            w.render_frame(cx);
            w.click("nav-qr", cx);
            let (tool, entity) = view.read(cx).active_tool.as_ref().unwrap();
            assert!(matches!(tool, ActiveTool::Qr { .. }));
            assert_eq!(entity.entity_id(), id);
            view.update(cx, |v, cx| {
                v.close_tool(w, cx);
                v.on_query_change("qr https://example.org".into(), w, cx);
                let result = v.results[0].clone();
                assert_eq!(result.kind, ItemKind::Inline);
                assert_eq!(result.payload["qr_text"], "https://example.org");
                v.open_action_menu(result, None, cx);
                let menu = v.action_menu.as_ref().unwrap();
                assert!(menu.options.iter().any(|o| {
                    matches!(&o.kind,
                        ActionKind::OpenDetached(ActiveTool::Qr { initial: Some(text), scan: false })
                        if text == "https://example.org"
                    )
                }));
            });
        });
    }

    #[test]
    fn tab_stays_in_action_menu_and_escape_cancels_it() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input("json");
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-k"
        } else {
            "ctrl-k"
        });
        cx.simulate_keystrokes("tab");

        cx.update(|_, cx| {
            let t = view.read(cx);
            assert!(t.active_tool.is_none());
            assert_eq!(t.action_menu.as_ref().unwrap().selected, 1);
        });
        cx.simulate_keystrokes("shift-tab escape");
        cx.update(|_, cx| {
            let t = view.read(cx);
            assert!(t.action_menu.is_none());
            assert_eq!(t.query, "json");
        });
    }

    #[test]
    fn leaving_search_after_using_a_tool_reads_the_current_clipboard() {
        use crate::ui_tests::{TestAppOptions, app_with};
        use gpui_kit::ClipboardItem;
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("https://example.org".into()));
            view.update(cx, |v, cx| {
                v.prepare_for_show(false, w, cx);
                v.focus_search(w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).clipboard_suggestion.is_some()));
        cx.simulate_input("json");
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(view.read(cx).active_tool.is_some());
            assert!(view.read(cx).clipboard_suggestion.is_none());
            cx.write_to_clipboard(ClipboardItem::new_string("http://wiki/docs".into()));
        });
        cx.simulate_keystrokes("escape escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.query.is_empty() && v.active_tool.is_none());
            let clip = v.clipboard_suggestion.as_ref().unwrap();
            assert_eq!(
                clip.primary,
                super::ClipAction::OpenUrl("http://wiki/docs".into())
            );
        });
        // A refresh queued before dismissal must not bring that same link back.
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.refresh_clipboard(w, cx);
                v.dismiss_clipboard(w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(view.read(cx).clipboard_suggestion.is_none()));
    }

    #[test]
    fn launcher_reads_a_new_snapshot_on_show_and_drops_it_on_hide() {
        use super::AppState;
        use gpui_kit::ClipboardItem;
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("https://example.org".into()));
            view.update(cx, |v, cx| v.refresh_clipboard(w, cx));
            assert!(view.read(cx).clipboard_task.is_none());
            cx.global::<AppState>()
                .windows
                .lock()
                .unwrap()
                .launcher_visible = true;
            view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(matches!(
                view.read(cx)
                    .clipboard_suggestion
                    .as_ref()
                    .map(|s| &s.primary),
                Some(super::ClipAction::OpenUrl(_))
            ));
            cx.write_to_clipboard(ClipboardItem::new_string("ordinary text".into()));
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            assert!(view.read(cx).clipboard_suggestion.is_some());
            view.update(cx, |v, cx| {
                v.dismiss_clipboard(w, cx);
                assert!(v.dismissed_clipboard.is_some());
                v.prepare_for_hide(w, cx);
                assert!(v.dismissed_clipboard.is_none());
                assert!(v.clipboard_suggestion.is_none());
                v.prepare_for_show(false, w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            assert!(view.read(cx).clipboard_suggestion.is_none());
            cx.write_to_clipboard(ClipboardItem::new_string("1700000000".into()));
            view.update(cx, |v, cx| {
                v.prepare_for_show(false, w, cx);
                v.prepare_for_hide(w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(view.read(cx).clipboard_suggestion.is_none());
            assert!(view.read(cx).clipboard_task.is_none());
        });
    }

    #[test]
    fn clipboard_banner_never_hijacks_enter_and_tab_navigates_focus() {
        use crate::ui_tests::{TestAppOptions, app_with};
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                "https://example.com".into(),
            ));
            view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.clipboard_suggestion.is_some());
            assert_eq!(v.home_focus, super::HomeFocus::Tile(0));
        });
        // Empty-query Tab navigates focus across home items instead of executing.
        cx.simulate_keystrokes("tab");
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.active_tool.is_none());
            assert_eq!(v.home_focus, super::HomeFocus::Tile(1));
        });
        cx.simulate_keystrokes("shift-tab");
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
        });
        // Pressing Up from top row reaches the clipboard banner.
        cx.simulate_keystrokes("up");
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).home_focus, super::HomeFocus::Clipboard);
        });
        cx.simulate_keystrokes("down");
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
        });
    }

    #[test]
    fn home_up_from_clipboard_wraps_to_last_row_start_for_four_tiles() {
        use super::AppState;
        use crate::ui_tests::{TestAppOptions, app_with};
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            let st = cx.global::<AppState>().clone();
            let mut cfg = st.config();
            cfg.pinned_home_items = vec![
                "tool:json".into(),
                "tool:screenshot".into(),
                "tool:color".into(),
                "tool:timestamp".into(),
            ];
            st.engine.update_config(cfg).unwrap();
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("1700000000".into()));
            view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                v.move_selection("up", cx);
                assert_eq!(v.home_focus, super::HomeFocus::Clipboard);
                v.move_selection("up", cx);
                assert_eq!(v.home_focus, super::HomeFocus::Tile(3));
            });
        });
    }

    #[test]
    fn home_shortcuts_skip_missing_apps_without_shifting_tool_actions() {
        app().update(|cx| {
            let state = cx.global::<super::AppState>();
            let mut cfg = state.config();
            cfg.pinned_home_items = vec![
                "app:offline".into(),
                "tool:json".into(),
                "tool:settings".into(),
            ];
            state.engine.update_config(cfg).unwrap();
            assert_eq!(state.home_tile_count(), 2);
            for (i, tile) in state.home_tiles().iter().enumerate() {
                assert_eq!(state.home_tile_at(i).unwrap().id, tile.id);
            }
            assert!(state.home_tile_at(2).is_none());
        });
    }

    #[test]
    fn single_row_keeps_card_insets_and_all_app_actions_in_bounds() {
        use super::{AppState, ItemKind, home_height};
        use gpui_kit::{point, px, size, test::TestWindowExt};
        let mut app = app();
        app.update(|cx| {
            let state = cx.global::<AppState>();
            let mut cfg = state.config();
            cfg.pinned_home_items = vec!["tool:json".into()];
            state.engine.update_config(cfg).unwrap();
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        let height = home_height(1, false);
        cx.simulate_resize(size(px(720.), px(height)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let bounds = w.find(("home-tile", 0usize)).bounds();
            assert_eq!(px(height) - bounds.bottom(), bounds.left());
            assert_eq!(bounds.top() - px(super::HEADER_HEIGHT), bounds.left());
            let mut app_item = cx.global::<super::AppState>().home_tiles().remove(0);
            app_item.kind = ItemKind::App;
            app_item.id = "app:test".into();
            app_item.payload = serde_json::json!({ "open": "test.exe" });
            for anchor in [None, Some(point(px(713.), px(height - 4.)))] {
                view.update(cx, |v, cx| v.open_action_menu(app_item.clone(), anchor, cx));
                w.render_frame(cx);
                let count = view.read(cx).action_menu.as_ref().unwrap().options.len();
                assert!(count >= 4);
                let first = w.find(("act-opt", 0usize)).bounds();
                let last = w.find(("act-opt", count - 1)).bounds();
                assert!(first.top() >= px(0.) && last.bottom() <= px(height));
                assert!(last.right() <= px(720.) && last.size.height >= px(24.));
            }
        });
    }

    #[test]
    fn clipboard_banner_preserves_the_bottom_inset_after_show_and_dismiss() {
        use crate::ui_tests::{TestAppOptions, app_with};
        use gpui_kit::{ClipboardItem, px, size, test::TestWindowExt};
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("https://example.com".into()));
            view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
        });
        cx.run_until_parked();
        for with_banner in [true, false] {
            let height = super::home_height(6, with_banner);
            cx.simulate_resize(size(px(720.), px(height)));
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(view.read(cx).last_window_size, Some((720., height)));
                assert_eq!(view.read(cx).clipboard_suggestion.is_some(), with_banner);
                let bottom_row = w.find(("home-tile", 3usize)).bounds();
                assert_eq!(px(height) - bottom_row.bottom(), bottom_row.left());
                if with_banner {
                    view.update(cx, |v, cx| v.dismiss_clipboard(w, cx));
                }
            });
        }
    }

    #[test]
    fn home_tiles_share_column_edges_and_stay_put_when_focus_moves() {
        use super::{AppState, HomeFocus, home_height};
        use gpui_kit::{px, size, test::TestWindowExt};
        for (width, count) in [600., 720., 960.]
            .into_iter()
            .flat_map(|width| [(width, 5), (width, 6)])
        {
            let mut app = app();
            app.update(|cx| {
                let st = cx.global::<AppState>();
                let mut cfg = st.config();
                cfg.default_window_width = width;
                cfg.pinned_home_items.truncate(count);
                st.engine.update_config(cfg).unwrap();
                st.engine.record_use("feat:builtin.crypto:crypto.hash");
            });
            let (view, cx) = render(&mut app, super::LauncherView::new);
            let height = home_height(count, false);
            cx.simulate_resize(size(px(width), px(height)));
            let before = cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(view.read(cx).last_window_size, Some((width, height)));
                let tiles = (0..count)
                    .map(|i| w.find(("home-tile", i)).bounds())
                    .collect::<Vec<_>>();
                for i in 0..count - 3 {
                    assert_eq!(tiles[i].left(), tiles[i + 3].left());
                    assert_eq!(tiles[i].right(), tiles[i + 3].right());
                    assert_eq!(tiles[i].top(), tiles[0].top());
                    assert_eq!(tiles[i + 3].top(), tiles[3].top());
                }
                assert_eq!(tiles[2].top(), tiles[0].top());
                assert!(tiles[3].top() > tiles[0].bottom());
                let inset = tiles[0].left();
                assert_eq!(px(width) - tiles[2].right(), inset);
                assert_eq!(tiles[0].top() - px(super::HEADER_HEIGHT), inset);
                assert_eq!(px(height) - tiles[3].bottom(), inset);
                for tile in &tiles {
                    assert!((tile.size.width - tiles[0].size.width).abs() <= px(1.));
                    assert_eq!(tile.size.height, tiles[0].size.height);
                }
                tiles
            });
            cx.simulate_keystrokes("right right down");
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert_eq!(view.read(cx).home_focus, HomeFocus::Tile(count - 1));
                for (i, bounds) in before.into_iter().enumerate() {
                    assert_eq!(w.find(("home-tile", i)).bounds(), bounds);
                }
            });
        }
    }

    #[test]
    fn whitespace_query_only_navigates_pins_even_after_search_history_changes() {
        use super::{AppState, HomeFocus::Tile};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|_, cx| {
            let st = cx.global::<AppState>();
            st.engine.record_use("feat:builtin.crypto:crypto.hash");
            assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6);
        });
        cx.simulate_input("   ");
        for (keys, expected) in [
            ("right", Tile(1)),
            ("down", Tile(4)),
            ("down", Tile(1)),
            ("left", Tile(0)),
            ("shift-tab", Tile(5)),
            ("tab", Tile(0)),
            ("left", Tile(5)),
        ] {
            cx.simulate_keystrokes(keys);
            cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, expected, "{keys}"));
        }
    }

    #[test]
    fn window_blur_hides_the_embedded_editor_but_keeps_its_draft() {
        use super::{ActiveTool, AppState};
        use crate::ui_tests::{TestAppOptions, app_with};
        use gpui_kit::test::TestWindowExt;
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        let editor = ActiveTool::Crypto {
            initial_tab: 0,
            initial: None,
            initial_enc: None,
        };
        cx.update(|w, cx| {
            w.activate_window();
            view.update(cx, |v, cx| v.open_tool(editor.clone(), w, cx));
            w.render_frame(cx);
        });
        cx.run_until_parked();
        cx.simulate_input("encoding draft");
        let output = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("crypto-output").bounds().center()
        });
        cx.simulate_click(output, Default::default());
        cx.update(|_, cx| assert!(view.read(cx).active_tool.is_some()));
        cx.deactivate_window();
        cx.update(|w, cx| {
            let state = cx.global::<AppState>();
            assert!(!state.windows.lock().unwrap().launcher_visible);
            assert!(view.read(cx).active_tool.is_none());
            state.windows.lock().unwrap().launcher_visible = true;
            w.activate_window();
            view.update(cx, |v, cx| {
                v.prepare_for_show(false, w, cx);
                v.open_tool(editor, w, cx);
            });
            w.render_frame(cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a cmd-c"
        } else {
            "ctrl-a ctrl-c"
        });
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                Some("encoding draft")
            );
        });
    }

    #[test]
    fn window_blur_respects_the_setting_and_temporary_focus_changes() {
        use super::{ActiveTool, AppState};
        use crate::ui_tests::{TestAppOptions, app_with};
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| v.open_tool(ActiveTool::Settings, w, cx));
        });
        for (enabled, detaching, keep_open) in [
            (false, false, true),
            (true, true, true),
            (true, false, false),
        ] {
            cx.update(|w, cx| {
                let state = cx.global::<AppState>();
                let mut cfg = state.config();
                cfg.hide_on_blur = enabled;
                state.engine.update_config(cfg).unwrap();
                view.update(cx, |v, _| v.detaching = detaching);
                w.activate_window();
            });
            cx.run_until_parked();
            cx.deactivate_window();
            cx.update(|_, cx| {
                assert_eq!(
                    cx.global::<AppState>()
                        .windows
                        .lock()
                        .unwrap()
                        .launcher_visible,
                    keep_open
                );
                assert_eq!(view.read(cx).active_settings_view.is_some(), keep_open);
            });
        }
    }

    #[test]
    fn window_blur_during_activation_only_hides_if_focus_stays_outside() {
        use super::{ActiveTool, AppState, BLUR_GRACE};
        use crate::ui_tests::{TestAppOptions, app_with};
        let mut app = app_with(TestAppOptions {
            visible: true,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(ActiveTool::Json { initial: None }, w, cx)
            });
        });
        for refocus in [true, false] {
            cx.update(|w, _| w.activate_window());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let state = cx.global::<AppState>();
                state.windows.lock().unwrap().last_shown_at = Some(std::time::Instant::now());
            });
            cx.deactivate_window();
            cx.update(|w, cx| {
                assert!(view.read(cx).active_tool.is_some());
                if refocus {
                    w.activate_window();
                }
            });
            cx.run_until_parked();
            cx.executor().advance_clock(BLUR_GRACE);
            cx.run_until_parked();
            cx.update(|_, cx| assert_eq!(view.read(cx).active_tool.is_some(), refocus));
        }
    }

    #[test]
    fn prepare_for_show_preserves_tool_and_ctrl_comma_is_noop_on_settings() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        let orig_id = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(super::ActiveTool::Settings, w, cx);
                v.active_settings_view.as_ref().unwrap().entity_id()
            })
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| v.prepare_for_show(true, w, cx));
            let v = view.read(cx);
            assert!(matches!(
                v.active_tool,
                Some((super::ActiveTool::Settings, _))
            ));
            assert_eq!(
                v.active_settings_view.as_ref().unwrap().entity_id(),
                orig_id
            );
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-,"
        } else {
            "ctrl-,"
        });
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(
                v.active_settings_view.as_ref().unwrap().entity_id(),
                orig_id
            );
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
            assert!(view.read(cx).active_tool.is_none());
        });
    }

    #[test]
    fn editor_shortcuts_ctrl_d_and_ctrl_shift_k_are_not_hijacked_in_tool() {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(super::ActiveTool::Json { initial: None }, w, cx);
            });
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-d cmd-shift-k"
        } else {
            "ctrl-d ctrl-shift-k"
        });
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(matches!(
                v.active_tool,
                Some((super::ActiveTool::Json { .. }, _))
            ));
            assert!(!v.detaching);
        });
    }

    #[test]
    fn crypto_sidebar_preserves_separate_inputs_and_undo_histories() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(940.), px(590.)));
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(
                    super::ActiveTool::Crypto {
                        initial_tab: 3,
                        initial: None,
                        initial_enc: None,
                    },
                    w,
                    cx,
                );
            });
            w.render_frame(cx);
        });
        cx.simulate_input("jwt-only-draft");
        let (undo, copy_all) = if cfg!(target_os = "macos") {
            ("cmd-z", "cmd-a cmd-c")
        } else {
            ("ctrl-z", "ctrl-a ctrl-c")
        };
        let drafts = [
            ("nav-cipher", "cipher"),
            ("nav-hash", "hash"),
            ("nav-enc", "encoding"),
        ];
        for (nav, text) in drafts {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.click(nav, cx);
                w.render_frame(cx);
            });
            cx.simulate_keystrokes(undo);
            cx.simulate_input(text);
        }
        for (nav, expected) in [("nav-jwt", "jwt-only-draft")].into_iter().chain(drafts) {
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.click(nav, cx);
                w.render_frame(cx);
            });
            cx.simulate_keystrokes(copy_all);
            cx.update(|_, cx| {
                assert_eq!(
                    cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                    Some(expected),
                    "{nav}"
                );
            });
        }
    }

    #[test]
    fn crypto_home_tile_restores_last_crypto_tab() {
        use super::AppState;
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.open_tool(
                    super::ActiveTool::Crypto {
                        initial_tab: 2,
                        initial: None,
                        initial_enc: None,
                    },
                    w,
                    cx,
                );
                v.close_tool(w, cx);
                let st = cx.global::<AppState>().clone();
                let tile = super::resolve_home_tile("tool:crypto", &st).unwrap();
                v.execute_item(tile, w, cx);
                assert!(matches!(
                    v.active_tool,
                    Some((super::ActiveTool::Crypto { initial_tab: 2, .. }, _))
                ));
            });
        });
    }

    #[test]
    fn onboarding_ignores_escape_instead_of_hiding() {
        use crate::ui_tests::{TestAppOptions, app_with};
        let mut app = app_with(TestAppOptions {
            onboarding_done: false,
            ..Default::default()
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|_, cx| assert!(view.read(cx).onboarding.is_some()));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).onboarding.is_some()));
    }
}
