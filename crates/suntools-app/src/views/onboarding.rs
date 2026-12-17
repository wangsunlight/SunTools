use crate::icons::render_app_logo_tile;
use crate::state::AppState;
use crate::ui::{
    Palette, RADIUS_ITEM, SPACE_2, SPACE_3, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS,
    apple_pill_chip, apple_primary_btn, font_mono, kbd_chip, status_badge, surface_card,
};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use suntools_core::{AppConfig, HomePreset};

pub struct OnboardingDone;

/// Lightweight first-run welcome card (V02-13):
/// 1. Check hotkey conflicts & offer 1-click alternatives
/// 2. Pick default home preset (Developer vs General)
/// 3. Toggle quiet auto-start (`--silent`)
pub struct OnboardingView {
    launcher_hotkey: String,
    screenshot_hotkey: String,
    pin_hotkey: String,
    preset: HomePreset,
    auto_start: bool,
}

impl EventEmitter<OnboardingDone> for OnboardingView {}

impl OnboardingView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let cfg = cx.global::<AppState>().config();
        Self {
            launcher_hotkey: cfg.launcher_hotkey,
            screenshot_hotkey: cfg.screenshot_hotkey,
            pin_hotkey: cfg.pin_clipboard_hotkey,
            preset: cfg.home_preset,
            auto_start: cfg.auto_start,
        }
    }

    fn apply_and_finish(&mut self, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.launcher_hotkey = self.launcher_hotkey.clone();
        cfg.screenshot_hotkey = self.screenshot_hotkey.clone();
        cfg.pin_clipboard_hotkey = self.pin_hotkey.clone();
        cfg.home_preset = self.preset;
        cfg.pinned_home_items = self.preset.default_pins();
        cfg.auto_start = self.auto_start;
        cfg.onboarding_done = true;
        let _ = state.save_config(cfg, cx);
        cx.emit(OnboardingDone);
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let warnings = cx
            .global::<AppState>()
            .hotkey_warnings
            .lock()
            .unwrap()
            .clone();

        let launcher_alts = ["Alt+Space", "Control+Space", "Alt+KeyQ"];
        let shot_alts = ["Alt+KeyA", "Control+Shift+KeyA", "F1"];

        div()
            .id("onboarding-root")
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .p(px(20.))
            .gap(px(14.))
            .bg(p.shell_top)
            // Draggable top header
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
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
                    .when(!warnings.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .p(px(8.))
                                .rounded(px(RADIUS_ITEM - 2.))
                                .bg(p.danger_soft)
                                .children(warnings.iter().map(|w| {
                                    div()
                                        .text_size(px(TEXT_XS))
                                        .text_color(p.danger)
                                        .child(w.clone())
                                })),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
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
                                    .gap(px(4.))
                                    .children(launcher_alts.into_iter().enumerate().map(|(i, alt)| {
                                        let active = self.launcher_hotkey.eq_ignore_ascii_case(alt);
                                        apple_pill_chip(
                                            ("ob-l", i),
                                            AppConfig::display_hotkey(alt),
                                            active,
                                            &p,
                                        )
                                        .font_family(font_mono())
                                        .on_click(cx.listener(move |t, _, _, cx| {
                                            t.launcher_hotkey = alt.to_string();
                                            cx.notify();
                                        }))
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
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
                                    .gap(px(4.))
                                    .children(shot_alts.into_iter().enumerate().map(|(i, alt)| {
                                        let active =
                                            self.screenshot_hotkey.eq_ignore_ascii_case(alt);
                                        apple_pill_chip(
                                            ("ob-s", i),
                                            AppConfig::display_hotkey(alt),
                                            active,
                                            &p,
                                        )
                                        .font_family(font_mono())
                                        .on_click(cx.listener(move |t, _, _, cx| {
                                            t.screenshot_hotkey = alt.to_string();
                                            cx.notify();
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
                                "JSON、截图、文件、时间戳、加解密、正则",
                                &p,
                                cx,
                            ))
                            .child(self.preset_card(
                                "ob-gen",
                                HomePreset::General,
                                "通用办公预设",
                                "截图、文件、时间戳、二维码、颜色、设置",
                                &p,
                                cx,
                            )),
                    ),
            )
            // Step 3: Auto-start & CTA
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
                            .gap(px(10.))
                            .child(
                                Switch::new("ob-autostart")
                                    .checked(self.auto_start)
                                    .small()
                                    .on_click(cx.listener(|t, checked: &bool, _, cx| {
                                        t.auto_start = *checked;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.text_secondary)
                                    .child("开机静默启动到系统托盘（不弹窗打扰）"),
                            ),
                    )
                    .child(
                        apple_primary_btn("ob-done", "开始使用", &p)
                            .px(px(20.))
                            .h(px(34.))
                            .text_size(px(TEXT_MD - 0.5))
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
    ) -> Stateful<Div> {
        let active = self.preset == preset;
        div()
            .id(id)
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(3.))
            .p(px(10.))
            .rounded(px(RADIUS_ITEM - 1.))
            .border_1()
            .border_color(if active { p.brand_border } else { p.border })
            .bg(if active {
                p.row_selected_bg
            } else {
                p.field_bg
            })
            .cursor_pointer()
            .on_click(cx.listener(move |t, _, _, cx| {
                t.preset = preset;
                cx.notify();
            }))
            .child(
                div()
                    .text_size(px(TEXT_BASE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(TEXT_2XS + 0.5))
                    .text_color(p.text_muted)
                    .child(desc),
            )
    }
}
