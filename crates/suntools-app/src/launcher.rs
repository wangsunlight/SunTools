use crate::icons::{kind_label, render_item_badge};
use crate::state::{ActiveTool, AppEvent, AppState, copy_text_to_clipboard};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, FONT_MONO, Palette, RADIUS_CHIP, RADIUS_ITEM,
    RADIUS_SHELL, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_LG, TEXT_MD, TEXT_SM,
    TEXT_XS, ToastKind, ToastState, active_row_shadow, kbd_chip, render_toast_overlay,
    section_label, status_badge,
};
use crate::views;
use crate::window_manager::{self, LAUNCHER_WIDTH, TOOL_WIDTH};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use suntools_core::AppConfig;
use suntools_platform::SystemAction;
use suntools_plugin::{ItemKind, SearchItem};

pub struct LauncherView {
    search_input: Entity<InputState>,
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    query: String,
    results: Vec<SearchItem>,
    selected: usize,
    active_tool: Option<(ActiveTool, AnyView)>,
    pending_confirm_id: Option<String>,
    toast: ToastState,
    search_gen: u64,
    async_cancel: Arc<AtomicBool>,
    _subscriptions: Vec<Subscription>,
}

impl LauncherView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索工具、应用、文件，或粘贴 JSON / 时间戳 / 算式")
        });
        let focus_handle = cx.focus_handle();

        let initial_results = cx.global::<AppState>().engine.default_home_items();

        let sub_input = cx.subscribe_in(
            &search_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let query = state.read(cx).value().to_string();
                    this.on_query_change(query, window, cx);
                }
                InputEvent::PressEnter { secondary, .. } if !state.read(cx).is_composing() => {
                    this.execute_selected(*secondary, window, cx);
                }
                _ => {}
            },
        );

        let sub_active = cx.observe_window_activation(window, |this, window, cx| {
            let state = cx.global::<AppState>().clone();
            if window.is_window_active() {
                if this.active_tool.is_none() {
                    this.search_input.update(cx, |s, cx| s.focus(window, cx));
                }
            } else {
                let cfg = state.config();
                let visible = state.windows.lock().unwrap().launcher_visible;
                if visible && cfg.hide_on_blur && this.active_tool.is_none() {
                    window_manager::hide_launcher(false, cx);
                }
            }
        });

        let view = Self {
            search_input,
            focus_handle,
            scroll_handle: ScrollHandle::new(),
            query: String::new(),
            results: initial_results,
            selected: 0,
            active_tool: None,
            pending_confirm_id: None,
            toast: ToastState::default(),
            search_gen: 0,
            async_cancel: Arc::new(AtomicBool::new(false)),
            _subscriptions: vec![sub_input, sub_active],
        };
        view.sync_window_size(window, cx);
        view.search_input.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(4100)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sync_window_size(&self, window: &mut Window, cx: &App) {
        let cfg = cx.global::<AppState>().config();
        let (w, h) = if self.active_tool.is_some() {
            (TOOL_WIDTH, cfg.default_tool_height.clamp(464.0, 760.0))
        } else {
            let header = 56.0;
            let footer = 36.0;
            let body = if self.results.is_empty() {
                64.0
            } else {
                let rows = self.results.len().clamp(1, 7) as f32;
                let section = if self.query.trim().is_empty() {
                    28.0
                } else {
                    0.0
                };
                8.0 + section + rows * 52.0
            };
            (LAUNCHER_WIDTH, header + body + footer)
        };
        window.resize(size(px(w), px(h)));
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
        self.search_gen += 1;
        let current_gen = self.search_gen;
        self.async_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.async_cancel = Arc::clone(&cancel);

        let engine = Arc::clone(&cx.global::<AppState>().engine);
        let fast = engine.search_fast(&query, &cancel);
        self.results = fast;
        self.selected = 0;
        self.scroll_handle.scroll_to_item(0);
        self.sync_window_size(window, cx);
        cx.notify();

        let trimmed = query.trim().to_string();
        if trimmed.len() >= 2 && trimmed.len() <= 200 && !trimmed.starts_with('{') {
            cx.spawn_in(window, async move |this, cx| {
                smol::Timer::after(Duration::from_millis(85)).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let cancel_bg = Arc::clone(&cancel);
                let io_hits = cx
                    .background_executor()
                    .spawn(async move { engine.search_async_io(&trimmed, &cancel_bg) })
                    .await;
                if cancel.load(Ordering::Relaxed) || io_hits.is_empty() {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.search_gen != current_gen || this.active_tool.is_some() {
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
                    this.results.truncate(40);
                    this.sync_window_size(window, cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn execute_selected(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tool.is_some() {
            return;
        }
        let Some(item) = self.results.get(self.selected).cloned() else {
            return;
        };
        self.execute_item(item, secondary, window, cx);
    }

    fn execute_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_tool.is_some() {
            return;
        }
        if let Some(item) = self.results.get(idx).cloned() {
            self.selected = idx;
            self.execute_item(item, false, window, cx);
        }
    }

    fn copy_selected_quick(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = self.results.get(self.selected).cloned() else {
            return false;
        };
        let text = item
            .inline_result
            .or_else(|| {
                item.payload
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
            .or_else(|| {
                item.payload
                    .get("open")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            });
        let Some(text) = text else {
            return false;
        };
        match copy_text_to_clipboard(&text) {
            Ok(()) => self.show_toast(ToastKind::Success, "已复制", cx),
            Err(err) => self.show_toast(ToastKind::Error, format!("{err}"), cx),
        }
        true
    }

    fn execute_item(
        &mut self,
        item: SearchItem,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<AppState>().clone();

        if let Some(val) = item.inline_result.clone() {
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

        if item.plugin_id == "builtin.screenshot" {
            state.engine.record_use(&item.id);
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
                    Ok(()) => window_manager::hide_launcher(false, cx),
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
                // Inline confirmation directly on the row (Tip 016).
                self.pending_confirm_id = Some(item.id.clone());
                cx.notify();
                return;
            }
            self.pending_confirm_id = None;
            if let Ok(action) = serde_json::from_value::<SystemAction>(action_val.clone()) {
                state.engine.record_use(&item.id);
                match suntools_platform::execute_system_action(action) {
                    Ok(()) => window_manager::hide_launcher(false, cx),
                    Err(err) => self.show_toast(ToastKind::Error, format!("执行失败：{err}"), cx),
                }
            }
            return;
        }

        if let Some(target) = item.payload.get("open").and_then(|v| v.as_str()) {
            state.engine.record_use(&item.id);
            match suntools_platform::open_target(target) {
                Ok(()) => window_manager::hide_launcher(false, cx),
                Err(err) => self.show_toast(ToastKind::Error, format!("启动失败：{err}"), cx),
            }
        }
    }

    fn open_tool(&mut self, tool: ActiveTool, window: &mut Window, cx: &mut Context<Self>) {
        let view = views::build_tool_view(&tool, window, cx);
        self.active_tool = Some((tool, view));
        self.sync_window_size(window, cx);
        cx.notify();
    }

    fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tool = None;
        self.sync_window_size(window, cx);
        self.search_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn detach_active_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((tool, _)) = self.active_tool.take() {
            self.sync_window_size(window, cx);
            window_manager::open_detached_tool(tool, cx);
            window_manager::hide_launcher(false, cx);
            cx.notify();
        }
    }

    fn handle_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.read(cx).is_composing() {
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
        window_manager::hide_launcher(true, cx);
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.active_tool.is_some() || self.results.is_empty() {
            return;
        }
        self.pending_confirm_id = None;
        let len = self.results.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len) as usize;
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
        let is_home = self.query.trim().is_empty();
        let primary_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };
        let shot_hotkey = AppConfig::display_hotkey(&cfg.screenshot_hotkey);

        let content: AnyElement = if let Some((tool, tool_view)) = &self.active_tool {
            let title = tool.title();
            let view_clone = tool_view.clone();
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    // Draggable Tool Header (48px on 4px grid)
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(48.))
                        .px(px(SPACE_3))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .bg(p.surface)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Button::new("back-btn")
                                        .ghost()
                                        .small()
                                        .icon(LucideIcon::ArrowLeft)
                                        .label("返回")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_tool(window, cx);
                                        })),
                                )
                                .child(div().w(px(1.)).h(px(16.)).bg(p.border))
                                .child(
                                    div()
                                        .text_size(px(TEXT_MD))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text)
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Button::new("detach-btn")
                                        .ghost()
                                        .small()
                                        .icon(LucideIcon::ExternalLink)
                                        .label("分离窗口")
                                        .tooltip(format!("{primary_key} + D"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.detach_active_tool(window, cx);
                                        })),
                                )
                                .child(kbd_chip(format!("{primary_key}D"), &p)),
                        ),
                )
                .child(div().flex_1().min_h_0().overflow_hidden().child(view_clone))
                .into_any_element()
        } else {
            let selected = self.selected;
            let pending_confirm = self.pending_confirm_id.clone();
            let distinct_kinds: HashSet<u8> = self
                .results
                .iter()
                .map(|r| match r.kind {
                    ItemKind::Inline => 0,
                    ItemKind::SmartTool => 1,
                    ItemKind::Tool => 2,
                    ItemKind::App => 3,
                    ItemKind::File => 4,
                    ItemKind::System => 5,
                })
                .collect();
            let show_kind_labels = !is_home && distinct_kinds.len() > 1;
            let selected_item = self.results.get(selected).cloned();

            let rows: Vec<AnyElement> = if self.results.is_empty() {
                let q_display: String = if self.query.trim().chars().count() > 24 {
                    format!(
                        "{}…",
                        self.query.trim().chars().take(24).collect::<String>()
                    )
                } else {
                    self.query.trim().to_string()
                };
                vec![
                    EmptyState::new(
                        EmptyStateKind::NoResults,
                        EmptyStateSize::Row,
                        LucideIcon::Search,
                        format!("没有匹配「{q_display}」的结果"),
                    )
                    .action(
                        Button::new("clear-search")
                            .ghost()
                            .small()
                            .label("清空搜索")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_query(window, cx);
                            })),
                    )
                    .render(&p)
                    .into_any_element(),
                ]
            } else {
                let mut list = Vec::with_capacity(self.results.len() + 1);
                if is_home {
                    list.push(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(24.))
                            .px(px(SPACE_4))
                            .mb(px(SPACE_1))
                            .child(section_label("常用工具", &p))
                            .into_any_element(),
                    );
                }
                for (idx, item) in self.results.iter().enumerate() {
                    let is_sel = idx == selected;
                    let is_confirm = pending_confirm.as_deref() == Some(item.id.as_str());
                    let item_clone = item.clone();
                    let swatch = item.payload.get("color").and_then(|v| v.as_str());

                    let right_slot: AnyElement = if is_confirm {
                        status_badge("再次按 ↵ 确认", p.danger, p.danger_soft).into_any_element()
                    } else if let Some(inline) = &item.inline_result {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(
                                div()
                                    .px(px(SPACE_2))
                                    .py(px(SPACE_1))
                                    .rounded(px(RADIUS_CHIP))
                                    .border_1()
                                    .border_color(p.brand_border)
                                    .bg(p.brand_soft)
                                    .text_color(p.brand_text)
                                    .text_size(px(TEXT_SM))
                                    .font_family(FONT_MONO)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .max_w(px(260.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(inline.clone()),
                            )
                            .when(is_sel, |el| el.child(kbd_chip("↵", &p)))
                            .into_any_element()
                    } else if item.kind == ItemKind::SmartTool {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(status_badge("智能推荐", p.brand_text, p.brand_soft))
                            .when(is_sel, |el| el.child(kbd_chip("↵", &p)))
                            .into_any_element()
                    } else if is_home && item.plugin_id == "builtin.screenshot" {
                        kbd_chip(shot_hotkey.clone(), &p).into_any_element()
                    } else if is_sel {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .when(show_kind_labels, |el| {
                                el.child(
                                    div()
                                        .text_size(px(TEXT_XS))
                                        .text_color(p.text_muted)
                                        .child(kind_label(item.kind)),
                                )
                            })
                            .child(kbd_chip("↵", &p))
                            .into_any_element()
                    } else if show_kind_labels {
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(p.text_muted)
                            .child(kind_label(item.kind))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    };

                    list.push(
                        div()
                            .id(("result-row", idx))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_3))
                            .h(px(48.))
                            .px(px(SPACE_2))
                            .mx(px(SPACE_2))
                            .my(px(2.))
                            .rounded(px(RADIUS_ITEM))
                            .border_1()
                            .border_color(if is_sel {
                                p.border
                            } else {
                                Hsla::transparent_black()
                            })
                            .bg(if is_sel {
                                p.surface_active
                            } else {
                                Hsla::transparent_black()
                            })
                            .when(is_sel, |el| el.shadow(active_row_shadow(&p)))
                            .when(!is_sel, |el| el.hover(|s| s.bg(p.surface_hover)))
                            .cursor_pointer()
                            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                if this.selected != idx {
                                    this.selected = idx;
                                    this.pending_confirm_id = None;
                                    cx.notify();
                                }
                            }))
                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                let secondary = match ev {
                                    ClickEvent::Mouse(m) => m.down.modifiers.secondary(cx),
                                    _ => false,
                                };
                                this.execute_item(item_clone.clone(), secondary, window, cx);
                            }))
                            // Subtle active indicator bar
                            .when(is_sel, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .left(px(0.))
                                        .top(px(14.))
                                        .w(px(3.))
                                        .h(px(20.))
                                        .rounded_full()
                                        .bg(p.brand),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_3))
                                    .flex_1()
                                    .min_w_0()
                                    .pl(px(SPACE_1))
                                    .child(render_item_badge(
                                        item.kind,
                                        item.icon.as_deref(),
                                        swatch,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.))
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(px(TEXT_BASE + 0.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(item.title.clone()),
                                            )
                                            .when_some(item.subtitle.clone(), |el, sub| {
                                                el.child(
                                                    div()
                                                        .text_size(px(TEXT_SM - 0.5))
                                                        .text_color(if is_sel {
                                                            p.text_secondary
                                                        } else {
                                                            p.text_muted
                                                        })
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .child(sub),
                                                )
                                            }),
                                    ),
                            )
                            .child(div().flex_shrink_0().pr(px(SPACE_1)).child(right_slot))
                            .into_any_element(),
                    );
                }
                list
            };

            let state_shot = state.clone();
            let state_set = state.clone();

            let enter_verb = match selected_item.as_ref().map(|i| i.kind) {
                Some(ItemKind::Inline) => "复制",
                Some(ItemKind::System) => "执行",
                _ => "打开",
            };
            let is_file_selected = selected_item
                .as_ref()
                .is_some_and(|i| i.kind == ItemKind::File);

            div()
                .flex()
                .flex_col()
                .size_full()
                .child(
                    // Command Input Bar (56px on 4px grid)
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .h(px(56.))
                        .px(px(SPACE_4))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .bg(p.surface)
                        .child(
                            Icon::new(LucideIcon::Search)
                                .size(px(17.))
                                .text_color(p.brand)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .ml(px(-4.))
                                .text_size(px(TEXT_LG - 0.5))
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
                                .gap(px(SPACE_1))
                                .child(
                                    Button::new("quick-shot")
                                        .ghost()
                                        .small()
                                        .icon(LucideIcon::Scissors)
                                        .tooltip(format!("屏幕截图 ({shot_hotkey})"))
                                        .on_click(move |_, _, _| {
                                            state_shot.emit(AppEvent::StartScreenshot);
                                        }),
                                )
                                .child(
                                    Button::new("quick-settings")
                                        .ghost()
                                        .small()
                                        .icon(LucideIcon::Settings)
                                        .tooltip(format!("设置 ({primary_key} + ,)"))
                                        .on_click(move |_, _, _| {
                                            state_set.emit(AppEvent::OpenSettings);
                                        }),
                                ),
                        ),
                )
                .child(
                    // Scrollable Results List
                    div()
                        .id("results-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll_handle)
                        .pt(px(SPACE_2))
                        .pb(px(SPACE_1))
                        .children(rows),
                )
                .child(
                    // Contextual Draggable Footer Bar (36px on 4px grid)
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(36.))
                        .px(px(SPACE_4))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .bg(p.surface)
                        .text_size(px(TEXT_XS))
                        .text_color(p.text_muted)
                        .on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move();
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .child(Icon::new(LucideIcon::Sun).size(px(13.)).text_color(p.brand))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_secondary)
                                        .child("SunTools"),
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
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_3))
                                .when(!self.results.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .child(kbd_chip("↵", &p))
                                            .child(enter_verb),
                                    )
                                })
                                .when(is_file_selected, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .child(kbd_chip(format!("{primary_key}↵"), &p))
                                            .child("定位"),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_1))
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
            68.0
        };
        let shell_radius = if cfg!(target_os = "macos") {
            RADIUS_SHELL
        } else {
            // Windows 11 DWMWA_WINDOW_CORNER_PREFERENCE rounds the outer frame cleanly with shadow.
            0.0
        };

        div()
            .id("suntools-launcher-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .rounded(px(shell_radius))
            .when(cfg!(target_os = "macos"), |el| {
                el.border_1().border_color(p.border)
            })
            .bg(if cfg!(target_os = "macos") {
                p.canvas.opacity(0.94)
            } else {
                p.canvas
            })
            .text_color(p.text)
            .overflow_hidden()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                if key == "escape" {
                    this.handle_escape(window, cx);
                    cx.stop_propagation();
                    return;
                }
                if ev.keystroke.modifiers.secondary(cx) && key == "," {
                    cx.global::<AppState>().emit(AppEvent::OpenSettings);
                    cx.stop_propagation();
                    return;
                }
                if this.active_tool.is_some() {
                    if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("d") {
                        this.detach_active_tool(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.search_input.read(cx).is_composing() {
                    return;
                }
                match key {
                    "up" => {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                    }
                    "down" => {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                    }
                    "tab" => {
                        if this
                            .results
                            .get(this.selected)
                            .is_some_and(SearchItem::opens_tool_view)
                        {
                            this.execute_selected(false, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    "c" | "C" if ev.keystroke.modifiers.secondary(cx) => {
                        if this.query.is_empty() && this.copy_selected_quick(cx) {
                            cx.stop_propagation();
                        }
                    }
                    "1" | "2" | "3" | "4" | "5" if ev.keystroke.modifiers.alt => {
                        if let Ok(n) = key.parse::<usize>() {
                            this.execute_index(n - 1, window, cx);
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            }))
            .child(content)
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
