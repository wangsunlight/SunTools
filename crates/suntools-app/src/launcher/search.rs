use super::*;

impl LauncherView {
    pub(super) fn clear_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.on_query_change(String::new(), window, cx);
        self.search_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub(super) fn on_query_change(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query = query.clone();
        self.pending_confirm_id = None;
        self.action_menu = None;
        self.search_gen += 1;
        self.searching = false;
        self.selection_moved = false;
        let current_gen = self.search_gen;
        self.async_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.async_cancel = Arc::clone(&cancel);

        let engine = Arc::clone(&cx.global::<AppState>().engine);
        let fast = engine.search_fast(&query, &cancel);
        let has_exact_inline = fast
            .first()
            .is_some_and(|i| i.kind == ItemKind::Inline && i.score >= 2400.0);
        self.results = fast;
        self.selected = 0;
        self.clip_selected = false;
        self.scroll_handle.scroll_to_item(0);

        let trimmed = query.trim().to_string();
        let is_pure_calc_or_ts = has_exact_inline
            && (trimmed
                .chars()
                .any(|c| matches!(c, '+' | '*' | '/' | '^' | '%' | '('))
                || (matches!(trimmed.len(), 10 | 13)
                    && trimmed.bytes().all(|b| b.is_ascii_digit())));
        if trimmed.len() >= 2
            && trimmed.len() <= 200
            && !is_pure_calc_or_ts
            && !trimmed.starts_with('{')
            && !trimmed.starts_with('[')
            && !trimmed.starts_with("http://")
            && !trimmed.starts_with("https://")
        {
            let max_cfg = cx
                .global::<AppState>()
                .config()
                .max_file_results
                .clamp(5, 200);
            self.searching = true;
            let staged = cx.global::<AppState>().files.needs_second_pass(&trimmed);
            let file_cap = if has_exact_inline { 4 } else { max_cfg.min(24) };
            cx.spawn_in(window, async move |this, cx| {
                for &preview in if staged {
                    &[true, false][..]
                } else {
                    &[false][..]
                } {
                    let delay = if staged && !preview { 150 } else { 80 };
                    smol::Timer::after(Duration::from_millis(delay)).await;
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let cancel_bg = cancel.clone();
                    let engine = engine.clone();
                    let trimmed = trimmed.clone();
                    let mut io_hits = cx
                        .background_executor()
                        .spawn(async move { engine.search_io_pass(&trimmed, &cancel_bg, preview) })
                        .await;
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    if preview && io_hits.is_empty() {
                        continue;
                    }
                    let complete = !preview || io_hits.len() >= file_cap;
                    io_hits.truncate(file_cap);
                    let _ = this.update_in(cx, |this, window, cx| {
                        if this.search_gen != current_gen
                            || !cx
                                .global::<AppState>()
                                .windows
                                .lock()
                                .unwrap()
                                .launcher_visible
                        {
                            return;
                        }
                        this.searching = !complete;
                        let selected_id = if this.selection_moved
                            || this.action_menu.is_some()
                            || this.pending_confirm_id.is_some()
                            || (staged && !preview)
                        {
                            this.results.get(this.selected).map(|i| i.id.clone())
                        } else {
                            None
                        };
                        this.results.retain(|item| item.kind != ItemKind::File);
                        for hit in io_hits {
                            if !this.results.iter().any(|r| r.id == hit.id) {
                                this.results.push(hit);
                            }
                        }
                        this.results.sort_by(|a, b| {
                            b.score
                                .partial_cmp(&a.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        });
                        this.results.truncate(32);
                        if let Some(id) = selected_id {
                            this.selected =
                                this.results.iter().position(|i| i.id == id).unwrap_or(0);
                            this.scroll_handle.scroll_to_item(this.selected);
                        }
                        if this.active_tool.is_none() {
                            this.sync_window_size(window, true, cx);
                        }
                        cx.notify();
                    });
                    if complete {
                        break;
                    }
                }
            })
            .detach();
        }
        // Do not shrink to the empty-state height during the debounce period.
        if !self.searching || !self.results.is_empty() {
            self.sync_window_size(window, true, cx);
        }
        cx.notify();
    }

    pub(super) fn ensure_qr_preview(
        &mut self,
        text: &str,
    ) -> Option<(image::RgbaImage, Arc<RenderImage>)> {
        if let Some((cached_txt, rgba, render)) = &self.qr_cache
            && cached_txt == text
        {
            return Some((rgba.clone(), Arc::clone(render)));
        }
        let rgba = suntools_tools::qr_tool::generate_qr_rgba(text, 6, 2).ok()?;
        let render = rgba_to_render_image(&rgba);
        self.qr_cache = Some((text.to_string(), rgba.clone(), Arc::clone(&render)));
        Some((rgba, render))
    }

    #[inline(never)]
    pub(super) fn render_search_body(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        if self.searching && self.results.is_empty() {
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(TEXT_BASE))
                .text_color(p.text_muted)
                .child("正在搜索文件…");
        }
        if self.results.is_empty() {
            let q_display: String = if self.query.trim().chars().count() > 24 {
                format!(
                    "{}…",
                    self.query.trim().chars().take(24).collect::<String>()
                )
            } else {
                self.query.trim().to_string()
            };
            return div().flex_1().min_h_0().child(
                EmptyState::new(
                    EmptyStateKind::NoResults,
                    EmptyStateSize::Row,
                    LucideIcon::Search,
                    format!("没有匹配「{q_display}」的结果"),
                )
                .action(
                    apple_pill_chip("clear-search", "清空搜索", false, &p).on_click(cx.listener(
                        |this, _, w, cx| {
                            this.clear_query(w, cx);
                        },
                    )),
                )
                .render(&p),
            );
        }

        let selected = self.selected.min(self.results.len() - 1);
        let pending_confirm = self.pending_confirm_id.clone();
        let selected_item = self.results[selected].clone();

        let rows: Vec<AnyElement> = self
            .results
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_sel = idx == selected;
                let item_clone = item.clone();
                let swatch = item.payload.get("color").and_then(|v| v.as_str());
                let hover_bg = p.surface_hover;
                let inline_badge = item
                    .inline_result
                    .as_ref()
                    .filter(|v| v.trim() != item.title.trim())
                    .cloned();
                div()
                    .id(("result-row", idx))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .h(px(44.))
                    .px(px(10.))
                    .mx(px(8.))
                    .my(px(1.5))
                    .rounded(px(RADIUS_ITEM - 2.))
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
                    .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                    .cursor_pointer()
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                        if this.pointer_actually_moved(ev.position)
                            && this.selected != idx
                            && this.action_menu.is_none()
                        {
                            this.selection_moved = true;
                            this.selected = idx;
                            this.pending_confirm_id = None;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener({
                            let it_ctx = item.clone();
                            move |this, _, _, cx| {
                                this.selected = idx;
                                this.open_action_menu(it_ctx.clone(), cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        let secondary = match ev {
                            ClickEvent::Mouse(m) => m.down.modifiers.secondary(cx),
                            _ => false,
                        };
                        if this
                            .results
                            .get(idx)
                            .is_some_and(|item| item.id == item_clone.id)
                        {
                            this.selected = idx;
                            this.selection_moved = true;
                            this.execute_item(item_clone.clone(), secondary, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_1()
                            .min_w_0()
                            .child(render_item_badge_with_path(
                                28.,
                                item.kind,
                                item.icon.as_deref(),
                                item.icon_path.as_deref(),
                                swatch,
                                p.is_dark,
                            ))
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
                                            .child(item.title.clone()),
                                    )
                                    .when_some(item.subtitle.clone(), |el, sub| {
                                        el.child(
                                            div()
                                                .text_size(px(TEXT_2XS))
                                                .text_color(p.text_muted)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(sub),
                                        )
                                    }),
                            ),
                    )
                    .when_some(inline_badge, |el, val| {
                        el.child(
                            div()
                                .font_family(font_mono())
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.brand_text)
                                .max_w(px(100.))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(val),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        // Right-hand preview inspector
        let is_confirm = pending_confirm.as_deref() == Some(selected_item.id.as_str());
        let swatch = selected_item.payload.get("color").and_then(|v| v.as_str());
        let qr_text = selected_item
            .payload
            .get("qr_text")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let qr_rendered = qr_text.as_deref().and_then(|t| self.ensure_qr_preview(t));
        let exec_item = selected_item.clone();
        let preview =
            if let Some((qr_rgba, qr_img)) = qr_rendered {
                let qr_cp = qr_rgba.clone();
                let qr_save = qr_rgba;
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(20.))
                    .gap(px(10.))
                    .child(status_badge("二维码预览", p.brand_text, p.brand_soft))
                    .child(
                        div()
                            .p(px(10.))
                            .rounded(px(10.))
                            .bg(rgb(0xFFFFFF))
                            .border_1()
                            .border_color(p.border)
                            .child(img(qr_img).size(px(176.)).object_fit(ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_muted)
                            .text_center()
                            .max_w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(compact_snippet(qr_text.as_deref().unwrap_or(""), 36)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(apple_primary_btn("qr-cp", "复制图片", &p).on_click(
                                cx.listener(move |t, _, _, cx| {
                                    if copy_image_to_clipboard(&qr_cp).is_ok() {
                                        t.show_toast(ToastKind::Success, "已复制二维码图片", cx);
                                    } else {
                                        t.show_toast(ToastKind::Error, "复制失败，请重试", cx);
                                    }
                                }),
                            ))
                            .child(apple_filled_btn("qr-save", "保存 PNG", &p).on_click(
                                cx.listener(move |t, _, w, cx| {
                                    if t.saving_qr {
                                        return;
                                    }
                                    t.saving_qr = true;
                                    let img = qr_save.clone();
                                    set_native_topmost(w, false);
                                    let rx = spawn_native_dialog(move || {
                                        rfd::FileDialog::new()
                                            .set_file_name("SunTools_QR.png")
                                            .add_filter("PNG", &["png"])
                                            .save_file()
                                            .map(|path| suntools_capture::save_rgba(&img, &path))
                                    });
                                    cx.spawn_in(w, async move |this, cx| {
                                        let result = rx.recv().await;
                                        let _ = this.update_in(cx, |t, w, cx| {
                                            t.saving_qr = false;
                                            set_native_topmost(w, true);
                                            t.focus_search(w, cx);
                                            match result {
                                                Ok(Some(Ok(()))) => t.show_toast(
                                                    ToastKind::Success,
                                                    "二维码已保存",
                                                    cx,
                                                ),
                                                Ok(None) => {}
                                                _ => t.show_toast(
                                                    ToastKind::Error,
                                                    "保存失败，请更换目录后重试",
                                                    cx,
                                                ),
                                            }
                                        });
                                    })
                                    .detach();
                                }),
                            )),
                    )
            } else if let Some(inline) = selected_item.inline_result.clone() {
                let big_size = if inline.chars().count() <= 14 {
                    28.0
                } else if inline.chars().count() <= 24 {
                    19.0
                } else {
                    14.5
                };
                let caption = if selected_item.title.trim() == inline.trim() {
                    selected_item
                        .subtitle
                        .clone()
                        .unwrap_or_else(|| selected_item.title.clone())
                } else {
                    selected_item.title.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(20.))
                    .gap(px(10.))
                    .when(swatch.is_some(), |el| {
                        el.child(render_item_badge_sized(
                            56.,
                            selected_item.kind,
                            selected_item.icon.as_deref(),
                            swatch,
                            p.is_dark,
                        ))
                    })
                    .child(status_badge(
                        kind_label(selected_item.kind),
                        p.brand_text,
                        p.brand_soft,
                    ))
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(big_size))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text)
                            .text_center()
                            .max_w_full()
                            .overflow_hidden()
                            .child(inline),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(p.text_muted)
                            .text_center()
                            .child(caption),
                    )
                    .child(
                        apple_primary_btn("prev-copy", "复制结果", &p)
                            .mt(px(4.))
                            .px(px(16.))
                            .on_click(cx.listener(move |t, _, w, cx| {
                                t.execute_item(exec_item.clone(), false, w, cx);
                            })),
                    )
                    .when_some(
                        selected_item
                            .payload
                            .get("tailwind")
                            .and_then(|v| v.as_str())
                            .map(ToString::to_string),
                        |el, tw| {
                            let hex_v = selected_item
                                .payload
                                .get("hex")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let rgb_v = selected_item
                                .payload
                                .get("rgb")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let hsl_v = selected_item
                                .payload
                                .get("hsl")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let pairs =
                                [("HEX", hex_v), ("RGB", rgb_v), ("HSL", hsl_v), ("TW", tw)];
                            el.child(
                                div()
                                    .mt(px(8.))
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .p(px(8.))
                                    .rounded(px(8.))
                                    .bg(p.field_bg)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .children(pairs.into_iter().map(|(k, v)| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_2XS))
                                            .child(div().text_color(p.text_muted).child(k))
                                            .child(div().text_color(p.text_secondary).child(v))
                                    })),
                            )
                        },
                    )
            } else {
                let btn_lbl = if is_confirm {
                    "再次确认执行"
                } else if selected_item.kind == ItemKind::System {
                    "执行命令"
                } else {
                    "打开"
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .px(px(22.))
                    .gap(px(8.))
                    .child(render_item_badge_with_path(
                        52.,
                        selected_item.kind,
                        selected_item.icon.as_deref(),
                        selected_item.icon_path.as_deref(),
                        swatch,
                        p.is_dark,
                    ))
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .text_center()
                            .max_w_full()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(selected_item.title.clone()),
                    )
                    .child(status_badge(
                        kind_label(selected_item.kind),
                        p.text_muted,
                        p.fill_tertiary,
                    ))
                    .when_some(selected_item.subtitle.clone(), |el, sub| {
                        el.child(
                            div()
                                .mt(px(2.))
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted)
                                .text_center()
                                .max_w_full()
                                .overflow_hidden()
                                .child(sub),
                        )
                    })
                    .when(is_confirm, |el| {
                        el.child(status_badge(
                            "危险操作：再按 ↵ 确认",
                            p.danger,
                            p.danger_soft,
                        ))
                    })
                    .child(
                        apple_primary_btn("prev-open", btn_lbl, &p)
                            .mt(px(6.))
                            .px(px(18.))
                            .on_click(cx.listener(move |t, _, w, cx| {
                                t.execute_item(exec_item.clone(), false, w, cx);
                            })),
                    )
            };

        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("results-scroll")
                    .flex_1()
                    .min_w(px(300.))
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .py(px(8.))
                    .border_r_1()
                    .border_color(p.border_subtle)
                    .children(rows),
            )
            .child(div().w(px(292.)).flex_shrink_0().h_full().child(preview))
    }
}
