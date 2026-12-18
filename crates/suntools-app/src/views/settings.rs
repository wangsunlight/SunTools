mod general;
mod index;
mod privacy;
mod update;
use crate::hotkeys;
use crate::icons::render_setting_icon;
use crate::state::{
    AppEvent, AppState, copy_text_to_clipboard, set_native_topmost, spawn_native_dialog,
};
use crate::ui::{
    Palette, RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_MD, TEXT_XS,
    ToastKind, ToastState, apple_field_shell, apple_filled_btn, apple_ghost_btn, apple_icon_btn,
    apple_tool_header, font_mono, font_sans, inline_error, render_toast_overlay, section_label,
    surface_card, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_core::{AppConfig, ThemeMode, default_ignored_clipboard_apps};

use privacy::Exclusion;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    General,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    Launcher,
    Screenshot,
    PinClipboard,
}

pub struct SettingsView {
    embedded: bool,
    focus_handle: FocusHandle,
    recording: Option<HotkeySlot>,
    hotkey_error: Option<String>,
    page: SettingsPage,
    expanded: Option<Exclusion>,
    new_ignored_dir: Entity<InputState>,
    new_ignored_app: Entity<InputState>,
    toast: ToastState,
    index_progress: crate::ui::IndexProgress,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.expanded
            .is_some_and(|kind| kind.input(self).read(cx).is_composing())
    }

    pub fn has_expanded_list(&self) -> bool {
        self.expanded.is_some()
    }

    pub fn new(embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let new_ignored_dir =
            cx.new(|cx| InputState::new(window, cx).placeholder("忽略目录名，如 build-out"));
        let new_ignored_app =
            cx.new(|cx| InputState::new(window, cx).placeholder("应用或进程名，如 1Password"));

        let subscriptions = [
            (&new_ignored_dir, Exclusion::Directory),
            (&new_ignored_app, Exclusion::App),
        ]
        .into_iter()
        .map(|(input, kind)| {
            cx.subscribe_in(input, window, move |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_exclusion(kind, w, cx);
                }
            })
        })
        .collect();

        Self {
            embedded,
            focus_handle,
            recording: None,
            hotkey_error: None,
            page: SettingsPage::General,
            expanded: None,
            new_ignored_dir,
            new_ignored_app,
            toast: ToastState::default(),
            index_progress: Default::default(),
            _subs: subscriptions,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // The standalone and embedded windows can be open at the same time.
    // Apply just the current edit to the latest saved settings.
    fn edit(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut AppConfig)) {
        let mut cfg = cx.global::<AppState>().config();
        change(&mut cfg);
        self.save(cfg, cx);
    }

    fn save(&mut self, cfg: AppConfig, cx: &mut Context<Self>) -> bool {
        let state = cx.global::<AppState>().clone();
        if let Err(err) = state.save_config(cfg, cx) {
            self.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx);
            return false;
        }
        cx.notify();
        true
    }

    pub(crate) fn select_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.expanded = None;
        self.index_progress.watch(false, cx);
        self.cancel_recording(cx);
    }

    fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        self.recording = None;
        self.hotkey_error = None;
        cx.notify();
    }

    fn set_hotkey(&mut self, slot: HotkeySlot, spec: String, cx: &mut Context<Self>) {
        self.cancel_recording(cx);
        let cfg = cx.global::<AppState>().config();
        if !spec.is_empty()
            && let Some(other) = HotkeySlot::ALL
                .into_iter()
                .find(|other| *other != slot && other.value(&cfg).eq_ignore_ascii_case(&spec))
        {
            self.hotkey_error = Some(format!("与「{}」重复，请更换组合键", other.title()));
            return;
        }
        if spec != slot.value(&cfg) {
            self.edit(cx, |cfg| match slot {
                HotkeySlot::Launcher => cfg.launcher_hotkey = spec,
                HotkeySlot::Screenshot => cfg.screenshot_hotkey = spec,
                HotkeySlot::PinClipboard => cfg.pin_clipboard_hotkey = spec,
            });
        }
    }

    fn start_recording(&mut self, slot: HotkeySlot, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(slot);
        self.hotkey_error = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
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

    fn inset_divider(p: &Palette) -> Div {
        div().h(px(1.)).ml(px(36.)).bg(p.border_subtle)
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let cfg = cx.global::<AppState>().config();
        if self.expanded == Some(Exclusion::App) && !cfg.clipboard_smart_detect {
            self.expanded = None;
        }
        let body = div()
            .flex()
            .flex_col()
            .max_w(px(680.))
            .mx_auto()
            .gap(px(SPACE_4));
        let body = match self.page {
            SettingsPage::General => body
                .child(self.general_section(&cfg, &p, cx))
                .child(self.hotkeys_section(&cfg, &p, cx))
                .child(self.update_section(&cfg, &p, cx)),
            SettingsPage::Search => body
                .when(!cfg!(target_os = "macos"), |el| {
                    el.child(self.index_section(&cfg, &p, cx))
                })
                .child(self.applications_section(&cfg, &p, cx))
                .child(self.diagnostics_section(&p, cx)),
        };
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
                    if this.expanded.is_some()
                        && ev.keystroke.key == "escape"
                        && !this.is_composing(cx)
                    {
                        this.expanded = None;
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
                apple_tool_header(self.embedded, &p)
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("偏好设置"),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                TabBar::new("settings-pages")
                                    .segmented()
                                    .small()
                                    .selected_index(self.page as usize)
                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                        let page = if *idx == 1 {
                                            SettingsPage::Search
                                        } else {
                                            SettingsPage::General
                                        };
                                        t.select_page(page, cx);
                                    }))
                                    .child(Tab::new().label("常规"))
                                    .child(Tab::new().label("搜索与诊断")),
                            ),
                    ),
            )
            .child(
                div()
                    .id(("settings-scroll", self.page as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .py(px(SPACE_4))
                    .child(body),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 62.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use super::{SettingsPage, SettingsView};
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
            assert!(w.try_find("ignored-dirs").is_none());

            let state = cx.global::<AppState>().clone();
            // A concurrent update in the other window must survive this switch.
            let mut cfg = state.config();
            let original_hide = cfg.hide_on_blur;
            cfg.default_window_width = 820.;
            cfg.max_file_results = 50;
            cfg.home_preset = HomePreset::General;
            cfg.pinned_home_items = vec!["tool:diff".into()];
            cfg.screenshot_hotkey = "F6".into();
            state.engine.update_config(cfg).unwrap();
            w.click("sw-blur", cx);
            let cfg = state.config();
            assert_ne!(cfg.hide_on_blur, original_hide);
            assert_eq!(cfg.default_window_width, 820.);
            assert_eq!(cfg.max_file_results, 50);
            assert_eq!(cfg.home_preset, HomePreset::General);
            assert_eq!(cfg.pinned_home_items, ["tool:diff"]);
            assert_eq!(cfg.screenshot_hotkey, "F6");
        });
    }

    #[test]
    fn clipboard_exceptions_are_only_shown_on_demand_and_survive_toggling() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.update(|w, cx| {
            w.click("sw-clip", cx);
            assert!(!view.read(cx).has_expanded_list());
            w.click("ignored-apps", cx);
            assert!(view.read(cx).has_expanded_list());
        });
        cx.simulate_input("PrivateNotes");
        cx.simulate_keystrokes("enter");
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            let ignored = state.config().ignored_clipboard_apps;
            assert!(ignored.iter().any(|name| name == "PrivateNotes"));
            w.click("sw-clip", cx);
            assert!(w.try_find("ignored-apps").is_none());
            assert!(!view.read(cx).has_expanded_list());
            w.click("sw-clip", cx);
            assert!(!view.read(cx).has_expanded_list());
            assert_eq!(state.config().ignored_clipboard_apps, ignored);
        });
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn long_file_lists_keep_the_exclusion_editor_in_view() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(540.), px(480.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>();
            let mut cfg = state.config();
            cfg.index_roots = (0..40)
                .map(|n| format!("root/{n}/{}", "long-folder/".repeat(15)).into())
                .collect();
            state.engine.update_config(cfg).unwrap();
            w.render_frame(cx);
            w.within("settings-pages").click(1usize, cx);
            w.click("ignored-dirs", cx);
            let add = w.find(("add-exclusion", super::Exclusion::Directory as usize));
            assert!(add.visible());
            assert!(add.bounds().bottom() <= px(480.));
            assert!(add.bounds().right() <= px(540.));
        });
    }

    #[test]
    fn page_switch_cancels_recording_and_preserves_hotkeys() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| SettingsView::new(true, w, cx));
        cx.update(|w, cx| {
            w.click("hk-launcher", cx);
            assert!(view.read(cx).is_recording());
            w.within("settings-pages").click(1usize, cx);
            assert_eq!(view.read(cx).page, SettingsPage::Search);
            assert!(!view.read(cx).is_recording());
            assert!(w.try_find("sw-clip").is_none());
            assert_eq!(
                w.try_find("ignored-dirs").is_some(),
                !cfg!(target_os = "macos")
            );
            w.press("left", cx);
            w.press("enter", cx);
            assert_eq!(view.read(cx).page, SettingsPage::General);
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
    fn update_section_toggles_auto_check_and_skips_available_version() {
        use crate::updater::{RELEASES_PAGE_URL, ReleaseAsset, ReleaseInfo, UpdateStatus};
        use std::path::PathBuf;

        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| SettingsView::new(false, w, cx));
        cx.simulate_resize(size(px(720.), px(900.)));
        cx.update(|w, cx| {
            let state = cx.global::<AppState>().clone();
            assert!(state.config().auto_check_updates);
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
            assert!(w.find("btn-download-update").visible());
            w.click("btn-skip-update", cx);
            assert_eq!(state.config().skipped_version.as_deref(), Some("0.2.0"));
            assert!(state.updater.visible_badge(Some("0.2.0")).is_none());

            state
                .updater
                .set_status_for_test(UpdateStatus::ReadyToInstall {
                    info,
                    path: PathBuf::from("suntools_0.2.0_x64-setup.exe"),
                });
            cx.refresh_windows();
            w.render_frame(cx);
            assert!(w.find("btn-install-update").visible());
        });
    }
}
