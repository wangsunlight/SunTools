use super::*;
use std::path::PathBuf;

#[derive(Clone, Copy)]
enum Scope {
    Files,
    Apps,
}

impl Scope {
    fn directories(self, cfg: &mut AppConfig) -> &mut Vec<PathBuf> {
        match self {
            Self::Files => &mut cfg.index_roots,
            Self::Apps => &mut cfg.extra_app_dirs,
        }
    }
}

impl SettingsView {
    fn pick_folder(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        let embedded = self.embedded;
        if embedded {
            set_native_topmost(window, false);
        }
        let rx = spawn_native_dialog(|| rfd::FileDialog::new().pick_folder());
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.recv().await.ok().flatten();
            if embedded {
                let _ = cx.update(|window, _| set_native_topmost(window, true));
            }
            let Some(folder) = picked else { return };
            let _ = this.update(cx, |this, cx| {
                let mut cfg = cx.global::<AppState>().config();
                let dirs = scope.directories(&mut cfg);
                if dirs.contains(&folder) {
                    this.show_toast(ToastKind::Info, "已添加此目录", cx);
                    return;
                }
                dirs.push(folder);
                this.save(cfg, cx);
            });
        })
        .detach();
    }

    fn directory_rows(
        &self,
        scope: Scope,
        dirs: &[PathBuf],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, remove_id) = match scope {
            Scope::Files => ("file-root", "rm-dir"),
            Scope::Apps => ("app-root", "rm-appdir"),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_1))
            .children(dirs.iter().enumerate().map(|(i, dir)| {
                let dir = dir.clone();
                let path = dir.to_string_lossy().to_string();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .pl(px(SPACE_2))
                    .rounded(px(6.))
                    .bg(p.field_bg)
                    .child(with_tip(
                        div()
                            .id((id, i))
                            .min_w_0()
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(TEXT_XS))
                            .text_color(p.text_secondary)
                            .child(path.clone()),
                        path,
                    ))
                    .child(
                        with_tip(
                            apple_icon_btn((remove_id, i), LucideIcon::X, p),
                            "从搜索范围移除",
                        )
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.edit(cx, |cfg| scope.directories(cfg).retain(|item| item != &dir));
                        })),
                    )
            }))
    }

    pub(super) fn applications_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(SPACE_2))
            .child(section_label("应用搜索", p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(
                        apple_ghost_btn("rescan-apps", "重新扫描", p).on_click(cx.listener(
                            |t, _, _, cx| {
                                cx.global::<AppState>().emit(AppEvent::RescanApps);
                                t.show_toast(ToastKind::Info, "正在扫描应用", cx);
                            },
                        )),
                    )
                    .child(
                        apple_filled_btn("add-app-dir", "添加应用目录", p)
                            .on_click(cx.listener(|t, _, w, cx| t.pick_folder(Scope::Apps, w, cx))),
                    ),
            );
        surface_card(p)
            .px(px(14.))
            .py(px(SPACE_3))
            .gap(px(SPACE_2))
            .child(header)
            .when(!cfg.extra_app_dirs.is_empty(), |el| {
                el.child(self.directory_rows(Scope::Apps, &cfg.extra_app_dirs, p, cx))
            })
    }

    pub(super) fn index_section(
        &mut self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = cx.global::<AppState>().files.status();
        self.index_progress.watch(status.indexing, cx);
        let title = if status.indexing {
            format!("正在索引 · {} 项", status.indexed_count)
        } else if status.incomplete {
            "索引不完整".to_string()
        } else if cfg.index_roots.is_empty() {
            "尚未添加文件目录".to_string()
        } else {
            format!("文件搜索 · 已索引 {} 项", status.indexed_count)
        };
        let controls = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(self.exclusion_button(Exclusion::Directory, cfg.ignored_index_dirs.len(), p, cx))
            .when(!status.indexing && !cfg.index_roots.is_empty(), |el| {
                el.child(
                    apple_ghost_btn("rebuild-idx", "重建索引", p).on_click(cx.listener(
                        |t, _, _, cx| {
                            let files = &cx.global::<AppState>().files;
                            if !files.status().indexing {
                                files.start_background_index();
                                t.show_toast(ToastKind::Info, "正在重建索引", cx);
                            }
                        },
                    )),
                )
            })
            .child(
                apple_filled_btn("add-dir", "添加文件目录", p)
                    .on_click(cx.listener(|t, _, w, cx| t.pick_folder(Scope::Files, w, cx))),
            );
        surface_card(p)
            .px(px(14.))
            .py(px(SPACE_3))
            .gap(px(SPACE_2))
            .when(status.everything_running, |el| {
                el.child(Self::setting_row(
                    LucideIcon::Zap,
                    "优先使用 Everything",
                    Switch::new("sw-ev")
                        .accessibility_label("优先使用 Everything")
                        .checked(cfg.use_everything_if_available)
                        .small()
                        .on_click(cx.listener(|t, value: &bool, _, cx| {
                            t.edit(cx, |cfg| cfg.use_everything_if_available = *value);
                        })),
                    p,
                ))
                .when(cfg.use_everything_if_available, |el| {
                    el.child(section_label("以下目录和忽略规则仅用于内置索引。", p))
                })
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .child(section_label(title, p))
                    .child(controls),
            )
            .when(!status.indexing && status.incomplete, |el| {
                el.child(inline_error(
                    "已保留旧索引，请检查目录权限或缩小范围后重建。",
                    p,
                ))
            })
            .when(self.expanded == Some(Exclusion::Directory), |el| {
                el.child(self.exclusions(Exclusion::Directory, &cfg.ignored_index_dirs, p, cx))
            })
            .when(!cfg.index_roots.is_empty(), |el| {
                el.child(self.directory_rows(Scope::Files, &cfg.index_roots, p, cx))
            })
    }

    pub(super) fn diagnostics_section(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let paths = &cx.global::<AppState>().paths;
        let folders = [
            ("open-data", "数据目录", &paths.data_dir),
            ("open-logs", "打开日志", &paths.logs_dir),
        ];
        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(SPACE_2))
            .px(px(6.))
            .child(section_label("诊断", p))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .children(folders.into_iter().map(|(id, label, dir)| {
                        let path = dir.to_string_lossy().to_string();
                        with_tip(apple_ghost_btn(id, label, p), path.clone()).on_click(cx.listener(
                            move |t, _, _, cx| {
                                if let Err(err) = suntools_platform::open_target(&path) {
                                    t.show_toast(
                                        ToastKind::Error,
                                        format!("无法打开目录：{err}"),
                                        cx,
                                    );
                                }
                            },
                        ))
                    }))
                    .child(
                        apple_ghost_btn("copy-diag", "复制诊断信息", p).on_click(cx.listener(
                            |t, _, _, cx| {
                                let summary = cx.global::<AppState>().diagnostics_summary();
                                match copy_text_to_clipboard(&summary) {
                                    Ok(()) => {
                                        t.show_toast(ToastKind::Success, "已复制诊断信息", cx)
                                    }
                                    Err(err) => t.show_toast(
                                        ToastKind::Error,
                                        format!("复制失败：{err}"),
                                        cx,
                                    ),
                                }
                            },
                        )),
                    ),
            )
    }
}
