use crate::state::{copy_text_to_clipboard, format_bytes, read_text_from_clipboard};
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

const ASYNC_BYTES: usize = 16 * 1024;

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
    validation: Option<Task<()>>,
    transform: Option<Task<()>>,
    checking: bool,
    _sub: Subscription,
}

impl JsonView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.editor.read(cx).is_composing()
    }

    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::from_text(initial.unwrap_or_default(), true, embedded, window, cx)
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let raw = self.current_text(cx);
        Box::new(move |window, cx| {
            cx.new(|cx| Self::from_text(raw, false, false, window, cx))
                .into()
        })
    }

    fn from_text(
        raw: String,
        format: bool,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let large = raw.len() > ASYNC_BYTES;
        let initial_text = if format && !large && !raw.is_empty() {
            format_json(&raw, 2).unwrap_or(raw)
        } else {
            raw
        };

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
                .placeholder(if cfg!(target_os = "macos") {
                    "在此粘贴或输入 JSON，按 ⌘Enter 格式化…"
                } else {
                    "在此粘贴或输入 JSON，按 Ctrl+Enter 格式化…"
                })
                .default_value(initial_text.clone())
        });

        let sub = cx.subscribe_in(
            &editor,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    let val = state.read(cx).value().to_string();
                    this.refresh_validation(val, cx);
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            embedded,
            editor,
            error: None,
            toast: ToastState::default(),
            validation: None,
            transform: None,
            checking: false,
            _sub: sub,
        };
        if format && large {
            view.apply_transform("格式化", |s| format_json(s, 2), window, cx);
        } else {
            view.refresh_validation(initial_text, cx);
        }
        view.editor.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    pub fn load_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_content(text, window, cx);
        self.apply_transform("格式化", |s| format_json(s, 2), window, cx);
        self.focus_editor(window, cx);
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

    fn refresh_validation(&mut self, text: String, cx: &mut Context<Self>) {
        self.validation = None;
        self.checking = false;
        self.error = None;
        if text.trim().is_empty() {
            return;
        }
        if text.len() > ASYNC_BYTES {
            self.checking = true;
            self.validation = Some(super::background(
                cx,
                true,
                move || validate_json(&text).err(),
                |this, error, cx| {
                    this.checking = false;
                    this.error = error;
                    cx.notify();
                },
            ));
        } else {
            self.error = validate_json(&text).err();
        }
    }

    fn apply_transform(
        &mut self,
        label: &'static str,
        f: fn(&str) -> Result<String, JsonErrorInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.current_text(cx);
        if raw.trim().is_empty() {
            self.show_toast(ToastKind::Info, "请先输入或粘贴 JSON", cx);
            return;
        }
        self.transform = None;
        self.validation = None;
        if raw.len() > ASYNC_BYTES {
            self.checking = true;
            self.transform = Some(cx.spawn_in(window, async move |this, cx| {
                let (original, result) = cx
                    .background_executor()
                    .spawn(async move {
                        let result = f(&raw);
                        (raw, result)
                    })
                    .await;
                let _ = this.update_in(cx, move |this, w, cx| {
                    if this.editor.read(cx).value().as_ref() == original.as_str() {
                        this.accept_transform(label, result, w, cx);
                    }
                });
            }));
            cx.notify();
        } else {
            self.accept_transform(label, f(&raw), window, cx);
        }
    }

    fn accept_transform(
        &mut self,
        label: &str,
        result: Result<String, JsonErrorInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checking = false;
        self.validation = None;
        match result {
            Ok(next) => {
                self.editor
                    .update(cx, |s, cx| s.replace_all(next, window, cx));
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
        self.transform = None;
        self.editor
            .update(cx, |s, cx| s.replace_all(next.clone(), window, cx));
        self.refresh_validation(next, cx);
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
            .capture_action(cx.listener(|this,action:&gpui_kit::base::input::Enter,w,cx|{
                if action.secondary && !this.is_composing(cx) {
                    this.apply_transform("格式化",|s|format_json(s,2),w,cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.is_composing(cx){return;}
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
                                            this.load_text(txt,w,cx);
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
                                    } else if self.checking {"正在检查…".into()} else if let Some(err) = &self.error {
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

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};

    #[test]
    fn cleared_or_minified_json_is_not_reloaded_on_detach() {
        let mut app = app();
        for raw in ["", "{\"b\":2,\"a\":1}"] {
            let (view, cx) = render(&mut app, |w, cx| {
                super::JsonView::new(Some("[]".into()), true, w, cx)
            });
            let build = cx.update(|w, cx| {
                view.update(cx, |t, cx| {
                    t.editor.update(cx, |s, cx| s.set_value(raw, w, cx));
                    t.detach(cx)
                })
            });
            let (shell, cx) = render(&mut app, |w, cx| {
                crate::views::DetachedToolShell::new(build, w, cx)
            });
            cx.update(|_, cx| {
                let entity = shell
                    .read(cx)
                    .inner
                    .clone()
                    .downcast::<super::JsonView>()
                    .ok()
                    .unwrap();
                assert_eq!(entity.read(cx).current_text(cx), raw);
            });
        }
    }

    #[test]
    fn format_shortcut_supports_undo() {
        let mut app = app();
        let raw = r#"{"a":1,"b":2}"#;
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::from_text(raw.into(), false, false, w, cx)
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-enter"
        } else {
            "ctrl-enter"
        });
        cx.update(|_, cx| assert!(view.read(cx).current_text(cx).contains('\n')));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).current_text(cx), raw));
    }
}
