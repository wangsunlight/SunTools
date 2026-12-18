use super::*;

impl ScreenshotOverlayView {
    fn render_final_crop(&self) -> Option<(image::RgbaImage, Rect2D)> {
        let sel = self.selection.unwrap_or(Rect2D {
            x: 0.0,
            y: 0.0,
            w: self.view_size.0,
            h: self.view_size.1,
        });
        let (sx, sy) = self.scales();
        let img =
            render_annotated_crop(&self.monitor.rgba, sel, sx, sy, self.stack.items()).ok()?;
        Some((img, sel.normalized()))
    }

    pub(super) fn finish_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.sync_view_size(window);
        self.commit_pending_text(window, cx);
        let Some((img, _)) = self.render_final_crop() else {
            self.toast = Some("请先框选截图区域".into());
            cx.notify();
            return;
        };
        self.complete_export(copy_image_to_clipboard(&img), "复制", window, cx);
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

    pub(super) fn finish_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.sync_view_size(window);
        self.commit_pending_text(window, cx);
        let rendered = self.render_final_crop();
        let (sx, sy) = self.scales();
        let mon_x = self.monitor.x;
        let mon_y = self.monitor.y;
        let origin_base = self.display_origin;
        let display_id = self.display_id;
        window_manager::close_screenshots_from(window, cx);
        if let Some((img, sel)) = rendered {
            let exact_origin = Some((origin_base.0 + sel.x, origin_base.1 + sel.y));
            #[cfg(target_os = "windows")]
            let physical_rect = Some((
                mon_x + (sel.x * sx).round() as i32,
                mon_y + (sel.y * sy).round() as i32,
                img.width() as i32,
                img.height() as i32,
            ));
            #[cfg(not(target_os = "windows"))]
            let physical_rect = {
                let _ = (sx, sy, mon_x, mon_y);
                None
            };
            cx.defer(move |cx| {
                window_manager::open_pin_window_at(
                    img,
                    sel.w,
                    sel.h,
                    exact_origin,
                    physical_rect,
                    display_id,
                    cx,
                );
            });
        }
    }

    pub(super) fn run_scan(&mut self, qr: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.scan_task.is_some() || self.closing {
            return;
        }
        self.sync_view_size(window);
        self.commit_pending_text(window, cx);
        let Some((img, _)) = self.render_final_crop() else {
            return;
        };
        let label = if qr { "二维码" } else { "文字" };
        self.toast = Some(format!("正在离线识别{label}…"));
        self.scan_popup = None;
        let selection = self.selection;
        self.scan_task = Some(crate::views::background(
            cx,
            false,
            move || {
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
                            let is_url = (text.starts_with("http://")
                                || text.starts_with("https://"))
                                && !text.contains(char::is_whitespace);
                            this.scan_popup = Some(ScanPopup {
                                title,
                                content,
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
        self.sync_view_size(window);
        self.commit_pending_text(window, cx);
        let Some((img, _)) = self.render_final_crop() else {
            self.closing = false;
            self.toast = Some("请先框选截图区域".into());
            cx.notify();
            return;
        };
        self.scan_task = None;
        window_manager::show_screenshot_overlays(window, false, cx);
        cx.spawn_in(window, async move |this, cx| {
            // Let the compositor hide all topmost overlays before opening the dialog.
            smol::Timer::after(std::time::Duration::from_millis(60)).await;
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
                    .map(|path| save_rgba(&img, &path))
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
