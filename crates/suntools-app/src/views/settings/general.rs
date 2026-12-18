use super::*;

impl HotkeySlot {
    pub(super) const ALL: [Self; 3] = [Self::Launcher, Self::Screenshot, Self::PinClipboard];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Launcher => "呼出主窗口",
            Self::Screenshot => "屏幕截图",
            Self::PinClipboard => "剪贴板贴图",
        }
    }

    pub(super) fn value(self, cfg: &AppConfig) -> &str {
        match self {
            Self::Launcher => &cfg.launcher_hotkey,
            Self::Screenshot => &cfg.screenshot_hotkey,
            Self::PinClipboard => &cfg.pin_clipboard_hotkey,
        }
    }
}

impl SettingsView {
    pub(super) fn general_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = TabBar::new("theme-seg")
            .segmented()
            .xsmall()
            .selected_index(match cfg.theme {
                ThemeMode::System => 0,
                ThemeMode::Light => 1,
                ThemeMode::Dark => 2,
            })
            .on_click(cx.listener(|t, idx: &usize, _, cx| {
                t.edit(cx, |cfg| {
                    cfg.theme = match *idx {
                        1 => ThemeMode::Light,
                        2 => ThemeMode::Dark,
                        _ => ThemeMode::System,
                    }
                });
            }))
            .child(Tab::new().label("跟随系统"))
            .child(Tab::new().label("浅色"))
            .child(Tab::new().label("深色"));

        let startup = Switch::new("sw-autostart")
            .accessibility_label("开机静默启动")
            .checked(cfg.auto_start)
            .small()
            .on_click(cx.listener(|t, v: &bool, _, cx| {
                t.edit(cx, |cfg| cfg.auto_start = *v);
            }));
        let hide = Switch::new("sw-blur")
            .accessibility_label("失焦自动隐藏")
            .checked(cfg.hide_on_blur)
            .small()
            .on_click(cx.listener(|t, v: &bool, _, cx| {
                t.edit(cx, |cfg| cfg.hide_on_blur = *v);
            }));
        let clipboard = div()
            .flex()
            .items_center()
            .gap(px(SPACE_3))
            .when(cfg.clipboard_smart_detect, |el| {
                el.child(self.exclusion_button(
                    Exclusion::App,
                    cfg.ignored_clipboard_apps.len(),
                    p,
                    cx,
                ))
            })
            .child(
                Switch::new("sw-clip")
                    .accessibility_label("呼出时识别剪贴板")
                    .checked(cfg.clipboard_smart_detect)
                    .small()
                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                        t.edit(cx, |cfg| cfg.clipboard_smart_detect = *v);
                    })),
            );

        surface_card(p)
            .px(px(14.))
            .py(px(SPACE_1))
            .child(Self::setting_row(LucideIcon::SunMoon, "主题", theme, p))
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::Power,
                "开机静默启动",
                startup,
                p,
            ))
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::EyeOff,
                "失焦自动隐藏",
                hide,
                p,
            ))
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::Shield,
                "呼出时识别剪贴板",
                clipboard,
                p,
            ))
            .when(self.expanded == Some(Exclusion::App), |el| {
                el.child(
                    self.exclusions(Exclusion::App, &cfg.ignored_clipboard_apps, p, cx)
                        .ml(px(36.))
                        .pb(px(SPACE_2)),
                )
            })
            .when(
                cfg!(target_os = "macos")
                    && !suntools_platform::check_permissions().screen_recording,
                |el| {
                    el.child(Self::inset_divider(p)).child(Self::setting_row(
                        LucideIcon::Lock,
                        "截图需要屏幕录制权限",
                        apple_ghost_btn("open-perms", "打开系统设置", p)
                            .text_color(p.brand_text)
                            .on_click(|_, _, _| {
                                let _ = suntools_platform::open_screen_recording_settings();
                            }),
                        p,
                    ))
                },
            )
    }

    pub(super) fn hotkeys_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let warnings = cx
            .global::<AppState>()
            .hotkey_warnings
            .lock()
            .unwrap()
            .clone();
        let mut rows = surface_card(p).px(px(14.)).py(px(SPACE_1));
        for slot in HotkeySlot::ALL {
            if slot != HotkeySlot::Launcher {
                rows = rows.child(Self::inset_divider(p));
            }
            rows = rows.child(self.hotkey_row(slot, slot.value(cfg), p, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(6.))
                    .child(section_label("全局快捷键", p))
                    .child(section_label("点击录制", p)),
            )
            .child(rows)
            .when_some(self.hotkey_error.clone(), |el, error| {
                el.child(inline_error(error, p))
            })
            .children(warnings.into_iter().map(|warning| inline_error(warning, p)))
    }

    fn hotkey_row(
        &self,
        slot: HotkeySlot,
        current: &str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, icon, default) = match slot {
            HotkeySlot::Launcher => ("hk-launcher", LucideIcon::Search, "Alt+Space"),
            HotkeySlot::Screenshot => ("hk-shot", LucideIcon::Scissors, "Alt+KeyA"),
            HotkeySlot::PinClipboard => ("hk-pin", LucideIcon::Pin, "Alt+KeyP"),
        };
        let recording = self.recording == Some(slot);
        let label = if recording {
            "按下快捷键 · Esc 取消".to_string()
        } else {
            AppConfig::display_hotkey(current)
        };
        let focus_color = p.brand;
        let recorder = div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_1()
            .h(px(30.))
            .px(px(6.))
            .rounded(px(RADIUS_ITEM - 2.))
            .border_1()
            .border_color(if recording { p.brand } else { p.border })
            .bg(if recording { p.brand_soft } else { p.field_bg })
            .font_family(font_mono())
            .text_size(px(TEXT_XS))
            .text_color(if recording { p.brand_text } else { p.text })
            .cursor_pointer()
            .hover(move |s| s.border_color(focus_color))
            .focusable()
            .tab_stop(true)
            .focus_visible(move |s| s.border_color(focus_color))
            .on_click(cx.listener(move |t, _, w, cx| t.start_recording(slot, w, cx)))
            .when(recording, |el| {
                el.on_mouse_down_out(cx.listener(|t, _, _, cx| t.cancel_recording(cx)))
            })
            .child(label)
            .test_support();
        let control = div()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .w(px(224.))
            .child(recorder)
            .when(current != default, |el| {
                el.child(
                    with_tip(
                        apple_icon_btn((id, 1usize), LucideIcon::RotateCcw, p),
                        format!("恢复默认 ({})", AppConfig::display_hotkey(default)),
                    )
                    .on_click(
                        cx.listener(move |t, _, _, cx| t.set_hotkey(slot, default.to_string(), cx)),
                    ),
                )
            })
            .when(!current.is_empty(), |el| {
                el.child(
                    with_tip(apple_icon_btn((id, 2usize), LucideIcon::X, p), "清除快捷键")
                        .on_click(
                            cx.listener(move |t, _, _, cx| t.set_hotkey(slot, String::new(), cx)),
                        ),
                )
            });
        Self::setting_row(icon, slot.title(), control, p)
    }
}
