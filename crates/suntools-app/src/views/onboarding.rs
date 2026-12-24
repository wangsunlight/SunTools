use crate::hotkeys;
use crate::icons::render_app_logo_tile;
use crate::state::AppState;
use crate::ui::{
    INPUT_H, Palette, RADIUS_ITEM, SPACE_2, SPACE_3, TEXT_2XS, TEXT_BASE, TEXT_SM, TEXT_XS,
    apple_pill_chip, apple_primary_btn, font_mono, inline_error, kbd_chip, status_badge,
    surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use suntools_core::{AppConfig, HomePreset};

pub struct OnboardingDone;

/// Lightweight first-run welcome card (V02-13):
/// 1. Check hotkey conflicts & offer 1-click alternatives
/// 2. Pick default home preset (Developer vs General)
/// 3. Configure quiet auto-start and explain local clipboard recognition.
pub struct OnboardingView {
    focus_handle: FocusHandle,
    initial_focus_done: bool,
    initial_launcher_hotkey: String,
    initial_screenshot_hotkey: String,
    launcher_hotkey: String,
    screenshot_hotkey: String,
    pin_hotkey: String,
    preset: HomePreset,
    auto_start: bool,
    hotkey_conflict: Option<String>,
    save_error: Option<String>,
}

impl EventEmitter<OnboardingDone> for OnboardingView {}

impl Focusable for OnboardingView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl OnboardingView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let cfg = cx.global::<AppState>().config();
        let mut view = Self {
            focus_handle: cx.focus_handle(),
            initial_focus_done: false,
            initial_launcher_hotkey: cfg.launcher_hotkey.clone(),
            initial_screenshot_hotkey: cfg.screenshot_hotkey.clone(),
            launcher_hotkey: cfg.launcher_hotkey,
            screenshot_hotkey: cfg.screenshot_hotkey,
            pin_hotkey: cfg.pin_clipboard_hotkey,
            preset: cfg.home_preset,
            auto_start: cfg.auto_start,
            hotkey_conflict: None,
            save_error: None,
        };
        view.hotkey_conflict = view.detect_hotkey_conflict();
        view
    }

    fn detect_hotkey_conflict(&self) -> Option<String> {
        if hotkeys::hotkeys_conflict(&self.launcher_hotkey, &self.screenshot_hotkey) {
            return Some("「呼出主框」与「屏幕截图」快捷键冲突，请选择其他组合键".into());
        }
        if hotkeys::hotkeys_conflict(&self.launcher_hotkey, &self.pin_hotkey) {
            return Some("「呼出主框」与「贴图剪贴板」快捷键冲突，请选择其他组合键".into());
        }
        if hotkeys::hotkeys_conflict(&self.screenshot_hotkey, &self.pin_hotkey) {
            return Some("「屏幕截图」与「贴图剪贴板」快捷键冲突，请选择其他组合键".into());
        }
        None
    }

    fn pick_launcher_hotkey(&mut self, alt: &str, cx: &mut Context<Self>) {
        if hotkeys::hotkeys_conflict(alt, &self.screenshot_hotkey) {
            self.hotkey_conflict = Some("与「屏幕截图」快捷键重复，请选择其他组合键".into());
            cx.notify();
            return;
        }
        if hotkeys::hotkeys_conflict(alt, &self.pin_hotkey) {
            self.hotkey_conflict = Some("与「贴图剪贴板」快捷键重复，请选择其他组合键".into());
            cx.notify();
            return;
        }
        self.launcher_hotkey = alt.to_string();
        self.hotkey_conflict = self.detect_hotkey_conflict();
        self.save_error = None;
        cx.notify();
    }

    fn pick_screenshot_hotkey(&mut self, alt: &str, cx: &mut Context<Self>) {
        if hotkeys::hotkeys_conflict(alt, &self.launcher_hotkey) {
            self.hotkey_conflict = Some("与「呼出主框」快捷键重复，请选择其他组合键".into());
            cx.notify();
            return;
        }
        if hotkeys::hotkeys_conflict(alt, &self.pin_hotkey) {
            self.hotkey_conflict = Some("与「贴图剪贴板」快捷键重复，请选择其他组合键".into());
            cx.notify();
            return;
        }
        self.screenshot_hotkey = alt.to_string();
        self.hotkey_conflict = self.detect_hotkey_conflict();
        self.save_error = None;
        cx.notify();
    }

    fn apply_and_finish(&mut self, cx: &mut Context<Self>) {
        if let Some(conflict) = self.detect_hotkey_conflict() {
            self.hotkey_conflict = Some(conflict);
            cx.notify();
            return;
        }
        self.save_error = None;
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.launcher_hotkey = self.launcher_hotkey.clone();
        cfg.screenshot_hotkey = self.screenshot_hotkey.clone();
        cfg.pin_clipboard_hotkey = self.pin_hotkey.clone();
        cfg.switch_home_preset(self.preset);
        cfg.auto_start = self.auto_start;
        cfg.onboarding_done = true;
        match state.save_config(cfg, cx) {
            Ok(()) => cx.emit(OnboardingDone),
            Err(err) => {
                self.save_error = Some(format!("保存失败，请重试。{err}"));
                cx.notify();
            }
        }
    }
    fn visible_hotkey_warnings(&self, cx: &App) -> Vec<String> {
        let launcher_changed =
            !hotkeys::hotkeys_conflict(&self.launcher_hotkey, &self.initial_launcher_hotkey)
                && self.launcher_hotkey != self.initial_launcher_hotkey;
        let screenshot_changed =
            !hotkeys::hotkeys_conflict(&self.screenshot_hotkey, &self.initial_screenshot_hotkey)
                && self.screenshot_hotkey != self.initial_screenshot_hotkey;
        let mut hotkey_errors: Vec<String> = cx
            .global::<AppState>()
            .hotkey_warnings
            .lock()
            .iter()
            .filter(|w| {
                !(launcher_changed && w.starts_with("呼出热键"))
                    && !(screenshot_changed && w.starts_with("截图热键"))
            })
            .cloned()
            .collect();
        hotkey_errors.extend(self.hotkey_conflict.clone());
        hotkey_errors
    }
}

impl Render for OnboardingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.initial_focus_done {
            self.initial_focus_done = true;
            window.focus(&self.focus_handle, cx);
        }
        let p = Palette::of(cx);
        let hotkey_errors = self.visible_hotkey_warnings(cx);
        let recovery_notice = cx.global::<AppState>().config().recovery_notice;

        let launcher_alts = if cfg!(target_os = "macos") {
            ["Alt+Space", "Alt+KeyQ", "Control+Shift+Space"]
        } else {
            ["Alt+Space", "Control+Space", "Alt+KeyQ"]
        };
        let shot_alts = ["Alt+KeyA", "Control+Shift+KeyA", "F1"];

        div()
            .id("onboarding-root")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .p(px(20.))
            .gap(px(12.))
            .bg(p.shell_top)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let key = ev.keystroke.key.as_str();
                let mods = &ev.keystroke.modifiers;
                if key == "enter" && !mods.control && !mods.alt && !mods.shift && !mods.platform {
                    this.apply_and_finish(cx);
                    cx.stop_propagation();
                } else if key == "escape" {
                    cx.stop_propagation();
                }
            }))
            // Draggable top header
            .child(
                crate::ui::window_drag_region()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(render_app_logo_tile(32.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .child("欢迎使用 SunTools"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_XS))
                                            .text_color(p.text_muted)
                                            .child("纯 Rust 离线效率启动器 · 10 秒完成基础设置"),
                                    ),
                            ),
                    )
                    .child(status_badge("首次引导", p.brand_text, p.brand_soft)),
            )
            .when_some(recovery_notice, |el, notice| {
                el.child(inline_error(notice, &p))
            })
            // Step 1: Hotkeys
            .child(
                surface_card(&p)
                    .p(px(14.))
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("1. 确认全局快捷键"),
                    )
                    .children(hotkey_errors.into_iter().map(|w| inline_error(w, &p)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .w(px(74.))
                                            .text_size(px(TEXT_SM))
                                            .text_color(p.text_secondary)
                                            .child("呼出主框"),
                                    )
                                    .child(kbd_chip(
                                        AppConfig::display_hotkey(&self.launcher_hotkey),
                                        &p,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .children(launcher_alts.into_iter().enumerate().map(|(i, alt)| {
                                        let active =
                                            hotkeys::hotkeys_conflict(&self.launcher_hotkey, alt);
                                        apple_pill_chip(
                                            ("ob-l", i),
                                            AppConfig::display_hotkey(alt),
                                            active,
                                            &p,
                                        )
                                        .font_family(font_mono())
                                        .on_click(cx.listener(move |t, _, _, cx| {
                                            t.pick_launcher_hotkey(alt, cx);
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .w(px(74.))
                                            .text_size(px(TEXT_SM))
                                            .text_color(p.text_secondary)
                                            .child("屏幕截图"),
                                    )
                                    .child(kbd_chip(
                                        AppConfig::display_hotkey(&self.screenshot_hotkey),
                                        &p,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap(px(4.))
                                    .children(shot_alts.into_iter().enumerate().map(|(i, alt)| {
                                        let active =
                                            hotkeys::hotkeys_conflict(&self.screenshot_hotkey, alt);
                                        apple_pill_chip(
                                            ("ob-s", i),
                                            AppConfig::display_hotkey(alt),
                                            active,
                                            &p,
                                        )
                                        .font_family(font_mono())
                                        .on_click(cx.listener(move |t, _, _, cx| {
                                            t.pick_screenshot_hotkey(alt, cx);
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_2XS + 0.5))
                            .text_color(p.text_muted)
                            .child(format!(
                                "贴图剪贴板默认 {}，稍后可在设置中按键录制任意快捷键。",
                                AppConfig::display_hotkey(&self.pin_hotkey)
                            )),
                    ),
            )
            // Step 2: Home preset
            .child(
                surface_card(&p)
                    .p(px(14.))
                    .gap(px(10.))
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("2. 选择首页快捷工具预设"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(SPACE_3))
                            .child(self.preset_card(
                                "ob-dev",
                                HomePreset::Developer,
                                "开发者预设",
                                "JSON、截图、时间戳、加解密、cURL、二维码",
                                &p,
                                cx,
                            ))
                            .child(self.preset_card(
                                "ob-gen",
                                HomePreset::General,
                                "通用办公预设",
                                "截图、时间戳、二维码、IP 查询、加解密、设置",
                                &p,
                                cx,
                            )),
                    ),
            )
            // Step 3: Clipboard notice and quiet startup.
            .child(
                surface_card(&p)
                    .p(px(12.))
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(p.text_secondary)
                            .child("唤起主窗口时会在本地识别剪贴板文本，包括来自密码管理器的文本。"),
                    )
                    .child(div().h(px(1.)).bg(p.border_subtle))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_3))
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.text_secondary)
                                    .child("开机静默启动到系统托盘（不弹窗打扰）"),
                            )
                            .child(
                                Switch::new("ob-autostart")
                                    .accessibility_label("开机静默启动")
                                    .checked(self.auto_start)
                                    .small()
                                    .on_click(cx.listener(|t, checked: &bool, _, cx| {
                                        t.auto_start = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(self.save_error.clone(), |el, err| {
                el.child(inline_error(err, &p))
            })
            // Footer CTA
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mt_auto()
                    .pt(px(SPACE_2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(kbd_chip("↵", &p))
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .child("按 Enter 完成设置"),
                            ),
                    )
                    .child(
                        apple_primary_btn("ob-done", "开始使用")
                            .disabled(self.hotkey_conflict.is_some())
                            .px(px(18.))
                            .h(px(INPUT_H))
                            .text_size(px(TEXT_BASE))
                            .on_click(cx.listener(|t, _, _, cx| t.apply_and_finish(cx))),
                    ),
            )
    }
}

impl OnboardingView {
    fn preset_card(
        &self,
        id: &'static str,
        preset: HomePreset,
        title: &'static str,
        desc: &'static str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.preset == preset;
        let hover_border = p.border_strong;
        let hover_bg = p.surface_hover;
        let focus_border = p.brand;
        div()
            .id(id)
            .role(Role::RadioButton)
            .aria_label(title)
            .aria_selected(active)
            .focusable()
            .tab_stop(true)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(11.))
            .rounded(px(RADIUS_ITEM - 1.))
            .border_1()
            .border_color(if active { p.brand_border } else { p.border })
            .bg(if active {
                p.row_selected_bg
            } else {
                p.field_bg
            })
            .cursor_pointer()
            .when(!active, |el| {
                el.hover(move |s| s.border_color(hover_border).bg(hover_bg))
            })
            .focus_visible(move |s| s.border_color(focus_border))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.preset = preset;
                cx.notify();
            }))
            .on_key_down(cx.listener(move |t, ev: &KeyDownEvent, _, cx| {
                let k = ev.keystroke.key.as_str();
                if k == "space" || k == "enter" {
                    t.preset = preset;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(title),
                    )
                    .when(active, |el| {
                        el.child(
                            Icon::new(LucideIcon::Check)
                                .size(px(14.))
                                .text_color(p.brand_text),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(TEXT_2XS + 0.5))
                    .line_height(px(16.))
                    .text_color(p.text_muted)
                    .whitespace_normal()
                    .child(desc),
            )
            .test_support()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{AppContext, AppState, Focusable, OnboardingDone, OnboardingView};
    use crate::ui_tests::{app, render};
    use gpui_kit::{px, size, test::TestWindowExt};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn failed_storage_keeps_setup_open() {
        let app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>().clone();
            let mut config = st.config();
            config.onboarding_done = false;
            st.engine.update_config(config).unwrap();
            let config_path = st.paths.data_dir.join("config.json");
            std::fs::remove_file(&config_path).unwrap();
            std::fs::create_dir(config_path).unwrap();
            let wizard = cx.new(OnboardingView::new);
            let emitted = Rc::new(Cell::new(false));
            let emitted_flag = Rc::clone(&emitted);
            let _sub = cx.subscribe(&wizard, move |_, _: &OnboardingDone, _| {
                emitted_flag.set(true);
            });
            wizard.update(cx, |view, cx| view.apply_and_finish(cx));
            assert!(wizard.read(cx).save_error.is_some());
            assert!(!emitted.get());
            assert!(!st.config().onboarding_done);
        });
    }

    #[test]
    fn enter_finishes_without_a_clipboard_toggle() {
        let mut app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>().clone();
            let mut config = st.config();
            config.onboarding_done = false;
            st.engine.update_config(config).unwrap();
        });
        let (view, cx) = render(&mut app, |_, cx| OnboardingView::new(cx));
        cx.simulate_resize(size(px(680.), px(640.)));
        let done = Rc::new(Cell::new(false));
        let done_flag = Rc::clone(&done);
        let _sub = cx.update(|w, cx| {
            let sub = cx.subscribe(&view, move |_, _: &OnboardingDone, _| {
                done_flag.set(true);
            });
            w.render_frame(cx);
            assert!(w.try_find("ob-clipboard").is_none());
            assert!(w.find("ob-autostart").visible());
            w.focus(&view.focus_handle(cx), cx);
            sub
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| {
            assert!(!done.get());
            assert!(!cx.global::<AppState>().config().onboarding_done);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            let cfg = cx.global::<AppState>().config();
            assert!(done.get());
            assert!(cfg.onboarding_done);
        });
    }

    #[test]
    fn hotkey_preset_conflict_shows_warning_and_blocks_duplicate() {
        let mut app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>().clone();
            let mut config = st.config();
            config.onboarding_done = false;
            config.pin_clipboard_hotkey = "F1".into();
            st.engine.update_config(config).unwrap();
        });
        let (view, cx) = render(&mut app, |_, cx| OnboardingView::new(cx));
        cx.simulate_resize(size(px(680.), px(640.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click(("ob-s", 2usize), cx);
            assert!(view.read(cx).hotkey_conflict.is_some());
            assert_eq!(view.read(cx).screenshot_hotkey, "Alt+KeyA");

            w.click(("ob-s", 1usize), cx);
            assert!(view.read(cx).hotkey_conflict.is_none());
            assert_eq!(view.read(cx).screenshot_hotkey, "Control+Shift+KeyA");
        });
    }

    #[test]
    fn picking_alternative_hotkey_clears_stale_startup_warning() {
        let mut app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>().clone();
            let mut config = st.config();
            config.onboarding_done = false;
            st.engine.update_config(config).unwrap();
            let mut warns = st.hotkey_warnings.lock();
            warns.push("呼出热键 Alt+Space 已被其他程序占用".into());
            warns.push("截图热键 Alt+A 已被其他程序占用".into());
        });
        let (view, cx) = render(&mut app, |_, cx| OnboardingView::new(cx));
        cx.simulate_resize(size(px(680.), px(640.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).visible_hotkey_warnings(cx).len(), 2);

            // Pick an alternative launcher hotkey -> launcher startup warning clears.
            w.click(("ob-l", 1usize), cx);
            let after_launcher = view.read(cx).visible_hotkey_warnings(cx);
            assert_eq!(after_launcher.len(), 1);
            assert!(after_launcher[0].starts_with("截图热键"));

            // Pick an alternative screenshot hotkey -> screenshot startup warning clears too.
            w.click(("ob-s", 1usize), cx);
            assert!(view.read(cx).visible_hotkey_warnings(cx).is_empty());
        });
    }

    #[test]
    fn preset_cards_render_full_wrapped_height_and_switch_selection() {
        let mut app = app();
        let (view, cx) = render(&mut app, |_, cx| OnboardingView::new(cx));
        cx.simulate_resize(size(px(680.), px(640.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let dev = w.find("ob-dev");
            let general = w.find("ob-gen");
            assert!(dev.visible() && general.visible());
            assert_eq!(dev.role(), Some(gpui_kit::Role::RadioButton));
            assert_eq!(general.role(), Some(gpui_kit::Role::RadioButton));
            assert!(
                dev.bounds().size.height >= px(52.),
                "preset card collapsed: {:?}",
                dev.bounds()
            );
            assert!(
                general.bounds().right() <= px(680.),
                "preset card overflowed viewport: {:?}",
                general.bounds()
            );
            w.click("ob-gen", cx);
            assert_eq!(view.read(cx).preset, super::HomePreset::General);
        });
    }
}
