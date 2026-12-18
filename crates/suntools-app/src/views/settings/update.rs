use super::*;
use crate::state::format_bytes;
use crate::ui::{apple_primary_btn, status_badge};
use crate::updater::{
    CURRENT_VERSION, RELEASES_PAGE_URL, UpdateStatus, launch_installer, open_https_url,
};
use gpui_kit::component::spinner::Spinner;

impl SettingsView {
    pub(super) fn update_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = cx.global::<AppState>().updater.status();
        let auto_switch = Switch::new("sw-auto-update")
            .accessibility_label("启动时自动检查更新")
            .checked(cfg.auto_check_updates)
            .small()
            .on_click(cx.listener(|t, v: &bool, _, cx| {
                t.edit(cx, |cfg| cfg.auto_check_updates = *v);
            }));

        let (summary, controls, extra_body): (String, Div, Option<AnyElement>) = match status {
            UpdateStatus::Idle => (
                format!("当前版本 v{CURRENT_VERSION}"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(Self::releases_link_btn(
                        "btn-releases",
                        RELEASES_PAGE_URL,
                        p,
                        cx,
                    ))
                    .child(Self::check_update_btn("btn-check-update", "检查更新", p)),
                None,
            ),
            UpdateStatus::Checking => (
                "正在检查更新…".into(),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(Spinner::new().xsmall()),
                None,
            ),
            UpdateStatus::UpToDate { checked_at } => (
                format!("已是最新版本（v{CURRENT_VERSION}）· {checked_at}"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(Self::releases_link_btn(
                        "btn-releases",
                        RELEASES_PAGE_URL,
                        p,
                        cx,
                    ))
                    .child(Self::check_update_btn("btn-check-update", "重新检查", p)),
                None,
            ),
            UpdateStatus::Available(info) => {
                let is_skipped = cfg
                    .skipped_version
                    .as_deref()
                    .is_some_and(|s| s == info.version);
                let mut summary = format!("发现新版本 v{}", info.version);
                if let Some(asset) = &info.asset
                    && asset.size > 0
                {
                    summary.push_str(&format!(" · {}", format_bytes(asset.size)));
                }
                if let Some(date) = &info.published_date {
                    summary.push_str(&format!(" · {date}"));
                }

                let skip_ver = info.version.clone();
                let html_url = info.html_url.clone();
                let info_dl = info.clone();
                let mut row_controls = div().flex().items_center().gap(px(SPACE_1));
                if is_skipped {
                    row_controls =
                        row_controls.child(status_badge("已跳过", p.text_muted, p.fill_secondary));
                } else {
                    row_controls = row_controls.child(
                        apple_ghost_btn("btn-skip-update", "跳过", p)
                            .on_click(cx.listener(move |t, _, _, cx| {
                                let v = skip_ver.clone();
                                t.edit(cx, |cfg| cfg.skipped_version = Some(v));
                            }))
                            .test_support(),
                    );
                }
                row_controls =
                    row_controls.child(Self::releases_link_btn("btn-releases", &html_url, p, cx));
                if info.asset.is_some() {
                    row_controls = row_controls.child(
                        apple_primary_btn("btn-download-update", "下载更新", p)
                            .on_click(cx.listener(move |t, _, _, cx| {
                                if cx.global::<AppState>().config().skipped_version.as_deref()
                                    == Some(info_dl.version.as_str())
                                {
                                    t.edit(cx, |cfg| cfg.skipped_version = None);
                                }
                                let st = cx.global::<AppState>().clone();
                                let dir = st.paths.cache_dir.join("updates");
                                st.updater
                                    .download(info_dl.clone(), dir, st.events_tx.clone());
                            }))
                            .test_support(),
                    );
                } else {
                    let dl_page = info.html_url.clone();
                    row_controls = row_controls.child(
                        apple_primary_btn("btn-open-download", "前往下载", p).on_click(
                            cx.listener(move |t, _, _, cx| {
                                if let Err(err) = open_https_url(&dl_page) {
                                    t.show_toast(
                                        ToastKind::Error,
                                        format!("无法打开链接：{err}"),
                                        cx,
                                    );
                                }
                            }),
                        ),
                    );
                }

                let notes_box = (!info.notes.is_empty()).then(|| {
                    div()
                        .id("update-notes")
                        .ml(px(36.))
                        .mb(px(SPACE_2))
                        .max_h(px(136.))
                        .overflow_y_scroll()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(p.field_bg)
                        .border_1()
                        .border_color(p.border_subtle)
                        .text_size(px(TEXT_XS))
                        .text_color(p.text_secondary)
                        .child(info.notes)
                        .into_any_element()
                });
                (summary, row_controls, notes_box)
            }
            UpdateStatus::Downloading {
                info,
                downloaded,
                total,
            } => {
                let pct = if total > 0 {
                    ((downloaded as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                };
                let summary = if total > 0 {
                    format!(
                        "正在下载 v{} · {} / {} ({:.0}%)",
                        info.version,
                        format_bytes(downloaded),
                        format_bytes(total),
                        pct
                    )
                } else {
                    format!("正在下载 v{} · {}", info.version, format_bytes(downloaded))
                };
                let controls = div().flex().items_center().gap(px(SPACE_1)).child(
                    apple_ghost_btn("btn-cancel-update", "取消", p).on_click(|_, _, cx| {
                        cx.global::<AppState>().updater.cancel_download();
                    }),
                );
                let ratio = (pct as f32 / 100.0).clamp(0.0, 1.0);
                let bar = div()
                    .ml(px(36.))
                    .mb(px(SPACE_2))
                    .h(px(4.))
                    .rounded_full()
                    .bg(p.fill_secondary)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(p.brand));
                (summary, controls, Some(bar.into_any_element()))
            }
            UpdateStatus::Verifying { info } => (
                format!("正在校验 v{}（SHA-256）…", info.version),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .child(Spinner::new().xsmall()),
                None,
            ),
            UpdateStatus::ReadyToInstall { info, path } => {
                let is_zip = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                let primary_label = if is_zip {
                    "打开压缩包"
                } else if cfg!(target_os = "windows") {
                    "安装并退出"
                } else {
                    "打开安装包"
                };
                let reveal_path = path.clone();
                let install_path = path.clone();
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(
                        apple_ghost_btn("btn-reveal-update", "打开目录", p).on_click(cx.listener(
                            move |t, _, _, cx| {
                                if let Err(err) =
                                    suntools_platform::reveal_in_file_manager(&reveal_path)
                                {
                                    t.show_toast(
                                        ToastKind::Error,
                                        format!("无法打开目录：{err}"),
                                        cx,
                                    );
                                }
                            },
                        )),
                    )
                    .child(
                        apple_primary_btn("btn-install-update", primary_label, p)
                            .on_click(cx.listener(move |t, _, _, cx| {
                                match launch_installer(&install_path) {
                                    Ok(true) => cx.global::<AppState>().emit(AppEvent::Quit),
                                    Ok(false) => {
                                        let msg = if is_zip {
                                            "已定位便携版压缩包，请解压覆盖替换"
                                        } else {
                                            "已打开安装包，请将 SunTools 拖入「应用程序」"
                                        };
                                        t.show_toast(ToastKind::Success, msg, cx);
                                    }
                                    Err(err) => {
                                        t.show_toast(
                                            ToastKind::Error,
                                            format!("启动失败：{err}"),
                                            cx,
                                        );
                                    }
                                }
                            }))
                            .test_support(),
                    );
                (
                    format!("v{} 已下载并校验完成", info.version),
                    controls,
                    None,
                )
            }
            UpdateStatus::Error(err) => (
                format!("当前版本 v{CURRENT_VERSION}"),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(Self::releases_link_btn(
                        "btn-releases",
                        RELEASES_PAGE_URL,
                        p,
                        cx,
                    ))
                    .child(Self::check_update_btn("btn-check-update", "重试", p)),
                Some(
                    inline_error(err, p)
                        .ml(px(36.))
                        .mb(px(SPACE_2))
                        .into_any_element(),
                ),
            ),
        };

        let status_row = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(SPACE_2))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w_0()
                    .child(render_setting_icon(LucideIcon::Download, p.is_dark))
                    .text_size(px(TEXT_BASE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(summary),
            )
            .child(controls);

        let card = surface_card(p)
            .px(px(14.))
            .py(px(SPACE_1))
            .child(Self::setting_row(
                LucideIcon::RotateCw,
                "启动时自动检查更新",
                auto_switch,
                p,
            ))
            .child(Self::inset_divider(p))
            .child(status_row)
            .when_some(extra_body, |el, extra| el.child(extra));

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(6.))
                    .child(section_label("软件更新", p))
                    .child(section_label(format!("v{CURRENT_VERSION}"), p)),
            )
            .child(card)
    }

    fn check_update_btn(id: &'static str, label: &'static str, p: &Palette) -> impl IntoElement {
        apple_filled_btn(id, label, p)
            .on_click(|_, _, cx| {
                let st = cx.global::<AppState>().clone();
                st.updater.check(st.events_tx.clone(), false);
            })
            .test_support()
    }

    fn releases_link_btn(
        id: &'static str,
        url: &str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = url.to_string();
        apple_ghost_btn(id, "发布页", p).on_click(cx.listener(move |t, _, _, cx| {
            if let Err(err) = open_https_url(&target) {
                t.show_toast(ToastKind::Error, format!("无法打开链接：{err}"), cx);
            }
        }))
    }
}
