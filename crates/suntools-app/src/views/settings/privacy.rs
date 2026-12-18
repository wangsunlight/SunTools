use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Exclusion {
    App,
    Directory,
}

impl Exclusion {
    fn entries(self, cfg: &mut AppConfig) -> &mut Vec<String> {
        match self {
            Self::App => &mut cfg.ignored_clipboard_apps,
            Self::Directory => &mut cfg.ignored_index_dirs,
        }
    }

    pub(super) fn input(self, view: &SettingsView) -> &Entity<InputState> {
        match self {
            Self::App => &view.new_ignored_app,
            Self::Directory => &view.new_ignored_dir,
        }
    }
}

impl SettingsView {
    pub(super) fn add_exclusion(
        &mut self,
        kind: Exclusion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = kind.input(self).read(cx).value().trim().to_string();
        if value.is_empty() {
            kind.input(self)
                .update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        let mut cfg = cx.global::<AppState>().config();
        let entries = kind.entries(&mut cfg);
        if entries.iter().any(|s| s.eq_ignore_ascii_case(&value)) {
            self.show_toast(ToastKind::Info, "已在忽略列表中", cx);
            return;
        }
        entries.push(value);
        if self.save(cfg, cx) {
            kind.input(self).update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        }
    }

    pub(super) fn exclusion_button(
        &self,
        kind: Exclusion,
        count: usize,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (id, title) = match kind {
            Exclusion::App => ("ignored-apps", "忽略应用"),
            Exclusion::Directory => ("ignored-dirs", "忽略目录"),
        };
        let label = if self.expanded == Some(kind) {
            "收起列表".to_string()
        } else if count == 0 {
            title.to_string()
        } else {
            format!("{title} ({count})")
        };
        let focus_bg = p.brand_soft;
        apple_ghost_btn(id, label, p)
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.bg(focus_bg))
            .text_color(p.brand_text)
            .on_click(cx.listener(move |t, _, w, cx| {
                if t.expanded == Some(kind) {
                    t.expanded = None;
                    w.focus(&t.focus_handle, cx);
                } else {
                    t.expanded = Some(kind);
                    kind.input(t).update(cx, |input, cx| input.focus(w, cx));
                }
                cx.notify();
            }))
            .test_support()
    }

    pub(super) fn exclusions(
        &self,
        kind: Exclusion,
        entries: &[String],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, title) = match kind {
            Exclusion::App => ("ign-app", "忽略这些应用的剪贴板内容"),
            Exclusion::Directory => ("ign-dir", "忽略目录名"),
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_label(title, p))
            .when(
                kind == Exclusion::App && entries != default_ignored_clipboard_apps(),
                |el| {
                    el.child(
                        apple_ghost_btn("reset-ign-apps", "恢复默认", p)
                            .text_size(px(TEXT_XS))
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.edit(cx, |cfg| {
                                    cfg.ignored_clipboard_apps = default_ignored_clipboard_apps()
                                });
                            })),
                    )
                },
            );
        let tags =
            div()
                .flex()
                .flex_wrap()
                .gap(px(SPACE_1))
                .children(entries.iter().enumerate().map(|(i, name)| {
                    let name = name.clone();
                    div()
                        .flex()
                        .items_center()
                        .max_w_full()
                        .pl(px(SPACE_2))
                        .rounded(px(6.))
                        .bg(p.fill_secondary)
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_secondary)
                                .child(name.clone()),
                        )
                        .child(
                            with_tip(
                                apple_icon_btn((id, i), LucideIcon::X, p).size(px(24.)),
                                format!("移除 {name}"),
                            )
                            .on_click(cx.listener(
                                move |t, _, _, cx| {
                                    t.edit(cx, |cfg| {
                                        kind.entries(cfg).retain(|entry| entry != &name)
                                    });
                                },
                            )),
                        )
                }));
        let input = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                apple_field_shell(p)
                    .flex_1()
                    .min_w_0()
                    .h(px(30.))
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(kind.input(self)).small().appearance(false)),
                    ),
            )
            .child(
                apple_filled_btn(("add-exclusion", kind as usize), "添加", p)
                    .on_click(cx.listener(move |t, _, w, cx| t.add_exclusion(kind, w, cx)))
                    .test_support(),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(header)
            .when(!entries.is_empty(), |el| el.child(tags))
            .child(input)
    }
}
