use super::*;
use std::path::PathBuf;

impl SettingsView {
    fn pick_app_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.picking = true;
        cx.notify();
        let embedded = self.embedded;
        let window_handle = window.window_handle();
        let state = cx.global::<AppState>().clone();
        if embedded {
            set_native_topmost(window, false);
        }
        let rx = spawn_native_dialog(|| rfd::FileDialog::new().pick_folder());
        cx.spawn(async move |this, cx| {
            let picked = rx.recv().await.ok().flatten();
            if embedded {
                let _ = cx.update_window(window_handle, |_, window, cx| {
                    if cx
                        .global::<AppState>()
                        .windows
                        .lock()
                        .unwrap()
                        .launcher_visible
                    {
                        set_native_topmost(window, true);
                    }
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.picking = false;
                cx.notify();
            });
            let Some(folder) = picked else { return };
            let result = cx.update(|cx| {
                let mut cfg = state.config();
                let dirs = &mut cfg.extra_app_dirs;
                if dirs.contains(&folder) {
                    return Ok(false);
                }
                dirs.push(folder);
                state.save_config(cfg, cx).map(|()| true)
            });
            let _ = this.update(cx, |this, cx| match result {
                Ok(true) => cx.notify(),
                Ok(false) => this.show_toast(ToastKind::Info, "已添加此目录", cx),
                Err(err) => this.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx),
            });
        })
        .detach();
    }

    fn directory_rows(dirs: &[PathBuf], p: &Palette, cx: &mut Context<Self>) -> Div {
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
                            .id(("app-root", i))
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
                            apple_icon_btn(("rm-appdir", i), LucideIcon::X, p),
                            "从搜索范围移除",
                        )
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.edit(cx, |cfg| cfg.extra_app_dirs.retain(|item| item != &dir));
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
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                apple_ghost_btn("rescan-apps", "重新扫描", p)
                    .on_click(cx.listener(
                        |t, _, _, cx| match cx.global::<AppState>().rescan_apps() {
                            Ok(()) => t.show_toast(ToastKind::Info, "正在扫描应用", cx),
                            Err(err) => t.show_toast(ToastKind::Error, err, cx),
                        },
                    ))
                    .test_support(),
            )
            .child(
                apple_filled_btn("add-app-dir", "添加应用目录", p)
                    .when(self.picking, |el| el.opacity(0.6).cursor_default())
                    .on_click(cx.listener(|t, _, w, cx| t.pick_app_folder(w, cx)))
                    .test_support(),
            );
        surface_card(p)
            .px(px(14.))
            .py(px(SPACE_1))
            .child(Self::setting_row(LucideIcon::Search, "应用搜索", controls, p).flex_wrap())
            .when(!cfg.extra_app_dirs.is_empty(), |el| {
                el.child(
                    Self::directory_rows(&cfg.extra_app_dirs, p, cx)
                        .ml(px(36.))
                        .pb(px(SPACE_2)),
                )
            })
            .child(Self::inset_divider(p))
            .child(Self::diagnostics_row(p, cx))
    }

    fn diagnostics_row(p: &Palette, cx: &mut Context<Self>) -> Div {
        let paths = &cx.global::<AppState>().paths;
        let folders = [
            ("open-data", "数据目录", &paths.data_dir),
            ("open-logs", "打开日志", &paths.logs_dir),
        ];
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_1))
            .children(folders.into_iter().map(|(id, label, dir)| {
                let path = dir.to_string_lossy().to_string();
                with_tip(apple_ghost_btn(id, label, p), path.clone())
                    .on_click(cx.listener(move |t, _, _, cx| {
                        if let Err(err) = suntools_platform::open_target(&path) {
                            t.show_toast(ToastKind::Error, format!("无法打开目录：{err}"), cx);
                        }
                    }))
                    .test_support()
            }))
            .child(
                apple_ghost_btn("copy-diag", "复制诊断信息", p)
                    .on_click(cx.listener(|t, _, _, cx| {
                        let summary = cx.global::<AppState>().diagnostics_summary();
                        match copy_text_to_clipboard(&summary) {
                            Ok(()) => t.show_toast(ToastKind::Success, "已复制诊断信息", cx),
                            Err(err) => {
                                t.show_toast(ToastKind::Error, format!("复制失败：{err}"), cx)
                            }
                        }
                    }))
                    .test_support(),
            );
        Self::setting_row(LucideIcon::Info, "诊断", controls, p).flex_wrap()
    }
}
