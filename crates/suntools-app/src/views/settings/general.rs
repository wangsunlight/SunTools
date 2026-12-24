use super::*;
use crate::launcher::{home_item_label, pinnable_tool_items};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use suntools_core::config::{
    MAX_HOME_PINS, MAX_TOOL_HEIGHT, MAX_WINDOW_WIDTH, MIN_TOOL_HEIGHT, MIN_WINDOW_WIDTH,
};

const WINDOW_WIDTH_STEP: f32 = 40.0;
const TOOL_HEIGHT_STEP: f32 = 30.0;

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
            .when(
                cfg!(target_os = "macos") && !self.has_screen_recording_permission,
                |el| {
                    el.child(Self::inset_divider(p)).child(Self::setting_row(
                        LucideIcon::Lock,
                        "截图需要屏幕录制权限",
                        apple_ghost_btn("open-perms", "打开系统设置")
                            .text_color(p.brand_text)
                            .on_click(cx.listener(|_, _, _, cx| {
                                Self::run_external_action(
                                    "无法打开系统设置",
                                    suntools_platform::open_screen_recording_settings,
                                    cx,
                                );
                            })),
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
        let warnings = cx.global::<AppState>().hotkey_warnings.lock().clone();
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
            .when(self.confirm_clear_launcher, |el| {
                el.child(
                    div()
                        .id("confirm-clear-launcher-hk")
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(px(SPACE_2))
                        .px(px(SPACE_3))
                        .py(px(SPACE_2))
                        .rounded(px(RADIUS_ITEM))
                        .bg(p.warning_soft)
                        .border_1()
                        .border_color(p.warning.opacity(0.28))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(TEXT_XS))
                                .text_color(p.warning)
                                .child(
                                    "清除「呼出主窗口」快捷键后，将只能通过系统托盘打开 SunTools。",
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_1))
                                .child(
                                    apple_ghost_btn("cancel-clear-launcher-hk", "取消").on_click(
                                        cx.listener(|t, _, _, cx| {
                                            t.confirm_clear_launcher = false;
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    Button::new("do-clear-launcher-hk")
                                        .danger()
                                        .xsmall()
                                        .label("确认清除")
                                        .h(px(CONTROL_H))
                                        .px(px(10.))
                                        .rounded(px(6.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .on_click(cx.listener(|t, _, _, cx| {
                                            t.confirm_clear_launcher = false;
                                            if t.set_hotkey(HotkeySlot::Launcher, String::new(), cx)
                                            {
                                                t.show_toast(
                                                    ToastKind::Info,
                                                    "已清除呼出主窗口快捷键，可通过系统托盘打开",
                                                    cx,
                                                );
                                            }
                                        })),
                                ),
                        ),
                )
            })
            .when_some(self.hotkey_error.clone(), |el, error| {
                el.child(inline_error(error, p))
            })
            .children(warnings.into_iter().map(|warning| inline_error(warning, p)))
    }

    pub(super) fn home_and_window_section(
        &self,
        cfg: &AppConfig,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let preset_seg = TabBar::new("home-preset-seg")
            .segmented()
            .xsmall()
            .selected_index(match cfg.home_preset {
                HomePreset::Developer => 0,
                HomePreset::General => 1,
            })
            .on_click(cx.listener(|t, idx: &usize, _, cx| {
                let next = if *idx == 1 {
                    HomePreset::General
                } else {
                    HomePreset::Developer
                };
                t.edit(cx, |cfg| cfg.switch_home_preset(next));
            }))
            .child(Tab::new().label("开发者"))
            .child(Tab::new().label("通用办公"));

        let pins_label = if self.pins_expanded {
            "收起列表".to_string()
        } else {
            format!(
                "管理固定项 ({}/{MAX_HOME_PINS})",
                cfg.pinned_home_items.len()
            )
        };
        let manage_pins = apple_ghost_btn("manage-pins", pins_label)
            .aria_expanded(self.pins_expanded)
            .text_color(p.brand_text)
            .on_click(cx.listener(|t, _, w, cx| {
                t.pins_expanded = !t.pins_expanded;
                if !t.pins_expanded {
                    w.focus(&t.focus_handle, cx);
                }
                cx.notify();
            }));

        let cur_w = cfg
            .default_window_width
            .clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
        let width_stepper = Self::stepper_control(
            "step-win-width",
            format!("{} px", cur_w.round() as i32),
            (cur_w > MIN_WINDOW_WIDTH, cur_w < MAX_WINDOW_WIDTH),
            |t, cx| {
                t.edit(cx, |cfg| {
                    let cur = cfg
                        .default_window_width
                        .clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
                    cfg.default_window_width =
                        (cur - WINDOW_WIDTH_STEP).clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
                });
            },
            |t, cx| {
                t.edit(cx, |cfg| {
                    let cur = cfg
                        .default_window_width
                        .clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
                    cfg.default_window_width =
                        (cur + WINDOW_WIDTH_STEP).clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
                });
            },
            p,
            cx,
        );

        let cur_h = cfg
            .default_tool_height
            .clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT);
        let height_stepper = Self::stepper_control(
            "step-tool-height",
            format!("{} px", cur_h.round() as i32),
            (cur_h > MIN_TOOL_HEIGHT, cur_h < MAX_TOOL_HEIGHT),
            |t, cx| {
                t.edit(cx, |cfg| {
                    let cur = cfg
                        .default_tool_height
                        .clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT);
                    cfg.default_tool_height =
                        (cur - TOOL_HEIGHT_STEP).clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT);
                });
            },
            |t, cx| {
                t.edit(cx, |cfg| {
                    let cur = cfg
                        .default_tool_height
                        .clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT);
                    cfg.default_tool_height =
                        (cur + TOOL_HEIGHT_STEP).clamp(MIN_TOOL_HEIGHT, MAX_TOOL_HEIGHT);
                });
            },
            p,
            cx,
        );

        let card = surface_card(p)
            .px(px(14.))
            .py(px(SPACE_1))
            .child(Self::setting_row(
                LucideIcon::LayoutGrid,
                "首页预设",
                preset_seg,
                p,
            ))
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::Pin,
                "首页固定项",
                manage_pins,
                p,
            ))
            .when(self.pins_expanded, |el| {
                el.child(
                    Self::pinned_items_editor(cfg, p, cx)
                        .ml(px(36.))
                        .pb(px(SPACE_2)),
                )
            })
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::MoveHorizontal,
                "默认窗口宽度",
                width_stepper,
                p,
            ))
            .child(Self::inset_divider(p))
            .child(Self::setting_row(
                LucideIcon::MoveVertical,
                "默认工具高度",
                height_stepper,
                p,
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .px(px(6.))
                    .child(section_label("首页与窗口", p)),
            )
            .child(card)
    }

    fn pinned_items_editor(cfg: &AppConfig, p: &Palette, cx: &mut Context<Self>) -> Div {
        let pinned_rows: Vec<(String, String, bool)> = cfg
            .pinned_home_items
            .iter()
            .map(|key| match home_item_label(key, cx) {
                Some(title) => (key.clone(), title, true),
                None => (key.clone(), format!("{key}（不可用）"), false),
            })
            .collect();
        let available_tools: Vec<(String, String)> = pinnable_tool_items(cx)
            .into_iter()
            .filter(|(key, _)| !cfg.pinned_home_items.iter().any(|item| item == key))
            .collect();
        let is_default = cfg.pinned_home_items == cfg.home_preset.default_pins();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(section_label(
                format!("已固定 {}/{MAX_HOME_PINS} 项", pinned_rows.len()),
                p,
            ))
            .when(!is_default, |el| {
                el.child(
                    apple_ghost_btn("reset-home-pins", "恢复预设")
                        .text_size(px(TEXT_XS))
                        .on_click(cx.listener(|t, _, _, cx| {
                            t.edit(cx, |cfg| {
                                cfg.pinned_home_items = cfg.home_preset.default_pins();
                            });
                        })),
                )
            });

        let list = if pinned_rows.is_empty() {
            div()
                .py(px(4.))
                .text_size(px(TEXT_XS))
                .text_color(p.text_muted)
                .child("当前未固定任何首页项，可从下方添加或恢复预设。")
        } else {
            div().flex().flex_col().gap(px(SPACE_1)).children(
                pinned_rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, (key, label, resolved))| {
                        let remove_tip = format!("移除 {label}");
                        let key_rm = key;
                        let up_control: AnyElement = if i > 0 {
                            apple_icon_btn(("pin-up", i), LucideIcon::ArrowUp)
                                .size(px(24.))
                                .tooltip("上移")
                                .on_click(cx.listener(move |t, _, _, cx| {
                                    t.edit(cx, |cfg| {
                                        if i > 0 && i < cfg.pinned_home_items.len() {
                                            cfg.pinned_home_items.swap(i - 1, i);
                                        }
                                    });
                                }))
                                .into_any_element()
                        } else {
                            div().w(px(24.)).flex_shrink_0().into_any_element()
                        };
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_2))
                            .pl(px(SPACE_2))
                            .pr(px(2.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(p.field_bg)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(16.))
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_XS))
                                            .text_color(p.text_muted)
                                            .child(format!("{}", i + 1)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(TEXT_XS))
                                            .text_color(if resolved {
                                                p.text
                                            } else {
                                                p.text_muted
                                            })
                                            .child(label),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(up_control)
                                    .child(
                                        apple_icon_btn(("pin-rm", i), LucideIcon::X)
                                            .size(px(24.))
                                            .tooltip(remove_tip)
                                            .on_click(cx.listener(move |t, _, _, cx| {
                                                t.edit(cx, |cfg| {
                                                    cfg.pinned_home_items
                                                        .retain(|item| item != &key_rm);
                                                });
                                            })),
                                    ),
                            )
                    }),
            )
        };

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_2))
            .child(header)
            .child(list)
            .when(!available_tools.is_empty(), |el| {
                el.child(section_label("添加内置工具", p)).child(
                    div().flex().flex_wrap().gap(px(SPACE_1)).children(
                        available_tools.into_iter().map(|(key, label)| {
                            let key_add = key;
                            apple_pill_chip(
                                SharedString::from(format!("pin-add-{key_add}")),
                                format!("+ {label}"),
                                false,
                                p,
                            )
                            .on_click(cx.listener(
                                move |t, _, _, cx| {
                                    let mut cfg = cx.global::<AppState>().config();
                                    match cfg.pin_home_item(&key_add) {
                                        Ok(true) => {
                                            t.save(cfg, cx);
                                        }
                                        Ok(false) => {}
                                        Err(err) => {
                                            t.show_toast(ToastKind::Info, err.to_string(), cx)
                                        }
                                    }
                                },
                            ))
                        }),
                    ),
                )
            })
            .child(section_label("应用可在搜索结果右键菜单中固定到首页。", p))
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
            .h(px(CONTROL_H))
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
            .on_key_down(cx.listener(move |t, ev: &KeyDownEvent, w, cx| {
                if !recording && matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                    t.start_recording(slot, w, cx);
                    cx.stop_propagation();
                }
            }))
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
            .when(
                !current.trim().eq_ignore_ascii_case(default)
                    && !hotkeys::hotkeys_conflict(current, default),
                |el| {
                    el.child(
                        apple_icon_btn((id, 1usize), LucideIcon::RotateCcw)
                            .tooltip(format!("恢复默认 ({})", AppConfig::display_hotkey(default)))
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.set_hotkey(slot, default.to_string(), cx);
                            })),
                    )
                },
            )
            .when(!current.is_empty(), |el| {
                el.child(
                    apple_icon_btn((id, 2usize), LucideIcon::X)
                        .tooltip("清除快捷键")
                        .on_click(cx.listener(move |t, _, _, cx| {
                            if slot == HotkeySlot::Launcher {
                                t.cancel_recording(cx);
                                t.confirm_clear_launcher = true;
                                cx.notify();
                            } else {
                                t.set_hotkey(slot, String::new(), cx);
                            }
                        })),
                )
            });
        Self::setting_row(icon, slot.title(), control, p)
    }
}
