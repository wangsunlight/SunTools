mod scan;

use crate::state::{
    AppState, clone_render_image, copy_image_to_clipboard, rgba_to_render_image,
    run_embedded_dialog,
};
use crate::ui::{
    Palette, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState, apple_filled_btn, apple_primary_btn,
    apple_tool_header, icon_label_btn, render_toast_overlay, section_label, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{InputEvent, Paste, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::RgbaImage;
use std::sync::Arc;

pub(crate) fn save_png_blocking(image: Arc<RgbaImage>) -> Option<anyhow::Result<()>> {
    rfd::FileDialog::new()
        .set_file_name("SunTools_QR.png")
        .add_filter("PNG", &["png"])
        .save_file()
        .map(|path| {
            image
                .save_with_format(path, image::ImageFormat::Png)
                .map_err(Into::into)
        })
}

pub(crate) struct Preview {
    pub pixels: Arc<RgbaImage>,
    pub image: Arc<RenderImage>,
}

impl Preview {
    pub fn generate(text: &str) -> anyhow::Result<Self> {
        let pixels = suntools_tools::qr_tool::qr_image(text)?;
        Ok(Self {
            image: rgba_to_render_image(&pixels),
            pixels: Arc::new(pixels),
        })
    }
}

pub struct QrView {
    embedded: bool,
    input: Entity<TextareaState>,
    scanning: bool,
    scanner: scan::Scanner,
    preview: Option<Preview>,
    error: Option<String>,
    generation: Option<Task<()>>,
    saving: bool,
    toast: ToastState,
    _subscription: Subscription,
}

impl QrView {
    pub fn open(
        initial: Option<String>,
        scan: bool,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = initial.unwrap_or_default();
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入或粘贴文本、网址…")
                .default_value(text.clone())
        });
        let subscription = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.generate(input.read(cx).value().to_string(), cx);
            }
        });
        cx.on_release(|view, cx| {
            if let Some(preview) = view.preview.take() {
                cx.drop_image(preview.image, None);
            }
            if let scan::ScanState::Ready { image, .. } = std::mem::take(&mut view.scanner.state) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let mut view = Self {
            embedded,
            input,
            scanning: scan,
            scanner: scan::Scanner::new(cx),
            preview: None,
            error: None,
            generation: None,
            saving: false,
            toast: ToastState::default(),
            _subscription: subscription,
        };
        view.generate(text, cx);
        view.focus_input(window, cx);
        view
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning {
            window.focus(&self.scanner.focus, cx);
        } else {
            self.input.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub fn select_scan(&mut self, scan: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning != scan {
            self.scanning = scan;
            self.toast.clear();
        }
        self.focus_input(window, cx);
        cx.notify();
    }

    pub fn is_composing(&self, cx: &App) -> bool {
        !self.scanning && self.input.read(cx).is_composing()
    }

    pub fn set_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.scanning = false;
        // Programmatic replacement does not emit the editor's Change event.
        self.input
            .update(cx, |s, cx| s.set_value(text.clone(), window, cx));
        self.generate(text, cx);
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let text = self.input.read(cx).value().to_string();
        let scanning = self.scanning;
        // Clone the preview image into a brand-new `RenderImage` (`ImageId`) so releasing
        // the source embedded `QrView` never evicts the detached window's GPU texture.
        let state = match &self.scanner.state {
            scan::ScanState::Ready {
                image,
                codes,
                index,
            } => clone_render_image(image).map_or(scan::ScanState::Empty, |cloned| {
                scan::ScanState::Ready {
                    image: cloned,
                    codes: Arc::clone(codes),
                    index: *index,
                }
            }),
            other => other.clone(),
        };
        Box::new(move |w, cx| {
            cx.new(|cx| {
                let mut view = Self::open(Some(text), scanning, false, w, cx);
                view.restore_scan(state, w, cx);
                view
            })
            .into()
        })
    }

    fn replace_preview(&mut self, next: Option<Preview>, cx: &mut Context<Self>) {
        let next_img = next.as_ref().map(|p| Arc::clone(&p.image));
        if let Some(old) = std::mem::replace(&mut self.preview, next)
            && !next_img
                .as_ref()
                .is_some_and(|n| Arc::ptr_eq(&old.image, n))
        {
            cx.drop_image(old.image, None);
        }
    }

    fn generate(&mut self, text: String, cx: &mut Context<Self>) {
        // Cancel the previous job and prevent exporting its image while editing.
        self.generation = None;
        self.replace_preview(None, cx);
        self.error = None;
        self.toast.clear();
        if !text.trim().is_empty() {
            self.generation = Some(super::background(
                cx,
                text.len() > 256,
                move || Preview::generate(&text),
                |this, result, cx| {
                    this.generation = None;
                    match result {
                        Ok(preview) => this.replace_preview(Some(preview), cx),
                        Err(error) => this.error = Some(error.to_string()),
                    }
                    cx.notify();
                },
            ));
        }
        cx.notify();
    }

    fn notify_result(&mut self, kind: ToastKind, msg: &'static str, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = &self.preview else { return };
        if copy_image_to_clipboard(&preview.pixels).is_ok() {
            self.notify_result(ToastKind::Success, "已复制二维码图片", cx);
        } else {
            self.notify_result(ToastKind::Error, "复制失败，请重试", cx);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(preview) = &self.preview else { return };
        if self.saving {
            return;
        }
        self.saving = true;
        let pixels = preview.pixels.clone();
        run_embedded_dialog(
            self.embedded,
            window,
            cx,
            move || save_png_blocking(pixels),
            |this, result, _, cx| {
                this.saving = false;
                match result {
                    Ok(Some(Ok(()))) => this.notify_result(ToastKind::Success, "二维码已保存", cx),
                    Ok(None) => cx.notify(),
                    _ => this.notify_result(ToastKind::Error, "保存失败，请更换目录后重试", cx),
                }
            },
        );
        cx.notify();
    }
}

impl QrView {
    fn generator_body(
        &self,
        p: &Palette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let size = window.viewport_size();
        let narrow = size.width < px(640.);
        let edge = (f32::from(size.height) - 224.)
            .min(f32::from(size.width) * 0.38)
            .clamp(132., 280.);
        let ready = self.preview.is_some();
        let preview = if let Some(code) = &self.preview {
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(p.border)
                .p(px(4.))
                .bg(rgb(0xffffff))
                .child(
                    img(code.image.clone())
                        .size(px(edge))
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            let hint = self
                .error
                .as_deref()
                .unwrap_or(if self.generation.is_some() {
                    "正在生成…"
                } else {
                    "输入内容后自动生成二维码"
                });
            div()
                .size(px(edge))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .child(if self.generation.is_some() {
                    Spinner::new().into_any_element()
                } else {
                    Icon::new(LucideIcon::QrCode)
                        .size(px(56.))
                        .text_color(if self.error.is_some() {
                            p.danger
                        } else {
                            p.text_placeholder
                        })
                        .into_any_element()
                })
                .child(
                    div()
                        .text_center()
                        .text_size(px(TEXT_SM))
                        .text_color(if self.error.is_some() {
                            p.danger
                        } else {
                            p.text_muted
                        })
                        .child(hint.to_owned()),
                )
        };
        let input =
            surface_card(p)
                .p_0()
                .flex_1()
                .min_w_0()
                .min_h(px(140.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(14.))
                        .h(px(40.))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .child(section_label("文本或链接", p))
                        .child(div().text_size(px(TEXT_XS)).text_color(p.text_muted).child(
                            format!("{} 字符", self.input.read(cx).value().chars().count()),
                        )),
                )
                .child(
                    div().flex_1().min_h_0().px(px(10.)).py(px(8.)).child(
                        Textarea::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .h_full(),
                    ),
                );
        let output = surface_card(p)
            .flex()
            .items_center()
            .justify_center()
            .gap(px(20.))
            .when(!narrow, |el| el.w(px(edge + 48.)).flex_shrink_0())
            .child(preview)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        apple_primary_btn("qr-copy-image", "复制图片")
                            .disabled(!ready)
                            .on_click(cx.listener(|v, _, _, cx| v.copy(cx))),
                    )
                    .child(
                        apple_filled_btn(
                            "qr-save-png",
                            if self.saving {
                                "保存中…"
                            } else {
                                "保存 PNG"
                            },
                        )
                        .disabled(!ready)
                        .loading(self.saving)
                        .on_click(cx.listener(|v, _, w, cx| v.save(w, cx))),
                    ),
            );
        div()
            .id("qr-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .when(narrow, |el| el.flex_col())
            .p(px(16.))
            .gap(px(14.))
            .child(input)
            .child(output)
    }
}

impl Render for QrView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let clear_disabled = if self.scanning {
            matches!(self.scanner.state, scan::ScanState::Empty)
        } else {
            self.input.read(cx).value().is_empty()
        };
        let body = if self.scanning {
            self.scanner_body(&p, window, cx)
        } else {
            self.generator_body(&p, window, cx)
        };
        div()
            .track_focus(&self.scanner.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.brand_soft))
            .on_drop(cx.listener(|v, files: &ExternalPaths, w, cx| v.scan_paths(files, w, cx)))
            .capture_action(cx.listener(|v, _: &Paste, w, cx| {
                if v.try_paste_image(w, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|v, ev: &KeyDownEvent, w, cx| {
                if !v.scanning {
                    return;
                }
                let key = ev.keystroke.key.as_str();
                if ev.keystroke.modifiers.secondary(cx) && key.eq_ignore_ascii_case("v") {
                    v.try_paste_image(w, cx);
                    cx.stop_propagation();
                } else if ev.keystroke.modifiers == Modifiers::default()
                    && !v.scanner.is_output_focused(w, cx)
                    && matches!(key, "left" | "right")
                {
                    v.switch_code(key == "right", w, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("二维码")
                            .child(
                                div().occlude().child(
                                    TabBar::new("qr-mode")
                                        .segmented()
                                        .xsmall()
                                        .selected_index(usize::from(self.scanning))
                                        .on_click(cx.listener(|v, idx: &usize, w, cx| {
                                            v.select_scan(*idx == 1, w, cx)
                                        }))
                                        .child(Tab::new().label("生成"))
                                        .child(Tab::new().label("图片解析")),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .occlude()
                            .gap(px(4.))
                            .child(
                                icon_label_btn(
                                    "qr-paste",
                                    LucideIcon::ClipboardPaste,
                                    if self.scanning {
                                        "粘贴图片"
                                    } else {
                                        "粘贴"
                                    },
                                )
                                .on_click(cx.listener(
                                    |v, _, w, cx| {
                                        if v.scanning {
                                            v.try_paste_image(w, cx);
                                        } else if !v.is_composing(cx) {
                                            v.focus_input(w, cx);
                                            w.dispatch_action(Box::new(Paste), cx);
                                        }
                                    },
                                )),
                            )
                            .child(
                                icon_label_btn("qr-clear", LucideIcon::Trash, "清空")
                                    .disabled(clear_disabled)
                                    .on_click(cx.listener(|v, _, w, cx| {
                                        if v.scanning {
                                            v.restore_scan(scan::ScanState::Empty, w, cx);
                                        } else {
                                            v.set_text(String::new(), w, cx);
                                        }
                                        v.focus_input(w, cx);
                                    })),
                            ),
                    ),
            )
            .child(body)
            .when_some(self.toast.active(), |el, msg| {
                el.child(render_toast_overlay(msg, 60., &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::QrView;
    use crate::ui_tests::{app, render};
    use gpui_kit::{ClipboardItem, px, size, test::TestWindowExt};

    #[test]
    fn paste_generates_a_readable_code_and_clear_drops_the_image() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| QrView::open(None, false, true, w, cx));
        cx.simulate_resize(size(px(750.), px(540.)));
        let text = "SunTools 测试\nhttps://example.org/qr";
        cx.update(|w, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
            w.render_frame(cx);
            w.click("qr-paste", cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert_eq!(v.input.read(cx).value().as_str(), text);
            let pixels = &v.preview.as_ref().unwrap().pixels;
            assert_eq!(suntools_capture::decode_qr(pixels).as_deref(), Some(text));
            w.render_frame(cx);
            w.click("qr-clear", cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.input.read(cx).value().is_empty());
            assert!(v.preview.is_none() && v.error.is_none() && v.generation.is_none());
        });
    }

    #[test]
    fn edited_text_replaces_pending_preview_in_detached_tool() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            QrView::open(Some("old".repeat(100)), false, false, w, cx)
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| v.set_text("new".into(), w, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let pixels = &view.read(cx).preview.as_ref().unwrap().pixels;
            assert_eq!(suntools_capture::decode_qr(pixels).as_deref(), Some("new"));
        });
    }

    #[test]
    fn detach_clones_scan_image_and_switch_code_preserves_shared_image() {
        use super::scan::ScanState;
        use crate::state::rgba_to_render_image;
        use std::sync::Arc;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| QrView::open(None, true, true, w, cx));
        let original_img = rgba_to_render_image(&image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([10, 20, 30, 255]),
        ));
        let weak_orig = Arc::downgrade(&original_img);

        let build = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.restore_scan(
                    ScanState::Ready {
                        image: Arc::clone(&original_img),
                        codes: Arc::from(["first".to_string(), "second".to_string()]),
                        index: 0,
                    },
                    w,
                    cx,
                );
                // Switching between multiple codes reuses the same RenderImage safely.
                v.switch_code(true, w, cx);
                match &v.scanner.state {
                    ScanState::Ready { image, index, .. } => {
                        assert_eq!(*index, 1);
                        assert!(Arc::ptr_eq(image, &original_img));
                    }
                    _ => panic!("expected Ready scan state"),
                }
                v.detach(cx)
            })
        });
        drop(original_img);

        // Clearing the source view releases the original Arc (and drops its ImageId)
        // without invalidating the detached clone prepared in `build`.
        assert!(weak_orig.upgrade().is_some());
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.restore_scan(ScanState::Empty, w, cx);
            });
        });
        assert!(weak_orig.upgrade().is_none());

        // Detaching produces a brand-new RenderImage (`ImageId`) independent of the source view.
        let (shell, cx_det) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx_det.update(|_, cx| {
            let detached = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<QrView>()
                .ok()
                .unwrap();
            match &detached.read(cx).scanner.state {
                ScanState::Ready { image, index, .. } => {
                    assert_eq!(*index, 1);
                    assert_eq!(
                        image.size(0),
                        gpui_kit::size(gpui_kit::DevicePixels(4), gpui_kit::DevicePixels(4))
                    );
                }
                _ => panic!("expected Ready scan state in detached QrView"),
            }
        });
    }
}
