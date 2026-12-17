use crate::state::{AppState, copy_text_to_clipboard, format_bytes, rgba_to_render_image};
use crate::ui::{
    DelayedLoader, EmptyState, EmptyStateKind, EmptyStateSize, FONT_MONO, Palette, RADIUS_CHIP,
    RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind,
    ToastState, file_list_skeleton, preview_skeleton, render_toast_overlay, status_badge,
};
use chrono::{DateTime, Local, Utc};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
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
    query_input: Entity<InputState>,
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
    pub fn new(initial_query: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let init = initial_query.unwrap_or_default();
        let query_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入文件名、拼音或 *.ext（如 report *.pdf）")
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
                        let _ = if *secondary {
                            suntools_platform::reveal_in_file_manager(&entry.path)
                        } else {
                            suntools_platform::open_target(&entry.path.to_string_lossy())
                        };
                    }
                }
                _ => {}
            },
        );

        let mut view = Self {
            query_input,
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

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2900)).await;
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
        // Only display skeleton if search runs longer than 300ms (Tip 017).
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
        let max = cx.global::<AppState>().config().max_file_results.max(40);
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
                div()
                    .id(("file-row", idx))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .h(px(44.))
                    .px(px(SPACE_3))
                    .mx(px(SPACE_2))
                    .my(px(1.))
                    .rounded(px(RADIUS_ITEM))
                    .bg(if is_sel {
                        p.surface_active
                    } else {
                        Hsla::transparent_black()
                    })
                    .when(!is_sel, |el| el.hover(|s| s.bg(p.surface_hover)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.selected = idx;
                        this.load_preview(cx);
                        if let ClickEvent::Mouse(m) = ev
                            && m.down.click_count >= 2
                        {
                            let _ = suntools_platform::open_target(&path_open);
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
                            rgb(0x0EA5E9).into()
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
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(f.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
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
            .bg(p.canvas)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if this.results.is_empty() {
                    return;
                }
                match ev.keystroke.key.as_str() {
                    "up" => {
                        this.selected =
                            (this.selected + this.results.len() - 1) % this.results.len();
                        this.load_preview(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    "down" => {
                        this.selected = (this.selected + 1) % this.results.len();
                        this.load_preview(cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            // Search & toggleable filter bar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .p(px(SPACE_3))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface)
                    .child(Input::new(&self.query_input).cleanable(true))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().flex().items_center().gap(px(SPACE_1)).children(
                                EXT_CHIPS.into_iter().enumerate().map(|(cidx, ext)| {
                                    let active = self.active_ext == Some(ext);
                                    let btn = Button::new(("chip", cidx))
                                        .xsmall()
                                        .label(format!("*.{ext}"));
                                    let btn = if active { btn.primary() } else { btn.ghost() };
                                    btn.on_click(cx.listener(move |this, _, w, cx| {
                                        this.active_ext = if active { None } else { Some(ext) };
                                        this.run_search(w, cx);
                                    }))
                                }),
                            ))
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .child(format!(
                                        "{} · {} 条索引",
                                        file_status.backend, file_status.indexed_count
                                    )),
                            ),
                    ),
            )
            // Split list + preview
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("file-list-scroll")
                            .w(px(360.))
                            .h_full()
                            .overflow_y_scroll()
                            .border_r_1()
                            .border_color(p.border_subtle)
                            .py(px(SPACE_2))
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
                                    .description("支持文件名、拼音首字母与上方扩展名筛选。")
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
                                        .description("请检查拼写，或尝试放宽扩展名筛选。")
                                        .action(
                                            Button::new("clr-f")
                                                .small()
                                                .outline()
                                                .label("清空筛选")
                                                .on_click(cx.listener(|t, _, w, cx| {
                                                    t.clear_filters(w, cx);
                                                })),
                                        )
                                        .render(&p),
                                    )
                                },
                            )
                            .when(!self.search_loader.is_visible() && !rows.is_empty(), |el| {
                                el.children(rows)
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .p(px(SPACE_3))
                            .gap(px(SPACE_3))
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
                                                        .text_size(px(TEXT_MD))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(p.text)
                                                        .child(entry.name.clone()),
                                                )
                                                .when_some(img_dims, |d, dim| {
                                                    d.child(status_badge(
                                                        dim,
                                                        p.text_muted,
                                                        p.surface,
                                                    ))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .font_family(FONT_MONO)
                                                .text_color(p.text_muted)
                                                .child(p_str),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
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
                                                .child(
                                                    Button::new("f-open")
                                                        .xsmall()
                                                        .primary()
                                                        .label("打开")
                                                        .on_click(move |_, _, _| {
                                                            let _ = suntools_platform::open_target(
                                                                &p_open,
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("f-rev")
                                                        .xsmall()
                                                        .outline()
                                                        .label("在目录中定位")
                                                        .on_click(move |_, _, _| {
                                                            let _ = suntools_platform::reveal_in_file_manager(&p_reveal);
                                                        }),
                                                )
                                                .child(
                                                    Button::new("f-cp")
                                                        .xsmall()
                                                        .ghost()
                                                        .icon(LucideIcon::Copy)
                                                        .label("复制路径")
                                                        .on_click(cx.listener(
                                                            move |t, _, _, cx| {
                                                                let _ =
                                                                    copy_text_to_clipboard(&p_copy);
                                                                t.show_toast(
                                                                    ToastKind::Success,
                                                                    "已复制文件路径",
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("file-preview-scroll")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .rounded(px(RADIUS_ITEM))
                                        .border_1()
                                        .border_color(p.border)
                                        .bg(p.surface)
                                        .p(px(SPACE_3))
                                        .child(if self.preview_loader.is_visible() {
                                            preview_skeleton().into_any_element()
                                        } else {
                                            match &self.preview {
                                                PreviewContent::None => div().into_any_element(),
                                                PreviewContent::Text(t) => div()
                                                    .font_family(FONT_MONO)
                                                    .text_size(px(TEXT_SM - 0.5))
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
                                                PreviewContent::Unsupported(msg) => EmptyState::new(
                                                    EmptyStateKind::FirstUse,
                                                    EmptyStateSize::Page,
                                                    LucideIcon::File,
                                                    msg.clone(),
                                                )
                                                .render(&p)
                                                .into_any_element(),
                                            }
                                        }),
                                )
                            }),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 92.0, &p))
            })
    }
}
