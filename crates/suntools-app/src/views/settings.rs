mod general;
mod index;
mod update;
use crate::hotkeys;
use crate::icons::render_setting_icon;
use crate::state::{
    AppEvent, AppState, copy_text_to_clipboard, run_embedded_dialog, spawn_shell_action,
};
use crate::ui::{
    CONTROL_H, EMBEDDED_HEADER_PR_NO_DETACH, Palette, RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3,
    SPACE_4, TEXT_BASE, TEXT_MD, TEXT_XS, ToastKind, ToastState, apple_filled_btn, apple_ghost_btn,
    apple_icon_btn, apple_pill_chip, apple_tool_header_pr, font_mono, font_sans, inline_error,
    render_toast_overlay, section_label, status_badge, surface_card, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::separator::Separator;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use suntools_core::{AppConfig, HomePreset, ThemeMode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Launcher,
    Screenshot,
    PinClipboard,
}

pub struct SettingsView {
    embedded: bool,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    recording: Option<HotkeySlot>,
    hotkey_error: Option<String>,
    confirm_clear_launcher: bool,
    pins_expanded: bool,
    picking: bool,
    launching_installer: bool,
    has_screen_recording_permission: bool,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn has_expanded_list(&self) -> bool {
        self.pins_expanded || self.confirm_clear_launcher
    }

    pub fn new(embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let mut subscriptions = Vec::new();

        let has_screen_recording_permission = suntools_platform::has_screen_recording_permission();
        if cfg!(target_os = "macos") {
            subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    let granted = suntools_platform::has_screen_recording_permission();
                    if this.has_screen_recording_permission != granted {
                        this.has_screen_recording_permission = granted;
                        cx.notify();
                    }
                }
            }));
        }

        Self {
            embedded,
            focus_handle,
            scroll: ScrollHandle::new(),
            recording: None,
            hotkey_error: None,
            confirm_clear_launcher: false,
            pins_expanded: false,
            picking: false,
            launching_installer: false,
            has_screen_recording_permission,
            toast: ToastState::default(),
            _subs: subscriptions,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub(crate) fn is_picking_folder(&self) -> bool {
        self.picking
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn run_external_action(
        failure: &'static str,
        action: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let pending = spawn_shell_action(action);
        cx.spawn(async move |this, cx| {
            if let Err(err) = pending.await {
                let _ = this.update(cx, |t, cx| {
                    t.show_toast(ToastKind::Error, format!("{failure}：{err}"), cx);
                });
            }
        })
        .detach();
    }

    // The standalone and embedded windows can be open at the same time.
    // Apply just the current edit to the latest saved settings.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppConfig)) -> bool {
        let mut cfg = cx.global::<AppState>().config();
        change(&mut cfg);
        self.save(cfg, cx)
    }

    fn save(&mut self, cfg: AppConfig, cx: &mut Context<Self>) -> bool {
        let state = cx.global::<AppState>().clone();
        if let Err(err) = state.save_config(cfg, cx) {
            self.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx);
            false
        } else {
            cx.notify();
            true
        }
    }

    pub(crate) fn reveal_update_section(&mut self, cx: &mut Context<Self>) {
        self.pins_expanded = false;
        self.confirm_clear_launcher = false;
        self.scroll.scroll_to_bottom();
        self.cancel_recording(cx);
    }

    fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        self.hotkey_error = None;
        cx.notify();
    }

    fn set_hotkey(&mut self, slot: HotkeySlot, spec: String, cx: &mut Context<Self>) -> bool {
        self.cancel_recording(cx);
        self.confirm_clear_launcher = false;
        let state = cx.global::<AppState>().clone();
        let cfg = state.config();
        if !spec.is_empty()
            && let Some(other) = HotkeySlot::ALL
                .into_iter()
                .find(|other| *other != slot && hotkeys::hotkeys_conflict(other.value(&cfg), &spec))
        {
            self.hotkey_error = Some(format!("与「{}」重复，请更换组合键", other.title()));
            return false;
        }
        let has_warnings = !state.hotkey_warnings.lock().is_empty();
        if spec != slot.value(&cfg) || has_warnings {
            self.edit(cx, |cfg| match slot {
                HotkeySlot::Launcher => cfg.launcher_hotkey = spec,
                HotkeySlot::Screenshot => cfg.screenshot_hotkey = spec,
                HotkeySlot::PinClipboard => cfg.pin_clipboard_hotkey = spec,
            })
        } else {
            true
        }
    }

    fn start_recording(&mut self, slot: HotkeySlot, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(slot);
        self.hotkey_error = None;
        self.confirm_clear_launcher = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn stepper_control(
        id: &'static str,
        value_label: String,
        (can_dec, can_inc): (bool, bool),
        on_dec: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        on_inc: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let dec = apple_icon_btn((id, 0usize), LucideIcon::Minus)
            .size(px(CONTROL_H))
            .tooltip("减小")
            .disabled(!can_dec)
            .on_click(cx.listener(move |t, _, _, cx| on_dec(t, cx)));
        let inc = apple_icon_btn((id, 1usize), LucideIcon::Plus)
            .size(px(CONTROL_H))
            .tooltip("增大")
            .disabled(!can_inc)
            .on_click(cx.listener(move |t, _, _, cx| on_inc(t, cx)));
        div()
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(dec)
            .child(
                div()
                    .min_w(px(64.))
                    .h(px(CONTROL_H))
                    .px(px(SPACE_2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(p.field_bg)
                    .border_1()
                    .border_color(p.border)
                    .font_family(font_mono())
                    .text_size(px(TEXT_XS))
                    .text_color(p.text)
                    .child(value_label),
            )
            .child(inc)
    }

    fn setting_row(
        icon: LucideIcon,
        title: &'static str,
        control: impl IntoElement,
        p: &Palette,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_3))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(render_setting_icon(icon, p.is_dark))
                    .text_size(px(TEXT_BASE))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .child(title),
            )
            .child(control)
    }

    fn inset_divider(p: &Palette) -> Separator {
        Separator::horizontal()
            .h(px(1.))
            .ml(px(36.))
            .color(p.border_subtle)
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let cfg = cx.global::<AppState>().config();
        let body = div()
            .flex()
            .flex_col()
            .max_w(px(680.))
            .mx_auto()
            .gap(px(SPACE_4))
            .when_some(cfg.recovery_notice.clone(), |el, notice| {
                el.child(
                    Alert::warning("settings-recovery-notice", notice)
                        .banner()
                        .xsmall()
                        .rounded(px(8.))
                        .border_0()
                        .bg(p.warning_soft)
                        .text_color(p.warning),
                )
            })
            .child(self.general_section(&cfg, &p, cx))
            .child(self.hotkeys_section(&cfg, &p, cx))
            .child(self.home_and_window_section(&cfg, &p, cx))
            .child(self.applications_section(&cfg, &p, cx))
            .child(self.update_section(&cfg, &p, window, cx));
        div()
            .id("settings-root")
            .track_focus(&self.focus_handle)
            .tab_group()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(font_sans())
            .bg(p.stage)
            .text_color(p.text)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                let Some(slot) = this.recording else {
                    if this.has_expanded_list() && ev.keystroke.key == "escape" {
                        this.pins_expanded = false;
                        this.confirm_clear_launcher = false;
                        w.focus(&this.focus_handle, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    return;
                };
                if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                    this.cancel_recording(cx);
                    cx.stop_propagation();
                    return;
                }
                if let Some(spec) = hotkeys::keystroke_to_spec(&ev.keystroke) {
                    this.set_hotkey(slot, spec, cx);
                    cx.stop_propagation();
                } else {
                    let k = ev.keystroke.key.to_ascii_lowercase();
                    if !matches!(
                        k.as_str(),
                        "control"
                            | "alt"
                            | "shift"
                            | "platform"
                            | "super"
                            | "meta"
                            | "win"
                            | "command"
                    ) {
                        this.hotkey_error = Some("请使用组合键，或单独按 F1–F12".into());
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header_pr(self.embedded, EMBEDDED_HEADER_PR_NO_DETACH, &p)
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("偏好设置"),
                    )
                    .when_some(
                        cx.global::<AppState>()
                            .updater
                            .visible_badge(cfg.skipped_version.as_deref()),
                        |el, label| {
                            el.child(
                                apple_ghost_btn("settings-update", label)
                                    .occlude()
                                    .text_color(p.brand_text)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| {
                                            view.reveal_update_section(cx)
                                        }),
                                    ),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .px(px(20.))
                    .py(px(SPACE_4))
                    .child(body),
            )
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 62.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use super::SettingsView;
    use crate::state::AppState;
    use crate::ui_tests::{app, render};
    use gpui_kit::{px, size, test::TestWindowExt};
    use suntools_core::HomePreset;

    #[test]
    fn general_fits_and_changes_only_the_selected_setting() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| SettingsView::new(true, w, cx));
        cx.simulate_resize(size(px(700.), px(530.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("hk-pin").visible());
            assert!(w.find("hk-pin").bounds().bottom() <= px(530.));
            assert!(w.try_find("ignored-apps").is_none());
            assert!(w.try_find("sw-clip").is_none());
            assert!(w.try_find("ignored-dirs").is_none());

            let state = cx.global::<AppState>().clone();
            // A concurrent update in the other window must survive this switch.
            let mut cfg = state.config();
            let original_hide = cfg.hide_on_blur;
            cfg.default_window_width = 820.;
            cfg.home_preset = HomePreset::General;
            cfg.pinned_home_items = vec!["tool:json".into()];
            cfg.screenshot_hotkey = "F6".into();
            state.engine.update_config(cfg).unwrap();
            w.click("sw-blur", cx);
            let cfg = state.config();
            assert_ne!(cfg.hide_on_blur, original_hide);
            assert_eq!(cfg.default_window_width, 820.);
            assert_eq!(cfg.home_preset, HomePreset::General);
            assert_eq!(cfg.pinned_home_items, ["tool:json"]);
            assert_eq!(cfg.screenshot_hotkey, "F6");
        });
    }

    #[test]
    fn standalone_settings_keeps_manual_clipboard_pinning_only() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("sw-clip").is_none());
            assert!(w.try_find("ignored-apps").is_none());
            w.click("hk-pin", cx);
            assert!(view.read(cx).is_recording());
        });
    }

    #[test]
    fn one_scroll_view_contains_general_search_diagnostics_and_updates() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(540.), px(480.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.find("sw-blur").visible());
            assert!(w.find("hk-launcher").visible());
            view.update(cx, |v, cx| {
                v.scroll.scroll_to_bottom();
                cx.notify();
            });
            w.render_frame(cx);
            for id in [
                "rescan-apps",
                "add-app-dir",
                "open-data",
                "open-logs",
                "copy-diag",
                "btn-check-update",
            ] {
                let item = w.find(id);
                assert!(item.visible(), "{id} should be on the same page");
                assert!(
                    item.bounds().right() <= px(540.),
                    "{id} exceeds the narrow window"
                );
            }
            assert!(w.find("add-app-dir").bounds().bottom() <= w.find("copy-diag").bounds().top());
            assert!(
                w.find("copy-diag").bounds().bottom() <= w.find("btn-check-update").bounds().top()
            );
            for obsolete in [
                "settings-pages",
                "ignored-dirs",
                "add-dir",
                "sw-ev",
                "rebuild",
                "file-search-provider",
                "download-everything",
            ] {
                assert!(w.try_find(obsolete).is_none());
            }
        });
    }

    #[test]
    fn escape_cancels_recording_and_preserves_hotkeys() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(true, w, cx));
        cx.update(|w, cx| {
            w.click("hk-launcher", cx);
            assert!(view.read(cx).is_recording());
            w.press("escape", cx);
            assert!(!view.read(cx).is_recording());
            assert_eq!(
                cx.global::<AppState>().config().launcher_hotkey,
                "Alt+Space"
            );
            w.click("hk-launcher", cx);
        });
        cx.simulate_keystrokes("alt-a");
        cx.update(|w, cx| {
            assert!(view.read(cx).hotkey_error.is_some());
            assert_eq!(
                cx.global::<AppState>().config().launcher_hotkey,
                "Alt+Space"
            );
            w.click("hk-launcher", cx);
        });
        cx.simulate_keystrokes("f8");
        cx.update(|_, cx| {
            assert_eq!(cx.global::<AppState>().config().launcher_hotkey, "F8");
        });
    }

    #[test]
    fn release_notes_are_readonly_and_selectable() {
        use crate::updater::{RELEASES_PAGE_URL, ReleaseInfo, UpdateStatus};
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(720.), px(1560.)));
        let text = "Release notes\n更新说明";
        let bounds = cx.update(|w, cx| {
            cx.global::<AppState>()
                .updater
                .set_status_for_test(UpdateStatus::Available(ReleaseInfo {
                    version: "0.2.0".into(),
                    tag: "v0.2.0".into(),
                    notes: text.into(),
                    html_url: RELEASES_PAGE_URL.into(),
                    published_date: None,
                    asset: None,
                    checksums_url: None,
                }));
            cx.refresh_windows();
            w.render_frame(cx);
            w.find("update-notes").bounds()
        });
        let start = bounds.origin + gpui_kit::point(px(28.), px(23.));
        crate::ui_tests::check_readonly_at(cx, start, text);
    }

    #[test]
    fn update_section_toggles_auto_check_and_skips_available_version() {
        use crate::updater::{RELEASES_PAGE_URL, ReleaseAsset, ReleaseInfo, UpdateStatus};
        use std::path::PathBuf;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(720.), px(900.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            assert!(state.config().auto_check_updates);
            view.update(cx, |v, cx| v.reveal_update_section(cx));
            w.render_frame(cx);
            assert!(w.find("btn-check-update").visible());
            w.click("sw-auto-update", cx);
            assert!(!state.config().auto_check_updates);

            let info = ReleaseInfo {
                version: "0.2.0".into(),
                tag: "v0.2.0".into(),
                notes: "- 新增更新功能".into(),
                html_url: RELEASES_PAGE_URL.into(),
                published_date: Some("2026-12-19".into()),
                asset: Some(ReleaseAsset {
                    name: "suntools_0.2.0_x64-setup.exe".into(),
                    download_url: "https://example.com/suntools_0.2.0_x64-setup.exe".into(),
                    size: 11_000_000,
                }),
                checksums_url: None,
            };
            state
                .updater
                .set_status_for_test(UpdateStatus::Available(info.clone()));
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.try_find("btn-download-update").is_none());
            let mut info = info;
            info.checksums_url = Some("https://example.com/SHA256SUMS.txt".into());
            state
                .updater
                .set_status_for_test(UpdateStatus::Available(info.clone()));
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.find("btn-download-update").visible());
            w.click("btn-skip-update", cx);
            assert_eq!(state.config().skipped_version.as_deref(), Some("0.2.0"));
            assert!(state.updater.visible_badge(Some("0.2.0")).is_none());

            state
                .updater
                .set_status_for_test(UpdateStatus::ReadyToInstall {
                    info,
                    path: PathBuf::from("suntools_0.2.0_x64-setup.exe"),
                    expected_sha256: "0".repeat(64),
                });
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.find("btn-install-update").visible());
        });
    }

    #[test]
    fn home_preset_pins_and_layout_controls_persist() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(720.), px(1200.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            w.render_frame(cx);
            w.within("home-preset-seg").click(1usize, cx);
            let cfg = state.config();
            assert_eq!(cfg.home_preset, HomePreset::General);
            assert_eq!(cfg.pinned_home_items, HomePreset::General.default_pins());

            w.click("manage-pins", cx);
            assert!(view.read(cx).has_expanded_list());
            let first = cfg.pinned_home_items[0].clone();
            let second = cfg.pinned_home_items[1].clone();
            w.click(("pin-up", 1usize), cx);
            let cfg = state.config();
            assert_eq!(cfg.pinned_home_items[0], second);
            assert_eq!(cfg.pinned_home_items[1], first);

            w.click(("pin-rm", 0usize), cx);
            let cfg = state.config();
            assert_eq!(
                cfg.pinned_home_items.len(),
                HomePreset::General.default_pins().len() - 1
            );
            assert!(!cfg.pinned_home_items.contains(&second));

            w.click("pin-add-tool:json", cx);
            let cfg = state.config();
            assert_eq!(
                cfg.pinned_home_items.last().map(String::as_str),
                Some("tool:json")
            );

            w.click("reset-home-pins", cx);
            assert_eq!(
                state.config().pinned_home_items,
                HomePreset::General.default_pins()
            );

            w.click(("step-win-width", 1usize), cx);
            assert_eq!(state.config().default_window_width, 760.);
            w.click(("step-tool-height", 0usize), cx);
            assert_eq!(state.config().default_tool_height, 560.);
        });
    }

    #[test]
    fn update_cancel_skip_indeterminate_progress_and_reveal() {
        use crate::updater::{RELEASES_PAGE_URL, ReleaseAsset, ReleaseInfo, UpdateStatus};
        use std::path::PathBuf;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(true, w, cx));
        cx.simulate_resize(size(px(700.), px(530.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            w.render_frame(cx);
            view.update(cx, |v, cx| v.reveal_update_section(cx));
            w.render_frame(cx);
            assert!(w.find("btn-check-update").visible());
            assert!(w.find("btn-check-update").bounds().bottom() <= px(530.));

            let info = ReleaseInfo {
                version: "0.2.0".into(),
                tag: "v0.2.0".into(),
                notes: "## Highlights\n- **Fast** [release](https://example.com)".into(),
                html_url: RELEASES_PAGE_URL.into(),
                published_date: Some("2026-12-19".into()),
                asset: Some(ReleaseAsset {
                    name: "suntools_0.2.0_x64-setup.exe".into(),
                    download_url: "https://example.com/suntools_0.2.0_x64-setup.exe".into(),
                    size: 11_000_000,
                }),
                checksums_url: Some("https://example.com/SHA256SUMS.txt".into()),
            };
            state
                .updater
                .set_status_for_test(UpdateStatus::Available(info.clone()));
            cx.refresh_windows();
            w.render_frame(cx);
            view.read(cx).scroll.set_offset(Default::default());
            cx.refresh_windows();
            w.render_frame(cx);
            w.click("hk-launcher", cx);
            assert!(view.read(cx).is_recording());
            w.click("settings-update", cx);
            w.render_frame(cx);
            assert!(!view.read(cx).is_recording());
            assert!(w.find("btn-recheck-update").visible());
            assert!(w.find("btn-recheck-update").bounds().bottom() <= px(530.));

            w.click("btn-skip-update", cx);
            assert_eq!(state.config().skipped_version.as_deref(), Some("0.2.0"));
            assert!(w.find("btn-unskip-update").visible());
            assert!(w.try_find("settings-update").is_none());

            w.click("btn-unskip-update", cx);
            assert!(state.config().skipped_version.is_none());
            assert!(w.find("btn-skip-update").visible());

            state
                .updater
                .set_status_for_test(UpdateStatus::Downloading {
                    info: info.clone(),
                    downloaded: 2048,
                    total: 0,
                });
            view.update(cx, |v, cx| v.reveal_update_section(cx));
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.find("update-progress-indeterminate").visible());

            state
                .updater
                .set_status_for_test(UpdateStatus::ReadyToInstall {
                    info,
                    path: PathBuf::from("suntools_0.2.0_x64-setup.exe"),
                    expected_sha256: "0".repeat(64),
                });
            view.update(cx, |v, cx| v.reveal_update_section(cx));
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.find("btn-recheck-update").visible());
        });
    }

    #[test]
    fn clearing_launcher_hotkey_requires_confirmation() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(700.), px(600.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            w.render_frame(cx);
            w.click(("hk-launcher", 2usize), cx);
            assert_eq!(state.config().launcher_hotkey, "Alt+Space");
            assert!(w.find("do-clear-launcher-hk").visible());

            w.click("cancel-clear-launcher-hk", cx);
            assert!(w.try_find("do-clear-launcher-hk").is_none());
            assert_eq!(state.config().launcher_hotkey, "Alt+Space");

            w.click(("hk-launcher", 2usize), cx);
            w.click("do-clear-launcher-hk", cx);
            assert!(state.config().launcher_hotkey.is_empty());
            assert!(w.find(("hk-launcher", 1usize)).visible());
        });
    }

    #[test]
    fn conflicted_hotkey_retries_same_key_and_failed_clear_keeps_error_toast() {
        use super::HotkeySlot;
        use crate::ui::ToastKind;
        use crate::updater::{RELEASES_PAGE_URL, ReleaseInfo, UpdateStatus};
        use std::path::PathBuf;

        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(700.), px(900.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            state
                .hotkey_warnings
                .lock()
                .push("呼出热键 Alt+Space 被占用".into());
            let current = state.config().launcher_hotkey;
            // Re-applying the same hotkey when warnings exist must retry registration.
            let ok = view.update(cx, |v, cx| v.set_hotkey(HotkeySlot::Launcher, current, cx));
            assert!(ok);
            assert!(state.hotkey_warnings.lock().is_empty());

            // Launching installer sets disabled/loading visual state on the install button.
            state
                .updater
                .set_status_for_test(UpdateStatus::ReadyToInstall {
                    info: ReleaseInfo {
                        version: "0.2.0".into(),
                        tag: "v0.2.0".into(),
                        notes: String::new(),
                        html_url: RELEASES_PAGE_URL.into(),
                        published_date: None,
                        asset: None,
                        checksums_url: None,
                    },
                    path: PathBuf::from("suntools_0.2.0_x64-setup.exe"),
                    expected_sha256: "0".repeat(64),
                });
            view.update(cx, |v, cx| {
                v.launching_installer = true;
                v.reveal_update_section(cx);
            });
            w.render_frame(cx);
            assert!(w.find("btn-install-update").visible());

            // Force config save failure and verify clearing launcher hotkey preserves Error Toast.
            let config_path = state.paths.data_dir.join("config.json");
            std::fs::remove_file(&config_path).unwrap();
            std::fs::create_dir(&config_path).unwrap();
            view.update(cx, |v, cx| {
                v.scroll.set_offset(Default::default());
                v.confirm_clear_launcher = true;
                cx.notify();
            });
            w.render_frame(cx);
            w.click("do-clear-launcher-hk", cx);
            let toast = view
                .read(cx)
                .toast
                .active()
                .expect("error toast should show");
            assert!(matches!(toast.kind, ToastKind::Error));
            assert!(toast.message.contains("保存失败"));
        });
    }
}
