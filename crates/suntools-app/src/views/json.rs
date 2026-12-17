use crate::state::{
    copy_text_to_clipboard, format_bytes, read_clipboard_text_bounded, read_text_from_clipboard,
};
use crate::ui::{
    Palette, SPACE_3, TEXT_2XS, TEXT_MD, ToastKind, ToastState, apple_filled_btn, apple_ghost_btn,
    apple_icon_btn, apple_primary_btn, apple_tool_header, font_mono, icon_label_btn, inline_error,
    render_toast_overlay, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::json_tool::{JsonErrorInfo, format_json, minify_json, validate_json};

const CLIPBOARD_MAX_BYTES: usize = 256 * 1024;

const SAMPLE_JSON: &str = r#"{
  "app": "SunTools",
  "engine": "GPUI",
  "openSource": true,
  "license": "Apache-2.0",
  "tools": ["json", "screenshot", "crypto", "files", "timestamp"]
}"#;

pub struct JsonView {
    embedded: bool,
    editor: Entity<EditorState>,
    error: Option<JsonErrorInfo>,
    toast: ToastState,
    _sub: Subscription,
}

impl JsonView {
    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_text = match initial {
            Some(ref s) if !s.trim().is_empty() => format_json(s, 2).unwrap_or_else(|_| s.clone()),
            _ => clipboard_json_or_empty(),
        };

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
                .placeholder("在此粘贴或输入 JSON，点击「格式化」或按 Ctrl+Enter…")
                .default_value(initial_text.clone())
        });

        let sub = cx.subscribe_in(
            &editor,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let val = state.read(cx).value().to_string();
                    this.refresh_validation(&val);
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            embedded,
            editor,
            error: None,
            toast: ToastState::default(),
            _sub: sub,
        };
        view.refresh_validation(&initial_text);
        view.editor.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    pub fn load_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let next = format_json(&text, 2).unwrap_or(text);
        self.set_content(next, window, cx);
        self.editor.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn current_text(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_validation(&mut self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.error = None;
        } else {
            self.error = validate_json(trimmed).err();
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
        if raw.trim().is_empty() {
            self.show_toast(ToastKind::Info, "请先输入或粘贴 JSON", cx);
            return;
        }
        match f(&raw) {
            Ok(next) => {
                self.editor
                    .update(cx, |s, cx| s.set_value(next, window, cx));
                self.error = None;
                self.show_toast(ToastKind::Success, format!("已{label}"), cx);
            }
            Err(err) => {
                self.error = Some(err);
                cx.notify();
            }
        }
    }

    fn set_content(&mut self, next: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |s, cx| s.set_value(next.clone(), window, cx));
        self.refresh_validation(&next);
        cx.notify();
    }
}

fn clipboard_json_or_empty() -> String {
    let Some(raw) = read_clipboard_text_bounded(CLIPBOARD_MAX_BYTES) else {
        return String::new();
    };
    let trimmed = raw.trim();
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return format_json(trimmed, 2).unwrap_or_default();
    }
    String::new()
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
        let editor_bg = rgb(if p.is_dark { 0x111215 } else { 0xFFFFFF });
        let mod_key = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl"
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                if ev.keystroke.modifiers.secondary(cx)
                    && (key == "enter"
                        || (ev.keystroke.modifiers.shift && key.eq_ignore_ascii_case("f")))
                {
                    this.apply_transform("格式化", |s| format_json(s, 2), window, cx);
                    cx.stop_propagation();
                }
            }))
            // Single crisp 52px toolbar
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .mr(px(8.))
                                    .child("JSON"),
                            )
                            .child(
                                with_tip(
                                    apple_primary_btn("fmt", "格式化", &p),
                                    format!("2 空格格式化 ({mod_key}+Enter)"),
                                )
                                .on_click(cx.listener(
                                    |this, _, w, cx| {
                                        this.apply_transform(
                                            "格式化",
                                            |s| format_json(s, 2),
                                            w,
                                            cx,
                                        );
                                    },
                                )),
                            )
                            .child(apple_filled_btn("min", "压缩", &p).on_click(cx.listener(
                                |this, _, w, cx| {
                                    this.apply_transform("压缩", minify_json, w, cx);
                                },
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(is_empty, |el| {
                                el.child(apple_ghost_btn("sample", "示例", &p).on_click(
                                    cx.listener(|this, _, w, cx| {
                                        this.set_content(SAMPLE_JSON.to_string(), w, cx);
                                    }),
                                ))
                            })
                            .child(
                                with_tip(
                                    icon_label_btn(
                                        "paste",
                                        LucideIcon::ClipboardPaste,
                                        "粘贴",
                                        &p,
                                    ),
                                    "从剪贴板粘贴并自动格式化",
                                )
                                .on_click(cx.listener(|this, _, w, cx| {
                                    match read_text_from_clipboard() {
                                        Ok(txt) if !txt.trim().is_empty() => {
                                            let next = format_json(&txt, 2).unwrap_or(txt);
                                            this.set_content(next, w, cx);
                                            this.show_toast(ToastKind::Success, "已粘贴", cx);
                                        }
                                        _ => {
                                            this.show_toast(
                                                ToastKind::Info,
                                                "剪贴板中没有文本",
                                                cx,
                                            );
                                        }
                                    }
                                })),
                            )
                            .child(
                                icon_label_btn("copy", LucideIcon::Copy, "复制", &p).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let val = this.editor.read(cx).value().to_string();
                                        if val.is_empty() {
                                            this.show_toast(ToastKind::Info, "内容为空", cx);
                                            return;
                                        }
                                        match copy_text_to_clipboard(&val) {
                                            Ok(()) => {
                                                this.show_toast(ToastKind::Success, "已复制", cx);
                                            }
                                            Err(err) => {
                                                this.show_toast(
                                                    ToastKind::Error,
                                                    format!("复制失败：{err}"),
                                                    cx,
                                                );
                                            }
                                        }
                                    }),
                                ),
                            )
                            .child(
                                with_tip(apple_icon_btn("clear", LucideIcon::Trash, &p), "清空")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.set_content(String::new(), w, cx);
                                    })),
                            ),
                    ),
            )
            // Inline error banner when invalid JSON is present
            .when_some(self.error.as_ref(), |el, err| {
                el.child(
                    div()
                        .px(px(SPACE_3))
                        .pt(px(8.))
                        .pb(px(2.))
                        .bg(editor_bg)
                        .child(inline_error(
                            format!("第 {} 行第 {} 列：{}", err.line, err.column, err.message),
                            &p,
                        )),
                )
            })
            // Full-width single-pane JSON editor
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(editor_bg)
                    .pt(px(8.))
                    .px(px(4.))
                    .child(Editor::new(&self.editor).appearance(false).h_full()),
            )
            // Slim 26px status bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(26.))
                    .px(px(14.))
                    .bg(p.stage)
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .text_size(px(TEXT_2XS))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().size(px(6.)).rounded_full().bg(if is_empty {
                                p.text_placeholder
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
                                        format!("等待输入 · {mod_key}+Enter 格式化")
                                    } else if let Some(err) = &self.error {
                                        format!("语法错误 · 第 {} 行第 {} 列", err.line, err.column)
                                    } else {
                                        "合法 JSON".into()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_color(p.text_muted)
                            .child(format!("{line_count} 行 · {}", format_bytes(byte_len))),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 60.0, &p))
            })
    }
}
