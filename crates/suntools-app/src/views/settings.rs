use crate::hotkeys;
use crate::icons::render_setting_icon;
use crate::state::{
    AppEvent, AppState, copy_text_to_clipboard, set_native_topmost, spawn_native_dialog,
};
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, Palette, RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3,
    SPACE_4, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState,
    apple_field_shell, apple_filled_btn, apple_ghost_btn, apple_icon_btn, apple_pill_chip,
    apple_tool_header, font_mono, font_sans, inline_error, render_toast_overlay, section_label,
    status_badge, surface_card, with_tip,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::time::Duration;
use suntools_core::{AppConfig, HomePreset, ThemeMode, default_ignored_clipboard_apps};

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
    launcher_hk: String,
    screenshot_hk: String,
    pin_hk: String,
    hotkey_error: Option<String>,
    theme: ThemeMode,
    auto_start: bool,
    hide_on_blur: bool,
    window_width: f32,
    max_file_results: usize,
    home_preset: HomePreset,
    use_everything: bool,
    index_roots: Vec<PathBuf>,
    ignored_index_dirs: Vec<String>,
    new_ignored_dir: Entity<InputState>,
    extra_app_dirs: Vec<PathBuf>,
    clipboard_smart_detect: bool,
    ignored_clipboard_apps: Vec<String>,
    new_ignored_app: Entity<InputState>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(embedded: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = cx.global::<AppState>().config();
        let focus_handle = cx.focus_handle();
        let new_ignored_dir =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入目录名，如 build-out…"));
        let new_ignored_app =
            cx.new(|cx| InputState::new(window, cx).placeholder("输入进程/应用名，如 1Password…"));

        let sub_dir = cx.subscribe_in(
            &new_ignored_dir,
            window,
            |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_ignored_dir(w, cx);
                }
            },
        );
        let sub_app = cx.subscribe_in(
            &new_ignored_app,
            window,
            |this, _, ev: &InputEvent, w, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.add_ignored_app(w, cx);
                }
            },
        );

        Self {
            embedded,
            focus_handle,
            recording: None,
            launcher_hk: cfg.launcher_hotkey,
            screenshot_hk: cfg.screenshot_hotkey,
            pin_hk: cfg.pin_clipboard_hotkey,
            hotkey_error: None,
            theme: cfg.theme,
            auto_start: cfg.auto_start,
            hide_on_blur: cfg.hide_on_blur,
            window_width: cfg.default_window_width.clamp(600.0, 960.0),
            max_file_results: cfg.max_file_results.clamp(5, 200),
            home_preset: cfg.home_preset,
            use_everything: cfg.use_everything_if_available,
            index_roots: cfg.index_roots,
            ignored_index_dirs: cfg.ignored_index_dirs,
            new_ignored_dir,
            extra_app_dirs: cfg.extra_app_dirs,
            clipboard_smart_detect: cfg.clipboard_smart_detect,
            ignored_clipboard_apps: cfg.ignored_clipboard_apps,
            new_ignored_app,
            toast: ToastState::default(),
            _subs: vec![sub_dir, sub_app],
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

    fn persist_immediate(&mut self, notice: &str, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.launcher_hotkey = self.launcher_hk.clone();
        cfg.screenshot_hotkey = self.screenshot_hk.clone();
        cfg.pin_clipboard_hotkey = self.pin_hk.clone();
        cfg.theme = self.theme;
        cfg.auto_start = self.auto_start;
        cfg.hide_on_blur = self.hide_on_blur;
        cfg.default_window_width = self.window_width;
        cfg.max_file_results = self.max_file_results;
        cfg.home_preset = self.home_preset;
        cfg.use_everything_if_available = self.use_everything;
        cfg.index_roots = self.index_roots.clone();
        cfg.ignored_index_dirs = self.ignored_index_dirs.clone();
        cfg.extra_app_dirs = self.extra_app_dirs.clone();
        cfg.clipboard_smart_detect = self.clipboard_smart_detect;
        cfg.ignored_clipboard_apps = self.ignored_clipboard_apps.clone();

        match state.save_config(cfg, cx) {
            Ok(()) => self.show_toast(ToastKind::Success, notice, cx),
            Err(err) => self.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx),
        }
    }

    fn set_hotkey(&mut self, slot: HotkeySlot, spec: String, cx: &mut Context<Self>) {
        if !spec.is_empty() {
            let others: [(&str, &str); 2] = match slot {
                HotkeySlot::Launcher => [
                    ("截图热键", &self.screenshot_hk),
                    ("贴图剪贴板热键", &self.pin_hk),
                ],
                HotkeySlot::Screenshot => [
                    ("呼出热键", &self.launcher_hk),
                    ("贴图剪贴板热键", &self.pin_hk),
                ],
                HotkeySlot::PinClipboard => [
                    ("呼出热键", &self.launcher_hk),
                    ("截图热键", &self.screenshot_hk),
                ],
            };
            for (name, existing) in others {
                if !existing.is_empty() && existing.eq_ignore_ascii_case(&spec) {
                    self.hotkey_error = Some(format!("与{name}重复，请更换组合键"));
                    self.recording = None;
                    cx.notify();
                    return;
                }
            }
        }
        match slot {
            HotkeySlot::Launcher => self.launcher_hk = spec,
            HotkeySlot::Screenshot => self.screenshot_hk = spec,
            HotkeySlot::PinClipboard => self.pin_hk = spec,
        }
        self.hotkey_error = None;
        self.recording = None;
        self.persist_immediate("快捷键已更新", cx);
    }

    fn start_recording(&mut self, slot: HotkeySlot, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(slot);
        self.hotkey_error = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn pick_folder_for(&mut self, for_apps: bool, window: &mut Window, cx: &mut Context<Self>) {
        let was_embedded = self.embedded;
        if was_embedded {
            set_native_topmost(window, false);
        }
        let rx = spawn_native_dialog(|| rfd::FileDialog::new().pick_folder());
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.recv().await.ok().flatten();
            if was_embedded {
                let _ = cx.update(|window, _| set_native_topmost(window, true));
            }
            let Some(folder) = picked else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if for_apps {
                    if !this.extra_app_dirs.contains(&folder) {
                        this.extra_app_dirs.push(folder);
                        this.persist_immediate("已添加应用扫描目录并开始扫描", cx);
                    }
                } else if !this.index_roots.contains(&folder) {
                    this.index_roots.push(folder);
                    this.persist_immediate("已添加索引目录", cx);
                }
            });
        })
        .detach();
    }

    fn add_ignored_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = self.new_ignored_dir.read(cx).value().trim().to_string();
        if val.is_empty() {
            return;
        }
        if !self
            .ignored_index_dirs
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&val))
        {
            self.ignored_index_dirs.push(val);
            self.new_ignored_dir
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.persist_immediate("已添加忽略目录", cx);
        }
    }

    fn add_ignored_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = self.new_ignored_app.read(cx).value().trim().to_string();
        if val.is_empty() {
            return;
        }
        if !self
            .ignored_clipboard_apps
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&val))
        {
            self.ignored_clipboard_apps.push(val);
            self.new_ignored_app
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.persist_immediate("已添加忽略应用", cx);
        }
    }

    fn icon_setting_row(
        icon_tile: Div,
        title: &'static str,
        desc: Option<String>,
        control: impl IntoElement,
        p: &Palette,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_4))
            .py(px(9.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .flex_1()
                    .min_w_0()
                    .child(icon_tile)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(TEXT_BASE))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text)
                                    .child(title),
                            )
                            .when_some(desc, |el, d| {
                                el.child(
                                    div()
                                        .text_size(px(TEXT_2XS + 0.5))
                                        .text_color(p.text_muted)
                                        .child(d),
                                )
                            }),
                    ),
            )
            .child(control)
    }

    fn inset_divider(p: &Palette) -> Div {
        div().h(px(1.)).ml(px(35.)).bg(p.border_subtle)
    }

    #[allow(clippy::too_many_arguments)]
    fn hotkey_recorder_row(
        &self,
        id: &'static str,
        slot: HotkeySlot,
        icon: LucideIcon,
        title: &'static str,
        current: &str,
        default_spec: &'static str,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_rec = self.recording == Some(slot);
        let label = if is_rec {
            "请按下快捷键（支持 F1–F12，Esc 取消）…".to_string()
        } else {
            AppConfig::display_hotkey(current)
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .py(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .child(render_setting_icon(icon, p.is_dark))
                    .child(
                        div()
                            .w(px(92.))
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(title),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id(id)
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_w(px(176.))
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(RADIUS_ITEM - 2.))
                            .border_1()
                            .border_color(if is_rec { p.brand } else { p.border })
                            .bg(if is_rec { p.brand_soft } else { p.field_bg })
                            .font_family(font_mono())
                            .text_size(px(if is_rec { TEXT_2XS } else { TEXT_XS }))
                            .text_color(if is_rec { p.brand_text } else { p.text })
                            .cursor_pointer()
                            .on_click(cx.listener(move |t, _, w, cx| {
                                t.start_recording(slot, w, cx);
                            }))
                            .child(label),
                    )
                    .child(
                        with_tip(
                            apple_icon_btn((id, 1usize), LucideIcon::RotateCcw, p),
                            format!("恢复默认 ({})", AppConfig::display_hotkey(default_spec)),
                        )
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.set_hotkey(slot, default_spec.to_string(), cx);
                        })),
                    )
                    .child(
                        with_tip(apple_icon_btn((id, 2usize), LucideIcon::X, p), "清除快捷键")
                            .on_click(cx.listener(move |t, _, _, cx| {
                                t.set_hotkey(slot, String::new(), cx);
                            })),
                    ),
            )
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
        let state = cx.global::<AppState>().clone();
        let perms = suntools_platform::check_permissions();
        let file_status = state.files.status();
        let hk_warnings = state.hotkey_warnings.lock().unwrap().clone();
        let app_count = state.apps.count();
        let theme_idx = match self.theme {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        };
        let preset_idx = match self.home_preset {
            HomePreset::Developer => 0,
            HomePreset::General => 1,
        };
        let widths: [f32; 3] = [660.0, 720.0, 820.0];
        let max_counts: [usize; 4] = [15, 30, 50, 100];

        div()
            .id("settings-root")
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(font_sans())
            .bg(p.stage)
            .text_color(p.text)
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let Some(slot) = this.recording else {
                    return;
                };
                if ev.keystroke.key.eq_ignore_ascii_case("escape") {
                    this.recording = None;
                    cx.notify();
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
                        "control" | "alt" | "shift" | "platform" | "super" | "meta" | "win" | "command"
                    ) {
                        this.hotkey_error = Some("非 F1–F12 按键需搭配 Ctrl/Alt/Shift/Win(Cmd) 修饰键".into());
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
            }))
            .child(
                apple_tool_header(self.embedded, &p).child(
                    div()
                        .text_size(px(TEXT_MD + 0.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child("偏好设置"),
                ),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .py(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .max_w(px(680.))
                            .mx_auto()
                            .gap(px(18.))
                            // 1. Appearance & General
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(section_label("外观与常规", &p).px(px(6.)))
                                    .child(
                                        surface_card(&p)
                                            .px(px(14.))
                                            .py(px(4.))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::SunMoon, p.is_dark),
                                                "主题外观",
                                                Some("跟随系统或手动切换浅色 / 深色".into()),
                                                TabBar::new("theme-seg")
                                                    .segmented()
                                                    .xsmall()
                                                    .selected_index(theme_idx)
                                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                                        t.theme = match *idx {
                                                            1 => ThemeMode::Light,
                                                            2 => ThemeMode::Dark,
                                                            _ => ThemeMode::System,
                                                        };
                                                        t.persist_immediate("主题已切换", cx);
                                                    }))
                                                    .child(Tab::new().label("自动"))
                                                    .child(Tab::new().label("浅色"))
                                                    .child(Tab::new().label("深色")),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::Power, p.is_dark),
                                                "开机静默启动",
                                                Some("登录系统时自动在托盘运行（--silent，不弹窗）".into()),
                                                Switch::new("sw-autostart")
                                                    .checked(self.auto_start)
                                                    .small()
                                                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                                                        t.auto_start = *v;
                                                        t.persist_immediate("已更新自启设置", cx);
                                                    })),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::EyeOff, p.is_dark),
                                                "失焦自动隐藏",
                                                Some("点击主搜索框外部时自动收起".into()),
                                                Switch::new("sw-blur")
                                                    .checked(self.hide_on_blur)
                                                    .small()
                                                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                                                        t.hide_on_blur = *v;
                                                        t.persist_immediate("已更新隐藏行为", cx);
                                                    })),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::Monitor, p.is_dark),
                                                "主搜索框宽度",
                                                Some(format!("当前 {} px", self.window_width as i32)),
                                                div().flex().gap(px(4.)).children(
                                                    widths.into_iter().enumerate().map(|(i, w)| {
                                                        let active =
                                                            (self.window_width - w).abs() < 1.0;
                                                        apple_pill_chip(
                                                            ("win-w", i),
                                                            format!("{}", w as i32),
                                                            active,
                                                            &p,
                                                        )
                                                        .font_family(font_mono())
                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                            t.window_width = w;
                                                            t.persist_immediate("已更新窗口宽度", cx);
                                                        }))
                                                    }),
                                                ),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::Star, p.is_dark),
                                                "首页默认预设",
                                                Some("切换后会重置首页置顶卡片；也可在搜索结果右键单独固定".into()),
                                                TabBar::new("preset-seg")
                                                    .segmented()
                                                    .xsmall()
                                                    .selected_index(preset_idx)
                                                    .on_click(cx.listener(|t, idx: &usize, _, cx| {
                                                        t.home_preset = if *idx == 1 {
                                                            HomePreset::General
                                                        } else {
                                                            HomePreset::Developer
                                                        };
                                                        let st = cx.global::<AppState>().clone();
                                                        let mut cfg = st.config();
                                                        cfg.home_preset = t.home_preset;
                                                        cfg.pinned_home_items =
                                                            t.home_preset.default_pins();
                                                        let _ = st.save_config(cfg, cx);
                                                        t.show_toast(
                                                            ToastKind::Success,
                                                            "已应用首页预设",
                                                            cx,
                                                        );
                                                    }))
                                                    .child(Tab::new().label("开发者"))
                                                    .child(Tab::new().label("通用")),
                                                &p,
                                            )),
                                    ),
                            )
                            // 2. Global Hotkeys (click-to-record, V02-12)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(section_label("全局快捷键（点击即可录制）", &p).px(px(6.)))
                                    .child(
                                        surface_card(&p)
                                            .px(px(14.))
                                            .py(px(8.))
                                            .child(self.hotkey_recorder_row(
                                                "hk-launcher",
                                                HotkeySlot::Launcher,
                                                LucideIcon::Search,
                                                "呼出主窗口",
                                                &self.launcher_hk,
                                                "Alt+Space",
                                                &p,
                                                cx,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(self.hotkey_recorder_row(
                                                "hk-shot",
                                                HotkeySlot::Screenshot,
                                                LucideIcon::Scissors,
                                                "屏幕截图",
                                                &self.screenshot_hk,
                                                "Alt+KeyA",
                                                &p,
                                                cx,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(self.hotkey_recorder_row(
                                                "hk-pin",
                                                HotkeySlot::PinClipboard,
                                                LucideIcon::Pin,
                                                "贴图剪贴板",
                                                &self.pin_hk,
                                                "Alt+KeyP",
                                                &p,
                                                cx,
                                            ))
                                            .when_some(self.hotkey_error.as_ref(), |el, err| {
                                                el.child(
                                                    div()
                                                        .pt(px(6.))
                                                        .child(inline_error(err.clone(), &p)),
                                                )
                                            })
                                            .when(!hk_warnings.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(4.))
                                                        .pt(px(6.))
                                                        .children(
                                                            hk_warnings
                                                                .iter()
                                                                .map(|w| inline_error(w.clone(), &p)),
                                                        ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .pt(px(6.))
                                                    .text_size(px(TEXT_2XS + 0.5))
                                                    .text_color(p.text_muted)
                                                    .child("提示：若与微信截图 (Alt+A) 冲突，建议改为 F1 或 Ctrl+Shift+A。"),
                                            ),
                                    ),
                            )
                            // 3. Privacy & Clipboard (V02-15)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(section_label("隐私与剪贴板", &p).px(px(6.)))
                                    .child(
                                        surface_card(&p)
                                            .px(px(14.))
                                            .py(px(8.))
                                            .gap(px(8.))
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::Shield, p.is_dark),
                                                "呼出时智能识别剪贴板",
                                                Some("自动识别 JSON、JWT、时间戳、颜色、链接与算式（全部本地处理）".into()),
                                                Switch::new("sw-clip")
                                                    .checked(self.clipboard_smart_detect)
                                                    .small()
                                                    .on_click(cx.listener(|t, v: &bool, _, cx| {
                                                        t.clipboard_smart_detect = *v;
                                                        t.persist_immediate("已更新剪贴板识别设置", cx);
                                                    })),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_SM))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(p.text)
                                                            .child("忽略的敏感应用（密码管理器）"),
                                                    )
                                                    .child(
                                                        apple_ghost_btn("reset-ign-apps", "恢复默认", &p)
                                                            .h(px(22.))
                                                            .text_size(px(TEXT_2XS))
                                                            .on_click(cx.listener(|t, _, _, cx| {
                                                                t.ignored_clipboard_apps =
                                                                    default_ignored_clipboard_apps();
                                                                t.persist_immediate("已恢复默认忽略列表", cx);
                                                            })),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap(px(5.))
                                                    .children(
                                                        self.ignored_clipboard_apps
                                                            .iter()
                                                            .enumerate()
                                                            .map(|(i, name)| {
                                                                div()
                                                                    .id(("ign-app", i))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(4.))
                                                                    .px(px(8.))
                                                                    .py(px(3.))
                                                                    .rounded_full()
                                                                    .bg(p.fill_secondary)
                                                                    .text_size(px(TEXT_XS))
                                                                    .text_color(p.text_secondary)
                                                                    .child(name.clone())
                                                                    .child(
                                                                        div()
                                                                            .id(("ign-app-x", i))
                                                                            .cursor_pointer()
                                                                            .text_color(p.text_muted)
                                                                            .on_click(cx.listener(
                                                                                move |t, _, _, cx| {
                                                                                    if i < t.ignored_clipboard_apps.len() {
                                                                                        t.ignored_clipboard_apps.remove(i);
                                                                                        t.persist_immediate("已移除忽略应用", cx);
                                                                                    }
                                                                                },
                                                                            ))
                                                                            .child("×"),
                                                                    )
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        apple_field_shell(&p)
                                                            .flex_1()
                                                            .h(px(28.))
                                                            .px(px(8.))
                                                            .flex()
                                                            .items_center()
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(&self.new_ignored_app)
                                                                        .small()
                                                                        .appearance(false),
                                                                ),
                                                            ),
                                                    )
                                                    .child(
                                                        apple_filled_btn("add-ign-app", "添加", &p)
                                                            .h(px(28.))
                                                            .on_click(cx.listener(|t, _, w, cx| {
                                                                t.add_ignored_app(w, cx);
                                                            })),
                                                    ),
                                            ),
                                    ),
                            )
                            // 4. Applications & Extra Scan Dirs (V02-07)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(6.))
                                            .child(section_label("应用发现（含 Store / UWP）", &p))
                                            .child(status_badge(
                                                format!("已索引 {app_count} 个应用"),
                                                p.text_muted,
                                                p.fill_tertiary,
                                            )),
                                    )
                                    .child(
                                        surface_card(&p)
                                            .px(px(14.))
                                            .py(px(10.))
                                            .gap(px(8.))
                                            .child(if self.extra_app_dirs.is_empty() {
                                                div()
                                                    .text_size(px(TEXT_XS))
                                                    .text_color(p.text_muted)
                                                    .child("未添加自定义目录（可添加 Scoop / 绿色便携软件目录）。")
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.))
                                                    .children(self.extra_app_dirs.iter().enumerate().map(|(i, dir)| {
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .px(px(8.))
                                                            .py(px(4.))
                                                            .rounded(px(6.))
                                                            .bg(p.field_bg)
                                                            .child(
                                                                div()
                                                                    .font_family(font_mono())
                                                                    .text_size(px(TEXT_XS))
                                                                    .text_color(p.text_secondary)
                                                                    .child(dir.to_string_lossy().to_string()),
                                                            )
                                                            .child(
                                                                apple_icon_btn(("rm-appdir", i), LucideIcon::Trash, &p)
                                                                    .on_click(cx.listener(move |t, _, _, cx| {
                                                                        if i < t.extra_app_dirs.len() {
                                                                            t.extra_app_dirs.remove(i);
                                                                            t.persist_immediate("已移除应用目录", cx);
                                                                        }
                                                                    })),
                                                            )
                                                    }))
                                                    .into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_2))
                                                    .child(
                                                        apple_filled_btn("add-app-dir", "添加扫描目录", &p)
                                                            .on_click(cx.listener(|t, _, w, cx| {
                                                                t.pick_folder_for(true, w, cx);
                                                            })),
                                                    )
                                                    .child(
                                                        apple_ghost_btn("rescan-apps", "重新扫描应用", &p)
                                                            .on_click(cx.listener(|t, _, _, cx| {
                                                                cx.global::<AppState>()
                                                                    .emit(AppEvent::RescanApps);
                                                                t.show_toast(
                                                                    ToastKind::Info,
                                                                    "已在后台重新扫描应用",
                                                                    cx,
                                                                );
                                                            })),
                                                    ),
                                            ),
                                    ),
                            )
                            // 5. File Search Index (V02-04, V02-05)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .px(px(6.))
                                            .child(section_label("文件搜索索引", &p))
                                            .child(status_badge(
                                                format!(
                                                    "{} · {} 条",
                                                    file_status.backend, file_status.indexed_count
                                                ),
                                                p.brand_text,
                                                p.brand_soft,
                                            )),
                                    )
                                    .child(
                                        surface_card(&p)
                                            .px(px(14.))
                                            .py(px(8.))
                                            .gap(px(8.))
                                            .when(cfg!(target_os = "windows"), |el| {
                                                el.child(Self::icon_setting_row(
                                                    render_setting_icon(LucideIcon::Zap, p.is_dark),
                                                    "优先桥接 Everything",
                                                    Some(
                                                        if file_status.everything_running {
                                                            "检测到 Everything 正在运行".into()
                                                        } else {
                                                            "未检测到 Everything，当前使用内置 FTS5 索引".into()
                                                        },
                                                    ),
                                                    Switch::new("sw-ev")
                                                        .checked(self.use_everything)
                                                        .small()
                                                        .on_click(cx.listener(|t, v: &bool, _, cx| {
                                                            t.use_everything = *v;
                                                            t.persist_immediate("已更新搜索引擎设置", cx);
                                                        })),
                                                    &p,
                                                ))
                                                .child(Self::inset_divider(&p))
                                            })
                                            .child(Self::icon_setting_row(
                                                render_setting_icon(LucideIcon::List, p.is_dark),
                                                "最大文件结果数",
                                                Some("同时作用于主搜索框与文件搜索面板".into()),
                                                div().flex().gap(px(4.)).children(
                                                    max_counts.into_iter().enumerate().map(|(i, n)| {
                                                        apple_pill_chip(
                                                            ("max-f", i),
                                                            format!("{n}"),
                                                            self.max_file_results == n,
                                                            &p,
                                                        )
                                                        .font_family(font_mono())
                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                            t.max_file_results = n;
                                                            t.persist_immediate("已更新最大结果数", cx);
                                                        }))
                                                    }),
                                                ),
                                                &p,
                                            ))
                                            .child(Self::inset_divider(&p))
                                            .child(if self.index_roots.is_empty() {
                                                EmptyState::new(
                                                    EmptyStateKind::NoResults,
                                                    EmptyStateSize::Row,
                                                    LucideIcon::Folder,
                                                    "尚未添加索引目录",
                                                )
                                                .render(&p)
                                                .into_any_element()
                                            } else {
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(4.))
                                                    .children(self.index_roots.iter().enumerate().map(|(i, dir)| {
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .px(px(8.))
                                                            .py(px(4.))
                                                            .rounded(px(6.))
                                                            .bg(p.field_bg)
                                                            .child(
                                                                div()
                                                                    .font_family(font_mono())
                                                                    .text_size(px(TEXT_XS))
                                                                    .text_color(p.text_secondary)
                                                                    .child(dir.to_string_lossy().to_string()),
                                                            )
                                                            .child(
                                                                apple_icon_btn(("rm-dir", i), LucideIcon::Trash, &p)
                                                                    .on_click(cx.listener(move |t, _, _, cx| {
                                                                        if i < t.index_roots.len() {
                                                                            t.index_roots.remove(i);
                                                                            t.persist_immediate("已移除索引目录", cx);
                                                                        }
                                                                    })),
                                                            )
                                                    }))
                                                    .into_any_element()
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_2))
                                                    .child(
                                                        apple_filled_btn("add-dir", "添加索引目录", &p)
                                                            .on_click(cx.listener(|t, _, w, cx| {
                                                                t.pick_folder_for(false, w, cx);
                                                            })),
                                                    )
                                                    .child(
                                                        apple_ghost_btn("rebuild-idx", "重建索引", &p)
                                                            .on_click(cx.listener(|t, _, _, cx| {
                                                                let st = cx.global::<AppState>().clone();
                                                                st.files.start_background_index();
                                                                t.show_toast(
                                                                    ToastKind::Info,
                                                                    "已开始后台重建索引（自动清理失效条目）",
                                                                    cx,
                                                                );
                                                            })),
                                                    ),
                                            )
                                            .child(Self::inset_divider(&p))
                                            .child(
                                                div()
                                                    .text_size(px(TEXT_SM))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text)
                                                    .child("自定义忽略目录名（追加到内置 node_modules / target / .git 等）"),
                                            )
                                            .when(!self.ignored_index_dirs.is_empty(), |el| {
                                                el.child(
                                                    div().flex().flex_wrap().gap(px(5.)).children(
                                                        self.ignored_index_dirs.iter().enumerate().map(|(i, name)| {
                                                            div()
                                                                .id(("ign-dir", i))
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(4.))
                                                                .px(px(8.))
                                                                .py(px(3.))
                                                                .rounded_full()
                                                                .bg(p.fill_secondary)
                                                                .font_family(font_mono())
                                                                .text_size(px(TEXT_XS))
                                                                .text_color(p.text_secondary)
                                                                .child(name.clone())
                                                                .child(
                                                                    div()
                                                                        .id(("ign-dir-x", i))
                                                                        .cursor_pointer()
                                                                        .text_color(p.text_muted)
                                                                        .on_click(cx.listener(move |t, _, _, cx| {
                                                                            if i < t.ignored_index_dirs.len() {
                                                                                t.ignored_index_dirs.remove(i);
                                                                                t.persist_immediate("已移除忽略目录", cx);
                                                                            }
                                                                        }))
                                                                        .child("×"),
                                                                )
                                                        }),
                                                    ),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .child(
                                                        apple_field_shell(&p)
                                                            .flex_1()
                                                            .h(px(28.))
                                                            .px(px(8.))
                                                            .flex()
                                                            .items_center()
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(&self.new_ignored_dir)
                                                                        .small()
                                                                        .appearance(false),
                                                                ),
                                                            ),
                                                    )
                                                    .child(
                                                        apple_filled_btn("add-ign-dir", "添加", &p)
                                                            .h(px(28.))
                                                            .on_click(cx.listener(|t, _, w, cx| {
                                                                t.add_ignored_dir(w, cx);
                                                            })),
                                                    ),
                                            ),
                                    ),
                            )
                            // 6. Permissions (macOS) & Logs / Diagnostics (V02-16)
                            .child(
                                surface_card(&p)
                                    .px(px(14.))
                                    .py(px(8.))
                                    .gap(px(SPACE_1))
                                    .when(cfg!(target_os = "macos"), |el| {
                                        el.child(Self::icon_setting_row(
                                            render_setting_icon(LucideIcon::Lock, p.is_dark),
                                            "屏幕录制权限",
                                            Some(if perms.screen_recording {
                                                "已授权".into()
                                            } else {
                                                "未授权，截图与取色需要此权限".into()
                                            }),
                                            if perms.screen_recording {
                                                status_badge("已授权", p.success, p.success_soft)
                                                    .into_any_element()
                                            } else {
                                                apple_filled_btn("open-perms", "打开系统设置", &p)
                                                    .on_click(|_, _, _| {
                                                        let _ = suntools_platform::open_screen_recording_settings();
                                                    })
                                                    .into_any_element()
                                            },
                                            &p,
                                        ))
                                        .child(Self::inset_divider(&p))
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_3))
                                            .py(px(4.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(TEXT_XS))
                                                    .font_family(font_mono())
                                                    .text_color(p.text_muted)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(format!(
                                                        "数据目录：{}",
                                                        state.paths.data_dir.display()
                                                    )),
                                            )
                                            .child(
                                                apple_ghost_btn("open-data", "打开数据目录", &p)
                                                    .h(px(24.))
                                                    .text_size(px(TEXT_XS))
                                                    .on_click({
                                                        let dir = state
                                                            .paths
                                                            .data_dir
                                                            .to_string_lossy()
                                                            .to_string();
                                                        move |_, _, _| {
                                                            let _ = suntools_platform::open_target(&dir);
                                                        }
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_3))
                                            .py(px(4.))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_size(px(TEXT_XS))
                                                    .font_family(font_mono())
                                                    .text_color(p.text_muted)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .child(format!(
                                                        "日志目录：{}（保留 7 天）",
                                                        state.paths.logs_dir.display()
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .child(
                                                        apple_ghost_btn("open-logs", "打开日志", &p)
                                                            .h(px(24.))
                                                            .text_size(px(TEXT_XS))
                                                            .on_click({
                                                                let dir = state
                                                                    .paths
                                                                    .logs_dir
                                                                    .to_string_lossy()
                                                                    .to_string();
                                                                move |_, _, _| {
                                                                    let _ = suntools_platform::open_target(&dir);
                                                                }
                                                            }),
                                                    )
                                                    .child(
                                                        apple_filled_btn("copy-diag", "复制诊断信息", &p)
                                                            .h(px(24.))
                                                            .text_size(px(TEXT_XS))
                                                            .on_click(cx.listener(|t, _, _, cx| {
                                                                let summary = cx
                                                                    .global::<AppState>()
                                                                    .diagnostics_summary();
                                                                if copy_text_to_clipboard(&summary).is_ok() {
                                                                    t.show_toast(
                                                                        ToastKind::Success,
                                                                        "已复制系统诊断信息",
                                                                        cx,
                                                                    );
                                                                }
                                                            })),
                                                    ),
                                            ),
                                    ),
                            ),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 62.0, &p))
            })
    }
}
