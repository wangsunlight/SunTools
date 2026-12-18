use crate::state::{AppState, copy_text_to_clipboard, format_bytes, rgba_to_render_image};
use crate::ui::{
    DelayedLoader, EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_CHIP, RADIUS_ITEM,
    SPACE_1, SPACE_2, SPACE_4, SPACE_5, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind,
    ToastState, active_row_shadow, apple_field_shell, apple_filled_btn, apple_ghost_btn,
    apple_pill_chip, apple_primary_btn, apple_tool_header, file_list_skeleton, font_mono,
    preview_skeleton, render_toast_overlay, status_badge, surface_card,
};
use chrono::{DateTime, Local, Utc};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use suntools_platform::FileEntry;

enum PreviewContent {
    None,
    Text(String),
    Image {
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    },
    Unsupported(String),
}

const EXT_CHIPS: [&str; 5] = ["md", "pdf", "rs", "json", "png"];

pub struct FileSearchView {
    embedded: bool,
    query_input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    query: String,
    active_ext: Option<&'static str>,
    results: Vec<FileEntry>,
    selected: usize,
    preview: PreviewContent,
    search_loader: DelayedLoader,
    preview_loader: DelayedLoader,
    toast: ToastState,
    index_progress: crate::ui::IndexProgress,
    search_gen: u64,
    preview_gen: u64,
    preview_task: Option<Task<()>>,
    cancel: Arc<AtomicBool>,
    _sub: Subscription,
}

impl FileSearchView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.query_input.read(cx).is_composing()
    }

    pub fn new(
        initial_query: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let init = initial_query.unwrap_or_default();
        let query_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入文件名、拼音或 *.ext…")
                .default_value(init.clone())
        });

        let sub = cx.subscribe_in(
            &query_input,
            window,
            |this, state, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    let value = state.read(cx).value().to_string();
                    if value == this.query {
                        return;
                    }
                    this.query = value;
                    this.run_search(window, cx);
                }
                InputEvent::PressEnter { secondary, .. } if !state.read(cx).is_composing() => {
                    if let Some(entry) = this.results.get(this.selected).cloned() {
                        let res = if *secondary {
                            suntools_platform::reveal_in_file_manager(&entry.path)
                        } else {
                            suntools_platform::open_target(&entry.path.to_string_lossy())
                        };
                        if let Err(err) = res {
                            this.show_toast(ToastKind::Error, format!("操作失败：{err}"), cx);
                        }
                    }
                }
                _ => {}
            },
        );

        let mut view = Self {
            embedded,
            query_input,
            scroll_handle: ScrollHandle::new(),
            query: init.clone(),
            active_ext: None,
            results: Vec::new(),
            selected: 0,
            preview: PreviewContent::None,
            search_loader: DelayedLoader::default(),
            preview_loader: DelayedLoader::default(),
            toast: ToastState::default(),
            index_progress: Default::default(),
            search_gen: 0,
            preview_gen: 0,
            preview_task: None,
            cancel: Arc::new(AtomicBool::new(false)),
            _sub: sub,
        };
        if !init.trim().is_empty() {
            view.run_search(window, cx);
        }
        view.query_input.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    pub fn set_query(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.active_ext = None;
        self.query = query.clone();
        self.query_input
            .update(cx, |s, cx| s.set_value(query, window, cx));
        self.run_search(window, cx);
        self.query_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let raw = self.query_input.read(cx).value().to_string();
        let ext = self.active_ext;
        Box::new(move |window, cx| {
            cx.new(|cx| {
                let mut view = Self::new(Some(raw), false, window, cx);
                if ext.is_some() {
                    view.active_ext = ext;
                    view.run_search(window, cx);
                }
                view
            })
            .into()
        })
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2800)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn effective_query(&self) -> String {
        let base = self.query.trim();
        match self.active_ext {
            Some(ext) if !base.is_empty() => format!("{base} *.{ext}"),
            Some(ext) => format!("*.{ext}"),
            None => base.to_string(),
        }
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_ext = None;
        self.query.clear();
        self.query_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.run_search(window, cx);
        self.focus_input(window, cx);
    }

    fn move_selection(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.query_input.read(cx).is_composing() {
            return;
        }
        let height: f32 = self.scroll_handle.bounds().size.height.into();
        let Some(index) = crate::ui::result_index(
            self.selected,
            self.results.len(),
            key,
            (height / 47.) as usize,
        ) else {
            return;
        };
        if index != self.selected {
            self.selected = index;
            self.scroll_handle.scroll_to_item(index);
            self.load_preview(cx);
            cx.notify();
        }
        cx.stop_propagation();
    }

    fn copy_path(&mut self, cx: &mut Context<Self>) {
        if let Some(entry) = self.results.get(self.selected) {
            match copy_text_to_clipboard(&entry.path.to_string_lossy()) {
                Ok(()) => self.show_toast(ToastKind::Success, "已复制文件路径", cx),
                Err(_) => self.show_toast(ToastKind::Error, "复制失败，请重试", cx),
            }
        }
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_gen += 1;
        let current_gen = self.search_gen;
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);

        let full_query = self.effective_query();
        // Enter must never open a hit from the previous query.
        self.results.clear();
        self.selected = 0;
        self.reset_preview();
        cx.notify();
        if full_query.is_empty() {
            self.search_loader.reset();
            return;
        }

        let load_tok = self.search_loader.begin();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, cx| {
                if this.search_loader.on_delay_elapsed(load_tok) {
                    cx.notify();
                }
            });
        })
        .detach();

        let engine = Arc::clone(&cx.global::<AppState>().files);
        let max = cx
            .global::<AppState>()
            .config()
            .max_file_results
            .clamp(5, 200);
        cx.spawn_in(window, async move |this, cx| {
            let staged = engine.needs_second_pass(&full_query);
            for &preview in if staged {
                &[true, false][..]
            } else {
                &[false][..]
            } {
                let delay = if staged && !preview { 150 } else { 60 };
                smol::Timer::after(Duration::from_millis(delay)).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let c_bg = cancel.clone();
                let engine = engine.clone();
                let query = full_query.clone();
                let hits = cx
                    .background_executor()
                    .spawn(async move {
                        if preview {
                            engine.prefix_hits(&query, max, &c_bg)
                        } else {
                            engine.search(&query, max, &c_bg)
                        }
                    })
                    .await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if preview && hits.is_empty() {
                    continue;
                }
                let complete = hits.len() >= max;
                let _ = this.update(cx, |this, cx| {
                    if this.search_gen != current_gen {
                        return;
                    }
                    if let Some(rem) = this.search_loader.finish(load_tok) {
                        cx.spawn(async move |this, cx| {
                            smol::Timer::after(rem).await;
                            let _ = this.update(cx, |this, cx| {
                                if this.search_loader.hide_if(load_tok) {
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }
                    let previous = this.results.get(this.selected).map(|e| e.path.clone());
                    this.results = hits;
                    this.selected = previous
                        .as_ref()
                        .and_then(|p| this.results.iter().position(|e| &e.path == p))
                        .unwrap_or(0);
                    this.scroll_handle.scroll_to_item(this.selected);
                    if previous.as_ref() != this.results.get(this.selected).map(|e| &e.path) {
                        this.load_preview(cx);
                    }
                    cx.notify();
                });
                if complete {
                    break;
                }
            }
        })
        .detach();
    }

    fn reset_preview(&mut self) {
        self.preview_gen += 1;
        self.preview_task = None;
        self.preview = PreviewContent::None;
        self.preview_loader.reset();
    }

    fn load_preview(&mut self, cx: &mut Context<Self>) {
        self.reset_preview();
        let Some(entry) = self.results.get(self.selected).cloned() else {
            self.preview = PreviewContent::None;
            return;
        };
        if entry.is_dir {
            self.preview = PreviewContent::Unsupported("文件夹".into());
            return;
        }
        let path = entry.path.clone();
        let ext = entry.ext.clone();
        let request = (self.search_gen, self.preview_gen, path.clone());

        let tok = self.preview_loader.begin();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, cx| {
                if this.preview_loader.on_delay_elapsed(tok) {
                    cx.notify();
                }
            });
        })
        .detach();

        self.preview_task = Some(cx.spawn(async move |this, cx| {
            let content = cx
                .background_executor()
                .spawn(async move {
                    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp")
                        && let Ok(dyn_img) = image::open(&path)
                    {
                        let width = dyn_img.width();
                        let height = dyn_img.height();
                        let thumb = dyn_img.thumbnail(520, 380).to_rgba8();
                        return PreviewContent::Image {
                            image: rgba_to_render_image(&thumb),
                            width,
                            height,
                        };
                    }
                    if matches!(
                        ext.as_str(),
                        "txt"
                            | "md"
                            | "rs"
                            | "toml"
                            | "json"
                            | "yaml"
                            | "yml"
                            | "js"
                            | "ts"
                            | "tsx"
                            | "py"
                            | "go"
                            | "java"
                            | "c"
                            | "cpp"
                            | "h"
                            | "css"
                            | "html"
                            | "xml"
                            | "sql"
                            | "sh"
                            | "ps1"
                            | "log"
                            | "csv"
                            | "ini"
                            | "conf"
                    ) && let Ok(text) = std::fs::File::open(&path).and_then(text_preview)
                    {
                        return PreviewContent::Text(text);
                    }
                    PreviewContent::Unsupported(format!(
                        "暂不支持 .{} 格式预览",
                        if ext.is_empty() { "无扩展名" } else { &ext }
                    ))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                if !preview_matches(
                    &request,
                    this.search_gen,
                    this.preview_gen,
                    this.results.get(this.selected).map(|e| e.path.as_path()),
                ) {
                    return;
                }
                if let Some(rem) = this.preview_loader.finish(tok) {
                    cx.spawn(async move |this, cx| {
                        smol::Timer::after(rem).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.preview_loader.hide_if(tok) {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                this.preview = content;
                cx.notify();
            });
        }));
    }
}

fn preview_matches(
    request: &(u64, u64, std::path::PathBuf),
    search: u64,
    preview: u64,
    selected: Option<&std::path::Path>,
) -> bool {
    request.0 == search && request.1 == preview && selected == Some(request.2.as_path())
}

fn text_preview(reader: impl std::io::Read) -> std::io::Result<String> {
    use std::io::Read;
    let mut buf = Vec::with_capacity(8192);
    reader.take(8192).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

impl Render for FileSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let file_status = cx.global::<AppState>().files.status();
        self.index_progress.watch(file_status.indexing, cx);
        let selected_entry = self.results.get(self.selected).cloned();
        let effective_q = self.effective_query();
        let has_query = !effective_q.is_empty();
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let searching = self.search_loader.is_busy();
        let show_skeleton = searching && self.search_loader.is_visible();
        let status = if searching {
            "搜索中…".into()
        } else if has_query {
            format!("{} 项结果", self.results.len())
        } else if file_status.indexing {
            format!("正在索引 {} 项", file_status.indexed_count)
        } else if file_status.incomplete {
            "索引未完成".into()
        } else {
            format!("已索引 {} 项", file_status.indexed_count)
        };

        let rows: Vec<AnyElement> = self
            .results
            .iter()
            .enumerate()
            .map(|(idx, f)| {
                let is_sel = idx == self.selected;
                let path_open = f.path.to_string_lossy().to_string();
                let parent = f
                    .path
                    .parent()
                    .map(|d| d.to_string_lossy().to_string())
                    .unwrap_or_default();
                let hover_bg = p.surface_hover;
                div()
                    .id(("file-row", idx))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .mx(px(8.))
                    .my(px(1.5))
                    .rounded(px(RADIUS_ITEM))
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
                    .when(is_sel, |el| el.shadow(active_row_shadow(&p)))
                    .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        if !this
                            .results
                            .get(idx)
                            .is_some_and(|e| e.path.to_string_lossy() == path_open)
                        {
                            return;
                        }
                        this.selected = idx;
                        this.load_preview(cx);
                        if let ClickEvent::Mouse(m) = ev
                            && m.down.click_count >= 2
                            && let Err(err) = suntools_platform::open_target(&path_open)
                        {
                            this.show_toast(ToastKind::Error, format!("打开失败：{err}"), cx);
                        }
                        cx.notify();
                    }))
                    .child(
                        Icon::new(if f.is_dir {
                            LucideIcon::Folder
                        } else {
                            LucideIcon::File
                        })
                        .size(px(16.))
                        .text_color(if f.is_dir {
                            if p.is_dark {
                                rgb(0x409CFF).into()
                            } else {
                                rgb(0x007AFF).into()
                            }
                        } else {
                            p.quiet_slate
                        })
                        .flex_shrink_0(),
                    )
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
                                    .child(f.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_2XS))
                                    .text_color(p.text_muted)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(parent),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .capture_action(cx.listener(|t,_:&gpui_kit::base::input::MovePageUp,_,cx|t.move_selection("pageup",cx)))
            .capture_action(cx.listener(|t,_:&gpui_kit::base::input::MovePageDown,_,cx|t.move_selection("pagedown",cx)))
            .capture_key_down(cx.listener(|this,ev:&KeyDownEvent,w,cx|{
                if this.query_input.read(cx).is_composing(){return;}
                let key=ev.keystroke.key.as_str();
                let mods=ev.keystroke.modifiers;
                if mods.secondary(cx) && key.eq_ignore_ascii_case("l"){
                    this.query_input.update(cx,|s,cx|{s.focus(w,cx);s.select_all(w,cx);});
                } else if !this.embedded && key=="escape" && !this.effective_query().is_empty() {
                    this.clear_filters(w,cx);
                } else if this.results.is_empty(){
                    return;
                } else if mods.secondary(cx) && mods.shift && key.eq_ignore_ascii_case("c") {
                    this.copy_path(cx);
                } else {
                    this.move_selection(key,cx);
                    return;
                }
                cx.stop_propagation();
            }))
            // Single unified 52px macOS Finder-style header with integrated search pill
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .text_size(px(TEXT_MD + 0.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .whitespace_nowrap()
                                    .child("文件搜索"),
                            )
                            .child(
                                apple_field_shell(&p)
                                    .flex()
                                    .items_center()
                                    .flex_1()
                                    .max_w(px(380.))
                                    .h(px(30.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .gap(px(7.))
                                    .child(
                                        Icon::new(LucideIcon::Search)
                                            .size(px(14.))
                                            .text_color(p.text_placeholder),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Input::new(&self.query_input)
                                                .small()
                                                .appearance(false)
                                                .cleanable(true),
                                        ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(TEXT_2XS + 0.5))
                            .text_color(p.text_muted)
                            .whitespace_nowrap()
                            .child(status),
                    ),
            )
            // Finder split list + Quick Look preview
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(312.))
                            .flex_shrink_0()
                            .h_full()
                            .border_r_1()
                            .border_color(p.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .px(px(10.))
                                    .pt(px(10.))
                                    .pb(px(6.))
                                    .children(EXT_CHIPS.into_iter().enumerate().map(
                                        |(cidx, ext)| {
                                            let active = self.active_ext == Some(ext);
                                            apple_pill_chip(
                                                ("chip", cidx),
                                                format!("*.{ext}"),
                                                active,
                                                &p,
                                            )
                                            .px(px(8.))
                                            .font_family(font_mono())
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.active_ext =
                                                    if active { None } else { Some(ext) };
                                                this.run_search(w, cx);
                                                this.focus_input(w,cx);
                                            }))
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("file-list-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll_handle)
                                    .py(px(4.))
                                    .when(show_skeleton, |el| {
                                        el.child(file_list_skeleton(6))
                                    })
                                    .when(!searching && !has_query, |el| {
                                        el.child(
                                            EmptyState::new(
                                                EmptyStateKind::FirstUse,
                                                EmptyStateSize::Page,
                                                LucideIcon::FolderSearch,
                                                "搜索本地文件",
                                            )
                                            .description(format!("支持文件名、拼音和扩展名。按 {modifier}L 重新搜索。"))
                                            .render(&p),
                                        )
                                    })
                                    .when(
                                        !searching
                                            && has_query
                                            && self.results.is_empty(),
                                        |el| {
                                            el.child(
                                                EmptyState::new(
                                                    EmptyStateKind::NoResults,
                                                    EmptyStateSize::Page,
                                                    LucideIcon::Search,
                                                    format!("没有匹配「{effective_q}」的文件"),
                                                )
                                                .description("请检查拼写或放宽扩展名筛选。")
                                                .action(
                                                    apple_filled_btn("clr-f", if self.active_ext.is_some(){"移除类型筛选"}else{"清空搜索"}, &p)
                                                        .on_click(cx.listener(|t, _, w, cx| {
                                                            if t.active_ext.take().is_some(){
                                                                t.run_search(w,cx);
                                                                t.focus_input(w,cx);
                                                            }else{t.clear_filters(w, cx);}
                                                        })),
                                                )
                                                .render(&p),
                                            )
                                        },
                                    )
                                    .when(
                                        !searching && !rows.is_empty(),
                                        |el| el.children(rows),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p(px(SPACE_5))
                            .gap(px(SPACE_4))
                            .when(selected_entry.is_none(), |el| {
                                el.child(
                                    EmptyState::new(
                                        EmptyStateKind::FirstUse,
                                        EmptyStateSize::Page,
                                        LucideIcon::Eye,
                                        "选择文件以预览",
                                    )
                                    .description(format!("↑ ↓ 选择，Enter 打开，{modifier}Enter 定位，{modifier}Shift+C 复制路径。"))
                                    .render(&p),
                                )
                            })
                            .when_some(selected_entry, |el, entry| {
                                let p_str = entry.path.to_string_lossy().to_string();
                                let p_open = p_str.clone();
                                let p_reveal = entry.path.clone();

                                let modified =
                                    DateTime::<Utc>::from_timestamp(entry.modified_at, 0)
                                        .map(|d| {
                                            d.with_timezone(&Local)
                                                .format("%Y-%m-%d %H:%M:%S")
                                                .to_string()
                                        })
                                        .unwrap_or_else(|| "-".into());
                                let img_dims = match &self.preview {
                                    PreviewContent::Image { width, height, .. } => {
                                        Some(format!("{width} × {height}"))
                                    }
                                    _ => None,
                                };
                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_1))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_2))
                                                .child(
                                                    div()
                                                        .text_size(px(TEXT_MD + 1.))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(p.text)
                                                        .child(entry.name.clone()),
                                                )
                                                .when_some(img_dims, |d, dim| {
                                                    d.child(status_badge(
                                                        dim,
                                                        p.text_muted,
                                                        p.fill_tertiary,
                                                    ))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .font_family(font_mono())
                                                .text_color(p.text_muted)
                                                .child(p_str),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_2XS + 0.5))
                                                .text_color(p.text_muted)
                                                .child(format!(
                                                    "{} · 修改于 {modified}",
                                                    if entry.is_dir {
                                                        "文件夹".into()
                                                    } else {
                                                        format_bytes(entry.size)
                                                    }
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(SPACE_2))
                                                .mt(px(SPACE_2))
                                                .child(crate::ui::with_tip(apple_primary_btn("f-open", "打开", &p),"打开文件  Enter").on_click(
                                                    cx.listener(move |t, _, _, cx| {
                                                        if let Err(err) = suntools_platform::open_target(&p_open) {
                                                            t.show_toast(ToastKind::Error, format!("打开失败：{err}"), cx);
                                                        }
                                                    }),
                                                ))
                                                .child(
                                                    crate::ui::with_tip(apple_filled_btn("f-rev", "在目录中定位", &p),format!("定位文件  {modifier}Enter"))
                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                            if let Err(err) = suntools_platform::reveal_in_file_manager(&p_reveal) {
                                                                t.show_toast(ToastKind::Error, format!("定位失败：{err}"), cx);
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    crate::ui::with_tip(apple_ghost_btn("f-cp","复制路径",&p),format!("复制路径  {modifier}Shift+C"))
                                                        .on_click(cx.listener(|t,_,_,cx|t.copy_path(cx))),
                                                ),
                                        ),
                                )
                                .child(
                                    surface_card(&p)
                                        .p_0()
                                        .flex_1()
                                        .min_h_0()
                                        .child(
                                            div()
                                                .id("file-preview-scroll")
                                                .size_full()
                                                .overflow_y_scroll()
                                                .p(px(SPACE_4))
                                                .child(if self.preview_loader.is_busy() && self.preview_loader.is_visible() {
                                                    preview_skeleton().into_any_element()
                                                } else {
                                                    match &self.preview {
                                                        PreviewContent::None => {
                                                            div().into_any_element()
                                                        }
                                                        PreviewContent::Text(t) => div()
                                                            .font_family(font_mono())
                                                            .text_size(px(TEXT_SM))
                                                            .text_color(p.text_secondary)
                                                            .child(t.clone())
                                                            .into_any_element(),
                                                        PreviewContent::Image { image, .. } => div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .size_full()
                                                            .child(
                                                                img(image.clone())
                                                                    .max_w_full()
                                                                    .max_h(px(300.))
                                                                    .rounded(px(RADIUS_CHIP))
                                                                    .object_fit(ObjectFit::Contain),
                                                            )
                                                            .into_any_element(),
                                                        PreviewContent::Unsupported(msg) => {
                                                            EmptyState::new(
                                                                EmptyStateKind::FirstUse,
                                                                EmptyStateSize::Page,
                                                                LucideIcon::File,
                                                                msg.clone(),
                                                            )
                                                            .render(&p)
                                                            .into_any_element()
                                                        }
                                                    }
                                                }),
                                        ),
                                )
                            }),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 62.0, &p))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{preview_matches, text_preview};
    #[test]
    fn reading_preview_stops_at_8k() {
        let mut data = std::io::Cursor::new(vec![b'a'; 65536]);
        assert_eq!(text_preview(&mut data).unwrap().len(), 8192);
        assert_eq!(data.position(), 8192);
    }
    #[test]
    fn preview_requires_both_generations_and_path() {
        let key = (1, 2, std::path::PathBuf::from("a"));
        assert!(preview_matches(&key, 1, 2, Some(&key.2)));
        assert!(!preview_matches(&key, 2, 2, Some(&key.2)));
        assert!(!preview_matches(&key, 1, 3, Some(&key.2)));
        assert!(!preview_matches(
            &key,
            1,
            2,
            Some(std::path::Path::new("b"))
        ));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    #[test]
    fn refocus_replaces_query_and_escape_clears_in_detached_window() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::FileSearchView::new(Some("old".into()), false, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-l"
        } else {
            "ctrl-l"
        });
        cx.simulate_input("new");
        cx.update(|_, cx| assert_eq!(view.read(cx).query, "new"));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            let t = view.read(cx);
            assert!(t.query.is_empty() && t.results.is_empty());
            assert!(!t.search_loader.is_busy());
        });
    }

    #[test]
    fn paging_and_arrows_keep_selection_in_the_list() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::FileSearchView::new(None, false, w, cx)
        });
        cx.update(|_, cx| {
            view.update(cx, |t, cx| {
                t.results = (0..30)
                    .map(|i| super::FileEntry {
                        path: format!("fixture-{i}").into(),
                        name: format!("fixture-{i}"),
                        ext: String::new(),
                        size: 0,
                        modified_at: 0,
                        is_dir: true,
                    })
                    .collect();
                cx.notify();
            })
        });
        cx.simulate_keystrokes("down");
        cx.update(|_, cx| assert_eq!(view.read(cx).selected, 1));
        cx.simulate_keystrokes("pagedown");
        cx.update(|_, cx| assert!(view.read(cx).selected > 1));
        cx.simulate_keystrokes("pageup pageup");
        cx.update(|_, cx| assert_eq!(view.read(cx).selected, 0));
    }
}
