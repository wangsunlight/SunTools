use super::*;

#[derive(Clone, Copy)]
enum Destination {
    Clipboard,
    Pin,
    Qr(u64),
}

// Snapshot only the lightweight edit state on the UI thread. The frozen single BGRA
// RenderImage frame and completed annotations are shared with the overlay.
struct Crop {
    frame: Arc<RenderImage>,
    width: u32,
    height: u32,
    area: Rect2D,
    scales: (f32, f32),
    annotations: Arc<Vec<Annotation>>,
}

impl Crop {
    fn render(self) -> anyhow::Result<image::RgbaImage> {
        let bgra = self
            .frame
            .as_bytes(0)
            .ok_or_else(|| anyhow::anyhow!("截图帧缓冲区不可用"))?;
        render_annotated_crop_bgra(
            bgra,
            self.width,
            self.height,
            self.area,
            self.scales.0,
            self.scales.1,
            &self.annotations,
        )
    }

    fn render_bgra(self) -> anyhow::Result<Arc<RenderImage>> {
        let bgra = self
            .frame
            .as_bytes(0)
            .ok_or_else(|| anyhow::anyhow!("截图帧缓冲区不可用"))?;
        let cropped = render_annotated_crop_to_bgra(
            bgra,
            self.width,
            self.height,
            self.area,
            self.scales.0,
            self.scales.1,
            &self.annotations,
        )?;
        Ok(bgra_into_render_image(cropped))
    }
}

impl ScreenshotOverlayView {
    fn snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Crop {
        self.sync_view_size(window);
        self.commit_pending_text(window, cx);
        let area = self
            .selection
            .unwrap_or(Rect2D {
                x: 0.,
                y: 0.,
                w: self.view_size.0,
                h: self.view_size.1,
            })
            .normalized();
        if self.qr_epoch.is_none() && self.selection.is_some() && area.w >= 4.0 && area.h >= 4.0 {
            cx.global::<crate::state::AppState>()
                .windows
                .lock()
                .last_screenshot_selection = Some(((self.monitor.x, self.monitor.y), area));
        }
        Crop {
            frame: self.render_image.clone(),
            width: self.monitor.physical_width(),
            height: self.monitor.physical_height(),
            area,
            scales: self.scales(),
            annotations: self.stack.snapshot(),
        }
    }

    pub(super) fn finish_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_image(Destination::Clipboard, window, cx);
    }

    pub(crate) fn finish_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_image(Destination::Pin, window, cx);
    }

    pub(super) fn finish_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(epoch) = self.qr_epoch {
            self.finish_image(Destination::Qr(epoch), window, cx);
        }
    }

    fn finish_image(&mut self, dest: Destination, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.drag = DragState::None;
        self.scan_task = None;
        let crop = self.snapshot(window, cx);
        let registry = cx.global::<crate::state::AppState>().windows.clone();
        let epoch = match dest {
            Destination::Qr(epoch) => epoch,
            _ => registry.lock().screenshot_epoch,
        };
        let area = crop.area;
        let scales = crop.scales;
        let action = match dest {
            Destination::Clipboard => "复制",
            Destination::Pin => "贴图",
            Destination::Qr(_) => "截取二维码",
        };
        self.toast = Some(format!("正在{action}…"));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| match dest {
            Destination::Clipboard => {
                // Render crop and write to OS clipboard off the UI thread so large 4K copies
                // never block GPUI's event loop.
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        let img = crop.render()?;
                        copy_image_to_clipboard(&img)
                    })
                    .await;
                if registry.lock().screenshot_epoch != epoch {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    this.complete_export(result, action, window, cx);
                });
            }
            Destination::Pin => {
                // Build the pin's BGRA RenderImage directly off the UI thread (zero channel
                // swizzle when there are no annotations) so PinView opens with zero main-thread copy.
                let result = cx
                    .background_executor()
                    .spawn(async move { crop.render_bgra() })
                    .await;
                if registry.lock().screenshot_epoch != epoch {
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| match result {
                    Ok(render_image) => this.pin_crop(render_image, area, scales, window, cx),
                    Err(err) => this.complete_export(Err(err), action, window, cx),
                });
            }
            Destination::Qr(_) => {
                let result = cx
                    .background_executor()
                    .spawn(async move { crop.render() })
                    .await;
                if registry.lock().screenshot_epoch != epoch {
                    return;
                }
                let _ = this.update_in(cx, |_, window, cx| {
                    registry
                        .lock()
                        .finish_qr_capture(result.map_err(|_| "无法截取选区，请重试"));
                    window_manager::close_screenshots_from(window, cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn complete_export(
        &mut self,
        result: anyhow::Result<()>,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                self.closing = true;
                window_manager::close_screenshots_from(window, cx);
            }
            Err(err) => {
                self.closing = false;
                tracing::warn!("screenshot export failed: {err:#}");
                self.toast = Some(format!("{action}失败，选区已保留，请重试"));
                cx.notify();
            }
        }
    }

    pub(super) fn copy_scan_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pop) = self.scan_popup.as_mut() {
            let result = copy_text_to_clipboard(&pop.content);
            if result.is_err() {
                pop.title = "复制失败，请重试";
            }
            self.complete_export(result, "复制", window, cx);
        }
    }

    pub(super) fn open_scan_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.toast = Some("正在打开链接…".into());
        cx.notify();
        let pending = spawn_shell_action(move || suntools_platform::open_target(&url));
        cx.spawn_in(window, async move |this, cx| {
            let result = pending.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.complete_export(result, "打开链接", window, cx);
            });
        })
        .detach();
    }

    fn pin_crop(
        &mut self,
        render_image: Arc<RenderImage>,
        sel: Rect2D,
        scales: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let display_id = self.display_id;
        let exact_origin = Some((self.display_origin.0 + sel.x, self.display_origin.1 + sel.y));
        #[cfg(target_os = "windows")]
        let physical_rect = {
            let sz = render_image.size(0);
            Some((
                self.monitor.x + (sel.x * scales.0).floor().max(0.0) as i32,
                self.monitor.y + (sel.y * scales.1).floor().max(0.0) as i32,
                sz.width.0,
                sz.height.0,
            ))
        };
        #[cfg(not(target_os = "windows"))]
        let physical_rect = {
            let _ = scales;
            None
        };
        window_manager::close_screenshots_from(window, cx);
        cx.defer(move |cx| {
            window_manager::open_pin_window_at(
                render_image,
                sel.w,
                sel.h,
                exact_origin,
                physical_rect,
                display_id,
                cx,
            );
        });
    }

    pub(super) fn run_scan(&mut self, qr: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.scan_task.is_some() || self.closing {
            return;
        }
        let crop = self.snapshot(window, cx);
        let label = if qr { "二维码" } else { "文字" };
        self.toast = Some(format!("正在离线识别{label}…"));
        self.scan_popup = None;
        let selection = self.selection;
        self.scan_task = Some(crate::views::background(
            cx,
            false,
            move || {
                let img = crop.render()?;
                if qr {
                    Ok(suntools_capture::decode_qr(&img).unwrap_or_default())
                } else {
                    suntools_platform::recognize_text(img.as_raw(), img.width(), img.height())
                }
            },
            move |this, result, cx| {
                this.scan_task = None;
                if this.closing || this.selection != selection {
                    this.toast = None;
                } else {
                    match result {
                        Ok(content) if !content.trim().is_empty() => {
                            let copied = copy_text_to_clipboard(&content).is_ok();
                            let title = match (qr, copied) {
                                (true, true) => "二维码识别结果（已自动复制）",
                                (false, true) => "OCR 识别结果（已自动复制）",
                                (_, false) => "已识别，复制失败，请重试",
                            };
                            let text = content.trim();
                            let is_url = suntools_plugin::matcher::parse_http_url(text).is_some();
                            this.scan_popup = Some(ScanPopup {
                                title,
                                content,
                                field: None,
                                is_url,
                            });
                            this.toast = None;
                        }
                        Ok(_) => this.toast = Some(format!("未识别到{label}，请调整选区后重试")),
                        Err(err) => this.toast = Some(format!("识别失败：{err}")),
                    }
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    pub(super) fn finish_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        let crop = self.snapshot(window, cx);
        if crop.area.w <= 0.0 || crop.area.h <= 0.0 {
            self.closing = false;
            self.toast = Some("请先框选截图区域".into());
            cx.notify();
            return;
        }
        self.scan_task = None;
        window_manager::show_screenshot_overlays(window, false, cx);
        cx.spawn_in(window, async move |this, cx| {
            // Let the OS compositor finish hiding topmost overlays before opening the dialog.
            cx.background_executor()
                .spawn(async { suntools_platform::wait_for_compositor_settle() })
                .await;
            let result = crate::state::spawn_native_dialog(move || {
                let name = format!(
                    "SunTools_{}.png",
                    chrono::Local::now().format("%Y%m%d_%H%M%S")
                );
                rfd::FileDialog::new()
                    .set_file_name(&name)
                    .add_filter("PNG Image", &["png"])
                    .add_filter("JPEG Image", &["jpg", "jpeg"])
                    .add_filter("WebP Image", &["webp"])
                    .save_file()
                    .map(|path| crop.render().and_then(|img| save_rgba(&img, &path)))
            })
            .recv()
            .await
            .unwrap_or_else(|_| Some(Err(anyhow::anyhow!("保存对话框异常退出"))));
            let _ = this.update_in(cx, |this, window, cx| {
                if !matches!(result, Some(Ok(()))) {
                    window_manager::show_screenshot_overlays(window, true, cx);
                    this.closing = false;
                    window.focus(&this.focus_handle, cx);
                }
                if let Some(result) = result {
                    this.complete_export(result, "保存", window, cx);
                } else {
                    this.toast = Some("已取消保存，可继续编辑".into());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
