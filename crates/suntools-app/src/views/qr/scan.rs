use super::*;
use crate::state::{QrCaptureResult, copy_text_to_clipboard, run_native_deferred};
use crate::ui::{apple_icon_btn, readonly_output};
use image::{ImageFormat, ImageReader};
use std::io::{Cursor, Read};
use std::path::PathBuf;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;
const LARGE: &str = "图片过大，请裁剪二维码区域后重试";
const INVALID: &str = "无法读取图片，请选择 PNG、JPEG、WebP、BMP 或 TIFF 文件";

pub(super) enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
    Screenshot(RgbaImage),
}

#[derive(Clone, Default)]
pub(super) enum ScanState {
    #[default]
    Empty,
    Loading(Arc<Source>),
    Failed(&'static str),
    Ready {
        image: Arc<RenderImage>,
        codes: Arc<[String]>,
        index: usize,
    },
}

pub(super) struct Scanner {
    pub focus: FocusHandle,
    pub state: ScanState,
    job: Option<Task<()>>,
    picking: bool,
    capturing: bool,
    output: Option<Entity<TextareaState>>,
}

impl Scanner {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            state: ScanState::Empty,
            job: None,
            picking: false,
            capturing: false,
            output: None,
        }
    }

    pub(super) fn is_output_focused(&self, w: &Window, cx: &App) -> bool {
        self.output
            .as_ref()
            .is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(w))
    }
}

fn decode(source: &Source) -> Result<ScanState, &'static str> {
    let mut buffer = Vec::new();
    let bytes = match source {
        Source::Screenshot(pixels) => return scan_pixels(pixels),
        Source::Bytes(bytes) => bytes,
        Source::File(path) => {
            let file = std::fs::File::open(path).map_err(|_| "无法打开图片，请检查文件或权限")?;
            let metadata = file.metadata().map_err(|_| INVALID)?;
            if !metadata.is_file() {
                return Err(INVALID);
            }
            if metadata.len() > MAX_BYTES as u64 {
                return Err(LARGE);
            }
            file.take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut buffer)
                .map_err(|_| INVALID)?;
            &buffer
        }
    };
    if bytes.len() > MAX_BYTES {
        return Err(LARGE);
    }
    let format = image::guess_format(bytes).map_err(|_| INVALID)?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::WebP
            | ImageFormat::Bmp
            | ImageFormat::Tiff
    ) {
        return Err(INVALID);
    }
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (w, h) = reader().into_dimensions().map_err(|_| INVALID)?;
    if w.max(h) > 16384 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(LARGE);
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(192 * 1024 * 1024);
    let mut decoder = reader();
    decoder.limits(limits);
    let pixels = decoder.decode().map_err(|_| INVALID)?.into_rgba8();
    scan_pixels(&pixels)
}

fn scan_pixels(pixels: &RgbaImage) -> Result<ScanState, &'static str> {
    let (w, h) = pixels.dimensions();
    if w.max(h) > 16384 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(LARGE);
    }
    let codes = suntools_capture::decode_qr_codes(pixels);
    // Keep only a bounded preview after scanning at the original resolution.
    let resized;
    let preview = if w.max(h) > 880 {
        let scale = 880.0 / w.max(h) as f64;
        resized = image::imageops::thumbnail(
            pixels,
            (w as f64 * scale).max(1.) as u32,
            (h as f64 * scale).max(1.) as u32,
        );
        &resized
    } else {
        pixels
    };
    Ok(ScanState::Ready {
        image: rgba_to_render_image(preview),
        codes: codes.into(),
        index: 0,
    })
}

impl QrView {
    pub(crate) fn has_external_dialog(&self) -> bool {
        self.saving || self.scanner.picking || self.scanner.capturing
    }

    pub(super) fn restore_scan(
        &mut self,
        state: ScanState,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Replacing the task cancels delivery of obsolete results, including after Clear.
        self.scanner.job = None;
        self.scanner.output = None;
        match &state {
            ScanState::Loading(source) => {
                let source = source.clone();
                self.scanner.job = Some(cx.spawn_in(w, async move |view, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { decode(&source).unwrap_or_else(ScanState::Failed) })
                        .await;
                    let _ = view.update_in(cx, |v, w, cx| v.restore_scan(result, w, cx));
                }));
            }
            ScanState::Ready { codes, index, .. } => {
                if let Some(text) = codes.get(*index) {
                    self.scanner.output =
                        Some(cx.new(|cx| TextareaState::new(w, cx).default_value(text.clone())));
                }
            }
            _ => {}
        }
        let next_img = match &state {
            ScanState::Ready { image, .. } => Some(Arc::clone(image)),
            _ => None,
        };
        let prev = std::mem::replace(&mut self.scanner.state, state);
        if let ScanState::Ready { image: old_img, .. } = prev
            && !next_img
                .as_ref()
                .is_some_and(|new_img| Arc::ptr_eq(&old_img, new_img))
        {
            cx.drop_image(old_img, Some(w));
        }
        cx.notify();
    }

    fn scan_image(&mut self, source: Source, w: &mut Window, cx: &mut Context<Self>) {
        self.select_scan(true, w, cx);
        self.restore_scan(ScanState::Loading(Arc::new(source)), w, cx);
    }

    pub(super) fn scan_paths(
        &mut self,
        paths: &ExternalPaths,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let [path] = paths.paths() {
            self.scan_image(Source::File(path.clone()), w, cx);
        } else {
            self.notify_result(ToastKind::Info, "请每次选择一张图片", cx);
        }
    }

    pub(super) fn try_paste_image(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(clip) = cx.read_from_clipboard() {
            for entry in clip.entries {
                match entry {
                    ClipboardEntry::Image(image) => {
                        self.scan_image(Source::Bytes(image.bytes), w, cx)
                    }
                    ClipboardEntry::ExternalPaths(files) => self.scan_paths(&files, w, cx),
                    ClipboardEntry::String(_) => continue,
                }
                return true;
            }
        }
        if self.scanning {
            self.notify_result(ToastKind::Info, "剪贴板中没有图片", cx);
        }
        self.scanning
    }

    fn capture_screen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.scanner.capturing || self.scanner.picking {
            return;
        }
        match crate::window_manager::start_qr_capture(w, cx) {
            Ok(rx) => self.await_capture(rx, w, cx),
            Err(message) => self.notify_result(ToastKind::Error, message, cx),
        }
    }

    fn await_capture(
        &mut self,
        rx: async_channel::Receiver<QrCaptureResult>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scanner.capturing = true;
        cx.notify();
        let embedded = self.embedded;
        cx.spawn_in(w, async move |view, cx| {
            let result = rx.recv().await;
            let _ = cx.update(|w, cx| {
                let visible = !embedded || cx.global::<AppState>().windows.lock().launcher_visible;
                if visible {
                    run_native_deferred(w, cx, move |raw| {
                        suntools_platform::set_window_visible(raw, true, true, false);
                        if !embedded {
                            suntools_platform::set_window_topmost(raw, false);
                        }
                    });
                }
                let _ = view.update(cx, |v, cx| {
                    v.scanner.capturing = false;
                    match result {
                        Ok(Ok(pixels)) => v.scan_image(Source::Screenshot(pixels), w, cx),
                        Ok(Err(message)) => v.notify_result(ToastKind::Error, message, cx),
                        // The channel closes on Esc, right click or external window close.
                        Err(_) => cx.notify(),
                    }
                });
            });
        })
        .detach();
    }

    fn pick_image(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.scanner.picking || self.scanner.capturing {
            return;
        }
        self.scanner.picking = true;
        cx.notify();
        run_embedded_dialog(
            self.embedded,
            w,
            cx,
            || {
                rfd::FileDialog::new()
                    .add_filter(
                        "二维码图片",
                        &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"],
                    )
                    .pick_file()
            },
            |v, file, w, cx| {
                v.scanner.picking = false;
                match file {
                    Ok(Some(path)) => v.scan_image(Source::File(path), w, cx),
                    Ok(None) => cx.notify(),
                    Err(_) => v.notify_result(ToastKind::Error, "无法打开文件选择器", cx),
                }
            },
        );
    }

    pub(super) fn switch_code(&mut self, next: bool, w: &mut Window, cx: &mut Context<Self>) {
        let ScanState::Ready {
            image,
            codes,
            index,
        } = &self.scanner.state
        else {
            return;
        };
        if codes.len() < 2 {
            return;
        }
        let step = if next { 1 } else { codes.len() - 1 };
        w.focus(&self.scanner.focus, cx);
        self.restore_scan(
            ScanState::Ready {
                image: image.clone(),
                codes: codes.clone(),
                index: (*index + step) % codes.len(),
            },
            w,
            cx,
        );
    }

    fn copy_result(&mut self, cx: &mut Context<Self>) {
        let Some(result) = &self.scanner.output else {
            return;
        };
        if copy_text_to_clipboard(&result.read(cx).value()).is_ok() {
            self.notify_result(ToastKind::Success, "已复制解析结果", cx);
        } else {
            self.notify_result(ToastKind::Error, "复制失败，请重试", cx);
        }
    }

    pub(super) fn scanner_body(
        &self,
        p: &Palette,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let narrow = w.viewport_size().width < px(640.);
        let body = div()
            .id("qr-scan-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .p(px(16.))
            .gap(px(14.))
            .when(narrow, |b| b.flex_col());
        let loaded = matches!(self.scanner.state, ScanState::Ready { .. });
        let actions = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_wrap()
            .gap(px(10.))
            .child(
                apple_primary_btn("qr-capture", "截图识别")
                    .loading(self.scanner.capturing)
                    .disabled(self.scanner.picking)
                    .on_click(cx.listener(|v, _, w, cx| v.capture_screen(w, cx))),
            )
            .child(
                apple_filled_btn(
                    "qr-open-image",
                    if loaded {
                        "更换图片"
                    } else {
                        "选择图片"
                    },
                )
                .loading(self.scanner.picking)
                .disabled(self.scanner.capturing)
                .on_click(cx.listener(|v, _, w, cx| v.pick_image(w, cx))),
            );
        let ScanState::Ready {
            image,
            codes,
            index,
        } = &self.scanner.state
        else {
            let loading = matches!(self.scanner.state, ScanState::Loading(_));
            let (title, error) = match self.scanner.state {
                ScanState::Loading(_) => ("正在解析图片…", false),
                ScanState::Failed(message) => (message, true),
                _ => ("截图或拖入二维码图片", false),
            };
            let shortcut = if cfg!(target_os = "macos") {
                "⌘V"
            } else {
                "Ctrl+V"
            };
            return body.child(
                surface_card(p)
                    .flex_1()
                    .min_h(px(230.))
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(66.))
                            .rounded(px(16.))
                            .bg(if error { p.danger_soft } else { p.brand_soft })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(if loading {
                                Spinner::new().into_any_element()
                            } else {
                                Icon::new(if error {
                                    LucideIcon::TriangleAlert
                                } else {
                                    LucideIcon::ScanLine
                                })
                                .size(px(34.))
                                .text_color(if error { p.danger } else { p.brand_text })
                                .into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if error { p.danger } else { p.text })
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_muted)
                            .child(format!(
                                "支持 PNG、JPEG、WebP、BMP、TIFF，也可按 {shortcut} 粘贴截图"
                            )),
                    )
                    .child(actions.mt(px(6.))),
            );
        };
        let preview = surface_card(p)
            .flex_1()
            .min_w_0()
            .min_h(px(200.))
            .gap(px(14.))
            .items_center()
            .justify_center()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(rgb(0xffffff))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .child(
                        img(image.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(actions);
        let result = surface_card(p)
            .flex_1()
            .min_w_0()
            .min_h(px(180.))
            .p_0()
            .child(
                div()
                    .h(px(44.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(section_label("解析结果", p))
                    .when(codes.len() > 1, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    apple_icon_btn("qr-prev", LucideIcon::ChevronLeft)
                                        .tooltip("上一个")
                                        .on_click(
                                            cx.listener(|v, _, w, cx| v.switch_code(false, w, cx)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_SM))
                                        .text_color(p.text_secondary)
                                        .child(format!("{} / {}", index + 1, codes.len())),
                                )
                                .child(
                                    apple_icon_btn("qr-next", LucideIcon::ChevronRight)
                                        .tooltip("下一个")
                                        .on_click(
                                            cx.listener(|v, _, w, cx| v.switch_code(true, w, cx)),
                                        ),
                                ),
                        )
                    }),
            )
            .when_some(self.scanner.output.as_ref(), |el, text| {
                el.child(
                    div()
                        .id("qr-result")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .px(px(6.))
                        .py(px(4.))
                        .child(readonly_output(text, "解析结果").h_full()),
                )
                .child(
                    div().flex().justify_end().p(px(14.)).child(
                        apple_primary_btn("qr-copy-text", "复制内容")
                            .on_click(cx.listener(|v, _, _, cx| v.copy_result(cx))),
                    ),
                )
            })
            .when(codes.is_empty(), |el| {
                el.child(
                    div()
                        .p(px(16.))
                        .text_color(p.text_secondary)
                        .text_size(px(TEXT_SM))
                        .child("没有识别到二维码，请换一张更清晰的图片或裁剪二维码区域。"),
                )
            });
        body.child(preview).child(result)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{QrView, ScanState, Source, decode};
    use crate::ui_tests::{app, render};
    use gpui_kit::{
        ClipboardItem, ExternalPaths, Image, ImageFormat, px, size, test::TestWindowExt,
    };
    use image::{Rgba, RgbaImage};
    use std::io::Cursor;
    use suntools_tools::qr_tool::qr_image;

    fn encode(image: &RgbaImage, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgba8(image.clone())
                .into_rgb8()
                .write_to(&mut bytes, format)
                .unwrap();
        } else {
            image.write_to(&mut bytes, format).unwrap();
        }
        bytes.into_inner()
    }

    fn clipboard_image(text: &str) -> ClipboardItem {
        let bytes = encode(&qr_image(text).unwrap(), image::ImageFormat::Png);
        ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes))
    }

    #[test]
    fn qr_reads_supported_formats_and_distinguishes_invalid_or_blank_images() {
        use image::ImageFormat::{Bmp, Jpeg, Png, Tiff, WebP};
        let text = "  示例\nhttps://example.org  ";
        let image = qr_image(text).unwrap();
        for format in [Png, Jpeg, Bmp, Tiff, WebP] {
            let ScanState::Ready { codes, .. } =
                decode(&Source::Bytes(encode(&image, format))).unwrap()
            else {
                panic!("decode {format:?} failed")
            };
            assert_eq!(&*codes, &[text], "{format:?}");
        }
        let mut transparent = image;
        for pixel in transparent.pixels_mut() {
            if pixel[0] == 255 {
                *pixel = Rgba([0, 0, 0, 0]);
            }
        }
        assert_eq!(suntools_capture::decode_qr_codes(&transparent), [text]);
        assert!(decode(&Source::Bytes(vec![0, 1, 2, 3])).is_err());
        let wide = RgbaImage::new(16385, 1);
        assert!(matches!(
            decode(&Source::Bytes(encode(&wide, Png))),
            Err(super::LARGE)
        ));
        let blank = RgbaImage::new(32, 32);
        assert!(
            matches!(decode(&Source::Bytes(encode(&blank, Png))), Ok(ScanState::Ready { codes, .. }) if codes.is_empty())
        );
    }

    #[test]
    fn decoded_qr_text_is_readonly_and_selectable() {
        let mut app = app();
        let text = "SunTools QR\n示例文本";
        let (view, cx) = render(&mut app, |w, cx| QrView::open(None, true, true, w, cx));
        cx.simulate_resize(size(px(752.), px(540.)));
        let bounds = cx.update(|w, cx| {
            let result = decode(&Source::Screenshot(qr_image(text).unwrap())).unwrap();
            view.update(cx, |v, cx| v.restore_scan(result, w, cx));
            w.render_frame(cx);
            w.find("qr-result").bounds()
        });
        crate::ui_tests::check_readonly_result(cx, bounds, text);
    }

    #[test]
    fn qr_screen_capture_supports_retry_cancel_and_keeps_the_original_draft() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            QrView::open(Some("draft".into()), true, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        for (reply, expected) in [
            (Some(Ok(qr_image("first").unwrap())), "first"),
            (None, "first"),
            (Some(Err("无法截取屏幕")), "first"),
            (Some(Ok(qr_image("第二次截图").unwrap())), "第二次截图"),
        ] {
            let (tx, rx) = async_channel::bounded(1);
            cx.update(|w, cx| {
                w.render_frame(cx);
                assert!(w.find("qr-capture").visible());
                view.update(cx, |v, cx| v.await_capture(rx, w, cx));
                assert!(view.read(cx).has_external_dialog());
            });
            if let Some(image) = reply {
                tx.try_send(image).unwrap();
            }
            drop(tx);
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                let v = view.read(cx);
                assert!(!v.has_external_dialog() && v.scanning);
                assert_eq!(v.input.read(cx).value().as_str(), "draft");
                assert_eq!(
                    v.scanner.output.as_ref().unwrap().read(cx).value().as_str(),
                    expected
                );
                assert!(w.find("qr-copy-text").visible());
            });
        }
    }

    #[test]
    fn qr_paste_works_in_both_modes_and_clear_preserves_the_generator() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            QrView::open(Some("draft".into()), false, true, w, cx)
        });
        cx.simulate_resize(size(px(750.), px(540.)));
        for text in ["first", "第二张图片"] {
            cx.update(|w, cx| {
                cx.write_to_clipboard(clipboard_image(text));
                w.render_frame(cx);
            });
            cx.simulate_keystrokes(if cfg!(target_os = "macos") {
                "cmd-v"
            } else {
                "ctrl-v"
            });
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.render_frame(cx);
                let v = view.read(cx);
                assert!(v.scanning);
                assert!(w.find("qr-copy-text").visible());
                assert_eq!(
                    v.scanner.output.as_ref().unwrap().read(cx).value().as_str(),
                    text
                );
            });
        }
        cx.update(|w, cx| {
            w.click("qr-clear", cx);
            let v = view.read(cx);
            assert!(v.scanner.output.is_none());
            assert!(matches!(v.scanner.state, ScanState::Empty));
            assert_eq!(v.input.read(cx).value().as_str(), "draft");
        });
    }

    #[test]
    fn qr_file_with_two_codes_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("二维码.png");
        let left = qr_image("one").unwrap();
        let right = qr_image("two").unwrap();
        let mut both = RgbaImage::from_pixel(2 * left.width(), left.height(), Rgba([255; 4]));
        image::imageops::replace(&mut both, &left, 0, 0);
        image::imageops::replace(&mut both, &right, left.width().into(), 0);
        both.save(&path).unwrap();
        let paths = ExternalPaths(vec![path].into());
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| QrView::open(None, true, false, w, cx));
        cx.simulate_resize(size(px(750.), px(540.)));
        cx.update(|w, cx| view.update(cx, |v, cx| v.scan_paths(&paths, w, cx)));
        cx.run_until_parked();
        let first = cx.update(|w, cx| {
            w.render_frame(cx);
            let get = |cx: &gpui_kit::App| {
                view.read(cx)
                    .scanner
                    .output
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .to_string()
            };
            let first = get(cx);
            w.click("qr-next", cx);
            let mut results = [first.clone(), get(cx)];
            results.sort();
            assert_eq!(results, ["one", "two"]);
            w.render_frame(cx);
            first
        });
        cx.simulate_keystrokes("left");
        cx.update(|w, cx| {
            let current = view
                .read(cx)
                .scanner
                .output
                .as_ref()
                .unwrap()
                .read(cx)
                .value()
                .to_string();
            assert_eq!(current, first);
            view.update(cx, |v, cx| {
                v.scan_paths(&paths, w, cx);
                v.restore_scan(ScanState::Empty, w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(matches!(view.read(cx).scanner.state, ScanState::Empty)));
    }
}
