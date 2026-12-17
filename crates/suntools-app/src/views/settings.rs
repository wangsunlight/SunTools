use crate::hotkeys;
use crate::state::AppState;
use crate::ui::{
    EmptyState, EmptyStateKind, EmptyStateSize, FONT_MONO, Palette, RADIUS_ITEM, SPACE_1, SPACE_2,
    SPACE_3, SPACE_4, SPACE_5, TEXT_BASE, TEXT_LG, TEXT_SM, TEXT_XS, ToastKind, ToastState,
    inline_error, kbd_chip, render_toast_overlay, section_label, status_badge, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use suntools_core::{AppConfig, ThemeMode};

pub struct SettingsView {
    launcher_hk: Entity<InputState>,
    screenshot_hk: Entity<InputState>,
    hotkey_error: Option<String>,
    hotkeys_dirty: bool,
    theme: ThemeMode,
    auto_start: bool,
    hide_on_blur: bool,
    use_everything: bool,
    index_roots: Vec<PathBuf>,
    toast: ToastState,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = cx.global::<AppState>().config();
        let launcher_hk = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 Alt+Space")
                .default_value(cfg.launcher_hotkey.clone())
        });
        let screenshot_hk = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 Alt+KeyA")
                .default_value(cfg.screenshot_hotkey.clone())
        });

        let sub_l = cx.subscribe_in(&launcher_hk, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.hotkeys_dirty = true;
                this.hotkey_error = None;
                cx.notify();
            }
        });
        let sub_s = cx.subscribe_in(&screenshot_hk, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.hotkeys_dirty = true;
                this.hotkey_error = None;
                cx.notify();
            }
        });

        Self {
            launcher_hk,
            screenshot_hk,
            hotkey_error: None,
            hotkeys_dirty: false,
            theme: cfg.theme,
            auto_start: cfg.auto_start,
            hide_on_blur: cfg.hide_on_blur,
            use_everything: cfg.use_everything_if_available,
            index_roots: cfg.index_roots,
            toast: ToastState::default(),
            _subs: vec![sub_l, sub_s],
        }
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(kind, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Persists immediate-effect controls (switches, segmented theme, directory changes) per Tip 020.
    fn persist_immediate(&mut self, notice: &str, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.theme = self.theme;
        cfg.auto_start = self.auto_start;
        cfg.hide_on_blur = self.hide_on_blur;
        cfg.use_everything_if_available = self.use_everything;
        cfg.index_roots = self.index_roots.clone();

        match state.save_config(cfg, cx) {
            Ok(()) => self.show_toast(ToastKind::Success, notice, cx),
            Err(err) => self.show_toast(ToastKind::Error, format!("保存失败：{err}"), cx),
        }
    }

    fn apply_hotkeys(&mut self, cx: &mut Context<Self>) {
        let l_hk = self.launcher_hk.read(cx).value().trim().to_string();
        let s_hk = self.screenshot_hk.read(cx).value().trim().to_string();
        if let Err(err) = hotkeys::parse_hotkey(&l_hk) {
            self.hotkey_error = Some(format!("呼出热键无效：{err}"));
            cx.notify();
            return;
        }
        if let Err(err) = hotkeys::parse_hotkey(&s_hk) {
            self.hotkey_error = Some(format!("截图热键无效：{err}"));
            cx.notify();
            return;
        }
        if l_hk.eq_ignore_ascii_case(&s_hk) {
            self.hotkey_error = Some("呼出热键与截图热键不能相同".into());
            cx.notify();
            return;
        }

        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.launcher_hotkey = l_hk;
        cfg.screenshot_hotkey = s_hk;
        match state.save_config(cfg, cx) {
            Ok(()) => {
                self.hotkey_error = None;
                self.hotkeys_dirty = false;
                self.show_toast(ToastKind::Success, "快捷键已更新", cx);
            }
            Err(err) => {
                self.hotkey_error = Some(format!("保存失败：{err}"));
                cx.notify();
            }
        }
    }

    fn add_index_folder(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async { rfd::FileDialog::new().pick_folder() })
                .await;
            let Some(folder) = picked else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.index_roots.contains(&folder) {
                    this.index_roots.push(folder);
                    this.persist_immediate("已添加索引目录", cx);
                }
            });
        })
        .detach();
    }

    fn setting_row(
        title: &'static str,
        desc: Option<&'static str>,
        control: impl IntoElement,
        p: &Palette,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_4))
            .py(px(SPACE_2))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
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
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted)
                                .child(d),
                        )
                    }),
            )
            .child(control)
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let state = cx.global::<AppState>().clone();
        let perms = suntools_platform::check_permissions();
        let file_status = state.files.status();

        let theme_idx = match self.theme {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        };

        let launcher_presets = ["Alt+Space", "Control+Space", "Alt+KeyQ"];
        let shot_presets = ["Alt+KeyA", "Control+Shift+KeyA", "F1"];

        div()
            .relative()
            .size_full()
            .bg(p.canvas)
            .text_color(p.text)
            .child(
                div()
                    .id("settings-scroll")
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_y_scroll()
                    .p(px(SPACE_5))
                    .gap(px(SPACE_4))
                    // Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(Icon::new(LucideIcon::Sun).size(px(18.)).text_color(p.brand))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_LG))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("设置"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .font_family(FONT_MONO)
                                    .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                            ),
                    )
                    // 1. Appearance & Behavior (instant-save controls, Tip 020)
                    .child(
                        surface_card(&p)
                            .gap(px(SPACE_2))
                            .child(section_label("外观与常规", &p).mb(px(SPACE_1)))
                            .child(Self::setting_row(
                                "主题外观",
                                None,
                                TabBar::new("theme-seg")
                                    .segmented()
                                    .small()
                                    .selected_index(theme_idx)
                                    .on_click(cx.listener(|this, idx: &usize, _, cx| {
                                        let next = match *idx {
                                            1 => ThemeMode::Light,
                                            2 => ThemeMode::Dark,
                                            _ => ThemeMode::System,
                                        };
                                        if this.theme != next {
                                            this.theme = next;
                                            this.persist_immediate("主题已切换", cx);
                                        }
                                    }))
                                    .child(Tab::new().label("跟随系统"))
                                    .child(Tab::new().label("浅色"))
                                    .child(Tab::new().label("深色")),
                                &p,
                            ))
                            .child(div().h(px(1.)).bg(p.border_subtle))
                            .child(Self::setting_row(
                                "失焦自动隐藏搜索框",
                                Some("点击外部窗口时收起主搜索框（进入工具页时保留）"),
                                Switch::new("sw-blur")
                                    .checked(self.hide_on_blur)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.hide_on_blur = *checked;
                                        this.persist_immediate("已更新窗口行为", cx);
                                    })),
                                &p,
                            ))
                            .child(div().h(px(1.)).bg(p.border_subtle))
                            .child(Self::setting_row(
                                "开机自启动",
                                None,
                                Switch::new("sw-autostart")
                                    .checked(self.auto_start)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.auto_start = *checked;
                                        this.persist_immediate(
                                            if *checked {
                                                "已开启开机自启动"
                                            } else {
                                                "已关闭开机自启动"
                                            },
                                            cx,
                                        );
                                    })),
                                &p,
                            )),
                    )
                    // 2. Global Hotkeys (explicit Apply + presets + inline error)
                    .child(
                        surface_card(&p)
                            .gap(px(SPACE_3))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(section_label("全局快捷键", &p))
                                    .when(self.hotkeys_dirty, |el| {
                                        el.child(status_badge("未应用", p.warning, p.warning_soft))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_2))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_3))
                                            .child(
                                                div()
                                                    .w(px(112.))
                                                    .text_size(px(TEXT_BASE))
                                                    .child("呼出主窗口"),
                                            )
                                            .child(div().flex_1().child(Input::new(&self.launcher_hk)))
                                            .child(kbd_chip(
                                                AppConfig::display_hotkey(
                                                    &self.launcher_hk.read(cx).value(),
                                                ),
                                                &p,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .pl(px(124.))
                                            .children(launcher_presets.into_iter().enumerate().map(
                                                |(i, preset)| {
                                                    Button::new(("lp", i))
                                                        .xsmall()
                                                        .ghost()
                                                        .label(AppConfig::display_hotkey(preset))
                                                        .on_click(cx.listener(
                                                            move |this, _, w, cx| {
                                                                this.launcher_hk.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_value(preset, w, cx);
                                                                    },
                                                                );
                                                                this.hotkeys_dirty = true;
                                                                this.hotkey_error = None;
                                                                cx.notify();
                                                            },
                                                        ))
                                                },
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_2))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_3))
                                            .child(
                                                div()
                                                    .w(px(112.))
                                                    .text_size(px(TEXT_BASE))
                                                    .child("屏幕截图"),
                                            )
                                            .child(
                                                div().flex_1().child(Input::new(&self.screenshot_hk)),
                                            )
                                            .child(kbd_chip(
                                                AppConfig::display_hotkey(
                                                    &self.screenshot_hk.read(cx).value(),
                                                ),
                                                &p,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .pl(px(124.))
                                            .children(shot_presets.into_iter().enumerate().map(
                                                |(i, preset)| {
                                                    Button::new(("sp", i))
                                                        .xsmall()
                                                        .ghost()
                                                        .label(AppConfig::display_hotkey(preset))
                                                        .on_click(cx.listener(
                                                            move |this, _, w, cx| {
                                                                this.screenshot_hk.update(
                                                                    cx,
                                                                    |s, cx| {
                                                                        s.set_value(preset, w, cx);
                                                                    },
                                                                );
                                                                this.hotkeys_dirty = true;
                                                                this.hotkey_error = None;
                                                                cx.notify();
                                                            },
                                                        ))
                                                },
                                            )),
                                    ),
                            )
                            .when_some(self.hotkey_error.clone(), |el, err| {
                                el.child(inline_error(err, &p))
                            })
                            .child(
                                div().flex().justify_end().child({
                                    let btn = Button::new("apply-hk").small().label("应用快捷键");
                                    let btn = if self.hotkeys_dirty {
                                        btn.primary()
                                    } else {
                                        btn.outline()
                                    };
                                    btn.on_click(cx.listener(|this, _, _, cx| {
                                        this.apply_hotkeys(cx);
                                    }))
                                }),
                            ),
                    )
                    // 3. File Search & Indexing
                    .child(
                        surface_card(&p)
                            .gap(px(SPACE_3))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(section_label("文件搜索索引", &p))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_2))
                                            .when(file_status.indexing, |el| {
                                                el.child(Spinner::new().xsmall())
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(TEXT_XS))
                                                    .text_color(p.text_muted)
                                                    .child(format!(
                                                        "{} · {} 文件 · {} 应用",
                                                        file_status.backend,
                                                        file_status.indexed_count,
                                                        state.apps.count()
                                                    )),
                                            ),
                                    ),
                            )
                            .when(cfg!(target_os = "windows"), |el| {
                                el.child(Self::setting_row(
                                    "优先桥接 Everything",
                                    Some(if file_status.everything_running {
                                        "已检测到 Everything 运行中"
                                    } else {
                                        "未检测到 Everything，当前使用内置索引"
                                    }),
                                    Switch::new("sw-everything")
                                        .checked(self.use_everything)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.use_everything = *checked;
                                            this.persist_immediate("已更新搜索引擎偏好", cx);
                                        })),
                                    &p,
                                ))
                                .child(div().h(px(1.)).bg(p.border_subtle))
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_1))
                                    .when(self.index_roots.is_empty(), |el| {
                                        el.child(
                                            EmptyState::new(
                                                EmptyStateKind::FirstUse,
                                                EmptyStateSize::Row,
                                                LucideIcon::FolderSearch,
                                                "尚未添加索引目录",
                                            )
                                            .render(&p),
                                        )
                                    })
                                    .children(self.index_roots.iter().enumerate().map(|(i, dir)| {
                                        let label = dir.to_string_lossy().to_string();
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_2))
                                            .px(px(SPACE_3))
                                            .py(px(6.))
                                            .rounded(px(RADIUS_ITEM))
                                            .bg(p.canvas)
                                            .border_1()
                                            .border_color(p.border_subtle)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_2))
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(
                                                        Icon::new(LucideIcon::Folder)
                                                            .size(px(14.))
                                                            .text_color(p.quiet_slate),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_SM))
                                                            .font_family(FONT_MONO)
                                                            .text_color(p.text_secondary)
                                                            .whitespace_nowrap()
                                                            .overflow_hidden()
                                                            .text_ellipsis()
                                                            .child(label),
                                                    ),
                                            )
                                            .child(
                                                Button::new(("rm-dir", i))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(LucideIcon::X)
                                                    .tooltip("移除目录")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if i < this.index_roots.len() {
                                                            this.index_roots.remove(i);
                                                            this.persist_immediate("已移除目录", cx);
                                                        }
                                                    })),
                                            )
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(
                                        Button::new("add-dir")
                                            .small()
                                            .outline()
                                            .icon(LucideIcon::FolderPlus)
                                            .label("添加目录")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.add_index_folder(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("rebuild-idx")
                                            .small()
                                            .ghost()
                                            .icon(LucideIcon::RotateCw)
                                            .label("重建索引")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let st = cx.global::<AppState>().clone();
                                                st.files.start_background_index();
                                                let apps = Arc::clone(&st.apps);
                                                std::thread::spawn(move || {
                                                    apps.refresh();
                                                });
                                                this.show_toast(
                                                    ToastKind::Info,
                                                    "已开始后台重建索引",
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    // 4. Permissions & Data dir
                    .child(
                        surface_card(&p)
                            .gap(px(SPACE_2))
                            .child(Self::setting_row(
                                "屏幕录制权限",
                                Some(if perms.screen_recording {
                                    "已授权"
                                } else {
                                    "未授权，截图与取色需要此权限"
                                }),
                                if perms.screen_recording {
                                    status_badge("已授权", p.success, p.success_soft)
                                        .into_any_element()
                                } else {
                                    Button::new("open-perms")
                                        .small()
                                        .outline()
                                        .label("打开系统设置")
                                        .on_click(|_, _, _| {
                                            let _ =
                                                suntools_platform::open_screen_recording_settings();
                                        })
                                        .into_any_element()
                                },
                                &p,
                            ))
                            .child(div().h(px(1.)).bg(p.border_subtle))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .pt(px(SPACE_1))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_XS))
                                            .font_family(FONT_MONO)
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
                                        Button::new("open-data")
                                            .xsmall()
                                            .ghost()
                                            .label("打开目录")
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
                            ),
                    ),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 12.0, &p))
            })
    }
}
