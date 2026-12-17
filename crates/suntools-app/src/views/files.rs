use crate::state::{AppState, copy_text_to_clipboard, format_bytes, rgba_to_render_image};
use crate::ui::{
    DelayedLoader, EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_CHIP, RADIUS_ITEM,
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS,
    ToastKind, ToastState, active_row_shadow, apple_field_shell, apple_filled_btn, apple_ghost_btn,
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
    search_gen: u64,
    cancel: Arc<AtomicBool>,
    _sub: Subscription,
}

impl FileSearchView {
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
                    this.query = state.read(cx).value().to_string();
                    this.run_search(window, cx);
                }
                InputEvent::PressEnter { secondary, .. } => {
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
            search_gen: 0,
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
        self.query = query.clone();
        self.query_input
            .update(cx, |s, cx| s.set_value(query, window, cx));
        self.run_search(window, cx);
        self.query_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn current_query(&self) -> String {
        self.effective_query()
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
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_gen += 1;
        let current_gen = self.search_gen;
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Arc::clone(&cancel);

        let full_query = self.effective_query();
        if full_query.is_empty() {
            self.results.clear();
            self.selected = 0;
            self.preview = PreviewContent::None;
            let tok = self.search_loader.begin();
            let _ = self.search_loader.finish(tok);
            cx.notify();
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
            smol::Timer::after(Duration::from_millis(60)).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let c_bg = Arc::clone(&cancel);
            let hits = cx
                .background_executor()
                .spawn(async move { engine.search(&full_query, max, &c_bg) })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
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
                this.results = hits;
                this.selected = 0;
                this.scroll_handle.scroll_to_item(0);
                this.load_preview(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn load_preview(&mut self, cx: &mut Context<Self>) {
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
        let idx = self.selected;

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

        cx.spawn(async move |this, cx| {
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
                    ) && let Ok(bytes) = std::fs::read(&path)
                    {
                        let slice = &bytes[..bytes.len().min(8192)];
                        let text = String::from_utf8_lossy(slice).into_owned();
                        return PreviewContent::Text(text);
                    }
                    PreviewContent::Unsupported(format!(
                        "暂不支持 .{} 格式预览",
                        if ext.is_empty() { "无扩展名" } else { &ext }
                    ))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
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
                if this.selected == idx {
                    this.preview = content;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for FileSearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let file_status = cx.global::<AppState>().files.status();
        let selected_entry = self.results.get(self.selected).cloned();
        let effective_q = self.effective_query();
        let has_query = !effective_q.is_empty();
        let _ = SPACE_3;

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
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if this.results.is_empty() {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "up" => {
                        this.selected =
                            (this.selected + this.results.len() - 1) % this.results.len();
                        this.scroll_handle.scroll_to_item(this.selected);
                        this.load_preview(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "down" => {
                        this.selected = (this.selected + 1) % this.results.len();
                        this.scroll_handle.scroll_to_item(this.selected);
                        this.load_preview(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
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
                            .child(format!("{} 文件", file_status.indexed_count)),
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
                                    .when(self.search_loader.is_visible(), |el| {
                                        el.child(file_list_skeleton(6))
                                    })
                                    .when(!self.search_loader.is_visible() && !has_query, |el| {
                                        el.child(
                                            EmptyState::new(
                                                EmptyStateKind::FirstUse,
                                                EmptyStateSize::Page,
                                                LucideIcon::FolderSearch,
                                                "搜索本地文件",
                                            )
                                            .description("支持文件名、拼音首字母与扩展名筛选。")
                                            .render(&p),
                                        )
                                    })
                                    .when(
                                        !self.search_loader.is_visible()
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
                                                    apple_filled_btn("clr-f", "清空筛选", &p)
                                                        .on_click(cx.listener(|t, _, w, cx| {
                                                            t.clear_filters(w, cx);
                                                        })),
                                                )
                                                .render(&p),
                                            )
                                        },
                                    )
                                    .when(
                                        !self.search_loader.is_visible() && !rows.is_empty(),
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
                                    .description("支持常见文本源码与 PNG / JPG / WebP 图片。")
                                    .render(&p),
                                )
                            })
                            .when_some(selected_entry, |el, entry| {
                                let p_str = entry.path.to_string_lossy().to_string();
                                let p_open = p_str.clone();
                                let p_reveal = entry.path.clone();
                                let p_copy = p_str.clone();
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
                                                .child(apple_primary_btn("f-open", "打开", &p).on_click(
                                                    cx.listener(move |t, _, _, cx| {
                                                        if let Err(err) = suntools_platform::open_target(&p_open) {
                                                            t.show_toast(ToastKind::Error, format!("打开失败：{err}"), cx);
                                                        }
                                                    }),
                                                ))
                                                .child(
                                                    apple_filled_btn("f-rev", "在目录中定位", &p)
                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                            if let Err(err) = suntools_platform::reveal_in_file_manager(&p_reveal) {
                                                                t.show_toast(ToastKind::Error, format!("定位失败：{err}"), cx);
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    apple_ghost_btn("f-cp", "复制路径", &p).on_click(
                                                        cx.listener(move |t, _, _, cx| {
                                                            let _ = copy_text_to_clipboard(&p_copy);
                                                            t.show_toast(
                                                                ToastKind::Success,
                                                                "已复制文件路径",
                                                                cx,
                                                            );
                                                        }),
                                                    ),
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
                                                .child(if self.preview_loader.is_visible() {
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
