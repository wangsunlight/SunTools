use super::*;

impl LauncherView {
    pub(super) fn resolve_cached_tool(
        &mut self,
        tool: &ActiveTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyView {
        match tool.clone() {
            ActiveTool::Json { initial } => {
                if let Some(existing) = &self.tool_cache.json {
                    existing.update(cx, |j, cx| {
                        if let Some(txt) = initial {
                            j.load_text(txt, window, cx);
                        } else {
                            j.focus_editor(window, cx);
                        }
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| views::json::JsonView::new(initial, true, window, cx));
                    self.tool_cache.json = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Crypto {
                initial_tab,
                initial,
                initial_enc,
            } => {
                if let Some(existing) = &self.tool_cache.crypto {
                    existing.update(cx, |c, cx| {
                        c.activate_tab(initial_tab, initial, initial_enc, window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::crypto::CryptoView::new(
                            initial_tab,
                            initial,
                            initial_enc,
                            true,
                            window,
                            cx,
                        )
                    });
                    self.tool_cache.crypto = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Files { initial_query } => {
                if let Some(existing) = &self.tool_cache.files {
                    existing.update(cx, |f, cx| {
                        if let Some(q) = initial_query {
                            f.set_query(q, window, cx);
                        } else {
                            f.focus_input(window, cx);
                        }
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::files::FileSearchView::new(initial_query, true, window, cx)
                    });
                    self.tool_cache.files = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Timestamp { initial } => {
                if let Some(existing) = &self.tool_cache.timestamp {
                    existing.update(cx, |t, cx| {
                        if let Some(val) = initial {
                            t.set_value(val, window, cx);
                        }
                        t.focus_input(window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity = cx
                        .new(|cx| views::timestamp::TimestampView::new(initial, true, window, cx));
                    self.tool_cache.timestamp = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Regex { pattern, text } => {
                if let Some(existing) = &self.tool_cache.regex {
                    existing.update(cx, |r, cx| r.load(pattern, text, window, cx));
                    existing.clone().into()
                } else {
                    let entity =
                        cx.new(|cx| views::regex::RegexView::new(pattern, text, true, window, cx));
                    self.tool_cache.regex = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Diff {
                left,
                right,
                json_mode,
            } => {
                if let Some(existing) = &self.tool_cache.diff {
                    existing.update(cx, |d, cx| {
                        if left.is_some() || right.is_some() {
                            d.load(left, right, json_mode, window, cx);
                        }
                        d.focus_input(window, cx);
                    });
                    existing.clone().into()
                } else {
                    let entity = cx.new(|cx| {
                        views::diff::DiffView::new(left, right, json_mode, true, window, cx)
                    });
                    self.tool_cache.diff = Some(entity.clone());
                    entity.into()
                }
            }
            ActiveTool::Settings => {
                let entity = cx.new(|cx| views::settings::SettingsView::new(true, window, cx));
                self.active_settings_view = Some(entity.clone());
                entity.into()
            }
        }
    }

    pub(super) fn open_tool(
        &mut self,
        tool: ActiveTool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_settings_view = None;
        self.action_menu = None;
        self.pending_confirm_id = None;
        let view = self.resolve_cached_tool(&tool, window, cx);
        self.active_tool = Some((tool, view));
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    pub(super) fn open_index_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tool(ActiveTool::Settings, window, cx);
        if let Some(settings) = &self.active_settings_view {
            settings.update(cx, |settings, cx| {
                settings.select_page(views::settings::SettingsPage::Search, cx);
            });
        }
    }

    pub(super) fn close_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tool = None;
        self.active_settings_view = None;
        if self.query.trim().is_empty() {
            self.refresh_clipboard(cx);
            self.selected = self
                .selected
                .min(self.home_tiles(cx).len().saturating_sub(1));
        } else {
            self.scroll_handle.scroll_to_item(self.selected);
        }
        self.sync_window_size(window, true, cx);
        self.focus_search(window, cx);
        cx.notify();
    }

    pub(super) fn detach_active_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.detaching {
            return;
        }
        let Some((tool, active)) = &self.active_tool else {
            return;
        };
        let title = tool.title();
        let id = active.entity_id();
        let build = match tool {
            ActiveTool::Json { .. } => self.tool_cache.json.as_ref().map(|e| e.read(cx).detach(cx)),
            ActiveTool::Crypto { .. } => self
                .tool_cache
                .crypto
                .as_ref()
                .map(|e| e.read(cx).detach(cx)),
            ActiveTool::Files { .. } => self
                .tool_cache
                .files
                .as_ref()
                .map(|e| e.read(cx).detach(cx)),
            ActiveTool::Timestamp { .. } => self
                .tool_cache
                .timestamp
                .as_ref()
                .map(|e| e.read(cx).detach(cx)),
            ActiveTool::Regex { .. } => self
                .tool_cache
                .regex
                .as_ref()
                .map(|e| e.read(cx).detach(cx)),
            ActiveTool::Diff { .. } => self.tool_cache.diff.as_ref().map(|e| e.read(cx).detach(cx)),
            ActiveTool::Settings => None,
        };
        if let Some(build) = build {
            self.detaching = true;
            let task = window_manager::open_detached_with(title, build, cx);
            cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |t, window, cx| {
                    t.detaching = false;
                    if let Err(err) = result {
                        tracing::warn!("could not detach tool: {err:#}");
                        t.show_toast(ToastKind::Error, "无法打开独立窗口，内容已保留", cx);
                        return;
                    }
                    // Release only the original tool and only once the new window exists.
                    let Some((tool, active)) = &t.active_tool else {
                        return;
                    };
                    if active.entity_id() != id {
                        return;
                    }
                    match tool {
                        ActiveTool::Json { .. } => t.tool_cache.json = None,
                        ActiveTool::Crypto { .. } => t.tool_cache.crypto = None,
                        ActiveTool::Files { .. } => t.tool_cache.files = None,
                        ActiveTool::Timestamp { .. } => t.tool_cache.timestamp = None,
                        ActiveTool::Regex { .. } => t.tool_cache.regex = None,
                        ActiveTool::Diff { .. } => t.tool_cache.diff = None,
                        ActiveTool::Settings => return,
                    }
                    t.hide_self(false, false, window, cx);
                });
            })
            .detach();
        }
    }

    #[inline(never)]
    pub(super) fn render_workspace(
        &self,
        tool: &ActiveTool,
        tool_view: AnyView,
        shot_hotkey: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let active_key = match tool {
            ActiveTool::Json { .. } => "json",
            ActiveTool::Crypto { initial_tab: 0, .. } => "encode",
            ActiveTool::Crypto { initial_tab: 1, .. } => "hash",
            ActiveTool::Crypto { initial_tab: 2, .. } => "cipher",
            ActiveTool::Crypto { .. } => "jwt",
            ActiveTool::Files { .. } => "files",
            ActiveTool::Timestamp { .. } => "timestamp",
            ActiveTool::Regex { .. } => "regex",
            ActiveTool::Diff { .. } => "diff",
            ActiveTool::Settings => "settings",
        };
        let is_settings = matches!(tool, ActiveTool::Settings);
        let mod_key = if cfg!(target_os = "macos") {
            "⌘K"
        } else {
            "Ctrl+K"
        };

        let nav_item = |id: &'static str,
                        key: &'static str,
                        label: &'static str,
                        icon: LucideIcon,
                        tint_hex: u32,
                        badge: Option<String>| {
            let active = active_key == key;
            let hover_bg = p.surface_hover;
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_between()
                .h(px(32.))
                .px(px(10.))
                .rounded(px(6.))
                .bg(if active {
                    p.sidebar_active
                } else {
                    Hsla::transparent_black()
                })
                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .child(Icon::new(icon).size(px(15.)).text_color(if active {
                            Hsla::from(rgb(tint_hex))
                        } else {
                            p.text_muted
                        }))
                        .child(
                            div()
                                .text_size(px(TEXT_BASE))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if active { p.text } else { p.text_secondary })
                                .child(label),
                        ),
                )
                .when_some(badge, |el, b| {
                    el.child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(10.))
                            .text_color(p.text_placeholder)
                            .child(b),
                    )
                })
        };

        let section = |title: &'static str, top_mt: f32| {
            div()
                .px(px(10.))
                .mt(px(top_mt))
                .mb(px(4.))
                .text_size(px(TEXT_2XS))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child(title)
        };

        let state_shot = cx.global::<AppState>().clone();
        let shot_short = shot_hotkey.replace(" + ", "+");

        div()
            .flex()
            .size_full()
            // Left sidebar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(SIDEBAR_WIDTH))
                    .flex_shrink_0()
                    .h_full()
                    .bg(p.sidebar)
                    .border_r_1()
                    .border_color(p.border_subtle)
                    // Clean draggable brand header (52px)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .h(px(52.))
                            .px(px(14.))
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move();
                            })
                            .child(render_app_logo_tile(20.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("SunTools"),
                            ),
                    )
                    // Quick return-to-search jump bar
                    .child(
                        div().px(px(10.)).pb(px(8.)).child(
                            div()
                                .id("sb-search-jump")
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(30.))
                                .px(px(9.))
                                .rounded(px(6.))
                                .bg(p.field_bg)
                                .border_1()
                                .border_color(p.border)
                                .hover({
                                    let h = p.fill_secondary;
                                    move |s| s.bg(h)
                                })
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.close_tool(w, cx);
                                    this.search_input.update(cx,|s,cx|s.select_all(w,cx));
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            Icon::new(LucideIcon::Search)
                                                .size(px(13.))
                                                .text_color(p.text_muted),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .text_color(p.text_muted)
                                                .child("快速搜索"),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(font_mono())
                                        .text_size(px(10.))
                                        .text_color(p.text_placeholder)
                                        .child(mod_key),
                                ),
                        ),
                    )
                    // Grouped navigation
                    .child(
                        div()
                            .id("sb-nav-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(10.))
                            .gap(px(2.))
                            .child(section("常用", 4.0))
                            .child(
                                nav_item(
                                    "nav-json",
                                    "json",
                                    "JSON 格式化",
                                    LucideIcon::Braces,
                                    0xF59E0B,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "json" {
                                        t.open_tool(ActiveTool::Json { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-shot",
                                    "shot",
                                    "屏幕截图",
                                    LucideIcon::Scissors,
                                    0xF43F5E,
                                    Some(shot_short),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.hide_self(false, false, w, cx);
                                    state_shot.emit(AppEvent::StartScreenshot);
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-files",
                                    "files",
                                    "文件搜索",
                                    LucideIcon::FolderSearch,
                                    0x3B82F6,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "files" {
                                        t.open_tool(
                                            ActiveTool::Files {
                                                initial_query: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-ts",
                                    "timestamp",
                                    "时间戳",
                                    LucideIcon::Clock,
                                    0xA855F7,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "timestamp" {
                                        t.open_tool(ActiveTool::Timestamp { initial: None }, w, cx);
                                    }
                                })),
                            )
                            .child(section("开发工具", 12.0))
                            .child(
                                nav_item(
                                    "nav-regex",
                                    "regex",
                                    "正则测试",
                                    LucideIcon::Regex,
                                    0x8B5CF6,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "regex" {
                                        t.open_tool(
                                            ActiveTool::Regex {
                                                pattern: None,
                                                text: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-diff",
                                    "diff",
                                    "文本 / JSON 对比",
                                    LucideIcon::FileDiff,
                                    0x0EA5E9,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "diff" {
                                        t.open_tool(
                                            ActiveTool::Diff {
                                                left: None,
                                                right: None,
                                                json_mode: false,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(section("加解密", 14.0))
                            .child(
                                nav_item(
                                    "nav-enc",
                                    "encode",
                                    "编解码",
                                    LucideIcon::KeyRound,
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "encode" {
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 0,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-hash",
                                    "hash",
                                    "哈希校验",
                                    LucideIcon::Hash,
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "hash" {
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 1,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-cipher",
                                    "cipher",
                                    "对称加密",
                                    LucideIcon::Lock,
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "cipher" {
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 2,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            )
                            .child(
                                nav_item(
                                    "nav-jwt",
                                    "jwt",
                                    "JWT 解析",
                                    LucideIcon::Terminal,
                                    0x10B981,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "jwt" {
                                        t.open_tool(
                                            ActiveTool::Crypto {
                                                initial_tab: 3,
                                                initial: None,
                                                initial_enc: None,
                                            },
                                            w,
                                            cx,
                                        );
                                    }
                                })),
                            ),
                    )
                    // Bottom pinned settings item
                    .child(
                        div()
                            .p(px(10.))
                            .border_t_1()
                            .border_color(p.border_subtle)
                            .child(
                                nav_item(
                                    "nav-set",
                                    "settings",
                                    "设置",
                                    LucideIcon::Settings,
                                    0x9CA3AF,
                                    None,
                                )
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    if active_key != "settings" {
                                        t.open_tool(ActiveTool::Settings, w, cx);
                                    }
                                })),
                            ),
                    ),
            )
            // Right content stage
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(p.stage)
                    .overflow_hidden()
                    .child(tool_view)
                    // Top-right window controls aligned inside the single 52px header
                    .child(
                        div()
                            .absolute()
                            .top(px(12.))
                            .right(px(12.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when(!is_settings, |el| {
                                el.child(
                                    div().w(px(1.)).h(px(16.)).mr(px(4.)).bg(p.border_subtle),
                                )
                                .child(
                                    with_tip(
                                        apple_icon_btn(
                                            "stage-detach",
                                            LucideIcon::ExternalLink,
                                            &p,
                                        ),
                                        if cfg!(target_os="macos"){"独立窗口打开  ⌘D"}else{"独立窗口打开  Ctrl+D"},
                                    )
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.detach_active_tool(w, cx);
                                    })),
                                )
                            })
                            .child(
                                with_tip(apple_icon_btn("stage-hide", LucideIcon::X, &p), "关闭并清空工具内容，按 Esc 可保留并返回")
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.hide_self(false, true, w, cx);
                                    })),
                            ),
                    ),
            )
    }
}
