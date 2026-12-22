use super::*;
use crate::ui::{preview_line, preview_text};
use gpui_kit::component::Sizable as _;

impl LauncherView {
    pub(crate) fn apps_refreshed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .action_menu
            .as_ref()
            .is_some_and(|menu| menu.item.kind == ItemKind::App)
        {
            self.action_menu = None;
        }
        if self.is_home_mode() {
            self.clamp_home_focus(cx);
        } else if !self.plugin_list_active {
            let selected_id = self.results.get(self.selected).map(|item| item.id.clone());
            // Refresh only apps, keeping generated values and displaced tools intact.
            let results = cx
                .global::<AppState>()
                .engine
                .refresh_apps(&self.query, std::mem::take(&mut self.results));
            self.replace_results(results);
            let selected =
                selected_id.and_then(|id| self.results.iter().position(|item| item.id == id));
            if selected.is_none() {
                self.pending_confirm = None;
            }
            self.selected = selected.unwrap_or(0);
            self.scroll_handle
                .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        }
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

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
        if self.query != query {
            self.clear_qr_cache(Some(window), cx);
        }
        let was_home = self.is_home_mode();
        self.plugin_list_active = false;
        self.query = query;
        let now_home = self.is_home_mode();
        if was_home && !now_home {
            self.clear_clipboard_suggestion();
        } else if !was_home && now_home && self.active_tool.is_none() && self.onboarding.is_none() {
            self.refresh_clipboard(window, cx);
        }
        self.pending_confirm = None;
        self.action_menu = None;
        self.show_link_details = false;
        let results = cx.global::<AppState>().engine.search_fast(&self.query);
        self.replace_results(results);
        self.selected = 0;
        self.home_focus = HomeFocus::Tile(0);
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);

        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    pub(super) fn replace_results(&mut self, results: suntools_core::engine::SearchResults) {
        // Ignore callbacks from an earlier frame, even if the new rows reuse the same IDs.
        self.result_version = self.result_version.wrapping_add(1);
        self.results = results;
    }

    pub(super) fn ensure_qr_preview<'a>(
        cache: &'a mut Option<QrPreview>,
        text: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> &'a mut QrPreview {
        if cache
            .as_ref()
            .is_none_or(|preview| preview.text.as_ref() != text)
        {
            if let Some(prev) = cache.take()
                && let Some(Ok(code)) = prev.result
            {
                cx.drop_image(code.image, window);
            }
            let text: Arc<str> = text.into();
            let input = Arc::clone(&text);
            let generation = Arc::clone(&text);
            let task = views::background(
                cx,
                text.len() > 256,
                move || views::qr::Preview::generate(&input),
                move |this, result, cx| {
                    // Replacing the query drops the previous task. Recheck the row as
                    // well: a rescan or keyboard movement can change the selection.
                    let Some(preview) = this.qr_cache.as_mut() else {
                        if let Ok(code) = result {
                            cx.drop_image(code.image, None);
                        }
                        return;
                    };
                    if !Arc::ptr_eq(&preview.text, &generation) {
                        if let Ok(code) = result {
                            cx.drop_image(code.image, None);
                        }
                        return;
                    }
                    let next_result = result.map_err(|err| err.to_string());
                    let next_img = next_result.as_ref().ok().map(|c| Arc::clone(&c.image));
                    let prev = preview.result.replace(next_result);
                    let copy = std::mem::take(&mut preview.copy_on_ready);
                    let preview_text = Arc::clone(&preview.text);
                    if let Some(Ok(old_code)) = prev
                        && !next_img
                            .as_ref()
                            .is_some_and(|n| Arc::ptr_eq(&old_code.image, n))
                    {
                        cx.drop_image(old_code.image, None);
                    }
                    if copy
                        && this.active_tool.is_none()
                        && let Some(row) = this.results.get(this.selected)
                        && row.qr_text() == Some(preview_text.as_ref())
                    {
                        let id = row.id.clone();
                        this.copy_ready_qr(&id, cx);
                    }
                    cx.notify();
                },
            );
            *cache = Some(QrPreview {
                text,
                result: None,
                copy_on_ready: false,
                _task: task,
            });
        }
        cache.as_mut().unwrap()
    }

    pub(super) fn copy_ready_qr(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(preview) = &mut self.qr_cache else {
            return;
        };
        let Some(result) = &preview.result else {
            preview.copy_on_ready = true;
            return;
        };
        let result = match result {
            Ok(code) => {
                #[cfg(test)]
                {
                    self.copied_qr = Some(Arc::clone(&code.pixels));
                    Ok(())
                }
                #[cfg(not(test))]
                crate::state::copy_image_to_clipboard(&code.pixels).map_err(|err| err.to_string())
            }
            Err(message) => Err(message.clone()),
        };
        match result {
            Ok(()) => {
                cx.global::<AppState>().engine.record_use(id);
                self.show_toast(ToastKind::Success, "已复制二维码图片", cx);
            }
            Err(message) => self.show_toast(ToastKind::Error, message, cx),
        }
    }

    fn color_row(
        index: usize,
        label: &'static str,
        value: String,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hover_bg = p.surface_hover;
        div()
            .id(("color-val", index))
            .flex()
            .items_center()
            .gap(px(5.))
            .pl(px(6.))
            .pr(px(2.))
            .py(px(1.))
            .rounded(px(5.))
            .font_family(font_mono())
            .text_size(px(TEXT_2XS))
            .hover(move |s| s.bg(hover_bg))
            .child(div().text_color(p.text_muted).flex_shrink_0().child(label))
            .child(
                div()
                    .id(("color-output", index))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(
                        preview_line(label, label, &value, window, cx)
                            .text_right()
                            .small()
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_secondary),
                    ),
            )
            .child(
                with_tip(
                    apple_icon_btn(("color-copy", index), LucideIcon::Copy, p).size(px(20.)),
                    format!("复制 {label}"),
                )
                .on_click(cx.listener(move |t, _, _, cx| {
                    match copy_text_to_clipboard(&value) {
                        Ok(()) => t.show_toast(ToastKind::Success, format!("已复制 {value}"), cx),
                        Err(err) => t.show_toast(ToastKind::Error, format!("复制失败：{err}"), cx),
                    }
                })),
            )
    }

    #[inline(never)]
    pub(super) fn render_search_body(
        &mut self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.results.is_empty() {
            let (empty_title, action_label) =
                if self.plugin_list_active && self.query.trim().is_empty() {
                    ("插件未返回结果".to_string(), "返回首页")
                } else {
                    let q_display: String = if self.query.trim().chars().count() > 24 {
                        format!(
                            "{}…",
                            self.query.trim().chars().take(24).collect::<String>()
                        )
                    } else {
                        self.query.trim().to_string()
                    };
                    (format!("没有匹配「{q_display}」的结果"), "清空搜索")
                };
            return div().flex_1().min_h_0().child(
                EmptyState::new(
                    EmptyStateKind::NoResults,
                    EmptyStateSize::Row,
                    LucideIcon::Search,
                    empty_title,
                )
                .action(
                    apple_pill_chip("clear-search", action_label, false, p).on_click(cx.listener(
                        |this, _, w, cx| {
                            this.clear_query(w, cx);
                        },
                    )),
                )
                .render(p),
            );
        }

        let selected = self.selected.min(self.results.len() - 1);
        let version = self.result_version;
        let result_count = self.results.len();
        let selected_item = &self.results[selected];

        let list = uniform_list(
            "results-scroll",
            result_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let p = Palette::of(cx);
                let sel = this.selected.min(this.results.len().saturating_sub(1));
                let cur_version = this.result_version;
                let hover_bg = p.surface_hover;
                range
                    .filter_map(|idx| {
                        let item = this.results.get(idx)?;
                        let is_sel = idx == sel;
                        let swatch = item.payload.get("color").and_then(|v| v.as_str());
                        Some(
                            div()
                                .w_full()
                                .px(px(8.))
                                .py(px(1.5))
                                .child(
                                    div()
                                        .id(("result-row", idx))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.))
                                        .h(px(44.))
                                        .px(px(10.))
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
                                        .on_mouse_move(cx.listener(
                                            move |this, ev: &MouseMoveEvent, _, cx| {
                                                if this.result_version == cur_version
                                                    && ev.pressed_button.is_none()
                                                    && this.pointer_actually_moved(ev.position)
                                                    && this.selected != idx
                                                    && this.action_menu.is_none()
                                                {
                                                    this.selected = idx;
                                                    this.pending_confirm = None;
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                if this.result_version == cur_version
                                                    && let Some(item) =
                                                        this.results.get(idx).cloned()
                                                {
                                                    this.selected = idx;
                                                    this.open_action_menu(
                                                        item,
                                                        Some(ev.position),
                                                        cx,
                                                    );
                                                    cx.stop_propagation();
                                                }
                                            }),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            if this.result_version == cur_version {
                                                this.execute_index(idx, window, cx);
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
                                                    item.icon_path.as_ref(),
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
                                                        .when_some(
                                                            item.display_subtitle()
                                                                .map(str::to_owned),
                                                            |el, sub| {
                                                                el.child(
                                                                    div()
                                                                        .text_size(px(TEXT_2XS))
                                                                        .text_color(p.text_muted)
                                                                        .whitespace_nowrap()
                                                                        .overflow_hidden()
                                                                        .text_ellipsis()
                                                                        .child(sub),
                                                                )
                                                            },
                                                        ),
                                                ),
                                        )
                                        .test_support(),
                                )
                                .into_any_element(),
                        )
                    })
                    .collect::<Vec<AnyElement>>()
            }),
        )
        .flex_1()
        .min_w(px(300.))
        .h_full()
        .track_scroll(&self.scroll_handle)
        .py(px(8.))
        .border_r_1()
        .border_color(p.border_subtle);

        // Right-hand preview inspector
        let is_confirm = self
            .pending_confirm
            .as_ref()
            .is_some_and(|p| p.id == selected_item.id);
        let swatch = selected_item.payload.get("color").and_then(|v| v.as_str());
        let qr_text = (selected_item.plugin_id == "builtin.qr")
            .then(|| selected_item.qr_text())
            .flatten();
        let qr_rendered = qr_text.and_then(|text| {
            Self::ensure_qr_preview(&mut self.qr_cache, text, Some(window), cx)
                .result
                .as_ref()
        });
        let preview = if let Some(Ok(code)) = qr_rendered {
            let qr_save = Arc::clone(&code.pixels);
            let qr_img = Arc::clone(&code.image);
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
                        .id("qr-preview-text")
                        .test_support()
                        .w_full()
                        .min_w_0()
                        .child(
                            preview_text("二维码内容", qr_text.unwrap_or(""), 2, window, cx)
                                .small()
                                .font_family(font_mono())
                                .text_size(px(TEXT_2XS))
                                .text_color(p.text_muted),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            apple_primary_btn("qr-cp", "复制图片", p).on_click(cx.listener(
                                move |t, _, w, cx| {
                                    if t.result_version == version && t.selected == selected {
                                        t.execute_index(selected, w, cx);
                                    }
                                },
                            )),
                        )
                        .child(
                            apple_filled_btn("qr-save", "保存 PNG", p).on_click(cx.listener(
                                move |t, _, w, cx| {
                                    if t.result_version != version
                                        || t.selected != selected
                                        || t.saving_qr
                                    {
                                        return;
                                    }
                                    t.saving_qr = true;
                                    let pixels = qr_save.clone();
                                    run_embedded_dialog(
                                        true,
                                        w,
                                        cx,
                                        move || views::qr::save_png_blocking(pixels),
                                        |t, result, w, cx| {
                                            t.saving_qr = false;
                                            if cx
                                                .global::<AppState>()
                                                .windows
                                                .lock()
                                                .launcher_visible
                                            {
                                                t.focus_search(w, cx);
                                            }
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
                                        },
                                    );
                                },
                            )),
                        ),
                )
        } else if qr_text.is_some() {
            let message = match qr_rendered {
                Some(Err(error)) => error.clone(),
                _ => "正在生成二维码…".into(),
            };
            div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_color(p.text_muted)
                .child(message)
        } else if selected_item.kind == ItemKind::Inline {
            let inline = selected_item.title.as_str();
            let length = inline.chars().count();
            let result = div().id("inline-output").test_support().w_full().min_w_0();
            let result = if length <= 24 && !inline.contains(['\n', '\r']) {
                let big_size = if length <= 14 { 28.0 } else { 16.5 };
                result.child(
                    preview_line("inline-value", "即时结果", inline, window, cx)
                        .text_center()
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(big_size))
                        .h(px(big_size * 1.5))
                        .text_color(p.text),
                )
            } else {
                result.child(
                    preview_text("即时结果", inline, 4, window, cx)
                        .font_family(font_mono())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.5))
                        .text_color(p.text),
                )
            };
            let caption = selected_item
                .subtitle
                .clone()
                .unwrap_or_else(|| selected_item.title.clone());
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .size_full()
                .px(px(20.))
                .gap(px(if swatch.is_some() { 6. } else { 10. }))
                .when(swatch.is_some(), |el| {
                    el.child(render_item_badge_sized(
                        44.,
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
                .child(result)
                .child(
                    div()
                        .text_size(px(TEXT_XS))
                        .text_color(p.text_muted)
                        .text_center()
                        .child(caption),
                )
                .child(
                    apple_primary_btn("prev-copy", "复制结果", p)
                        .mt(px(4.))
                        .px(px(16.))
                        .on_click(cx.listener(move |t, _, w, cx| {
                            if t.result_version == version {
                                t.execute_index(selected, w, cx);
                            }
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
                        let pairs = [("HEX", hex_v), ("RGB", rgb_v), ("HSL", hsl_v), ("TW", tw)];
                        el.child(
                            div()
                                .id("color-results")
                                .test_support()
                                .mt(px(4.))
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .p(px(6.))
                                .rounded(px(8.))
                                .bg(p.field_bg)
                                .border_1()
                                .border_color(p.border_subtle)
                                .children(
                                    pairs
                                        .into_iter()
                                        .enumerate()
                                        .filter(|(_, (_, v))| !v.is_empty())
                                        .map(|(ci, (k, v))| {
                                            Self::color_row(ci, k, v, p, window, cx)
                                        }),
                                ),
                        )
                    },
                )
        } else {
            let btn_lbl = if is_confirm {
                "再次确认执行"
            } else if selected_item.plugin_id == "builtin.ip"
                && selected_item.kind == ItemKind::SmartTool
            {
                "查询"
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
                    selected_item.icon_path.as_ref(),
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
                .when_some(
                    selected_item.display_subtitle().map(str::to_owned),
                    |el, sub| {
                        el.child(with_tip(
                            div()
                                .id("selected-subtitle")
                                .mt(px(2.))
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted)
                                .text_center()
                                .max_w_full()
                                .max_h(px(85.))
                                .overflow_y_scroll()
                                .child(sub.clone()),
                            sub,
                        ))
                    },
                )
                .when(is_confirm, |el| {
                    el.child(status_badge(
                        "危险操作 · 5 秒内再按 ↵ 确认",
                        p.danger,
                        p.danger_soft,
                    ))
                })
                .child(
                    apple_primary_btn("prev-open", btn_lbl, p)
                        .mt(px(6.))
                        .px(px(18.))
                        .on_click(cx.listener(move |t, ev: &ClickEvent, w, cx| {
                            if t.result_version != version || t.selected != selected {
                                return;
                            }
                            if is_confirm {
                                if ev.click_count() == 1
                                    && !ev.is_keyboard()
                                    && t.pending_confirm
                                        .as_ref()
                                        .is_some_and(|p| p.id == t.results[selected].id)
                                {
                                    t.confirm_selected(w, cx);
                                }
                            } else {
                                t.execute_index(selected, w, cx);
                            }
                        })),
                )
        };

        div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(div().w(px(292.)).flex_shrink_0().h_full().child(preview))
    }
}
