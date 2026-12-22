use super::*;
use crate::state::format_bytes;
use crate::ui::{apple_primary_btn, preview_text};
use crate::updater::{
    CURRENT_VERSION, InstallPreparation, RELEASES_PAGE_URL, UpdateStatus, open_https_url,
    prepare_installer_launch,
};
use gpui_kit::component::spinner::Spinner;
use std::time::Duration;

impl SettingsView {
    pub(super) fn update_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        window: &mut Window,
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

        let mut skipped_handled_inline = false;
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
                let mut row_controls = div().flex().flex_wrap().items_center().gap(px(SPACE_1));
                if is_skipped {
                    skipped_handled_inline = true;
                    row_controls = row_controls
                        .child(status_badge("已跳过", p.text_muted, p.fill_secondary))
                        .child(
                            apple_ghost_btn("btn-unskip-update", "取消跳过", p)
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.edit(cx, |cfg| cfg.skipped_version = None);
                                }))
                                .test_support(),
                        );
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
                row_controls = row_controls
                    .child(Self::recheck_update_btn("btn-recheck-update", p))
                    .child(Self::releases_link_btn("btn-releases", &html_url, p, cx));
                if info.checksums_url.is_none() {
                    summary.push_str(" · 缺少校验文件，已停用应用内下载");
                } else if info.asset.is_some() {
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
                                let dl_page = dl_page.clone();
                                t.run_external_action(
                                    "无法打开链接",
                                    move || open_https_url(&dl_page),
                                    cx,
                                );
                            }),
                        ),
                    );
                }

                let cleaned_notes = clean_release_notes(&info.notes);
                let notes_box = (!cleaned_notes.is_empty()).then(|| {
                    div()
                        .id("update-notes")
                        .ml(px(36.))
                        .mb(px(SPACE_2))
                        .min_w_0()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(p.field_bg)
                        .border_1()
                        .border_color(p.border_subtle)
                        .child(
                            preview_text("更新说明", &cleaned_notes, 5, window, cx)
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_secondary),
                        )
                        .test_support()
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
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2))
                    .when(total == 0, |el| el.child(Spinner::new().xsmall()))
                    .child(
                        apple_ghost_btn("btn-cancel-update", "取消", p).on_click(|_, _, cx| {
                            cx.global::<AppState>().updater.cancel_download();
                        }),
                    );
                let bar = if total > 0 {
                    let ratio = (pct as f32 / 100.0).clamp(0.0, 1.0);
                    div()
                        .ml(px(36.))
                        .mb(px(SPACE_2))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.fill_secondary)
                        .overflow_hidden()
                        .child(div().h_full().w(relative(ratio)).rounded_full().bg(p.brand))
                        .into_any_element()
                } else {
                    div()
                        .id("update-progress-indeterminate")
                        .relative()
                        .ml(px(36.))
                        .mb(px(SPACE_2))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.fill_secondary)
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .w(relative(0.32))
                                .rounded_full()
                                .bg(p.brand)
                                .with_animation(
                                    "update-indeterminate",
                                    Animation::new(Duration::from_millis(1200))
                                        .repeat()
                                        .with_easing(|t| {
                                            let phase =
                                                if t < 0.5 { t * 2.0 } else { (1.0 - t) * 2.0 };
                                            ease_in_out(phase)
                                        }),
                                    |el, delta| el.left(relative(delta * 0.68)),
                                ),
                        )
                        .test_support()
                        .into_any_element()
                };
                (summary, controls, Some(bar))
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
            UpdateStatus::ReadyToInstall {
                info,
                path,
                expected_sha256,
            } => {
                let is_zip = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                let launching = self.launching_installer;
                let primary_label = if launching {
                    "正在启动…"
                } else if is_zip {
                    "打开压缩包"
                } else if cfg!(target_os = "windows") {
                    "更新并重启"
                } else {
                    "打开安装包"
                };
                let reveal_path = path.clone();
                let install_path = path;
                let controls = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_1))
                    .child(Self::recheck_update_btn("btn-recheck-update", p))
                    .child(
                        apple_ghost_btn("btn-reveal-update", "打开目录", p).on_click(cx.listener(
                            move |t, _, _, cx| {
                                let reveal_path = reveal_path.clone();
                                t.run_external_action(
                                    "无法打开目录",
                                    move || suntools_platform::reveal_in_file_manager(&reveal_path),
                                    cx,
                                );
                            },
                        )),
                    )
                    .child(
                        apple_primary_btn("btn-install-update", primary_label, p)
                            .when(launching, |el| {
                                el.opacity(0.6)
                                    .cursor_default()
                                    .child(Spinner::new().xsmall())
                            })
                            .when(!launching, |el| {
                                el.on_click(cx.listener(move |t, _, _, cx| {
                                    t.install_update(
                                        install_path.clone(),
                                        expected_sha256.clone(),
                                        is_zip,
                                        cx,
                                    );
                                }))
                            })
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

        let skipped_row = (!skipped_handled_inline)
            .then(|| cfg.skipped_version.clone())
            .flatten()
            .map(|ver| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_2))
                    .ml(px(36.))
                    .py(px(6.))
                    .child(section_label(format!("已跳过版本 v{ver}"), p))
                    .child(
                        apple_ghost_btn("btn-unskip-update", "取消跳过", p)
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.edit(cx, |cfg| cfg.skipped_version = None);
                            }))
                            .test_support(),
                    )
            });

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
            .when_some(extra_body, |el, extra| el.child(extra))
            .when_some(skipped_row, |el, row| {
                el.child(Self::inset_divider(p)).child(row)
            });

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(6.))
                    .child(section_label("软件更新", p)),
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

    fn recheck_update_btn(id: &'static str, p: &Palette) -> impl IntoElement {
        apple_ghost_btn(id, "重新检查", p)
            .on_click(|_, _, cx| {
                let st = cx.global::<AppState>().clone();
                st.updater.check(st.events_tx.clone(), false);
            })
            .test_support()
    }

    fn install_update(
        &mut self,
        install_path: std::path::PathBuf,
        expected_sha256: String,
        is_zip: bool,
        cx: &mut Context<Self>,
    ) {
        if self.launching_installer {
            return;
        }
        self.launching_installer = true;
        cx.notify();
        let state = cx.global::<AppState>().clone();
        let engine = state.engine.clone();
        let updates_dir = state.paths.cache_dir.join("updates");
        let sha_bg = expected_sha256.clone();
        let pending = spawn_shell_action(move || {
            // Flush usage/frecency before launching the installer so an immediate process
            // termination during in-place overwrite never loses recent updates.
            if let Err(err) = engine.flush_usage() {
                tracing::warn!("failed to flush usage before launching installer: {err:#}");
            }
            prepare_installer_launch(&install_path, &sha_bg, &updates_dir)
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |t, cx| match result {
                Ok(InstallPreparation::QuitAndLaunch(verified_path)) => {
                    // Hand off to the main event loop so hotkeys, tray icon, and single-instance
                    // guard are explicitly released before spawning the Windows NSIS installer.
                    cx.global::<AppState>()
                        .emit(AppEvent::LaunchInstallerAndQuit {
                            path: verified_path,
                            expected_sha256,
                        });
                }
                Ok(InstallPreparation::OpenedExternally) => {
                    t.launching_installer = false;
                    let msg = if is_zip {
                        "已定位便携版压缩包，请解压覆盖替换"
                    } else {
                        "已打开安装包，请将 SunTools 拖入「应用程序」"
                    };
                    t.show_toast(ToastKind::Success, msg, cx);
                }
                Err(err) => {
                    t.launching_installer = false;
                    t.show_toast(ToastKind::Error, format!("启动失败：{err}"), cx);
                }
            });
        })
        .detach();
    }

    fn releases_link_btn(
        id: &'static str,
        url: &str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = url.to_string();
        apple_ghost_btn(id, "发布页", p).on_click(cx.listener(move |t, _, _, cx| {
            let target = target.clone();
            t.run_external_action("无法打开链接", move || open_https_url(&target), cx);
        }))
    }
}

pub(super) fn clean_release_notes(raw: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in raw.replace("\r\n", "\n").lines() {
        let mut s = line.trim();
        if s.len() >= 3
            && (s.chars().all(|c| c == '-' || c == ' ')
                || s.chars().all(|c| c == '*' || c == ' ')
                || s.chars().all(|c| c == '_' || c == ' '))
            && s.chars().filter(|c| !c.is_whitespace()).count() >= 3
        {
            continue;
        }
        while let Some(rest) = s.strip_prefix('>') {
            s = rest.trim_start();
        }
        let trimmed_hashes = s.trim_start_matches('#');
        if trimmed_hashes.len() < s.len()
            && (trimmed_hashes.is_empty() || trimmed_hashes.starts_with(char::is_whitespace))
        {
            s = trimmed_hashes.trim().trim_end_matches('#').trim();
        }
        let mut is_bullet = false;
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            is_bullet = true;
            s = rest.trim_start();
            if let Some(task) = s
                .strip_prefix("[x] ")
                .or_else(|| s.strip_prefix("[X] "))
                .or_else(|| s.strip_prefix("[ ] "))
            {
                s = task.trim_start();
            }
        }
        let inline = strip_inline_markdown(s);
        let inline = inline.trim();
        if inline.is_empty() {
            if !out.is_empty() && !out.last().is_some_and(|prev| prev.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        if is_bullet {
            out.push(format!("• {inline}"));
        } else {
            out.push(inline.to_string());
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn strip_inline_markdown(input: &str) -> String {
    let mut text = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(open_bracket) = rest.find('[') {
        let is_image = open_bracket > 0 && rest.as_bytes()[open_bracket - 1] == b'!';
        let after_open = &rest[open_bracket + 1..];
        if let Some(close_bracket) = after_open.find("](") {
            let label = &after_open[..close_bracket];
            let after_paren = &after_open[close_bracket + 2..];
            if let Some(close_paren) = after_paren.find(')') {
                let prefix_end = if is_image {
                    open_bracket - 1
                } else {
                    open_bracket
                };
                text.push_str(&rest[..prefix_end]);
                text.push_str(label);
                rest = &after_paren[close_paren + 1..];
                continue;
            }
        }
        text.push_str(&rest[..open_bracket + 1]);
        rest = after_open;
    }
    text.push_str(rest);

    let text = text
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");
    strip_single_star_emphasis(&text)
}

fn strip_single_star_emphasis(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('*') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if !after.is_empty()
            && !after.starts_with(char::is_whitespace)
            && let Some(end) = after.find('*')
            && end > 0
            && !after[..end].ends_with(char::is_whitespace)
        {
            out.push_str(&after[..end]);
            rest = &after[end + 1..];
        } else {
            out.push('*');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::clean_release_notes;

    #[test]
    fn clean_release_notes_strips_markdown_syntax() {
        let raw = "\
## What's Changed
- **New**: Added [auto-update](https://github.com/wangsunlight/SunTools/releases) support
* Fixed `macOS` *screen recording* check ![badge](https://example.com/b.svg)
---
> Note: 2 * 3 = 6, see [README](https://example.com)
- [x] Done item
";
        let cleaned = clean_release_notes(raw);
        assert_eq!(
            cleaned,
            "What's Changed\n\
             • New: Added auto-update support\n\
             • Fixed macOS screen recording check badge\n\
             Note: 2 * 3 = 6, see README\n\
             • Done item"
        );
    }
}
