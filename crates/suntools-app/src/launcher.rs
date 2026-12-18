mod actions;
mod clipboard;
mod home;
mod search;
mod workspace;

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
    index_progress: crate::ui::IndexProgress,
    search_gen: u64,
    saving_qr: bool,
    detaching: bool,
    searching: bool,
    selection_moved: bool,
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
                        if query != this.query {
                            this.on_query_change(query, window, cx);
                        }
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
                    && !this.saving_qr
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
            index_progress: Default::default(),
            search_gen: 0,
            saving_qr: false,
            detaching: false,
            searching: false,
            selection_moved: false,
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
        self.searching = false;
        self.selection_moved = false;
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

    fn is_composing(&self, cx: &App) -> bool {
        match self.active_tool.as_ref().map(|(tool, _)| tool) {
            None => self.search_input.read(cx).is_composing(),
            Some(ActiveTool::Json { .. }) => self
                .tool_cache
                .json
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Files { .. }) => self
                .tool_cache
                .files
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Timestamp { .. }) => self
                .tool_cache
                .timestamp
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Regex { .. }) => self
                .tool_cache
                .regex
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Diff { .. }) => self
                .tool_cache
                .diff
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Crypto { .. }) => self
                .tool_cache
                .crypto
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
            Some(ActiveTool::Settings) => self
                .active_settings_view
                .as_ref()
                .is_some_and(|e| e.read(cx).is_composing(cx)),
        }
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

        let height: f32 = self.scroll_handle.bounds().size.height.into();
        let Some(next) = crate::ui::result_index(
            self.selected,
            self.results.len(),
            key,
            (height / 47.) as usize,
        ) else {
            return;
        };
        self.pending_confirm_id = None;
        self.selection_moved = true;
        self.selected = next;
        self.scroll_handle.scroll_to_item(next);
        cx.notify();
    }
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = cx.global::<AppState>().clone();
        let cfg = state.config();
        let file_status = state.files.status();
        self.index_progress
            .watch(file_status.indexing && self.active_tool.is_none(), cx);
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
            let enter_verb = if self.action_menu.is_some() {
                "执行"
            } else if self.pending_confirm_id.is_some() {
                "确认"
            } else if is_home && self.clip_selected {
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
            let update_badge = state.updater.visible_badge(cfg.skipped_version.as_deref());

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
                                            let now_ts_cp=Local::now().timestamp().to_string();
                                            if copy_text_to_clipboard(&now_ts_cp).is_ok() {
                                                this.dismissed_clipboard = Some(now_ts_cp.clone());
                                                this.show_toast(
                                                    ToastKind::Success,
                                                    format!("已复制 {now_ts_cp}"),
                                                    cx,
                                                );
                                            } else {this.show_toast(ToastKind::Error,"复制失败，请重试",cx);}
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
                                .when(file_status.incomplete && !file_status.indexing,|el| {
                                    el.child(with_tip(crate::ui::apple_ghost_btn("index-hint","索引不完整",&p),"点击查看索引设置")
                                    .on_click(cx.listener(|t,_,w,cx|t.open_index_settings(w,cx))))
                                })
                                .when(!file_status.indexing && !file_status.incomplete && file_status.indexed_count > 0, |el| {
                                    el.child(
                                        div()
                                            .text_color(p.text_placeholder)
                                            .child(format!("· {} 文件", file_status.indexed_count)),
                                    )
                                })
                                .when_some(update_badge, |el, label| {
                                    el.child(
                                        with_tip(
                                            crate::ui::apple_ghost_btn("footer-update", label, &p)
                                                .h(px(22.))
                                                .px(px(7.))
                                                .text_size(px(TEXT_2XS + 0.5))
                                                .text_color(p.brand_text),
                                            "点击查看版本更新",
                                        )
                                        .on_click(cx.listener(|t, _, w, cx| {
                                            t.open_tool(ActiveTool::Settings, w, cx);
                                        })),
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
                                        .child(if self.action_menu.is_some()||self.pending_confirm_id.is_some(){"取消"}else if is_home { "隐藏" } else { "清空" }),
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
            // GPUI resolves text input bindings before raw key-down listeners.
            // Handle single-line navigation without stealing tabs from editors.
            .when(self.active_tool.is_none() && self.onboarding.is_none(),|el|el
                .capture_action(cx.listener(|t,_:&gpui_kit::base::input::IndentInline,w,cx|{
                    if t.is_composing(cx){return;}
                    if t.action_menu.is_some(){
                        t.move_selection("down",cx);
                    }else if t.query.is_empty() || t.results.get(t.selected).is_some_and(SearchItem::opens_tool_view){
                        t.execute_selected(false,w,cx);
                    }else{return;}
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|t,_:&gpui_kit::base::input::OutdentInline,_,cx|{
                    if t.action_menu.is_some() && !t.is_composing(cx){t.move_selection("up",cx);cx.stop_propagation();}
                }))
                .capture_action(cx.listener(|t,_:&gpui_kit::base::input::MovePageUp,_,cx|{
                    if !t.is_composing(cx){t.move_selection("pageup",cx);cx.stop_propagation();}
                }))
                .capture_action(cx.listener(|t,_:&gpui_kit::base::input::MovePageDown,_,cx|{
                    if !t.is_composing(cx){t.move_selection("pagedown",cx);cx.stop_propagation();}
                })))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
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
                        this.search_input
                            .update(cx, |s, cx| s.select_all(window, cx));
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
                if this.action_menu.is_some() {
                    match key {
                        "tab" => this.move_selection(
                            if ev.keystroke.modifiers.shift {
                                "up"
                            } else {
                                "down"
                            },
                            cx,
                        ),
                        "up" | "down" => this.move_selection(key, cx),
                        "enter" => this.execute_selected(false, window, cx),
                        _ => {}
                    }
                    cx.stop_propagation();
                    return;
                }
                let empty_query = this.query.is_empty();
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
                            cx.listener(|t, _, w, cx| {
                                t.action_menu = None;
                                t.focus_search(w, cx);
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

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    #[test]
    fn keyboard_opens_tool_and_escape_restores_query() {
        let mut app = app();
        let (view, cx) = render(&mut app, |window, cx| {
            super::LauncherView::new(None, window, cx)
        });
        cx.simulate_input("diff");
        cx.update(|_, cx| assert_eq!(view.read(cx).query, "diff"));
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(matches!(
                view.read(cx).active_tool,
                Some((crate::state::ActiveTool::Diff { .. }, _))
            ))
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(view.read(cx).active_tool.is_none());
            assert_eq!(view.read(cx).query, "diff");
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).query.is_empty()));
    }

    #[test]
    fn tab_stays_in_action_menu_and_escape_cancels_it() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| super::LauncherView::new(None, w, cx));
        cx.simulate_input("diff");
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
            assert_eq!(t.query, "diff");
        });
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn index_hint_opens_search_and_escape_collapses_the_list_first() {
        use gpui_kit::test::TestWindowExt;
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| super::LauncherView::new(None, w, cx));
        cx.update(|w, cx| view.update(cx, |v, cx| v.open_index_settings(w, cx)));
        cx.update(|w, cx| {
            w.click("ignored-dirs", cx);
            let settings = view
                .read(cx)
                .active_settings_view
                .as_ref()
                .unwrap()
                .read(cx);
            assert!(settings.has_expanded_list());
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            let settings = view
                .read(cx)
                .active_settings_view
                .as_ref()
                .unwrap()
                .read(cx);
            assert!(!settings.has_expanded_list());
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).active_tool.is_none()));
    }
}
