use crate::state::{copy_text_to_clipboard, format_bytes, read_text_from_clipboard};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, FONT_MONO, Palette, RADIUS_CHIP, SPACE_1, SPACE_2,
    SPACE_3, TEXT_SM, TEXT_XS, ToastKind, ToastState, inline_error, render_toast_overlay,
    tool_toolbar,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;
use suntools_tools::json_tool::{
    FlatJsonNode, JsonErrorInfo, collect_container_paths, escape_json_string,
    flatten_json_tree_filtered, format_json, minify_json, sort_json_keys, unescape_json_string,
    validate_json,
};

const SAMPLE_JSON: &str = r#"{
  "app": "SunTools",
  "engine": "GPUI",
  "openSource": true,
  "license": "Apache-2.0",
  "tools": [
    { "id": "json", "name": "JSON 工具", "hotkey": null },
    { "id": "screenshot", "name": "超级截图", "hotkey": "Alt+A" },
    { "id": "crypto", "name": "加密解密", "algorithms": ["AES-GCM", "SM3", "SM4"] }
  ]
}"#;

const MAX_TREE_NODES: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonViewMode {
    Code,
    Split,
    Tree,
}

pub struct JsonView {
    editor: Entity<EditorState>,
    tree_filter: Entity<InputState>,
    mode: JsonViewMode,
    parsed_value: Option<Value>,
    error: Option<JsonErrorInfo>,
    parsed_nodes: Vec<FlatJsonNode>,
    truncated: bool,
    collapsed: HashSet<String>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl JsonView {
    pub fn new(initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_text = match initial {
            Some(ref s) if !s.trim().is_empty() => format_json(s, 2).unwrap_or_else(|_| s.clone()),
            _ => SAMPLE_JSON.to_string(),
        };

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
                .default_value(initial_text.clone())
        });

        let tree_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("筛选键名、路径或值"));

        let sub_ed = cx.subscribe_in(
            &editor,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let val = state.read(cx).value().to_string();
                    let filter = this.tree_filter.read(cx).value().to_string();
                    this.refresh_parse(&val, &filter);
                    cx.notify();
                }
            },
        );
        let sub_flt = cx.subscribe_in(
            &tree_filter,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let filter = state.read(cx).value().to_string();
                    this.rebuild_tree(&filter);
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            editor,
            tree_filter,
            mode: JsonViewMode::Split,
            parsed_value: None,
            error: None,
            parsed_nodes: Vec::new(),
            truncated: false,
            collapsed: HashSet::new(),
            toast: ToastState::default(),
            _subs: vec![sub_ed, sub_flt],
        };
        view.refresh_parse(&initial_text, "");
        view
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_parse(&mut self, text: &str, filter: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.parsed_value = None;
            self.error = None;
            self.parsed_nodes.clear();
            self.truncated = false;
            return;
        }
        match validate_json(trimmed) {
            Ok(val) => {
                self.error = None;
                self.parsed_value = Some(val);
                self.rebuild_tree(filter);
            }
            Err(err) => {
                self.parsed_value = None;
                self.error = Some(err);
                self.parsed_nodes.clear();
                self.truncated = false;
            }
        }
    }

    fn rebuild_tree(&mut self, filter: &str) {
        if let Some(val) = &self.parsed_value {
            let (nodes, truncated) =
                flatten_json_tree_filtered(val, &self.collapsed, filter, MAX_TREE_NODES);
            self.parsed_nodes = nodes;
            self.truncated = truncated;
        } else {
            self.parsed_nodes.clear();
            self.truncated = false;
        }
    }

    fn apply_transform(
        &mut self,
        label: &str,
        f: impl FnOnce(&str) -> Result<String, JsonErrorInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.editor.read(cx).value().to_string();
        let filter = self.tree_filter.read(cx).value().to_string();
        match f(&raw) {
            Ok(next) => {
                self.editor
                    .update(cx, |s, cx| s.set_value(next.clone(), window, cx));
                self.refresh_parse(&next, &filter);
                self.show_toast(ToastKind::Success, format!("已{label}"), cx);
            }
            Err(err) => {
                self.error = Some(err);
                self.parsed_value = None;
                self.parsed_nodes.clear();
                cx.notify();
            }
        }
    }

    fn set_content(&mut self, next: String, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.tree_filter.read(cx).value().to_string();
        self.editor
            .update(cx, |s, cx| s.set_value(next.clone(), window, cx));
        self.collapsed.clear();
        self.refresh_parse(&next, &filter);
        cx.notify();
    }

    fn toggle_node(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&path) {
            self.collapsed.insert(path);
        }
        let filter = self.tree_filter.read(cx).value().to_string();
        self.rebuild_tree(&filter);
        cx.notify();
    }
}

impl Render for JsonView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let raw_text = self.editor.read(cx).value();
        let is_empty = raw_text.trim().is_empty();
        let byte_len = raw_text.len() as u64;
        let line_count = if raw_text.is_empty() {
            0
        } else {
            raw_text.lines().count().max(1)
        };
        let filter_val = self.tree_filter.read(cx).value().to_string();
        let show_code = matches!(self.mode, JsonViewMode::Code | JsonViewMode::Split);
        let show_tree = matches!(self.mode, JsonViewMode::Tree | JsonViewMode::Split);
        let mode_idx = match self.mode {
            JsonViewMode::Code => 0,
            JsonViewMode::Split => 1,
            JsonViewMode::Tree => 2,
        };

        let tree_rows: Vec<AnyElement> = self
            .parsed_nodes
            .iter()
            .enumerate()
            .map(|(idx, node)| {
                let path_toggle = node.path.clone();
                let path_copy = node.path.clone();
                let val_copy = node.raw_value.clone();
                let has_children = node.has_children;
                let expanded = node.is_expanded;
                let val_color: Hsla = match node.kind {
                    "string" => p.success,
                    "number" => {
                        if p.is_dark {
                            rgb(0x60A5FA).into()
                        } else {
                            rgb(0x2563EB).into()
                        }
                    }
                    "bool" => p.brand_text,
                    _ => p.text_muted,
                };

                div()
                    .id(("json-node", idx))
                    .group("jnode")
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_1))
                    .h(px(28.))
                    .pl(px(8.0 + (node.depth as f32) * 16.0))
                    .pr(px(SPACE_2))
                    .rounded(px(RADIUS_CHIP))
                    .hover(|s| s.bg(p.surface_hover))
                    .text_size(px(TEXT_SM))
                    .font_family(FONT_MONO)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .flex_1()
                            .min_w_0()
                            .when(has_children, |el| el.cursor_pointer())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    if has_children {
                                        this.toggle_node(path_toggle.clone(), cx);
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .w(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(has_children, |el| {
                                        el.child(
                                            Icon::new(if expanded {
                                                LucideIcon::ChevronDown
                                            } else {
                                                LucideIcon::ChevronRight
                                            })
                                            .size(px(12.))
                                            .text_color(p.text_muted),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_color(p.text)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(node.key.clone()),
                            )
                            .child(div().text_color(p.text_muted).child(":"))
                            .child(
                                div()
                                    .text_color(val_color)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(node.value_preview.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .opacity(0.0)
                            .group_hover("jnode", |s| s.opacity(1.0))
                            .child(
                                Button::new(("cp-path", idx))
                                    .ghost()
                                    .xsmall()
                                    .label("Path")
                                    .tooltip(format!("复制 {}", node.path))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = copy_text_to_clipboard(&path_copy);
                                        this.show_toast(
                                            ToastKind::Success,
                                            format!("已复制 {path_copy}"),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new(("cp-val", idx))
                                    .ghost()
                                    .xsmall()
                                    .label("值")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let _ = copy_text_to_clipboard(&val_copy);
                                        this.show_toast(ToastKind::Success, "已复制节点值", cx);
                                    })),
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
            .child(
                tool_toolbar(&p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_1))
                            .child(
                                Button::new("fmt2")
                                    .small()
                                    .primary()
                                    .label("格式化")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.apply_transform("格式化", |s| format_json(s, 2), w, cx);
                                    })),
                            )
                            .child(Button::new("fmt4").small().outline().label("4 空格").on_click(
                                cx.listener(|this, _, w, cx| {
                                    this.apply_transform("格式化", |s| format_json(s, 4), w, cx);
                                }),
                            ))
                            .child(Button::new("min").small().outline().label("压缩").on_click(
                                cx.listener(|this, _, w, cx| {
                                    this.apply_transform("压缩", minify_json, w, cx);
                                }),
                            ))
                            .child(
                                Button::new("sort")
                                    .small()
                                    .outline()
                                    .label("排序 Key")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.apply_transform(
                                            "按 Key 排序",
                                            |s| sort_json_keys(s, 2),
                                            w,
                                            cx,
                                        );
                                    })),
                            )
                            .child(div().w(px(1.)).h(px(16.)).mx(px(SPACE_1)).bg(p.border))
                            .child(Button::new("esc").small().ghost().label("转义").on_click(
                                cx.listener(|this, _, w, cx| {
                                    this.apply_transform(
                                        "转义",
                                        |s| Ok(escape_json_string(s)),
                                        w,
                                        cx,
                                    );
                                }),
                            ))
                            .child(
                                Button::new("unesc")
                                    .small()
                                    .ghost()
                                    .label("反转义")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.apply_transform(
                                            "反转义",
                                            unescape_json_string,
                                            w,
                                            cx,
                                        );
                                    })),
                            )
                            .child(div().w(px(1.)).h(px(16.)).mx(px(SPACE_1)).bg(p.border))
                            .child(
                                Button::new("paste")
                                    .small()
                                    .ghost()
                                    .icon(LucideIcon::ClipboardPaste)
                                    .tooltip("粘贴并格式化")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        if let Ok(txt) = read_text_from_clipboard() {
                                            let next = format_json(&txt, 2).unwrap_or(txt);
                                            this.set_content(next, w, cx);
                                            this.show_toast(ToastKind::Success, "已粘贴", cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("copy")
                                    .small()
                                    .ghost()
                                    .icon(LucideIcon::Copy)
                                    .tooltip("复制全部")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let val = this.editor.read(cx).value().to_string();
                                        let _ = copy_text_to_clipboard(&val);
                                        this.show_toast(ToastKind::Success, "已复制 JSON", cx);
                                    })),
                            )
                            .child(
                                Button::new("clear")
                                    .small()
                                    .ghost()
                                    .icon(LucideIcon::Trash)
                                    .tooltip("清空")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.set_content(String::new(), w, cx);
                                    })),
                            ),
                    )
                    .child(
                        // Segmented view switcher (Tip 020)
                        TabBar::new("json-mode")
                            .segmented()
                            .xsmall()
                            .selected_index(mode_idx)
                            .on_click(cx.listener(|this, idx: &usize, _, cx| {
                                this.mode = match *idx {
                                    0 => JsonViewMode::Code,
                                    2 => JsonViewMode::Tree,
                                    _ => JsonViewMode::Split,
                                };
                                cx.notify();
                            }))
                            .child(Tab::new().label("源码"))
                            .child(Tab::new().label("分栏"))
                            .child(Tab::new().label("树形")),
                    ),
            )
            // Main split
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(show_code, |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .when(show_tree, |d| {
                                    d.border_r_1().border_color(p.border_subtle)
                                })
                                .p(px(SPACE_2))
                                .child(Editor::new(&self.editor).appearance(false)),
                        )
                    })
                    .when(show_tree, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .when(!is_empty && self.error.is_none(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .px(px(SPACE_2))
                                            .py(px(6.))
                                            .border_b_1()
                                            .border_color(p.border_subtle)
                                            .child(
                                                div().flex_1().child(
                                                    Input::new(&self.tree_filter)
                                                        .xsmall()
                                                        .cleanable(true),
                                                ),
                                            )
                                            .child(
                                                Button::new("exp-all")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("展开")
                                                    .on_click(cx.listener(|t, _, _, cx| {
                                                        t.collapsed.clear();
                                                        let f = t.tree_filter.read(cx).value().to_string();
                                                        t.rebuild_tree(&f);
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("col-all")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("折叠")
                                                    .on_click(cx.listener(|t, _, _, cx| {
                                                        if let Some(v) = &t.parsed_value {
                                                            t.collapsed = collect_container_paths(
                                                                v,
                                                                MAX_TREE_NODES,
                                                            );
                                                        }
                                                        let f = t.tree_filter.read(cx).value().to_string();
                                                        t.rebuild_tree(&f);
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .id("json-tree-scroll")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .p(px(SPACE_2))
                                        .when(is_empty, |d| {
                                            d.child(
                                                EmptyState::new(
                                                    EmptyStateKind::FirstUse,
                                                    EmptyStateSize::Page,
                                                    LucideIcon::Braces,
                                                    "暂无 JSON 内容",
                                                )
                                                .description("粘贴剪贴板文本或在左侧输入，即可实时校验与浏览节点。")
                                                .action(
                                                    Button::new("empty-paste")
                                                        .small()
                                                        .primary()
                                                        .label("粘贴剪贴板")
                                                        .on_click(cx.listener(|t, _, w, cx| {
                                                            if let Ok(txt) = read_text_from_clipboard() {
                                                                let next = format_json(&txt, 2).unwrap_or(txt);
                                                                t.set_content(next, w, cx);
                                                            }
                                                        })),
                                                )
                                                .action(
                                                    Button::new("empty-sample")
                                                        .small()
                                                        .outline()
                                                        .label("加载示例")
                                                        .on_click(cx.listener(|t, _, w, cx| {
                                                            t.set_content(SAMPLE_JSON.to_string(), w, cx);
                                                        })),
                                                )
                                                .render(&p),
                                            )
                                        })
                                        .when(!is_empty && self.error.is_some(), |d| {
                                            let err = self.error.as_ref().unwrap();
                                            d.p(px(SPACE_3)).child(inline_error(
                                                format!(
                                                    "第 {} 行第 {} 列：{}",
                                                    err.line, err.column, err.message
                                                ),
                                                &p,
                                            ))
                                        })
                                        .when(
                                            !is_empty
                                                && self.error.is_none()
                                                && tree_rows.is_empty()
                                                && !filter_val.trim().is_empty(),
                                            |d| {
                                                d.child(
                                                    EmptyState::new(
                                                        EmptyStateKind::NoResults,
                                                        EmptyStateSize::Page,
                                                        LucideIcon::Search,
                                                        format!("没有匹配「{}」的节点", filter_val.trim()),
                                                    )
                                                    .action(
                                                        Button::new("clr-jflt")
                                                            .small()
                                                            .outline()
                                                            .label("清空筛选")
                                                            .on_click(cx.listener(|t, _, w, cx| {
                                                                t.tree_filter.update(cx, |s, cx| {
                                                                    s.set_value("", w, cx);
                                                                });
                                                                t.rebuild_tree("");
                                                                cx.notify();
                                                            })),
                                                    )
                                                    .render(&p),
                                                )
                                            },
                                        )
                                        .when(!is_empty && self.error.is_none(), |d| {
                                            d.children(tree_rows).when(self.truncated, |d| {
                                                d.child(
                                                    div()
                                                        .px(px(SPACE_2))
                                                        .py(px(SPACE_2))
                                                        .text_size(px(TEXT_XS))
                                                        .text_color(p.text_muted)
                                                        .child(format!(
                                                            "仅展示前 {MAX_TREE_NODES} 个节点，可使用上方筛选框精确定位"
                                                        )),
                                                )
                                            })
                                        }),
                                ),
                        )
                    }),
            )
            // Compact status bar (28px)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.))
                    .px(px(SPACE_3))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .bg(p.surface)
                    .text_size(px(TEXT_XS))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(div().size(px(6.)).rounded_full().bg(if is_empty {
                                p.quiet_slate
                            } else if self.error.is_some() {
                                p.danger
                            } else {
                                p.success
                            }))
                            .child(
                                div()
                                    .text_color(if self.error.is_some() {
                                        p.danger
                                    } else {
                                        p.text_muted
                                    })
                                    .child(if is_empty {
                                        "空".into()
                                    } else if let Some(err) = &self.error {
                                        format!("语法错误 · 第 {} 行第 {} 列", err.line, err.column)
                                    } else {
                                        format!("合法 JSON · {} 节点", self.parsed_nodes.len())
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_color(p.text_muted)
                            .child(format!("{line_count} 行 · {}", format_bytes(byte_len))),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 56.0, &p))
            })
    }
}
