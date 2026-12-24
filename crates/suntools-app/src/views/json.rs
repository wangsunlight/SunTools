use crate::state::{copy_text_to_clipboard, format_bytes};
use crate::ui::{
    Palette, SPACE_3, TEXT_2XS, TEXT_MD, ToastKind, ToastState, apple_filled_btn, apple_ghost_btn,
    apple_icon_btn, apple_primary_btn, apple_tool_header, font_mono, icon_label_btn, inline_error,
    render_toast_overlay,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Paste, Position, Rope, RopeExt};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use suntools_plugin::json::{JsonErrorInfo, auto_format, format_json, minify_json, validate_json};

const ASYNC_BYTES: usize = 16 * 1024;

const SAMPLE_JSON: &str = r#"{
  "app": "SunTools",
  "engine": "GPUI",
  "openSource": true,
  "license": "Apache-2.0",
  "tools": ["json", "screenshot", "crypto", "color", "timestamp"]
}"#;

pub struct JsonView {
    embedded: bool,
    editor: Entity<EditorState>,
    error: Option<JsonErrorInfo>,
    toast: ToastState,
    validation: Option<Task<()>>,
    transform: Option<Task<()>>,
    checking: bool,
    line_count: usize,
    byte_len: u64,
    is_empty: bool,
    suppress_validation_for: Option<Rope>,
    _sub: Subscription,
}

fn background_json(text: &str) -> bool {
    // Deeply nested compact input can grow far beyond its original byte length.
    text.len() > ASYNC_BYTES
        || text
            .bytes()
            .filter(|b| matches!(b, b'[' | b'{'))
            .nth(63)
            .is_some()
}

fn background_json_rope(rope: &Rope) -> bool {
    if rope.len() > ASYNC_BYTES {
        return true;
    }
    let mut openers = 0usize;
    for chunk in rope.chunks() {
        for &b in chunk.as_bytes() {
            if matches!(b, b'[' | b'{') {
                openers += 1;
                if openers >= 64 {
                    return true;
                }
            }
        }
    }
    false
}

fn compute_line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count().max(1)
    }
}

fn compute_rope_line_count(rope: &Rope) -> usize {
    let len = rope.len();
    if len == 0 {
        return 0;
    }
    let raw = rope.lines_len();
    let ends_with_newline = rope.byte(len - 1) == b'\n';
    if ends_with_newline {
        raw.saturating_sub(1).max(1)
    } else {
        raw.max(1)
    }
}

fn rope_is_blank(rope: &Rope) -> bool {
    rope.chunks().all(|chunk| chunk.trim().is_empty())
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
        let large = background_json(&raw);
        let (initial_text, initial_error) = if format && !large && !raw.trim().is_empty() {
            match auto_format(&raw) {
                Ok(formatted) => (formatted.unwrap_or(raw), None),
                Err(error) => (raw, Some(error)),
            }
        } else {
            (raw, None)
        };

        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
                .placeholder("粘贴 JSON 后自动格式化，也可以直接输入…")
                .default_value(initial_text.clone())
        });

        let sub = cx.subscribe_in(
            &editor,
            window,
            |this, state, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::Change) {
                    // Paste and the subsequent formatting can both queue a change
                    // for the same document. Neither should cancel its own transform.
                    let text = state.read(cx).text();
                    if this.suppress_validation_for.as_ref() == Some(text) {
                        return;
                    }
                    this.suppress_validation_for = None;
                    let rope = text.clone();
                    this.update_rope_stats(&rope);
                    this.refresh_validation_rope(rope, cx);
                    cx.notify();
                }
            },
        );

        let line_count = compute_line_count(&initial_text);
        let byte_len = initial_text.len() as u64;
        let is_empty = initial_text.trim().is_empty();

        let mut view = Self {
            embedded,
            editor,
            error: initial_error,
            toast: ToastState::default(),
            validation: None,
            transform: None,
            checking: false,
            line_count,
            byte_len,
            is_empty,
            suppress_validation_for: None,
            _sub: sub,
        };
        if !format {
            view.refresh_validation(initial_text, cx);
        } else if large && !is_empty {
            view.transform_text(initial_text, "格式化", auto_format, window, cx);
        }
        view.editor.update(cx, |s, cx| s.focus(window, cx));
        view
    }

    fn update_text_stats(&mut self, text: &str) {
        self.line_count = compute_line_count(text);
        self.byte_len = text.len() as u64;
        self.is_empty = text.trim().is_empty();
    }

    fn update_rope_stats(&mut self, rope: &Rope) {
        self.line_count = compute_rope_line_count(rope);
        self.byte_len = rope.len() as u64;
        self.is_empty = rope_is_blank(rope);
    }

    pub fn load_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |s, cx| s.replace_all(text, window, cx));
        self.format_after_paste(window, cx);
        self.focus_editor(window, cx);
    }

    fn format_after_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suppress_validation_for = Some(self.editor.read(cx).text().clone());
        let raw = self.current_text(cx);
        self.update_text_stats(&raw);
        if self.is_empty {
            self.refresh_validation(raw, cx);
            cx.notify();
        } else {
            self.transform_text(raw, "格式化", auto_format, window, cx);
        }
    }

    pub fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn current_text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn refresh_validation_rope(&mut self, rope: Rope, cx: &mut Context<Self>) {
        self.transform = None;
        self.validation = None;
        self.checking = false;
        self.error = None;
        if self.is_empty {
            return;
        }
        if background_json_rope(&rope) {
            self.checking = true;
            // Defer materializing the full String until after debounce and off the UI thread.
            self.validation = Some(super::background(
                cx,
                true,
                move || {
                    let text = rope.to_string();
                    validate_json(&text).err()
                },
                |this, error, cx| {
                    this.checking = false;
                    this.error = error;
                    cx.notify();
                },
            ));
        } else {
            let text = rope.to_string();
            self.error = validate_json(&text).err();
        }
    }

    fn refresh_validation(&mut self, text: String, cx: &mut Context<Self>) {
        self.transform = None;
        self.validation = None;
        self.checking = false;
        self.error = None;
        if text.trim().is_empty() {
            return;
        }
        if background_json(&text) {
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
        self.transform_text(raw, label, move |s| f(s).map(Some), window, cx);
    }

    fn transform_text(
        &mut self,
        raw: String,
        label: &'static str,
        f: impl FnOnce(&str) -> Result<Option<String>, JsonErrorInfo> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.transform = None;
        self.validation = None;
        self.error = None;
        if background_json(&raw) {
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
                    if this.editor.read(cx).text() == original.as_str() {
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
        result: Result<Option<String>, JsonErrorInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checking = false;
        self.validation = None;
        match result {
            Ok(None) => {
                self.show_toast(
                    ToastKind::Info,
                    "自动格式化结果超过 1 MiB，已保留原文，可手动格式化",
                    cx,
                );
            }
            Ok(Some(next)) => {
                self.update_text_stats(&next);
                if self.editor.read(cx).text() != next.as_str() {
                    self.editor
                        .update(cx, |s, cx| s.replace_all(next, window, cx));
                    self.suppress_validation_for = Some(self.editor.read(cx).text().clone());
                }
                self.error = None;
                self.show_toast(ToastKind::Success, format!("已{label}"), cx);
            }
            Err(err) => {
                self.error = Some(err);
                cx.notify();
            }
        }
    }

    fn jump_to_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(err) = self.error.as_ref() else {
            return;
        };
        let pos = Position::new(
            err.line.saturating_sub(1) as u32,
            err.column.saturating_sub(1) as u32,
        );
        self.editor
            .update(cx, |s, cx| s.set_cursor_position(pos, window, cx));
    }

    fn set_content(&mut self, next: String, window: &mut Window, cx: &mut Context<Self>) {
        self.transform = None;
        self.update_text_stats(&next);
        self.editor
            .update(cx, |s, cx| s.replace_all(next.clone(), window, cx));
        self.suppress_validation_for = Some(self.editor.read(cx).text().clone());
        self.refresh_validation(next, cx);
        cx.notify();
    }
}

impl Render for JsonView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let is_empty = self.is_empty;
        let byte_len = self.byte_len;
        let line_count = self.line_count;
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
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                let editor = this.editor.read(cx);
                if editor.is_composing() || !editor.focus_handle(cx).is_focused(window) {
                    return;
                }
                // Let the native action handle selections, multiple cursors and undo.
                // Format the resulting document only if paste actually changed it.
                let before = editor.text().clone();
                let selection = editor.selected_range();
                cx.defer_in(window, move |this, window, cx| {
                    let editor = this.editor.read(cx);
                    if !editor.is_composing()
                        && (editor.text() != &before || editor.selected_range() != selection)
                    {
                        this.format_after_paste(window, cx);
                    }
                });
            }))
            .capture_action(cx.listener(|this, action: &gpui_kit::base::input::Enter, w, cx| {
                if action.secondary && !this.is_composing(cx) {
                    this.apply_transform("格式化", |s| format_json(s, 2), w, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.is_composing(cx) {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if ev.keystroke.modifiers.secondary(cx)
                    && (key == "enter"
                        || (ev.keystroke.modifiers.shift && key.eq_ignore_ascii_case("f")))
                {
                    this.apply_transform("格式化", |s| format_json(s, 2), window, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers.secondary(cx)
                    && ev.keystroke.modifiers.shift
                    && !ev.keystroke.modifiers.alt
                    && key.eq_ignore_ascii_case("m")
                {
                    this.apply_transform("压缩", minify_json, window, cx);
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
                            .occlude()
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .mr(px(8.))
                                    .child("JSON"),
                            )
                            .child(
                                apple_primary_btn("fmt", "格式化")
                                    .disabled(is_empty)
                                    .tooltip(format!("2 空格格式化 ({mod_key}+Enter)"))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.apply_transform(
                                            "格式化",
                                            |s| format_json(s, 2),
                                            w,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                apple_filled_btn("min", "压缩")
                                    .disabled(is_empty)
                                    .tooltip(format!("压缩为单行 ({mod_key}+Shift+M)"))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.apply_transform("压缩", minify_json, w, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .occlude()
                            .when(is_empty, |el| {
                                el.child(
                                    apple_ghost_btn("sample", "示例")
                                        .tooltip("填入示例 JSON")
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.set_content(SAMPLE_JSON.to_string(), w, cx);
                                        })),
                                )
                            })
                            .child(
                                icon_label_btn("paste", LucideIcon::ClipboardPaste, "粘贴")
                                    .tooltip("粘贴到光标或选区并自动格式化")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        if this.is_composing(cx) {
                                            return;
                                        }
                                        this.focus_editor(w, cx);
                                        w.dispatch_action(Box::new(Paste), cx);
                                    })),
                            )
                            .child(
                                icon_label_btn("copy", LucideIcon::Copy, "复制")
                                    .disabled(is_empty)
                                    .tooltip("复制全部 JSON")
                                    .on_click(cx.listener(|this, _, _, cx| {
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
                                    })),
                            )
                            .child(
                                apple_icon_btn("clear", LucideIcon::Trash)
                                    .disabled(is_empty)
                                    .tooltip("清空")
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
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(SPACE_3))
                        .pt(px(8.))
                        .pb(px(2.))
                        .bg(editor_bg)
                        .child(
                            div().flex_1().min_w_0().child(inline_error(
                                format!(
                                    "第 {} 行第 {} 列：{}",
                                    err.line, err.column, err.message
                                ),
                                &p,
                            )),
                        )
                        .child(
                            apple_ghost_btn("json-jump-err", "定位")
                                .h(px(26.))
                                .text_color(p.danger)
                                .tooltip("将光标跳转到语法错误位置")
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.jump_to_error(w, cx);
                                })),
                        ),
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
                            .child(if self.checking {
                                Spinner::new().xsmall().into_any_element()
                            } else {
                                div()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(if is_empty {
                                        p.text_placeholder
                                    } else if self.error.is_some() {
                                        p.danger
                                    } else {
                                        p.success
                                    })
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_color(if self.error.is_some() {
                                        p.danger
                                    } else {
                                        p.text_muted
                                    })
                                    .child(if is_empty {
                                        format!("粘贴后自动格式化 · {mod_key}+Enter 手动格式化")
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
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 60.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use crate::ui_tests::{app, render};
    use gpui_kit::ClipboardItem;

    const PASTE: &str = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };
    const UNDO: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };

    #[test]
    fn keyboard_paste_formats_and_undo_does_not_reformat() {
        for embedded in [false, true] {
            let mut app = app();
            let raw = r#"{"b":[1,2],"a":true}"#;
            let (view, cx) = render(&mut app, |w, cx| {
                super::JsonView::new(None, embedded, w, cx)
            });
            cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw.into())));
            cx.simulate_keystrokes(PASTE);
            cx.update(|_, cx| {
                let v = view.read(cx);
                let expected = super::format_json(raw, 2).unwrap();
                assert_eq!(v.current_text(cx), expected);
                assert_eq!(v.line_count, expected.lines().count());
                assert_eq!(v.byte_len, expected.len() as u64);
                assert!(!v.checking && v.error.is_none());
            });
            cx.simulate_keystrokes(UNDO);
            cx.update(|_, cx| assert_eq!(view.read(cx).current_text(cx), raw));
            cx.simulate_keystrokes(UNDO);
            cx.update(|_, cx| assert!(view.read(cx).current_text(cx).is_empty()));
        }
    }

    #[test]
    fn paste_action_formats_the_document_after_replacing_a_selection() {
        let mut app = app();
        let raw = r#"{"名称":null,"keep":2}"#;
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::from_text(raw.into(), false, true, w, cx)
        });
        cx.update(|w, cx| {
            let start = raw.find("null").unwrap();
            view.read(cx).editor.clone().update(cx, |e, cx| {
                e.set_selected_range(start..start + 4, cx);
            });
            cx.write_to_clipboard(ClipboardItem::new_string("[1,2]".into()));
            w.dispatch_action(Box::new(super::Paste), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).current_text(cx),
                super::format_json(&raw.replace("null", "[1,2]"), 2).unwrap()
            );
        });
    }

    #[test]
    fn toolbar_paste_respects_selection_and_undo() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let raw = r#"{"name":null,"keep":2}"#;
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::from_text(raw.into(), false, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let start = raw.find("null").unwrap();
            view.read(cx)
                .editor
                .clone()
                .update(cx, |e, cx| e.set_selected_range(start..start + 4, cx));
            cx.write_to_clipboard(ClipboardItem::new_string("[1,2]".into()));
        });
        let paste = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("paste").bounds().center()
        });
        cx.simulate_click(paste, Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).current_text(cx),
                super::format_json(&raw.replace("null", "[1,2]"), 2).unwrap()
            )
        });
        cx.simulate_keystrokes(UNDO);
        cx.simulate_keystrokes(UNDO);
        cx.update(|_, cx| assert_eq!(view.read(cx).current_text(cx), raw));
    }

    #[test]
    fn invalid_paste_preserves_input_and_typing_only_validates() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| super::JsonView::new(None, true, w, cx));
        let raw = r#"{"a":1"#;
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw.into())));
        cx.simulate_keystrokes(PASTE);
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).current_text(cx), raw);
            assert!(view.read(cx).error.is_some());
        });
        cx.simulate_input("}");
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).current_text(cx), r#"{"a":1}"#);
            assert!(view.read(cx).error.is_none());
        });
    }

    #[test]
    fn deep_import_keeps_original_when_indentation_exceeds_budget() {
        let mut app = app();
        let raw = format!(
            "{}[{}0]{}",
            "[".repeat(126),
            "0,".repeat(7970),
            "]".repeat(126)
        );
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::new(Some(raw.clone()), true, w, cx)
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.current_text(cx), raw);
            assert!(!v.checking && v.error.is_none());
        });
    }

    #[test]
    fn large_paste_finishes_in_the_background() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| super::JsonView::new(None, true, w, cx));
        let raw = format!(r#"{{"data":"{}"}}"#, "x".repeat(super::ASYNC_BYTES));
        cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw.clone())));
        cx.simulate_keystrokes(PASTE);
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.current_text(cx), super::format_json(&raw, 2).unwrap());
            assert!(!v.checking && v.error.is_none());
        });
    }

    #[test]
    fn empty_clipboard_leaves_minified_json_and_its_selection_untouched() {
        let mut app = app();
        let raw = r#"{"a":1}"#;
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::from_text(raw.into(), false, true, w, cx)
        });
        cx.update(|w, cx| {
            view.read(cx)
                .editor
                .clone()
                .update(cx, |e, cx| e.select_all(w, cx));
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        });
        cx.simulate_keystrokes(PASTE);
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.current_text(cx), raw);
            assert_eq!(v.editor.read(cx).selected_range(), 0..raw.len());
            cx.write_to_clipboard(ClipboardItem::new_string(raw.into()));
        });
        cx.simulate_keystrokes(PASTE);
        cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).current_text(cx),
                super::format_json(raw, 2).unwrap()
            )
        });
    }

    #[test]
    fn formatting_a_large_import_never_overwrites_a_later_edit() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| super::JsonView::new(None, true, w, cx));
        let raw = format!(r#"{{"data":"{}"}}"#, "x".repeat(super::ASYNC_BYTES));
        let newer = r#"{"new":true}"#;
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.load_text(raw, w, cx);
                assert!(v.checking);
                v.editor.update(cx, |e, cx| e.replace_all(newer, w, cx));
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert_eq!(v.current_text(cx), newer);
            assert!(!v.checking && v.error.is_none());
        });
    }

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

    #[test]
    fn rope_stats_match_string_line_count_and_blank_checks() {
        for sample in [
            "",
            "   ",
            "\n\t  \r\n",
            "{}",
            "{}\n",
            "{\n  \"a\": 1,\n  \"b\": \"中文\"\n}",
            "a\r\nb\r\n",
            "line1\n\nline3",
        ] {
            let rope = super::Rope::from(sample);
            assert_eq!(
                super::compute_rope_line_count(&rope),
                super::compute_line_count(sample),
                "sample={sample:?}"
            );
            assert_eq!(
                super::rope_is_blank(&rope),
                sample.trim().is_empty(),
                "sample={sample:?}"
            );
        }
    }

    #[test]
    fn minify_shortcut_and_jump_to_error_position_editor() {
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let pretty = "{\n  \"a\": 1,\n  \"b\": 2\n}";
        let (view, cx) = render(&mut app, |w, cx| {
            super::JsonView::from_text(pretty.into(), false, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(590.)));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-shift-m"
        } else {
            "ctrl-shift-m"
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).current_text(cx), r#"{"a":1,"b":2}"#));

        let broken = "{\n  \"a\": 1,\n  \"b\": ]\n}";
        cx.update(|w, cx| {
            view.update(cx, |v, cx| v.set_content(broken.into(), w, cx));
            w.render_frame(cx);
            assert!(w.find("json-jump-err").visible());
            w.click("json-jump-err", cx);
            let offset = view.read(cx).editor.read(cx).selected_range().start;
            assert_eq!(offset, broken.find(']').unwrap());
        });
    }
}
