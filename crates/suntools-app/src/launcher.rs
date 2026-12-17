use crate::icons::{
    kind_label, render_app_logo_tile, render_item_badge_sized, render_item_badge_with_path,
};
use crate::state::{
    ActiveTool, AppEvent, AppState, copy_image_to_clipboard, copy_text_to_clipboard, format_bytes,
    raw_window_handle_of, read_clipboard_text_bounded, rgba_to_render_image, set_native_topmost,
    spawn_native_dialog,
};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_ITEM, RADIUS_SHELL, SPACE_1,
    SPACE_3, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_XS, ToastKind, ToastState, apple_filled_btn,
    apple_icon_btn, apple_pill_chip, apple_primary_btn, floating_shadow, font_mono, font_sans,
    icon_label_btn, kbd_chip, render_toast_overlay, section_label, status_badge, with_tip,
};
use crate::views;
use crate::views::onboarding::OnboardingDone;
use crate::window_manager::{self, TOOL_DEFAULT_HEIGHT, TOOL_WIDTH};
use chrono::Local;
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
const SEARCH_SPLIT_HEIGHT: f32 = 408.0;
const ONBOARDING_HEIGHT: f32 = 516.0;
const SIDEBAR_WIDTH: f32 = 188.0;
const CLIPBOARD_MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipAction {
    OpenJson(String),
    OpenJwt(String),
    OpenTimestamp(String),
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
    raw_text: String,
    primary: ClipAction,
    secondary: Option<ClipAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadgeTone {
    Brand,
    Success,
    Danger,
}

#[derive(Clone)]
enum HomeAction {
    Json,
    Screenshot,
    Files,
    Timestamp,
    Crypto,
    Regex,
    Diff,
    QrHint,
    ColorHint,
    Settings,
    App(Box<SearchItem>),
}

#[derive(Clone)]
struct HomeTile {
    title: String,
    caption: String,
    icon_name: String,
    icon_path: Option<String>,
    kind: ItemKind,
    action: HomeAction,
}

fn resolve_home_tile(key: &str, state: &AppState) -> Option<HomeTile> {
    let builtin = |title: &str, caption: &str, icon: &str, action: HomeAction| HomeTile {
        title: title.into(),
        caption: caption.into(),
        icon_name: icon.into(),
        icon_path: None,
        kind: ItemKind::Tool,
        action,
    };
    match key {
        "tool:json" | "feat:builtin.json:json.format" => Some(builtin(
            "JSON 格式化",
            "格式化、压缩与校验",
            "braces",
            HomeAction::Json,
        )),
        "tool:screenshot" | "feat:builtin.screenshot:screenshot.capture" => Some(builtin(
            "屏幕截图",
            "框选、标注与贴图",
            "scissors",
            HomeAction::Screenshot,
        )),
        "tool:files" | "feat:builtin.files:files.search" => Some(builtin(
            "文件搜索",
            "文件名、拼音与预览",
            "folder-search",
            HomeAction::Files,
        )),
        "tool:timestamp" | "feat:builtin.timestamp:timestamp.convert" => Some(builtin(
            "时间戳",
            "秒 / 毫秒与日期互转",
            "clock",
            HomeAction::Timestamp,
        )),
        "tool:crypto" | "feat:builtin.crypto:crypto.encode" => Some(builtin(
            "加解密",
            "编码、哈希、AES、JWT",
            "key-round",
            HomeAction::Crypto,
        )),
        "tool:regex" | "feat:builtin.regex:regex.test" => Some(builtin(
            "正则测试",
            "匹配、捕获组与模板",
            "regex",
            HomeAction::Regex,
        )),
        "tool:diff" | "feat:builtin.diff:diff.compare" => Some(builtin(
            "文本 / JSON 对比",
            "行级与语义排序对比",
            "file-diff",
            HomeAction::Diff,
        )),
        "tool:qr" => Some(builtin(
            "二维码生成",
            "输入 qr <内容> 预览",
            "qr-code",
            HomeAction::QrHint,
        )),
        "tool:color" => Some(builtin(
            "颜色转换",
            "HEX / RGB / HSL / TW",
            "palette",
            HomeAction::ColorHint,
        )),
        "tool:settings" => Some(builtin(
            "设置",
            "主题、热键与索引",
            "settings",
            HomeAction::Settings,
        )),
        other if other.starts_with("app:") => state.apps.item_by_id(other).map(|item| HomeTile {
            title: item.title.clone(),
            caption: "应用".into(),
            icon_name: item.icon.clone().unwrap_or_else(|| "app-window".into()),
            icon_path: item.icon_path.clone(),
            kind: ItemKind::App,
            action: HomeAction::App(Box::new(item)),
        }),
        _ => None,
    }
}

fn pin_key_for_item(item: &SearchItem) -> Option<String> {
    match item.plugin_id.as_str() {
        "builtin.json" => Some("tool:json".into()),
        "builtin.screenshot" => Some("tool:screenshot".into()),
        "builtin.files" if item.kind == ItemKind::Tool => Some("tool:files".into()),
        "builtin.timestamp" if item.kind == ItemKind::Tool => Some("tool:timestamp".into()),
        "builtin.crypto" => Some("tool:crypto".into()),
        "builtin.regex" => Some("tool:regex".into()),
        "builtin.diff" => Some("tool:diff".into()),
        "builtin.apps" => Some(item.id.clone()),
        _ => None,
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
    RunAsAdmin(String),
    RevealInFolder(String),
    CopyText(String),
    CopyFileContent(String),
    OpenDetached(ActiveTool),
    TogglePin(String),
}

struct ActionMenuState {
    item: SearchItem,
    options: Vec<ActionOption>,
    selected: usize,
}

/// Keeps embedded tool views alive across navigation so switching tools or pressing `Esc`
/// never discards unsaved user text, results, or scroll state.
#[derive(Default)]
struct ToolCache {
    json: Option<Entity<views::json::JsonView>>,
    crypto: Option<Entity<views::crypto::CryptoView>>,
    files: Option<Entity<views::files::FileSearchView>>,
    timestamp: Option<Entity<views::timestamp::TimestampView>>,
    regex: Option<Entity<views::regex::RegexView>>,
    diff: Option<Entity<views::diff::DiffView>>,
}

pub struct LauncherView {
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    query: String,
    results: Vec<SearchItem>,
    selected: usize,
    active_tool: Option<(ActiveTool, AnyView)>,
    active_settings_view: Option<Entity<views::settings::SettingsView>>,
    onboarding: Option<Entity<views::OnboardingView>>,
    action_menu: Option<ActionMenuState>,
    qr_cache: Option<(String, image::RgbaImage, Arc<RenderImage>)>,
    tool_cache: ToolCache,
    was_tool_mode: bool,
    last_window_size: Option<(f32, f32)>,
    last_pointer_pos: Option<Point<Pixels>>,
    suppress_query_change: bool,
    clipboard_suggestion: Option<ClipboardSuggestion>,
    dismissed_clipboard: Option<String>,
    clip_selected: bool,
    pending_confirm_id: Option<String>,
    toast: ToastState,
    search_gen: u64,
    async_cancel: Arc<AtomicBool>,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(
        initial_tool: Option<ActiveTool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索应用、文件、工具，或输入算式 / 日期 / 时间戳…")
        });
        let focus_handle = cx.focus_handle();
        let initial_results = cx.global::<AppState>().engine.default_home_items();

        let sub_input = cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if !this.suppress_query_change {
                        let query = state.read(cx).value().to_string();
                        this.on_query_change(query, window, cx);
                    }
                }
                InputEvent::PressEnter { secondary, .. } if !state.read(cx).is_composing() => {
                    this.execute_selected(*secondary, window, cx);
                }
                _ => {}
            },
        );

        let sub_active = cx.observe_window_activation(window, |this, window, cx| {
            let state = cx.global::<AppState>().clone();
            let (visible, just_shown, in_blur_grace) = {
                let reg = state.windows.lock().unwrap();
                let shown = reg
                    .last_shown_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(320));
                let grace = reg
                    .last_shown_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(180));
                (reg.launcher_visible, shown, grace)
            };
            if window.is_window_active() {
                if this.active_tool.is_none() && this.onboarding.is_none() {
                    if !just_shown {
                        if this.query.trim().is_empty() {
                            this.results = state.engine.default_home_items();
                            this.selected = 0;
                            this.refresh_clipboard(cx);
                        }
                        this.sync_window_size(window, false, cx);
                    }
                    this.focus_search(window, cx);
                    cx.notify();
                }
            } else {
                let cfg = state.config();
                if visible
                    && !in_blur_grace
                    && cfg.hide_on_blur
                    && this.active_tool.is_none()
                    && this.onboarding.is_none()
                {
                    this.hide_self(false, false, window, cx);
                }
            }
        });

        let has_initial_tool = initial_tool.is_some();
        let show_onboarding =
            !has_initial_tool && !cx.global::<AppState>().config().onboarding_done;
        let mut subscriptions = vec![sub_input, sub_active];
        let onboarding = if show_onboarding {
            let ob = cx.new(views::OnboardingView::new);
            let sub_ob = cx.subscribe_in(&ob, window, |this, _, _: &OnboardingDone, w, cx| {
                this.onboarding = None;
                this.refresh_clipboard(cx);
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
            results: initial_results,
            selected: 0,
            active_tool: None,
            active_settings_view: None,
            onboarding,
            action_menu: None,
            qr_cache: None,
            tool_cache: ToolCache::default(),
            was_tool_mode: has_initial_tool,
            last_window_size: None,
            last_pointer_pos: None,
            suppress_query_change: false,
            clipboard_suggestion: None,
            dismissed_clipboard: None,
            clip_selected: false,
            pending_confirm_id: None,
            toast: ToastState::default(),
            search_gen: 0,
            async_cancel: Arc::new(AtomicBool::new(false)),
            _subscriptions: subscriptions,
        };

        if let Some(tool) = initial_tool {
            let any = view.resolve_cached_tool(&tool, window, cx);
            view.active_tool = Some((tool, any));
        } else if view.onboarding.is_none() {
            view.refresh_clipboard(cx);
        }
        view.sync_window_size(window, false, cx);
        if view.active_tool.is_none() && view.onboarding.is_none() {
            view.search_input.update(cx, |s, cx| s.focus(window, cx));
        }
        view
    }

    fn resolve_cached_tool(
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
            } => {
                if let Some(existing) = &self.tool_cache.crypto {
                    existing.update(cx, |c, cx| {
                        c.activate_tab(initial_tab, initial, initial_enc, window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::crypto::CryptoView::new(
                            initial_tab,
                            initial,
                            initial_enc,
                            true,
                            window,
                            cx,
                        )
                    });
                    self.tool_cache.crypto = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Files { initial_query } => {
                if let Some(existing) = &self.tool_cache.files {
                    existing.update(cx, |f, cx| {
                        if let Some(q) = initial_query {
                            f.set_query(q, window, cx);
                        } else {
                            f.focus_input(window, cx);
                        }
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::files::FileSearchView::new(initial_query, true, window, cx)
                    });
                    self.tool_cache.files = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Timestamp { initial } => {
                if let Some(existing) = &self.tool_cache.timestamp {
                    if let Some(val) = initial {
                        existing.update(cx, |t, cx| t.set_value(val, window, cx));
                    }
                    existing.clone().into()
                } else {
                    let entity = cx
                        .new(|cx| views::timestamp::TimestampView::new(initial, true, window, cx));
                    self.tool_cache.timestamp = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Regex { pattern, text } => {
                if let Some(existing) = &self.tool_cache.regex {
                    if pattern.is_some() || text.is_some() {
                        existing.update(cx, |r, cx| r.load(pattern, text, window, cx));
                    }
                    existing.clone().into()
                } else {
                    let entity =
                        cx.new(|cx| views::regex::RegexView::new(pattern, text, true, window, cx));
                    self.tool_cache.regex = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Diff {
                left,
                right,
                json_mode,
            } => {
                if let Some(existing) = &self.tool_cache.diff {
                    if left.is_some() || right.is_some() {
                        existing.update(cx, |d, cx| d.load(left, right, json_mode, window, cx));
                    }
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::diff::DiffView::new(left, right, json_mode, true, window, cx)
                    });
                    self.tool_cache.diff = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Settings => {
                // Always instantiate fresh so changes made in a standalone Settings window stay in sync.
                let entity = cx.new(|cx| views::settings::SettingsView::new(true, window, cx));
                self.active_settings_view = Some(entity.clone());
                entity.into()
            }
        }
    }

    fn home_tiles(&self, cx: &App) -> Vec<HomeTile> {
        let state = cx.global::<AppState>();
        let cfg = state.config();
        let mut tiles: Vec<HomeTile> = cfg
            .pinned_home_items
            .iter()
            .filter_map(|k| resolve_home_tile(k, state))
            .collect();
        if tiles.is_empty() {
            tiles = cfg
                .home_preset
                .default_pins()
                .iter()
                .filter_map(|k| resolve_home_tile(k, state))
                .collect();
        }
        tiles
    }

    fn recent_home_items(&self, cx: &App) -> Vec<SearchItem> {
        let state = cx.global::<AppState>();
        let pinned: std::collections::HashSet<String> =
            state.config().pinned_home_items.into_iter().collect();
        let mut out = Vec::new();
        for id in state.engine.top_frecency_ids(16) {
            if pinned.contains(&id) {
                continue;
            }
            let item = if id.starts_with("app:") {
                state.apps.item_by_id(&id)
            } else if id.starts_with("feat:") {
                state.engine.feature_item_by_id(&id)
            } else {
                None
            };
            if let Some(it) = item {
                if let Some(pk) = pin_key_for_item(&it)
                    && pinned.contains(&pk)
                {
                    continue;
                }
                if !out.iter().any(|x: &SearchItem| x.id == it.id) {
                    out.push(it);
                }
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }

    fn refresh_clipboard(&mut self, cx: &App) {
        let cfg = cx.global::<AppState>().config();
        if !cfg.clipboard_smart_detect || suntools_platform::is_clipboard_concealed() {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        if let Some(prev_app) = suntools_platform::previous_foreground_app_name()
            && cfg.ignored_clipboard_apps.iter().any(|ig| {
                !ig.trim().is_empty()
                    && (prev_app.eq_ignore_ascii_case(ig.trim())
                        || prev_app
                            .to_ascii_lowercase()
                            .contains(&ig.trim().to_ascii_lowercase()))
            })
        {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        let Some(raw) = read_clipboard_text_bounded(CLIPBOARD_MAX_BYTES) else {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        };
        if self.dismissed_clipboard.as_deref() == Some(raw.as_str()) {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        let next = detect_clipboard_suggestion(&raw);
        let changed = self
            .clipboard_suggestion
            .as_ref()
            .map(|s| s.raw_text.as_str())
            != next.as_ref().map(|s| s.raw_text.as_str());
        self.clipboard_suggestion = next;
        if self.clipboard_suggestion.is_some() {
            if changed {
                self.clip_selected = true;
            }
        } else {
            self.clip_selected = false;
        }
    }

    fn dismiss_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.clipboard_suggestion.take() {
            self.dismissed_clipboard = Some(s.raw_text);
        }
        self.clip_selected = false;
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    fn run_clipboard_action(
        &mut self,
        action: ClipAction,
        raw_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismissed_clipboard = Some(raw_text);
        self.clipboard_suggestion = None;
        self.clip_selected = false;
        match action {
            ClipAction::OpenJson(txt) => {
                self.open_tool(ActiveTool::Json { initial: Some(txt) }, window, cx);
            }
            ClipAction::OpenJwt(txt) => {
                self.open_tool(
                    ActiveTool::Crypto {
                        initial_tab: 3,
                        initial: Some(txt),
                        initial_enc: None,
                    },
                    window,
                    cx,
                );
            }
            ClipAction::OpenTimestamp(txt) => {
                self.open_tool(ActiveTool::Timestamp { initial: Some(txt) }, window, cx);
            }
            ClipAction::OpenUrlEncode(txt) => {
                self.open_tool(
                    ActiveTool::Crypto {
                        initial_tab: 0,
                        initial: Some(txt),
                        initial_enc: Some(EncodingKind::Url),
                    },
                    window,
                    cx,
                );
            }
            ClipAction::OpenUrl(url) => match suntools_platform::open_target(&url) {
                Ok(()) => self.hide_self(false, false, window, cx),
                Err(err) => {
                    self.sync_window_size(window, true, cx);
                    self.show_toast(ToastKind::Error, format!("打开链接失败：{err}"), cx);
                }
            },
            ClipAction::Copy(value) => match copy_text_to_clipboard(&value) {
                Ok(()) => {
                    self.dismissed_clipboard = Some(value.clone());
                    self.sync_window_size(window, true, cx);
                    self.show_toast(ToastKind::Success, format!("已复制 {value}"), cx);
                }
                Err(err) => {
                    self.sync_window_size(window, true, cx);
                    self.show_toast(ToastKind::Error, format!("复制失败：{err}"), cx);
                }
            },
        }
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reset_search_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_gen += 1;
        self.async_cancel.store(true, Ordering::Relaxed);
        self.async_cancel = Arc::new(AtomicBool::new(false));
        self.action_menu = None;
        self.pending_confirm_id = None;
        self.selected = 0;
        self.clip_selected = false;
        self.last_pointer_pos = None;
        self.toast = ToastState::default();
        self.results = cx.global::<AppState>().engine.default_home_items();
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
        if self.active_tool.is_none() && self.onboarding.is_none() {
            self.search_input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// Resets transient state when hiding the launcher. When `clear_tool_cache` is true
    /// (user explicitly clicked close on a workspace), embedded tool inputs are discarded too.
    pub fn prepare_for_hide(
        &mut self,
        clear_tool_cache: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        if clear_tool_cache {
            self.tool_cache = ToolCache::default();
        }
        cx.notify();
    }

    /// Prepares the launcher before showing so it always opens on a clean search surface
    /// with the exact right size (no flash of stale query or previous workspace).
    pub fn prepare_for_show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            self.sync_window_size(window, false, cx);
            cx.notify();
            return;
        }
        self.reset_search_state(window, cx);
        self.active_tool = None;
        self.active_settings_view = None;
        self.was_tool_mode = false;
        self.refresh_clipboard(cx);
        self.sync_window_size(window, false, cx);
        cx.notify();
    }

    fn hide_self(
        &mut self,
        restore_prev_focus: bool,
        clear_tool_cache: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_for_hide(clear_tool_cache, window, cx);
        window_manager::hide_launcher_current(window, restore_prev_focus, cx);
    }

    fn pointer_actually_moved(&mut self, pos: Point<Pixels>) -> bool {
        let moved = match self.last_pointer_pos {
            Some(prev) => {
                (f32::from(pos.x) - f32::from(prev.x)).hypot(f32::from(pos.y) - f32::from(prev.y))
                    >= 2.0
            }
            None => false,
        };
        self.last_pointer_pos = Some(pos);
        moved
    }

    fn sync_window_size(
        &mut self,
        window: &mut Window,
        allow_reposition: bool,
        cx: &mut Context<Self>,
    ) {
        let cfg = cx.global::<AppState>().config();
        let lw = window_manager::launcher_width(cx);
        let is_tool = self.active_tool.is_some();
        let mode_changed = is_tool != self.was_tool_mode;
        self.was_tool_mode = is_tool;

        let (w, h) = if self.onboarding.is_some() {
            (lw.max(660.0), ONBOARDING_HEIGHT)
        } else if is_tool {
            let th = cfg
                .default_tool_height
                .max(TOOL_DEFAULT_HEIGHT)
                .clamp(540.0, 780.0);
            (TOOL_WIDTH, th)
        } else if self.query.trim().is_empty() {
            let tile_count = self.home_tiles(cx).len();
            let rows = tile_count.div_ceil(HOME_COLS).max(1) as f32;
            let has_clip = self.clipboard_suggestion.is_some();
            let has_recent = !self.recent_home_items(cx).is_empty();
            let base = 56.0 + 34.0 + 32.0 + rows * 56.0 + (rows - 1.0) * 10.0;
            let clip_h = if has_clip { 68.0 } else { 0.0 };
            let recent_h = if has_recent { 58.0 } else { 0.0 };
            (lw, (base + clip_h + recent_h).clamp(210.0, 520.0))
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
            && let Some(raw) = raw_window_handle_of(window)
            && cx
                .global::<AppState>()
                .windows
                .lock()
                .unwrap()
                .launcher_visible
        {
            let center = mode_changed;
            let st = cx.global::<AppState>().clone();
            cx.foreground_executor()
                .spawn(async move {
                    if st.windows.lock().unwrap().launcher_visible {
                        suntools_platform::position_window_in_work_area(raw, center);
                    }
                    smol::Timer::after(Duration::from_millis(24)).await;
                    if st.windows.lock().unwrap().launcher_visible {
                        suntools_platform::position_window_in_work_area(raw, center);
                    }
                })
                .detach();
        }
    }

    fn clear_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.on_query_change(String::new(), window, cx);
        self.search_input.update(cx, |s, cx| s.focus(window, cx));
    }

    fn on_query_change(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.query = query.clone();
        self.pending_confirm_id = None;
        self.action_menu = None;
        self.search_gen += 1;
        let current_gen = self.search_gen;
        self.async_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.async_cancel = Arc::clone(&cancel);

        let engine = Arc::clone(&cx.global::<AppState>().engine);
        let fast = engine.search_fast(&query, &cancel);
        let has_exact_inline = fast
            .first()
            .is_some_and(|i| i.kind == ItemKind::Inline && i.score >= 2400.0);
        self.results = fast;
        self.selected = 0;
        self.scroll_handle.scroll_to_item(0);
        self.sync_window_size(window, true, cx);
        cx.notify();

        let trimmed = query.trim().to_string();
        let is_pure_calc_or_ts = has_exact_inline
            && (trimmed
                .chars()
                .any(|c| matches!(c, '+' | '*' | '/' | '^' | '%' | '('))
                || (matches!(trimmed.len(), 10 | 13)
                    && trimmed.bytes().all(|b| b.is_ascii_digit())));
        if trimmed.len() >= 2
            && trimmed.len() <= 200
            && !is_pure_calc_or_ts
            && !trimmed.starts_with('{')
            && !trimmed.starts_with('[')
            && !trimmed.starts_with("http://")
            && !trimmed.starts_with("https://")
        {
            let max_cfg = cx
                .global::<AppState>()
                .config()
                .max_file_results
                .clamp(5, 200);
            let file_cap = if has_exact_inline { 4 } else { max_cfg.min(24) };
            cx.spawn_in(window, async move |this, cx| {
                smol::Timer::after(Duration::from_millis(80)).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let cancel_bg = Arc::clone(&cancel);
                let mut io_hits = cx
                    .background_executor()
                    .spawn(async move { engine.search_async_io(&trimmed, &cancel_bg) })
                    .await;
                if cancel.load(Ordering::Relaxed) || io_hits.is_empty() {
                    return;
                }
                io_hits.truncate(file_cap);
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.search_gen != current_gen
                        || this.active_tool.is_some()
                        || !cx
                            .global::<AppState>()
                            .windows
                            .lock()
                            .unwrap()
                            .launcher_visible
                    {
                        return;
                    }
                    for hit in io_hits {
                        if !this.results.iter().any(|r| r.id == hit.id) {
                            this.results.push(hit);
                        }
                    }
                    this.results.sort_by(|a, b| {
                        b.score
                            .partial_cmp(&a.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    this.results.truncate(32);
                    this.sync_window_size(window, true, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn execute_home_action(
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

    fn execute_selected(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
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

    fn execute_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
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

    fn execute_item(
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

    fn open_tool(&mut self, tool: ActiveTool, window: &mut Window, cx: &mut Context<Self>) {
        self.active_settings_view = None;
        self.action_menu = None;
        self.pending_confirm_id = None;
        let view = self.resolve_cached_tool(&tool, window, cx);
        self.active_tool = Some((tool, view));
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tool = None;
        self.active_settings_view = None;
        self.reset_search_state(window, cx);
        self.refresh_clipboard(cx);
        self.sync_window_size(window, true, cx);
        self.focus_search(window, cx);
        cx.notify();
    }

    fn snapshot_tool(&self, mut tool: ActiveTool, cx: &App) -> ActiveTool {
        match tool {
            ActiveTool::Json { ref mut initial } => {
                if let Some(cached) = &self.tool_cache.json {
                    let txt = cached.read(cx).current_text(cx);
                    if !txt.is_empty() {
                        *initial = Some(txt);
                    }
                }
            }
            ActiveTool::Crypto {
                ref mut initial_tab,
                ref mut initial,
                ref mut initial_enc,
            } => {
                if let Some(cached) = &self.tool_cache.crypto {
                    let (tab, txt, enc) = cached.read(cx).snapshot(cx);
                    *initial_tab = tab;
                    *initial_enc = Some(enc);
                    if !txt.is_empty() {
                        *initial = Some(txt);
                    }
                }
            }
            ActiveTool::Files {
                ref mut initial_query,
            } => {
                if let Some(cached) = &self.tool_cache.files {
                    let q = cached.read(cx).current_query();
                    if !q.is_empty() {
                        *initial_query = Some(q);
                    }
                }
            }
            ActiveTool::Timestamp { ref mut initial } => {
                if let Some(cached) = &self.tool_cache.timestamp {
                    let v = cached.read(cx).current_value(cx);
                    if !v.is_empty() {
                        *initial = Some(v);
                    }
                }
            }
            ActiveTool::Regex {
                ref mut pattern,
                ref mut text,
            } => {
                if let Some(cached) = &self.tool_cache.regex {
                    let (p, t) = cached.read(cx).snapshot(cx);
                    if !p.is_empty() {
                        *pattern = Some(p);
                    }
                    if !t.is_empty() {
                        *text = Some(t);
                    }
                }
            }
            ActiveTool::Diff {
                ref mut left,
                ref mut right,
                ref mut json_mode,
            } => {
                if let Some(cached) = &self.tool_cache.diff {
                    let (l, r, jm) = cached.read(cx).snapshot(cx);
                    *json_mode = jm;
                    if !l.is_empty() {
                        *left = Some(l);
                    }
                    if !r.is_empty() {
                        *right = Some(r);
                    }
                }
            }
            ActiveTool::Settings => {}
        }
        tool
    }

    fn detach_active_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((tool, _)) = self.active_tool.take() {
            self.active_settings_view = None;
            let tool = self.snapshot_tool(tool, cx);
            window_manager::open_detached_tool(tool, cx);
            self.hide_self(false, false, window, cx);
        }
    }

    fn open_action_menu(&mut self, item: SearchItem, cx: &mut Context<Self>) {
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

        self.action_menu = Some(ActionMenuState {
            item,
            options,
            selected: 0,
        });
        cx.notify();
    }

    fn run_action_option(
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

    fn ensure_qr_preview(&mut self, text: &str) -> Option<(image::RgbaImage, Arc<RenderImage>)> {
        if let Some((cached_txt, rgba, render)) = &self.qr_cache
            && cached_txt == text
        {
            return Some((rgba.clone(), Arc::clone(render)));
        }
        let rgba = suntools_tools::qr_tool::generate_qr_rgba(text, 6, 2).ok()?;
        let render = rgba_to_render_image(&rgba);
        self.qr_cache = Some((text.to_string(), rgba.clone(), Arc::clone(&render)));
        Some((rgba, render))
    }

    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.read(cx).is_composing() {
            return;
        }
        if self.action_menu.is_some() {
            self.action_menu = None;
            cx.notify();
            return;
        }
        if self.pending_confirm_id.is_some() {
            self.pending_confirm_id = None;
            cx.notify();
            return;
        }
        if self.active_tool.is_some() {
            self.close_tool(window, cx);
            return;
        }
        if !self.query.is_empty() {
            self.clear_query(window, cx);
            return;
        }
        self.hide_self(true, false, window, cx);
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
            let count = self.home_tiles(cx).len();
            if count == 0 {
                return;
            }
            let has_clip = self.clipboard_suggestion.is_some();
            match key {
                "left" => {
                    if self.clip_selected {
                        self.clip_selected = false;
                        self.selected = count - 1;
                    } else {
                        self.selected = (self.selected + count - 1) % count;
                    }
                }
                "right" => {
                    if self.clip_selected {
                        self.clip_selected = false;
                        self.selected = 0;
                    } else {
                        self.selected = (self.selected + 1) % count;
                    }
                }
                "down" => {
                    if self.clip_selected {
                        self.clip_selected = false;
                        self.selected = 0;
                    } else if self.selected + HOME_COLS < count {
                        self.selected += HOME_COLS;
                    } else if has_clip {
                        self.clip_selected = true;
                    } else {
                        self.selected %= HOME_COLS.min(count);
                    }
                }
                "up" => {
                    if self.clip_selected {
                        self.clip_selected = false;
                        self.selected = count.saturating_sub(HOME_COLS);
                    } else if self.selected >= HOME_COLS {
                        self.selected -= HOME_COLS;
                    } else if has_clip {
                        self.clip_selected = true;
                    } else {
                        let last_row_start = ((count - 1) / HOME_COLS) * HOME_COLS;
                        self.selected =
                            (last_row_start + (self.selected % HOME_COLS)).min(count - 1);
                    }
                }
                _ => return,
            }
            cx.notify();
            return;
        }

        let len = self.results.len() as isize;
        if len == 0 {
            return;
        }
        let delta = match key {
            "up" => -1,
            "down" => 1,
            _ => return,
        };
        self.pending_confirm_id = None;
        let next = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.selected = next;
        self.scroll_handle.scroll_to_item(next);
        cx.notify();
    }

    #[inline(never)]
    fn render_workspace(
        &self,
        tool: &ActiveTool,
        tool_view: AnyView,
        shot_hotkey: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_key = match tool {
            ActiveTool::Json { .. } => "json",
            ActiveTool::Crypto { initial_tab: 0, .. } => "encode",
            ActiveTool::Crypto { initial_tab: 1, .. } => "hash",
            ActiveTool::Crypto { initial_tab: 2, .. } => "cipher",
            ActiveTool::Crypto { .. } => "jwt",
            ActiveTool::Files { .. } => "files",
            ActiveTool::Timestamp { .. } => "timestamp",
            ActiveTool::Regex { .. } => "regex",
            ActiveTool::Diff { .. } => "diff",
            ActiveTool::Settings => "settings",
        };
        let is_settings = matches!(tool, ActiveTool::Settings);
        let mod_key = if cfg!(target_os = "macos") {
            "⌘K"
        } else {
            "Ctrl+K"
        };

        let nav_item = |id: &'static str,
                        key: &'static str,
                        label: &'static str,
                        icon: LucideIcon,
                        tint_hex: u32,
                        badge: Option<String>| {
            let active = active_key == key;
            let hover_bg = p.surface_hover;
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .bg(if active {
                    p.sidebar_active
                } else {
                    Hsla::transparent_black()
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .child(Icon::new(icon).size(px(15.)).text_color(if active {
                            Hsla::from(rgb(tint_hex))
                        } else {
                            p.text_muted
                        }))
                        .child(
                            div()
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
                            .font_family(font_mono())
                            .text_size(px(10.))
                            .text_color(p.text_placeholder)
                            .child(b),
                    )
                })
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

        let state_shot = cx.global::<AppState>().clone();
        let shot_short = shot_hotkey.replace(" + ", "+");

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
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(52.))
                            .px(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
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
                            div()
                                .id("sb-search-jump")
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(30.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .bg(p.field_bg)
                                .border_1()
                                .border_color(p.border)
                                .hover({
                                    let h = p.fill_secondary;
                                    move |s| s.bg(h)
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.close_tool(w, cx);
                                }))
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
                                    0xF59E0B,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "json" {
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
                                    0xF43F5E,
                                    Some(shot_short),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.hide_self(false, false, w, cx);
                                    state_shot.emit(AppEvent::StartScreenshot);
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-files",
                                    "files",
                                    "文件搜索",
                                    LucideIcon::FolderSearch,
                                    0x3B82F6,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "files" {
                                        t.open_tool(
                                            ActiveTool::Files {
                                                initial_query: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-ts",
                                    "timestamp",
                                    "时间戳",
                                    LucideIcon::Clock,
                                    0xA855F7,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "timestamp" {
                                        t.open_tool(ActiveTool::Timestamp { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(section("开发工具", 12.0))
                            .child(
                                nav_item(
                                    "nav-regex",
                                    "regex",
                                    "正则测试",
                                    LucideIcon::Regex,
                                    0x8B5CF6,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "regex" {
                                        t.open_tool(
                                            ActiveTool::Regex {
                                                pattern: None,
                                                text: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-diff",
                                    "diff",
                                    "文本 / JSON 对比",
                                    LucideIcon::FileDiff,
                                    0x0EA5E9,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "diff" {
                                        t.open_tool(
                                            ActiveTool::Diff {
                                                left: None,
                                                right: None,
                                                json_mode: false,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(section("加解密", 14.0))
                            .child(
                                nav_item(
                                    "nav-enc",
                                    "encode",
                                    "编解码",
                                    LucideIcon::KeyRound,
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "encode" {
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
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "hash" {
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
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "cipher" {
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
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "jwt" {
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
                            ),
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
                                    0x9CA3AF,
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
                            .top(px(12.))
                            .right(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(!is_settings, |el| {
                                el.child(
                                    div().w(px(1.)).h(px(16.)).mr(px(4.)).bg(p.border_subtle),
                                )
                                .child(
                                    with_tip(
                                        apple_icon_btn(
                                            "stage-detach",
                                            LucideIcon::ExternalLink,
                                            &p,
                                        ),
                                        "独立窗口打开",
                                    )
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.detach_active_tool(w, cx);
                                    })),
                                )
                            })
                            .child(
                                with_tip(apple_icon_btn("stage-hide", LucideIcon::X, &p), "关闭")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.hide_self(false, true, w, cx);
                                    })),
                            ),
                    ),
            )
    }

    #[inline(never)]
    fn render_clipboard_banner(
        &self,
        s: &ClipboardSuggestion,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_sel = self.clip_selected;
        let primary = s.primary.clone();
        let raw_primary = s.raw_text.clone();
        let secondary = s.secondary.clone();
        let raw_secondary = s.raw_text.clone();
        let sec_label = s.secondary_label;
        let swatch = s.swatch_hex.as_deref();
        let hover_bg = p.row_selected_bg;
        let (badge_lbl, tone) = s.badge;
        let (badge_fg, badge_bg) = match tone {
            BadgeTone::Brand => (p.brand_text, p.brand_soft),
            BadgeTone::Success => (p.success, p.success_soft),
            BadgeTone::Danger => (p.danger, p.danger_soft),
        };

        div()
            .id("clip-banner")
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(58.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(if is_sel { p.brand_border } else { p.border })
            .bg(if is_sel { p.row_selected_bg } else { p.surface })
            .when(!is_sel, |el| el.hover(move |st| st.bg(hover_bg)))
            .cursor_pointer()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.pointer_actually_moved(ev.position) && !this.clip_selected {
                    this.clip_selected = true;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.run_clipboard_action(primary.clone(), raw_primary.clone(), w, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .flex_1()
                    .min_w_0()
                    .child(render_item_badge_sized(
                        34.,
                        ItemKind::SmartTool,
                        Some(s.icon_name),
                        swatch,
                        p.is_dark,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .whitespace_nowrap()
                                            .child(s.title.clone()),
                                    )
                                    .child(status_badge(badge_lbl, badge_fg, badge_bg)),
                            )
                            .child(
                                div()
                                    .font_family(font_mono())
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(s.preview.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when_some(sec_label.zip(secondary), |el, (lbl, act)| {
                        el.child(apple_filled_btn("clip-sec", lbl, &p).on_click(cx.listener(
                            move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_action(
                                    act.clone(),
                                    raw_secondary.clone(),
                                    w,
                                    cx,
                                );
                            },
                        )))
                    })
                    .child(apple_primary_btn("clip-pri", s.primary_label, &p).on_click(
                        cx.listener({
                            let act = s.primary.clone();
                            let raw = s.raw_text.clone();
                            move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_action(act.clone(), raw.clone(), w, cx);
                            }
                        }),
                    ))
                    .child(
                        with_tip(apple_icon_btn("clip-dismiss", LucideIcon::X, &p), "忽略")
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.dismiss_clipboard(w, cx);
                            })),
                    ),
            )
    }

    #[inline(never)]
    fn render_home_body(&self, shot_hotkey: &str, p: Palette, cx: &mut Context<Self>) -> Div {
        let tiles = self.home_tiles(cx);
        let tile_count = tiles.len();
        let selected = self.selected.min(tile_count.saturating_sub(1));
        let shot_short = shot_hotkey.replace(" + ", "+");
        let row_count = tile_count.div_ceil(HOME_COLS);
        let recent = self.recent_home_items(cx);

        let mut grid_rows = Vec::with_capacity(row_count);
        for row_idx in 0..row_count {
            let start = row_idx * HOME_COLS;
            let end = (start + HOME_COLS).min(tile_count);
            let mut row_el = div().flex().items_stretch().gap(px(10.));
            for (offset, tile) in tiles[start..end].iter().enumerate() {
                let i = start + offset;
                let is_sel = !self.clip_selected && i == selected;
                let hover_bg = p.row_selected_bg;
                let shortcut_tag: Option<String> = if matches!(tile.action, HomeAction::Screenshot)
                {
                    Some(shot_short.clone())
                } else if is_sel {
                    Some("↵".into())
                } else {
                    None
                };
                let act = tile.action.clone();
                row_el = row_el.child(
                    div()
                        .id(("home-tile", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .flex_1()
                        .min_w_0()
                        .h(px(56.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if is_sel { p.brand_border } else { p.border })
                        .bg(if is_sel { p.row_selected_bg } else { p.surface })
                        .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                        .cursor_pointer()
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if this.pointer_actually_moved(ev.position)
                                && (this.clip_selected || this.selected != i)
                            {
                                this.clip_selected = false;
                                this.selected = i;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.execute_home_action(act.clone(), w, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .flex_1()
                                .min_w_0()
                                .child(render_item_badge_with_path(
                                    34.,
                                    tile.kind,
                                    Some(&tile.icon_name),
                                    tile.icon_path.as_deref(),
                                    None,
                                    p.is_dark,
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(tile.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_2XS + 0.5))
                                                .text_color(p.text_muted)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(tile.caption.clone()),
                                        ),
                                ),
                        )
                        .when_some(shortcut_tag, |el, tag| el.child(kbd_chip(tag, &p))),
                );
            }
            for _ in (end - start)..HOME_COLS {
                row_el = row_el.child(div().flex_1());
            }
            grid_rows.push(row_el);
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .py(px(16.))
            .gap(px(12.))
            .when_some(self.clipboard_suggestion.as_ref(), |el, s| {
                el.child(self.render_clipboard_banner(s, p, cx))
            })
            .child(div().flex().flex_col().gap(px(10.)).children(grid_rows))
            .when(!recent.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .pt(px(2.))
                        .child(section_label("最近使用", &p))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .overflow_hidden()
                                .children(recent.into_iter().enumerate().map(|(ri, item)| {
                                    let it_click = item.clone();
                                    let hover_bg = p.surface_hover;
                                    div()
                                        .id(("recent-item", ri))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .min_w_0()
                                        .h(px(28.))
                                        .px(px(8.))
                                        .max_w(px(136.))
                                        .rounded(px(7.))
                                        .bg(p.surface)
                                        .border_1()
                                        .border_color(p.border_subtle)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |t, _, w, cx| {
                                            t.execute_item(it_click.clone(), false, w, cx);
                                        }))
                                        .child(render_item_badge_with_path(
                                            18.,
                                            item.kind,
                                            item.icon.as_deref(),
                                            item.icon_path.as_deref(),
                                            None,
                                            p.is_dark,
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .text_color(p.text_secondary)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(item.title),
                                        )
                                })),
                        ),
                )
            })
    }

    #[inline(never)]
    fn render_search_body(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        if self.results.is_empty() {
            let q_display: String = if self.query.trim().chars().count() > 24 {
                format!(
                    "{}…",
                    self.query.trim().chars().take(24).collect::<String>()
                )
            } else {
                self.query.trim().to_string()
            };
            return div().flex_1().min_h_0().child(
                EmptyState::new(
                    EmptyStateKind::NoResults,
                    EmptyStateSize::Row,
                    LucideIcon::Search,
                    format!("没有匹配「{q_display}」的结果"),
                )
                .action(
                    apple_pill_chip("clear-search", "清空搜索", false, &p).on_click(cx.listener(
                        |this, _, w, cx| {
                            this.clear_query(w, cx);
                        },
                    )),
                )
                .render(&p),
            );
        }

        let selected = self.selected.min(self.results.len() - 1);
        let pending_confirm = self.pending_confirm_id.clone();
        let selected_item = self.results[selected].clone();

        let rows: Vec<AnyElement> = self
            .results
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_sel = idx == selected;
                let item_clone = item.clone();
                let swatch = item.payload.get("color").and_then(|v| v.as_str());
                let hover_bg = p.surface_hover;
                let inline_badge = item
                    .inline_result
                    .as_ref()
                    .filter(|v| v.trim() != item.title.trim())
                    .cloned();
                div()
                    .id(("result-row", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .mx(px(8.))
                    .my(px(1.5))
                    .rounded(px(RADIUS_ITEM - 2.))
                    .border_1()
                    .border_color(if is_sel {
                        p.row_selected_border
                    } else {
                        Hsla::transparent_black()
                    })
                    .bg(if is_sel {
                        p.row_selected_bg
                    } else {
                        Hsla::transparent_black()
                    })
                    .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                    .cursor_pointer()
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if this.pointer_actually_moved(ev.position) && this.selected != idx {
                            this.selected = idx;
                            this.pending_confirm_id = None;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener({
                            let it_ctx = item.clone();
                            move |this, _, _, cx| {
                                this.selected = idx;
                                this.open_action_menu(it_ctx.clone(), cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        let secondary = match ev {
                            ClickEvent::Mouse(m) => m.down.modifiers.secondary(cx),
                            _ => false,
                        };
                        this.execute_item(item_clone.clone(), secondary, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_1()
                            .min_w_0()
                            .child(render_item_badge_with_path(
                                28.,
                                item.kind,
                                item.icon.as_deref(),
                                item.icon_path.as_deref(),
                                swatch,
                                p.is_dark,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(TEXT_BASE))
                                            .font_weight(if is_sel {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(p.text)
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(item.title.clone()),
                                    )
                                    .when_some(item.subtitle.clone(), |el, sub| {
                                        el.child(
                                            div()
                                                .text_size(px(TEXT_2XS))
                                                .text_color(p.text_muted)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(sub),
                                        )
                                    }),
                            ),
                    )
                    .when_some(inline_badge, |el, val| {
                        el.child(
                            div()
                                .font_family(font_mono())
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.brand_text)
                                .max_w(px(100.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(val),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        // Right-hand preview inspector
        let is_confirm = pending_confirm.as_deref() == Some(selected_item.id.as_str());
        let swatch = selected_item.payload.get("color").and_then(|v| v.as_str());
        let qr_text = selected_item
            .payload
            .get("qr_text")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let qr_rendered = qr_text.as_deref().and_then(|t| self.ensure_qr_preview(t));
        let exec_item = selected_item.clone();
        let preview =
            if let Some((qr_rgba, qr_img)) = qr_rendered {
                let qr_cp = qr_rgba.clone();
                let qr_save = qr_rgba;
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(20.))
                    .gap(px(10.))
                    .child(status_badge("二维码预览", p.brand_text, p.brand_soft))
                    .child(
                        div()
                            .p(px(10.))
                            .rounded(px(10.))
                            .bg(rgb(0xFFFFFF))
                            .border_1()
                            .border_color(p.border)
                            .child(img(qr_img).size(px(176.)).object_fit(ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_muted)
                            .text_center()
                            .max_w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(compact_snippet(qr_text.as_deref().unwrap_or(""), 36)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(apple_primary_btn("qr-cp", "复制图片", &p).on_click(
                                cx.listener(move |t, _, _, cx| {
                                    if copy_image_to_clipboard(&qr_cp).is_ok() {
                                        t.show_toast(ToastKind::Success, "已复制二维码图片", cx);
                                    }
                                }),
                            ))
                            .child(apple_filled_btn("qr-save", "保存 PNG", &p).on_click(
                                cx.listener(move |t, _, w, cx| {
                                    let img = qr_save.clone();
                                    set_native_topmost(w, false);
                                    let rx = spawn_native_dialog(move || {
                                        rfd::FileDialog::new()
                                            .set_file_name("SunTools_QR.png")
                                            .add_filter("PNG", &["png"])
                                            .save_file()
                                    });
                                    let _ = t;
                                    cx.spawn_in(w, async move |_, cx| {
                                        let picked = rx.recv().await.ok().flatten();
                                        let _ = cx.update(|w, _| set_native_topmost(w, true));
                                        if let Some(path) = picked {
                                            let _ = suntools_capture::save_rgba(&img, &path);
                                        }
                                    })
                                    .detach();
                                }),
                            )),
                    )
            } else if let Some(inline) = selected_item.inline_result.clone() {
                let big_size = if inline.chars().count() <= 14 {
                    28.0
                } else if inline.chars().count() <= 24 {
                    19.0
                } else {
                    14.5
                };
                let caption = if selected_item.title.trim() == inline.trim() {
                    selected_item
                        .subtitle
                        .clone()
                        .unwrap_or_else(|| selected_item.title.clone())
                } else {
                    selected_item.title.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(20.))
                    .gap(px(10.))
                    .when(swatch.is_some(), |el| {
                        el.child(render_item_badge_sized(
                            56.,
                            selected_item.kind,
                            selected_item.icon.as_deref(),
                            swatch,
                            p.is_dark,
                        ))
                    })
                    .child(status_badge(
                        kind_label(selected_item.kind),
                        p.brand_text,
                        p.brand_soft,
                    ))
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(big_size))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .text_center()
                            .max_w_full()
                            .overflow_hidden()
                            .child(inline),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(p.text_muted)
                            .text_center()
                            .child(caption),
                    )
                    .child(
                        apple_primary_btn("prev-copy", "复制结果", &p)
                            .mt(px(4.))
                            .px(px(16.))
                            .on_click(cx.listener(move |t, _, w, cx| {
                                t.execute_item(exec_item.clone(), false, w, cx);
                            })),
                    )
                    .when_some(
                        selected_item
                            .payload
                            .get("tailwind")
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string),
                        |el, tw| {
                            let hex_v = selected_item
                                .payload
                                .get("hex")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let rgb_v = selected_item
                                .payload
                                .get("rgb")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let hsl_v = selected_item
                                .payload
                                .get("hsl")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let pairs =
                                [("HEX", hex_v), ("RGB", rgb_v), ("HSL", hsl_v), ("TW", tw)];
                            el.child(
                                div()
                                    .mt(px(8.))
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .p(px(8.))
                                    .rounded(px(8.))
                                    .bg(p.field_bg)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .children(pairs.into_iter().map(|(k, v)| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_2XS))
                                            .child(div().text_color(p.text_muted).child(k))
                                            .child(div().text_color(p.text_secondary).child(v))
                                    })),
                            )
                        },
                    )
            } else {
                let btn_lbl = if is_confirm {
                    "再次确认执行"
                } else if selected_item.kind == ItemKind::System {
                    "执行命令"
                } else {
                    "打开"
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(22.))
                    .gap(px(8.))
                    .child(render_item_badge_with_path(
                        52.,
                        selected_item.kind,
                        selected_item.icon.as_deref(),
                        selected_item.icon_path.as_deref(),
                        swatch,
                        p.is_dark,
                    ))
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .text_center()
                            .max_w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(selected_item.title.clone()),
                    )
                    .child(status_badge(
                        kind_label(selected_item.kind),
                        p.text_muted,
                        p.fill_tertiary,
                    ))
                    .when_some(selected_item.subtitle.clone(), |el, sub| {
                        el.child(
                            div()
                                .mt(px(2.))
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted)
                                .text_center()
                                .max_w_full()
                                .overflow_hidden()
                                .child(sub),
                        )
                    })
                    .when(is_confirm, |el| {
                        el.child(status_badge(
                            "危险操作：再按 ↵ 确认",
                            p.danger,
                            p.danger_soft,
                        ))
                    })
                    .child(
                        apple_primary_btn("prev-open", btn_lbl, &p)
                            .mt(px(6.))
                            .px(px(18.))
                            .on_click(cx.listener(move |t, _, w, cx| {
                                t.execute_item(exec_item.clone(), false, w, cx);
                            })),
                    )
            };

        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("results-scroll")
                    .flex_1()
                    .min_w(px(300.))
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .py(px(8.))
                    .border_r_1()
                    .border_color(p.border_subtle)
                    .children(rows),
            )
            .child(div().w(px(292.)).flex_shrink_0().h_full().child(preview))
    }
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = cx.global::<AppState>().clone();
        let cfg = state.config();
        let file_status = state.files.status();
        let is_home = self.query.trim().is_empty();
        let primary_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let shot_hotkey = AppConfig::display_hotkey(&cfg.screenshot_hotkey);

        let content: AnyElement = if let Some(ob) = &self.onboarding {
            ob.clone().into_any_element()
        } else if let Some((tool, tool_view)) = &self.active_tool {
            let tool_clone = tool.clone();
            let view_clone = tool_view.clone();
            self.render_workspace(&tool_clone, view_clone, &shot_hotkey, p, cx)
                .into_any_element()
        } else {
            let state_shot = state.clone();
            let selected_item = if !is_home {
                self.results.get(self.selected).cloned()
            } else {
                None
            };
            let enter_verb = if is_home && self.clip_selected {
                self.clipboard_suggestion
                    .as_ref()
                    .map(|s| s.primary_label)
                    .unwrap_or("打开")
            } else {
                match selected_item.as_ref().map(|i| i.kind) {
                    Some(ItemKind::Inline) => "复制",
                    Some(ItemKind::System) => "执行",
                    _ => "打开",
                }
            };
            let is_file_selected = selected_item
                .as_ref()
                .is_some_and(|i| i.kind == ItemKind::File);
            let now_ts = Local::now().timestamp().to_string();
            let now_ts_cp = now_ts.clone();
            let ts_hover = p.fill_secondary;

            div()
                .flex()
                .flex_col()
                .size_full()
                // Crisp 56px search header
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(56.))
                        .px(px(16.))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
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
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Input::new(&self.search_input)
                                        .appearance(false)
                                        .cleanable(true),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    with_tip(
                                        icon_label_btn(
                                            "quick-shot",
                                            LucideIcon::Scissors,
                                            "截图",
                                            &p,
                                        ),
                                        format!("屏幕截图 ({shot_hotkey})"),
                                    )
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.hide_self(false, false, w, cx);
                                        state_shot.emit(AppEvent::StartScreenshot);
                                    })),
                                )
                                .child(
                                    with_tip(
                                        apple_icon_btn("quick-settings", LucideIcon::Settings, &p),
                                        format!("设置 ({primary_key}+,)"),
                                    )
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.open_tool(ActiveTool::Settings, w, cx);
                                    })),
                                ),
                        ),
                )
                .child(if is_home {
                    self.render_home_body(&shot_hotkey, p, cx)
                } else {
                    self.render_search_body(p, cx)
                })
                // Compact 34px footer bar with clickable live Unix timestamp
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(34.))
                        .px(px(14.))
                        .bg(p.sidebar)
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .text_size(px(TEXT_2XS + 0.5))
                        .text_color(p.text_muted)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    with_tip(
                                        div()
                                            .id("footer-ts")
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .h(px(22.))
                                            .px(px(7.))
                                            .rounded(px(5.))
                                            .hover(move |s| s.bg(ts_hover))
                                            .cursor_pointer(),
                                        "点击复制当前 Unix 秒时间戳",
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            if copy_text_to_clipboard(&now_ts_cp).is_ok() {
                                                this.dismissed_clipboard = Some(now_ts_cp.clone());
                                                this.show_toast(
                                                    ToastKind::Success,
                                                    format!("已复制 {now_ts_cp}"),
                                                    cx,
                                                );
                                            }
                                        },
                                    ))
                                    .child(div().size(px(6.)).rounded_full().bg(p.success))
                                    .child(
                                        div()
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_2XS + 0.5))
                                            .text_color(p.text_secondary)
                                            .child(now_ts),
                                    ),
                                )
                                .when(file_status.indexing, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .child(Spinner::new().xsmall())
                                            .child(format!("索引中 {}", file_status.indexed_count)),
                                    )
                                })
                                .when(!file_status.indexing && file_status.indexed_count > 0, |el| {
                                    el.child(
                                        div()
                                            .text_color(p.text_placeholder)
                                            .child(format!("· {} 文件", file_status.indexed_count)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_3))
                                .when(is_home, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(kbd_chip("↑↓←→", &p))
                                            .child("移动"),
                                    )
                                })
                                .when(is_home || !self.results.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(kbd_chip("↵", &p))
                                            .child(enter_verb),
                                    )
                                })
                                .when(!is_home && !self.results.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(kbd_chip(format!("{primary_key}K"), &p))
                                            .child("动作"),
                                    )
                                })
                                .when(is_file_selected, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(kbd_chip(format!("{primary_key}↵"), &p))
                                            .child("定位"),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(kbd_chip("Esc", &p))
                                        .child(if is_home { "隐藏" } else { "清空" }),
                                ),
                        ),
                )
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
            .when(cfg!(target_os = "macos"), |el| {
                el.border_1().border_color(p.border_strong)
            })
            .text_color(p.text)
            .overflow_hidden()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // Let embedded SettingsView consume every key while recording a hotkey (including Esc / Ctrl+K).
                if let Some(ref sv) = this.active_settings_view
                    && sv.read(cx).is_recording()
                {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    this.handle_escape(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.onboarding.is_some() {
                    return;
                }
                if ev.keystroke.modifiers.secondary(cx) && key == "," {
                    this.open_tool(ActiveTool::Settings, window, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.active_tool.is_none()
                    && ev.keystroke.modifiers.secondary(cx)
                    && key.eq_ignore_ascii_case("k")
                {
                    if this.action_menu.is_some() {
                        this.action_menu = None;
                        cx.notify();
                    } else if let Some(item) = this.results.get(this.selected).cloned()
                        && !this.query.trim().is_empty()
                    {
                        this.open_action_menu(item, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if this.active_tool.is_some() {
                    if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("k") {
                        this.close_tool(window, cx);
                        cx.stop_propagation();
                    } else if ev.keystroke.modifiers.secondary(cx)
                        && key.eq_ignore_ascii_case("d")
                        && !matches!(this.active_tool, Some((ActiveTool::Settings, _)))
                    {
                        this.detach_active_tool(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.search_input.read(cx).is_composing() {
                    return;
                }
                let empty_query = this.query.is_empty();
                match key {
                    "up" | "down" => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "left" | "right" if empty_query => {
                        this.move_selection(key, cx);
                        cx.stop_propagation();
                    }
                    "tab" => {
                        if empty_query
                            || this
                                .results
                                .get(this.selected)
                                .is_some_and(SearchItem::opens_tool_view)
                        {
                            this.execute_selected(false, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" | "6" if ev.keystroke.modifiers.alt => {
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
                el.child(
                    div()
                        .id("action-menu-backdrop")
                        .absolute()
                        .inset_0()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|t, _, _, cx| {
                                t.action_menu = None;
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .id("action-menu-panel")
                                .absolute()
                                .right(px(14.))
                                .bottom(px(42.))
                                .w(px(236.))
                                .flex()
                                .flex_col()
                                .p(px(5.))
                                .rounded(px(RADIUS_ITEM + 1.))
                                .bg(p.surface_raised)
                                .border_1()
                                .border_color(p.border_strong)
                                .shadow(floating_shadow(&p))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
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
                                        .h(px(30.))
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
                                })),
                        ),
                )
            })
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, toast_top, &p))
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

fn hex_to_rgb_label(hex: &str) -> Option<String> {
    let body = hex.strip_prefix('#')?;
    let (r, g, b) = match body.len() {
        3 | 4 => {
            let expand = |i: usize| u8::from_str_radix(&body[i..=i].repeat(2), 16).ok();
            (expand(0)?, expand(1)?, expand(2)?)
        }
        6 | 8 => (
            u8::from_str_radix(&body[0..2], 16).ok()?,
            u8::from_str_radix(&body[2..4], 16).ok()?,
            u8::from_str_radix(&body[4..6], 16).ok()?,
        ),
        _ => return None,
    };
    Some(format!("rgb({r}, {g}, {b})"))
}

fn detect_clipboard_suggestion(raw: &str) -> Option<ClipboardSuggestion> {
    if raw.len() > CLIPBOARD_MAX_BYTES {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(kind) = detect_smart_kind(trimmed).into_iter().next() {
        match kind {
            SmartMatchKind::Json => {
                return Some(ClipboardSuggestion {
                    title: format!("JSON · {}", format_bytes(trimmed.len() as u64)),
                    badge: ("剪贴板", BadgeTone::Brand),
                    preview: compact_snippet(trimmed, 56),
                    primary_label: "格式化",
                    secondary_label: None,
                    icon_name: "braces",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenJson(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::Jwt => {
                let badge = match decode_jwt(trimmed).ok().and_then(|j| j.is_expired) {
                    Some(true) => ("已过期", BadgeTone::Danger),
                    Some(false) => ("有效期内", BadgeTone::Success),
                    None => ("剪贴板", BadgeTone::Brand),
                };
                return Some(ClipboardSuggestion {
                    title: "JWT Token".into(),
                    badge,
                    preview: compact_snippet(trimmed, 48),
                    primary_label: "解析",
                    secondary_label: None,
                    icon_name: "key-round",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenJwt(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::TimestampSeconds(sec) => {
                let snap = timestamp::from_unix_seconds(sec)?;
                let rel = timestamp::relative_time_zh(snap.seconds, Local::now().timestamp());
                return Some(ClipboardSuggestion {
                    title: snap.local_str.clone(),
                    badge: ("剪贴板 · 秒", BadgeTone::Brand),
                    preview: format!("{trimmed} · {rel}"),
                    primary_label: "复制时间",
                    secondary_label: Some("转换工具"),
                    icon_name: "clock",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(snap.local_str),
                    secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
                });
            }
            SmartMatchKind::TimestampMillis(ms) => {
                let snap = timestamp::from_unix_millis(ms)?;
                let rel = timestamp::relative_time_zh(snap.seconds, Local::now().timestamp());
                return Some(ClipboardSuggestion {
                    title: snap.local_str.clone(),
                    badge: ("剪贴板 · 毫秒", BadgeTone::Brand),
                    preview: format!("{trimmed} · {rel}"),
                    primary_label: "复制时间",
                    secondary_label: Some("转换工具"),
                    icon_name: "clock",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(snap.local_str),
                    secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
                });
            }
            SmartMatchKind::HexColor => {
                let upper = trimmed.to_uppercase();
                let rgb_str = hex_to_rgb_label(&upper);
                let (primary_label, primary_val, sec_label, sec_act) = match rgb_str.clone() {
                    Some(rgb) => (
                        "复制 RGB",
                        rgb,
                        Some("复制 HEX"),
                        Some(ClipAction::Copy(upper.clone())),
                    ),
                    None => ("复制色值", upper.clone(), None, None),
                };
                return Some(ClipboardSuggestion {
                    title: upper.clone(),
                    badge: ("剪贴板 · 颜色", BadgeTone::Brand),
                    preview: rgb_str.unwrap_or_else(|| upper.clone()),
                    primary_label,
                    secondary_label: sec_label,
                    icon_name: "palette",
                    swatch_hex: Some(upper),
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(primary_val),
                    secondary: sec_act,
                });
            }
            SmartMatchKind::Url => {
                return Some(ClipboardSuggestion {
                    title: "网页链接".into(),
                    badge: ("剪贴板", BadgeTone::Brand),
                    preview: compact_snippet(trimmed, 46),
                    primary_label: "打开链接",
                    secondary_label: Some("URL 编解码"),
                    icon_name: "globe",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenUrl(trimmed.to_string()),
                    secondary: Some(ClipAction::OpenUrlEncode(trimmed.to_string())),
                });
            }
        }
    }

    // Date string like `2026-12-18` or `2026-12-18 09:30:00` -> instant Unix seconds copy
    if (8..=32).contains(&trimmed.len())
        && trimmed.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && (trimmed.contains('-') || trimmed.contains('/'))
        && !trimmed.contains('\n')
        && let Ok(snap) = timestamp::parse_date_string(trimmed)
    {
        let secs = snap.seconds.to_string();
        return Some(ClipboardSuggestion {
            title: secs.clone(),
            badge: ("剪贴板 · 日期", BadgeTone::Brand),
            preview: format!("{} → Unix 秒", snap.local_str),
            primary_label: "复制时间戳",
            secondary_label: Some("转换工具"),
            icon_name: "clock",
            swatch_hex: None,
            raw_text: raw.to_string(),
            primary: ClipAction::Copy(secs),
            secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
        });
    }

    if let Some(res) = calculator::evaluate_inline(trimmed) {
        return Some(ClipboardSuggestion {
            title: format!("= {}", res.value),
            badge: ("剪贴板 · 计算", BadgeTone::Brand),
            preview: compact_snippet(trimmed, 46),
            primary_label: "复制结果",
            secondary_label: None,
            icon_name: "calculator",
            swatch_hex: None,
            raw_text: raw.to_string(),
            primary: ClipAction::Copy(res.value),
            secondary: None,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{BadgeTone, CLIPBOARD_MAX_BYTES, ClipAction, detect_clipboard_suggestion};

    #[test]
    fn detects_clipboard_kinds_and_skips_plain_text() {
        let j = detect_clipboard_suggestion(r#"{"a":1,"b":"ok"}"#).unwrap();
        assert_eq!(j.icon_name, "braces");
        assert!(matches!(j.primary, ClipAction::OpenJson(_)));

        let jwt = detect_clipboard_suggestion(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIiwiZXhwIjoxMDAwMDAwMDAwfQ.sig",
        )
        .unwrap();
        assert!(matches!(jwt.primary, ClipAction::OpenJwt(_)));
        assert_eq!(jwt.badge, ("已过期", BadgeTone::Danger));

        let ts = detect_clipboard_suggestion("1700000000").unwrap();
        assert!(matches!(ts.primary, ClipAction::Copy(_)));
        assert!(matches!(ts.secondary, Some(ClipAction::OpenTimestamp(_))));

        let date = detect_clipboard_suggestion("2026-12-18").unwrap();
        assert!(matches!(date.primary, ClipAction::Copy(_)));

        let col = detect_clipboard_suggestion("#0071e3").unwrap();
        assert_eq!(col.preview, "rgb(0, 113, 227)");
        assert_eq!(col.primary, ClipAction::Copy("rgb(0, 113, 227)".into()));
        assert_eq!(col.secondary, Some(ClipAction::Copy("#0071E3".into())));

        let url = detect_clipboard_suggestion("https://example.com/a?b=1").unwrap();
        assert!(matches!(url.primary, ClipAction::OpenUrl(_)));
        assert!(matches!(url.secondary, Some(ClipAction::OpenUrlEncode(_))));

        let calc = detect_clipboard_suggestion("(12 + 8) * 3").unwrap();
        assert_eq!(calc.primary, ClipAction::Copy("60".into()));

        assert!(detect_clipboard_suggestion("-42").is_none());
        assert!(detect_clipboard_suggestion("hello world").is_none());
        assert!(detect_clipboard_suggestion(&"a".repeat(CLIPBOARD_MAX_BYTES + 1)).is_none());
    }
}
