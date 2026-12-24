use super::*;

impl CryptoView {
    pub(super) fn pick_and_hash_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_file {
            return;
        }
        self.picking_file = true;
        run_embedded_dialog(
            self.embedded,
            window,
            cx,
            || rfd::FileDialog::new().pick_file(),
            |this, picked, _, cx| {
                this.picking_file = false;
                if let Ok(Some(path)) = picked {
                    this.hash_file(path, cx);
                } else {
                    cx.notify();
                }
            },
        );
    }

    pub(super) fn hash_file(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.cancel_hash_task();
        let id = self.hash.begin(path.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.hash_cancel = Some(Arc::clone(&cancel));
        self.inline_err = None;
        self.hash_task = Some(crate::views::background(
            cx,
            false,
            move || hash_all_file(&path, &cancel),
            move |this, result, cx| {
                let rows = match result {
                    Ok(Some(rows)) => Ok(rows),
                    Ok(None) => return,
                    Err(err) => Err(err),
                };
                let Some(result) = this.hash.finish(id, rows) else {
                    return;
                };
                this.hash_cancel = None;
                match result {
                    Ok(()) => this.show_toast(ToastKind::Success, "文件哈希计算完成", cx),
                    Err(err) => {
                        this.inline_err = Some(format!("读取失败，请重试或选择其他文件。{err}"));
                        cx.notify();
                    }
                }
            },
        ));
        cx.notify();
    }

    #[inline(never)]
    pub(super) fn render_hash_view(
        &self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let expected = self
            .expected_hash
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let rows = &self.hash.digests;
        let has_expected = !expected.is_empty();
        let any_match = has_expected && rows.iter().any(|(_, v)| v.eq_ignore_ascii_case(&expected));
        let input_empty = self.input.read(cx).value().is_empty();

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                apple_tool_header(self.embedded, p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .occlude()
                            .child(
                                div()
                                    .text_size(px(TEXT_MD + 0.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("哈希校验"),
                            )
                            .child(
                                apple_filled_btn("pick-file", "选择文件")
                                    .loading(self.picking_file)
                                    .tooltip(if cfg!(target_os = "macos") {
                                        "选择文件  ⌘O"
                                    } else {
                                        "选择文件  Ctrl+O"
                                    })
                                    .on_click(
                                        cx.listener(|t, _, w, cx| t.pick_and_hash_file(w, cx)),
                                    ),
                            )
                            .when(
                                self.hash.path().is_some() && !self.hash.pending && rows.is_empty(),
                                |el| {
                                    el.child(apple_ghost_btn("retry-file", "重试").on_click(
                                        cx.listener(|t, _, _, cx| {
                                            if let Some(path) = t.hash.path() {
                                                t.hash_file(path.to_owned(), cx);
                                            }
                                        }),
                                    ))
                                },
                            )
                            .when_some(
                                self.hash.path().map(|path| {
                                    path.file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned()
                                }),
                                |el, name| {
                                    let tip = self
                                        .hash
                                        .path()
                                        .map(|p| p.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| name.clone());
                                    el.child(with_tip(
                                        div().id("hash-file-badge").max_w(px(200.)).child(
                                            status_badge(
                                                format!("文件：{name}"),
                                                p.text_secondary,
                                                p.fill_secondary,
                                            )
                                            .max_w_full()
                                            .overflow_hidden()
                                            .text_ellipsis(),
                                        ),
                                        tip,
                                    ))
                                    .child(
                                        apple_ghost_btn("clr-file", "切回文本")
                                            .h(px(24.))
                                            .text_size(px(TEXT_XS))
                                            .on_click(cx.listener(|t, _, w, cx| {
                                                t.cancel_hash_task();
                                                t.hash.reset();
                                                t.focus_input(w, cx);
                                                t.inline_err = None;
                                                t.recompute_auto(w, cx);
                                            })),
                                    )
                                },
                            ),
                    )
                    .child(div().flex().items_center().when(
                        has_expected && !self.hash.pending && !rows.is_empty(),
                        |el| {
                            el.child(if any_match {
                                status_badge("校验匹配", p.success, p.success_soft)
                            } else {
                                status_badge("校验不匹配", p.danger, p.danger_soft)
                            })
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_5))
                    .gap(px(SPACE_4))
                    .child(
                        apple_input("hash-expected-input", &self.expected_hash, INPUT_H, p)
                            .aria_label("期望哈希值")
                            .cleanable(true)
                            .w_full(),
                    )
                    .when_some(self.inline_err.clone(), |el, e| {
                        el.child(inline_error(e, p))
                    })
                    .when(self.hash.path().is_none(), |el| {
                        el.child(
                            surface_card(p)
                                .p_0()
                                .h(px(110.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .h(px(30.))
                                        .pl(px(14.))
                                        .pr(px(8.))
                                        .border_b_1()
                                        .border_color(p.border_subtle)
                                        .child(section_label("待计算文本", p))
                                        .child(
                                            apple_ghost_btn("clr-h-in", "清空")
                                                .h(px(22.))
                                                .px(px(7.))
                                                .text_size(px(TEXT_XS))
                                                .disabled(input_empty)
                                                .on_click(cx.listener(|t, _, w, cx| {
                                                    t.clear_input(w, cx);
                                                })),
                                        ),
                                )
                                .child(
                                    div().flex_1().min_h_0().px(px(10.)).py(px(4.)).child(
                                        Textarea::new(&self.input)
                                            .appearance(false)
                                            .bordered(false)
                                            .h_full(),
                                    ),
                                ),
                        )
                    })
                    .child(
                        surface_card(p).p_0().flex_1().min_h_0().child(
                            div()
                                .id("hash-rows-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .when(self.hash.pending, |el| {
                                    el.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(SPACE_2))
                                            .size_full()
                                            .text_size(px(TEXT_SM))
                                            .text_color(p.text_muted)
                                            .child(Spinner::new().small())
                                            .child(if self.hash.path().is_some() {
                                                "正在读取文件并计算摘要…"
                                            } else {
                                                "正在计算文本摘要…"
                                            }),
                                    )
                                })
                                .when(!self.hash.pending && rows.is_empty(), |el| {
                                    el.child(
                                        EmptyState::new(
                                            EmptyStateSize::Page,
                                            LucideIcon::Hash,
                                            "等待输入或选择文件",
                                        )
                                        .description(
                                            "单次计算 MD5、SHA-1、SHA-256、SHA-512、SM3 与 CRC32。",
                                        )
                                        .action(
                                            apple_filled_btn("empty-pick", "选择文件").on_click(
                                                cx.listener(|t, _, w, cx| {
                                                    t.pick_and_hash_file(w, cx);
                                                }),
                                            ),
                                        )
                                        .render(p),
                                    )
                                })
                                .when(!self.hash.pending && !rows.is_empty(), |el| {
                                    el.child(div().flex().flex_col().children(
                                        rows.iter().enumerate().map(|(i, (algo, digest))| {
                                            let algo = *algo;
                                            let matched = has_expected
                                                && digest.eq_ignore_ascii_case(&expected);
                                            // New input/file, new field. Editing the expected hash
                                            // must leave the current digest selection intact.
                                            let field = window.use_keyed_state(
                                                (algo, self.hash.generation() as usize),
                                                cx,
                                                |w, cx| {
                                                    TextareaState::new(w, cx)
                                                        .auto_grow(1, 5)
                                                        .default_value(digest.as_str())
                                                },
                                            );
                                            let hover_bg = p.surface_hover;
                                            div()
                                                .id(("h-row", i))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(SPACE_2))
                                                .min_h(px(40.))
                                                .py(px(4.))
                                                .px(px(14.))
                                                .when(i > 0, |d| {
                                                    d.border_t_1().border_color(p.border_subtle)
                                                })
                                                .when(matched, |d| d.bg(p.success_soft))
                                                .when(!matched, |d| {
                                                    d.hover(move |s| s.bg(hover_bg))
                                                })
                                                .child(
                                                    div()
                                                        .w(px(76.))
                                                        .whitespace_nowrap()
                                                        .flex_shrink_0()
                                                        .text_size(px(TEXT_SM))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(if matched {
                                                            p.success
                                                        } else {
                                                            p.text_muted
                                                        })
                                                        .child(algo),
                                                )
                                                .child(
                                                    div()
                                                        .id(("hash-output", i))
                                                        .flex_1()
                                                        .min_w_0()
                                                        .font_family(font_mono())
                                                        .text_size(px(TEXT_SM))
                                                        .text_color(p.text)
                                                        .child(
                                                            readonly_output(&field, algo).small(),
                                                        )
                                                        .test_support(),
                                                )
                                                .child(
                                                    apple_icon_btn(("cp-h", i), LucideIcon::Copy)
                                                        .tooltip(format!("复制 {algo}"))
                                                        .on_click(cx.listener(
                                                            move |t, _, _, cx| {
                                                                t.copy_with_toast(
                                                                    algo,
                                                                    &field.read(cx).value(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                        }),
                                    ))
                                }),
                        ),
                    ),
            )
    }
}
