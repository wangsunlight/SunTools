use crate::ui_tests::{app, render};

#[test]
fn reopening_does_not_reuse_the_previous_toast_id() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.show_toast(super::ToastKind::Info, "before", cx);
            let old = v.toast.active().unwrap().id;
            v.prepare_for_hide(w, cx);
            assert!(v.toast.active().is_none());
            v.prepare_for_show(false, w, cx);
            v.show_toast(super::ToastKind::Info, "after", cx);
            assert!(v.toast.active().unwrap().id > old);
        });
    });
}

#[test]
fn scan_completion_updates_the_current_query_without_changing_generated_values() {
    use super::{AppState, ItemKind, SearchItem};
    use suntools_plugin::{PluginManifest, ToolProvider};
    struct ScannedApp(PluginManifest);
    impl ToolProvider for ScannedApp {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn query(&self, query: &suntools_plugin::SearchQuery<'_>) -> Vec<SearchItem> {
            let input = query.text;
            if input != "NewlyIndexedApp" {
                return vec![];
            }
            vec![SearchItem {
                id: "app:NewlyIndexedApp".into(),
                plugin_id: self.0.id.clone(),
                feature_code: "apps.launch".into(),
                kind: ItemKind::App,
                title: input.into(),
                subtitle: None,
                icon: None,
                icon_path: None,
                score: 1000.,
                payload: serde_json::json!({"open": "test.exe"}),
            }]
        }
    }
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.on_query_change("NewlyIndexedApp".into(), w, cx)
        });
        assert!(view.read(cx).results.is_empty());
        let state = cx.global::<AppState>();
        state
            .engine
            .register_provider(ScannedApp(state.apps.manifest().clone()));
        let mut reg = state.windows.lock();
        reg.launcher = Some(w.window_handle());
        reg.launcher_view = Some(view.clone());
        drop(reg);
        cx.defer(crate::window_manager::apps_refreshed);
    });
    let uuid = cx.update(|w, cx| {
        let v = view.read(cx);
        assert_eq!(v.results[0].title, v.query);
        assert_eq!(v.results[0].kind, ItemKind::App);
        cx.defer(crate::window_manager::apps_refreshed);
        view.update(cx, |v, cx| {
            v.on_query_change("uuid".into(), w, cx);
            v.selected = 1;
            v.results[1].title.clone()
        })
    });
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.selected, 1);
        assert_eq!(v.results[1].title, uuid);
    });
}

#[test]
fn internal_and_unicode_urls_open_in_browser_before_qr_preview() {
    let app = app();
    app.update(|cx| {
        let state = cx.global::<super::AppState>();
        for url in [
            "http://wiki/docs",
            "https://例子.测试/项目",
            "https://example.com.",
        ] {
            let rows = state.engine.search_fast(url);
            assert_eq!(rows[0].feature_code, "url.open");
            assert_eq!(rows[0].open_target(), Some(url));
            assert_eq!(rows[0].display_subtitle(), Some(url));
            assert_eq!(rows[1].feature_code, "qr.generate");
        }
    });
}

#[test]
fn preview_results_are_readonly_and_keep_the_query_intact() {
    use crate::ui_tests::{check_readonly_at, check_readonly_result};
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(720.), px(408.)));
    for query in ["12345678+1", "uuid", "qr SunTools preview text"] {
        let item = cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.focus_search(w, cx);
                v.search_input.update(cx, |s, cx| s.set_value(query, w, cx));
                v.on_query_change(query.into(), w, cx);
            });
            w.render_frame(cx);
            view.read(cx).results[0].clone()
        });
        if let Some(text) = item.qr_text() {
            cx.run_until_parked();
            let bounds = cx.update(|w, cx| {
                w.render_frame(cx);
                w.find("qr-preview-text").bounds()
            });
            check_readonly_result(cx, bounds, text);
        } else {
            let result = item.title;
            let bounds = cx.update(|w, _| w.find("inline-output").bounds());
            if result.len() > 24 {
                check_readonly_result(cx, bounds, &result);
            } else {
                check_readonly_at(cx, bounds.center(), &result);
            }
        }
        cx.update(|_, cx| {
            assert_eq!(view.read(cx).query, query);
            assert_eq!(view.read(cx).search_input.read(cx).value().as_str(), query);
        });
    }
}

#[test]
fn closing_settings_preserves_other_tool_drafts_and_uses_configured_height() {
    use super::{ActiveTool, AppState};
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(940.), px(540.)));
    let before = cx.update(|w, cx| {
        let app = cx.global::<AppState>();
        let mut cfg = app.config();
        cfg.default_tool_height = 540.;
        app.engine.update_config(cfg).unwrap();
        view.update(cx, |v, cx| {
            v.open_tool(
                ActiveTool::Json {
                    initial: Some(r#"{"keep":true}"#.into()),
                },
                w,
                cx,
            );
            assert_eq!(v.last_window_size, Some((940., 540.)));
            let draft = v
                .tool_cache
                .json
                .as_ref()
                .unwrap()
                .read(cx)
                .current_text(cx);
            v.open_tool(ActiveTool::Settings, w, cx);
            draft
        })
    });
    let close = cx.update(|w, cx| {
        w.render_frame(cx);
        w.find("stage-hide").bounds().center()
    });
    cx.simulate_click(close, Default::default());
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            assert!(v.active_tool.is_none());
            v.open_tool(ActiveTool::Json { initial: None }, w, cx);
            assert!(before.contains("keep"));
            assert_eq!(
                v.tool_cache
                    .json
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .current_text(cx),
                before
            );
        })
    });
}

#[test]
fn an_open_launcher_tracks_changes_to_both_window_sizes() {
    use super::{ActiveTool, AppState};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let state = cx.global::<AppState>().clone();
        {
            let mut reg = state.windows.lock();
            reg.launcher = Some(w.window_handle());
            reg.launcher_view = Some(view.clone());
        }
        let mut cfg = state.config();
        cfg.default_window_width = 600.;
        state.save_config(cfg, cx).unwrap();
    });
    cx.update(|w, cx| {
        assert_eq!(view.read(cx).last_window_size.unwrap().0, 600.);
        view.update(cx, |v, cx| v.open_tool(ActiveTool::Settings, w, cx));
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.default_tool_height = 540.;
        state.save_config(cfg, cx).unwrap();
    });
    cx.update(|_, cx| assert_eq!(view.read(cx).last_window_size, Some((940., 540.))));
}

#[test]
fn restore_empty_home_uses_the_active_preset() {
    use super::AppState;
    use gpui_kit::test::TestWindowExt;
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.switch_home_preset(suntools_core::config::HomePreset::General);
        cfg.pinned_home_items.clear();
        state.save_config(cfg, cx).unwrap();
        assert!(cx.global::<super::AppState>().home_tiles().is_empty());
        w.render_frame(cx);
        w.click("restore-home", cx);
        let cfg = state.config();
        assert_eq!(cfg.pinned_home_items, cfg.home_preset.default_pins());
        assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6);
        assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
    });
}

#[test]
fn sixth_shortcut_opens_the_last_tile_of_each_preset() {
    use suntools_core::HomePreset;
    for preset in [HomePreset::Developer, HomePreset::General] {
        let mut app = app();
        app.update(|cx| {
            let state = cx.global::<super::AppState>();
            let mut cfg = state.config();
            cfg.switch_home_preset(preset);
            state.engine.update_config(cfg).unwrap();
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.update(|_, cx| assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6));
        cx.simulate_keystrokes("alt-6");
        cx.update(|_, cx| match preset {
            HomePreset::Developer => assert!(matches!(
                view.read(cx).active_tool,
                Some((
                    super::ActiveTool::Qr {
                        initial: None,
                        scan: false
                    },
                    _
                ))
            )),
            HomePreset::General => assert!(matches!(
                view.read(cx).active_tool,
                Some((super::ActiveTool::Settings, _))
            )),
        });
    }
}

#[test]
fn home_search_fills_the_header_up_to_settings_and_keeps_the_screenshot_tile() {
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(600.), px(super::home_height(6, false))));
    cx.update(|w, cx| {
        w.render_frame(cx);
        let query = w.find("launcher-query").bounds();
        let settings = w.find("quick-settings").bounds();
        assert_eq!(settings.left() - query.right(), px(10.));
        assert!(
            cx.global::<super::AppState>()
                .home_tiles()
                .iter()
                .any(|item| item.plugin_id == "builtin.screenshot")
        );
        w.click("quick-settings", cx);
        assert!(matches!(
            view.read(cx).active_tool,
            Some((super::ActiveTool::Settings, _))
        ));
    });
}

#[test]
fn removed_file_tool_has_no_entry_point() {
    use super::AppState;
    let app = app();
    app.update(|cx| {
        let state = cx.global::<AppState>();
        assert!(super::resolve_home_tile("tool:files", state).is_none());
        assert!(
            state
                .engine
                .feature_item_by_id("feat:builtin.files:files.search")
                .is_none()
        );
        for alias in ["files", "file", "文件搜索", "*.txt"] {
            assert!(crate::LaunchAction::tool(alias).is_none());
            let hits = state.engine.search_fast(alias);
            assert!(hits.iter().all(|hit| hit.plugin_id != "builtin.files"));
        }
    });
}

#[test]
fn removed_color_tool_has_no_entry_point() {
    use super::AppState;
    let app = app();
    app.update(|cx| {
        let state = cx.global::<AppState>();
        assert!(super::resolve_home_tile("tool:color", state).is_none());
        assert!(
            state
                .engine
                .feature_item_by_id("feat:builtin.color:color.convert")
                .is_none()
        );
        for alias in [
            "color",
            "颜色",
            "#2563EB",
            "rgb(37, 99, 235)",
            "hsl(217, 91%, 60%)",
            "tailwind",
        ] {
            assert!(crate::LaunchAction::tool(alias).is_none());
            let hits = state.engine.search_fast(alias);
            assert!(hits.iter().all(|hit| hit.plugin_id != "builtin.color"));
        }
    });
}

#[test]
fn link_details_collapse_when_the_clipboard_changes() {
    use crate::ui_tests::{TestAppOptions, app_with};
    use gpui_kit::test::TestWindowExt;
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    for path in ["first", "second"] {
        cx.update(|w, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(format!(
                "https://example.org/{path}"
            )));
            view.update(cx, |v, cx| v.refresh_clipboard(w, cx));
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            assert!(!view.read(cx).show_link_details);
            w.render_frame(cx);
            w.click("clip-details", cx);
            assert!(view.read(cx).show_link_details);
            assert!(view.read(cx).executed_actions.is_empty());
        });
    }
}

#[test]
fn qr_preview_shares_pixels_and_releases_them_on_hide() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.on_query_change("qr sample".into(), w, cx);
            v.execute_selected(w, cx);
            assert!(v.qr_cache.as_ref().unwrap().copy_on_ready);
        })
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            let pixels = &v
                .qr_cache
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .pixels;
            assert!(std::sync::Arc::ptr_eq(
                pixels,
                v.copied_qr.as_ref().unwrap()
            ));
            v.prepare_for_hide(w, cx);
            assert!(v.qr_cache.is_none());
        })
    });
}

#[test]
fn pending_qr_copy_does_not_follow_a_new_query_or_selection() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.on_query_change("qr old query".into(), w, cx);
            v.execute_selected(w, cx);
            v.on_query_change("https://example.com".into(), w, cx);
            v.selected = 1;
            v.execute_selected(w, cx);
            v.selected = 0;
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).copied_qr.is_none()));
}

#[test]
fn slow_mouse_moves_accumulate_after_keyboard_navigation() {
    use gpui_kit::{point, px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(720.), px(super::home_height(6, false))));
    cx.update(|w, cx| w.render_frame(cx));
    let pointer = |x| point(px(x), px(95.));
    cx.simulate_mouse_move(pointer(85.), None, Default::default());
    cx.simulate_keystrokes("right");
    cx.simulate_mouse_move(pointer(86.), None, Default::default());
    cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(1)));
    cx.simulate_mouse_move(pointer(87.), None, Default::default());
    cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0)));
}

#[test]
fn dangerous_commands_require_enter_release_and_another_press() {
    use gpui_kit::{KeyDownEvent, KeyUpEvent, Keystroke, PlatformInput};
    for query in ["restart", "shutdown", "trash"] {
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_input(query);
        let enter = |is_held| {
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: Keystroke::parse("enter").unwrap(),
                is_held,
                prefer_character_input: false,
            })
        };
        cx.update(|w, cx| {
            w.dispatch_event(enter(false), cx);
        });
        for _ in 0..3 {
            cx.update(|w, cx| {
                w.dispatch_event(enter(true), cx);
            });
        }
        cx.update(|w, cx| {
            assert!(view.read(cx).pending_confirm.is_some(), "{query}");
            assert!(view.read(cx).executed_actions.is_empty());
            w.dispatch_event(
                PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: Keystroke::parse("enter").unwrap(),
                }),
                cx,
            );
        });
        cx.update(|w, cx| {
            w.dispatch_event(enter(false), cx);
        });
        cx.update(|_, cx| assert_eq!(view.read(cx).executed_actions.len(), 1, "{query}"));
    }
}

#[test]
fn expired_and_cancelled_requests_cannot_execute_a_system_action() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("restart");
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let item = v.results[0].clone();
            for _ in 0..2 {
                v.execute_item(item.clone(), window, cx);
            }
            assert!(v.executed_actions.is_empty());
            v.pending_confirm.as_mut().unwrap().since -= super::CONFIRM_TIMEOUT;
            v.confirm_selected(window, cx);
            assert!(v.executed_actions.is_empty());
            v.execute_item(item, window, cx);
            v.handle_escape(window, cx);
            assert!(v.pending_confirm.is_none());
            v.confirm_selected(window, cx);
            assert!(v.executed_actions.is_empty());
        })
    });
}

#[test]
fn feature_aliases_pins_and_cli_route_to_the_same_page() {
    use super::{ActiveTool, AppState, EncodingKind, pin_key_for_item, resolve_home_tile};
    let app = app();
    app.update(|cx| {
        let st = cx.global::<AppState>();
        let search = |q| st.engine.search_fast(q).items.remove(0);
        for (q, tab, encoding, key) in [
            ("hash", 1, None, "hash"),
            ("sha256", 1, None, "hash"),
            ("cipher", 2, None, "cipher"),
            ("jwt", 3, None, "jwt"),
            ("unicode", 0, Some(EncodingKind::Unicode), "unicode"),
            ("html", 0, Some(EncodingKind::Html), "html"),
            ("hex", 0, Some(EncodingKind::Hex), "hex"),
        ] {
            let result = search(q);
            let tool = Some(ActiveTool::Crypto {
                initial_tab: tab,
                initial: None,
                initial_enc: encoding,
            });
            assert_eq!(ActiveTool::from_feature(&result), tool, "{q}");
            let pin = pin_key_for_item(&result).unwrap();
            assert_eq!(pin, format!("tool:{key}"));
            let item = resolve_home_tile(&pin, st).unwrap();
            assert_eq!(ActiveTool::from_feature(&item), tool);
            st.engine.record_use(&result.id);
            assert_eq!(ActiveTool::from_feature(&search(q)), tool);
            if let Some(cli) = crate::LaunchAction::tool(key) {
                let Some(crate::AppEvent::OpenTool(panel)) = cli.event() else {
                    panic!()
                };
                assert_eq!(Some(panel), tool);
            }
        }
        for key in ["qr", "二维码", "密码", "密码生成", "password"] {
            let result = search(key);
            assert!(result.opens_tool_view());
            assert!(pin_key_for_item(&result).is_some());
        }
        for key in ["扫码", "二维码解析", "二维码图片解析", "图片解析", "qrscan"]
        {
            assert_eq!(
                ActiveTool::from_feature(&search(key)),
                Some(ActiveTool::Qr {
                    initial: None,
                    scan: true
                }),
                "{key}"
            );
        }
        for key in ["ip", "归属地", "IP 地址查询", "ipv6"] {
            let item = search(key);
            assert_eq!(pin_key_for_item(&item).as_deref(), Some("tool:ip"), "{key}");
            assert_eq!(
                ActiveTool::from_feature(&item),
                Some(ActiveTool::Ip { initial: None })
            );
        }
        for query in ["ip 8.8.8.8", "8.8.8.8"] {
            let item = search(query);
            assert_eq!(
                ActiveTool::from_feature(&item),
                Some(ActiveTool::Ip {
                    initial: Some("8.8.8.8".into())
                })
            );
            let pin = pin_key_for_item(&item).unwrap();
            let tile = resolve_home_tile(&pin, st).unwrap();
            assert_eq!(
                ActiveTool::from_feature(&tile),
                Some(ActiveTool::Ip { initial: None })
            );
        }
        let password = search("密码生成");
        assert_eq!(
            ActiveTool::from_feature(&password),
            Some(ActiveTool::Password)
        );
        assert_eq!(
            pin_key_for_item(&password).as_deref(),
            Some("tool:password")
        );
        assert_eq!(search("pwd 20").title.len(), 20);
        for _ in 0..20 {
            st.engine.record_use("qr:url:https://example.org/first");
        }
        assert_eq!(search("https://example.net/new").feature_code, "url.open");
        assert_eq!(search("HTTPS://example.com").feature_code, "url.open");
        let mut cfg = st.config();
        cfg.pinned_home_items.clear();
        st.engine.update_config(cfg).unwrap();
        assert!(st.home_tiles().is_empty());
    });
}

#[test]
fn full_home_rejects_new_pin_without_evicting_existing_items() {
    use super::{ActionKind, AppState};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let st = cx.global::<AppState>().clone();
        let mut cfg = st.config();
        cfg.pinned_home_items = (0..12).map(|n| format!("app:{n}")).collect();
        st.engine.update_config(cfg.clone()).unwrap();
        let item = st
            .engine
            .feature_item_by_id("feat:builtin.json:json.format")
            .unwrap();
        view.update(cx, |v, cx| {
            v.run_action_option(&item, ActionKind::TogglePin("tool:json".into()), w, cx)
        });
        assert_eq!(st.config().pinned_home_items, cfg.pinned_home_items);
    });
}

#[test]
fn tab_navigation_does_not_submit_an_ip_address() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("ip 8.8.8.8");
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.results[v.selected].plugin_id, "builtin.ip");
        assert!(!v.tab_opens_selected_tool());
    });
    cx.simulate_keystrokes("tab");
    cx.update(|_, cx| assert!(view.read(cx).active_tool.is_none()));
}

#[test]
fn ip_search_opens_a_result_and_sidebar_restores_it() {
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("ip 192.168.1.9");
    cx.simulate_keystrokes("enter");
    cx.simulate_resize(size(px(940.), px(540.)));
    cx.run_until_parked();
    let original = cx.update(|w, cx| {
        w.render_frame(cx);
        let result = w.find(("ip-row", 1usize)).bounds();
        assert!(result.size.width > px(100.));
        let page = view.read(cx).tool_cache.ip.clone().unwrap();
        w.click("nav-json", cx);
        page
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.click("nav-ip", cx);
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        let (tool, active) = view.read(cx).active_tool.as_ref().unwrap();
        assert_eq!(tool, &super::ActiveTool::Ip { initial: None });
        assert_eq!(active.entity_id(), original.entity_id());
        assert!(w.find(("ip-row", 1usize)).bounds().size.width > px(100.));
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        assert!(view.read(cx).active_tool.is_none());
        assert_eq!(view.read(cx).query, "ip 192.168.1.9");
    });
}

#[test]
fn curl_search_prefills_without_sending_and_embedded_does_not_cache() {
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|_, cx| {
        let st = cx.global::<super::AppState>();
        for key in ["curl", "http", "请求"] {
            let item = st.engine.search_fast(key).items.remove(0);
            assert_eq!(
                super::pin_key_for_item(&item).as_deref(),
                Some("tool:curl"),
                "{key}"
            );
            assert_eq!(
                super::ActiveTool::from_feature(&item),
                Some(super::ActiveTool::Curl { initial: None }),
                "{key}"
            );
        }
    });
    cx.simulate_input("curl -X POST https://api.example.com/v1/ping -H 'X-Key: 1'");
    cx.simulate_keystrokes("enter");
    cx.simulate_resize(size(px(940.), px(540.)));
    let original_id = cx.update(|w, cx| {
        w.render_frame(cx);
        let (tool, active) = view.read(cx).active_tool.as_ref().unwrap();
        assert!(matches!(tool, super::ActiveTool::Curl { initial: Some(_) }));
        let id = active.entity_id();
        w.click("nav-json", cx);
        id
    });
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.click("nav-curl", cx);
    });
    let reopened_id = cx.update(|w, cx| {
        w.render_frame(cx);
        let (tool, active) = view.read(cx).active_tool.as_ref().unwrap();
        assert_eq!(tool, &super::ActiveTool::Curl { initial: None });
        assert_ne!(active.entity_id(), original_id);
        let page = active
            .clone()
            .downcast::<crate::views::curl::CurlView>()
            .unwrap();
        assert!(!page.read(cx).is_composing(cx));
        active.entity_id()
    });
    cx.update(|w, cx| {
        view.update(cx, |v, cx| v.prepare_for_hide(w, cx));
        assert!(view.read(cx).active_tool.is_none());
        view.update(cx, |v, cx| {
            v.open_tool(super::ActiveTool::Curl { initial: None }, w, cx);
        });
        let (_, active) = view.read(cx).active_tool.as_ref().unwrap();
        assert_ne!(active.entity_id(), reopened_id);
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        assert!(view.read(cx).active_tool.is_none());
    });
}

#[test]
fn keyboard_opens_tool_and_escape_restores_query() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("json");
    cx.update(|_, cx| assert_eq!(view.read(cx).query, "json"));
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx).active_tool,
            Some((crate::state::ActiveTool::Json { .. }, _))
        ))
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        assert!(view.read(cx).active_tool.is_none());
        assert_eq!(view.read(cx).query, "json");
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| assert!(view.read(cx).query.is_empty()));
}

#[test]
fn right_click_retargets_the_open_menu_and_dismisses_on_blank_space() {
    use super::{ActionKind, ItemKind, SearchItem};
    use gpui_kit::{MouseButton, point, px, size, test::TestWindowExt};
    const TERMINAL: &str = r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App";
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(720.), px(408.)));
    let (first, second) = cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.on_query_change("终端".into(), w, cx);
            v.results.items = ["终端", "备用终端"]
                .into_iter()
                .map(|title| SearchItem {
                    id: format!("app:{title}"),
                    plugin_id: "builtin.apps".into(),
                    feature_code: "apps.launch".into(),
                    kind: ItemKind::App,
                    title: title.into(),
                    subtitle: Some("Microsoft Store / 系统应用".into()),
                    icon: None,
                    icon_path: None,
                    score: 0.,
                    payload: serde_json::json!({"open": TERMINAL, "is_virtual": true}),
                })
                .collect();
        });
        w.render_frame(cx);
        let first = w.find(("result-row", 0usize)).bounds();
        let second = w.find(("result-row", 1usize)).bounds();
        (
            first.center(),
            point(second.left() + px(18.), second.center().y),
        )
    });
    for (position, title) in [(first, "终端"), (second, "备用终端"), (first, "终端")] {
        cx.simulate_mouse_down(position, MouseButton::Right, Default::default());
        cx.simulate_mouse_up(position, MouseButton::Right, Default::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            let menu = view.read(cx).action_menu.as_ref().unwrap();
            assert_eq!(menu.item.title, title);
            assert_eq!(menu.anchor, Some(position));
            assert_eq!(menu.item.open_target(), Some(TERMINAL));
            assert_eq!(
                menu.item.display_subtitle(),
                Some("Microsoft Store / 系统应用")
            );
            let has_admin = menu
                .options
                .iter()
                .any(|o| matches!(o.kind, ActionKind::RunAsAdmin));
            assert_eq!(has_admin, cfg!(target_os = "windows"));
            assert!(
                !menu.options.iter().any(|o| {
                    matches!(o.kind, ActionKind::RevealInFolder | ActionKind::CopyPath)
                })
            );
        });
    }
    let blank = point(px(24.), px(360.));
    cx.simulate_mouse_down(blank, MouseButton::Right, Default::default());
    cx.simulate_mouse_up(blank, MouseButton::Right, Default::default());
    cx.update(|_, cx| assert!(view.read(cx).action_menu.is_none()));
}

#[test]
fn home_menu_handles_repeat_and_click_away_without_launching_a_tile() {
    use gpui_kit::{MouseButton, point, px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(720.), px(super::home_height(6, false))));
    let (qr, json) = cx.update(|w, cx| {
        w.render_frame(cx);
        (
            w.find(("home-tile", 5usize)).bounds().center(),
            w.find(("home-tile", 0usize)).bounds().center(),
        )
    });
    let fractional = point(px(f32::from(json.x).floor() + 0.75), json.y);
    for (position, button, expected) in [
        (qr, MouseButton::Right, Some("builtin.qr")),
        (json, MouseButton::Right, Some("builtin.json")),
        (json, MouseButton::Right, None),
        (fractional, MouseButton::Right, Some("builtin.json")),
        (fractional, MouseButton::Right, None),
        (qr, MouseButton::Right, Some("builtin.qr")),
        (json, MouseButton::Left, None),
    ] {
        cx.simulate_mouse_down(position, button, Default::default());
        cx.simulate_mouse_up(position, button, Default::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            if v.action_menu.is_some() {
                let panel = w.find("action-menu-panel").bounds();
                assert!(panel.contains(&position), "{panel:?} missed {position:?}");
            }
            assert_eq!(
                v.action_menu.as_ref().map(|m| m.item.plugin_id.as_str()),
                expected
            );
            assert!(v.active_tool.is_none());
        });
    }
}

#[test]
fn qr_scan_search_and_password_sidebar_open_the_requested_views() {
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(940.), px(590.)));
    cx.simulate_input("二维码图片解析");
    cx.simulate_keystrokes("enter");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("qr-open-image").visible());
        w.click("nav-password", cx);
        w.render_frame(cx);
        assert!(w.find("pw-copy").visible());
        let first = view.read(cx).active_tool.as_ref().unwrap().1.entity_id();
        w.click("nav-qr", cx);
        w.render_frame(cx);
        assert!(w.find("qr-save-png").visible());
        w.click("nav-password", cx);
        w.render_frame(cx);
        assert_ne!(
            view.read(cx).active_tool.as_ref().unwrap().1.entity_id(),
            first
        );
    });
}

#[test]
fn qr_entry_opens_an_editor_while_prefixed_text_keeps_the_inline_result() {
    use super::{ActionKind, ActiveTool, ItemKind};
    use gpui_kit::test::TestWindowExt;
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("二维码");
    cx.simulate_keystrokes("enter");
    let id = cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(matches!(v.active_tool, Some((ActiveTool::Qr { .. }, _))));
        v.tool_cache.qr.as_ref().unwrap().entity_id()
    });
    cx.simulate_input("draft");
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(ActiveTool::Json { initial: None }, w, cx)
        });
        w.render_frame(cx);
        w.click("nav-qr", cx);
        let (tool, entity) = view.read(cx).active_tool.as_ref().unwrap();
        assert!(matches!(tool, ActiveTool::Qr { .. }));
        assert_eq!(entity.entity_id(), id);
        view.update(cx, |v, cx| {
            v.close_tool(w, cx);
            v.on_query_change("qr https://example.org".into(), w, cx);
            let result = v.results[0].clone();
            assert_eq!(result.kind, ItemKind::Inline);
            assert_eq!(result.payload["qr_text"], "https://example.org");
            v.open_action_menu(result, None, cx);
            let menu = v.action_menu.as_ref().unwrap();
            assert!(menu.options.iter().any(|o| {
                matches!(&o.kind,
                    ActionKind::OpenDetached(ActiveTool::Qr { initial: Some(text), scan: false })
                    if text == "https://example.org"
                )
            }));
        });
    });
}

#[test]
fn tab_stays_in_action_menu_and_escape_cancels_it() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_input("json");
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    });
    cx.simulate_keystrokes("tab");

    cx.update(|_, cx| {
        let t = view.read(cx);
        assert!(t.active_tool.is_none());
        assert_eq!(t.action_menu.as_ref().unwrap().selected, 1);
    });
    cx.simulate_keystrokes("shift-tab escape");
    cx.update(|_, cx| {
        let t = view.read(cx);
        assert!(t.action_menu.is_none());
        assert_eq!(t.query, "json");
    });
}

#[test]
fn leaving_search_after_using_a_tool_reads_the_current_clipboard() {
    use crate::ui_tests::{TestAppOptions, app_with};
    use gpui_kit::ClipboardItem;
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("https://example.org".into()));
        view.update(cx, |v, cx| {
            v.prepare_for_show(false, w, cx);
            v.focus_search(w, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).clipboard_suggestion.is_some()));
    cx.simulate_input("json");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        assert!(view.read(cx).active_tool.is_some());
        assert!(view.read(cx).clipboard_suggestion.is_none());
        cx.write_to_clipboard(ClipboardItem::new_string("http://wiki/docs".into()));
    });
    cx.simulate_keystrokes("escape escape");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(v.query.is_empty() && v.active_tool.is_none());
        let clip = v.clipboard_suggestion.as_ref().unwrap();
        assert_eq!(
            clip.primary,
            super::ClipAction::OpenUrl("http://wiki/docs".into())
        );
    });
    // A refresh queued before dismissal must not bring that same link back.
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.refresh_clipboard(w, cx);
            v.dismiss_clipboard(w, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| assert!(view.read(cx).clipboard_suggestion.is_none()));
}

#[test]
fn launcher_reads_a_new_snapshot_on_show_and_drops_it_on_hide() {
    use super::AppState;
    use gpui_kit::ClipboardItem;
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("https://example.org".into()));
        view.update(cx, |v, cx| v.refresh_clipboard(w, cx));
        assert!(view.read(cx).clipboard_task.is_none());
        cx.global::<AppState>().windows.lock().launcher_visible = true;
        view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(matches!(
            view.read(cx)
                .clipboard_suggestion
                .as_ref()
                .map(|s| &s.primary),
            Some(super::ClipAction::OpenUrl(_))
        ));
        cx.write_to_clipboard(ClipboardItem::new_string("ordinary text".into()));
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(view.read(cx).clipboard_suggestion.is_some());
        view.update(cx, |v, cx| {
            v.dismiss_clipboard(w, cx);
            assert!(v.dismissed_clipboard.is_some());
            v.prepare_for_hide(w, cx);
            assert!(v.dismissed_clipboard.is_none());
            assert!(v.clipboard_suggestion.is_none());
            v.prepare_for_show(false, w, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(view.read(cx).clipboard_suggestion.is_none());
        cx.write_to_clipboard(ClipboardItem::new_string("1700000000".into()));
        view.update(cx, |v, cx| {
            v.prepare_for_show(false, w, cx);
            v.prepare_for_hide(w, cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(view.read(cx).clipboard_suggestion.is_none());
        assert!(view.read(cx).clipboard_task.is_none());
    });
}

#[test]
fn clipboard_banner_never_hijacks_enter_and_tab_navigates_focus() {
    use crate::ui_tests::{TestAppOptions, app_with};
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
            "https://example.com".into(),
        ));
        view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(v.clipboard_suggestion.is_some());
        assert_eq!(v.home_focus, super::HomeFocus::Tile(0));
    });
    // Empty-query Tab navigates focus across home items instead of executing.
    cx.simulate_keystrokes("tab");
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(v.active_tool.is_none());
        assert_eq!(v.home_focus, super::HomeFocus::Tile(1));
    });
    cx.simulate_keystrokes("shift-tab");
    cx.update(|_, cx| {
        assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
    });
    // Pressing Up from top row reaches the clipboard banner.
    cx.simulate_keystrokes("up");
    cx.update(|_, cx| {
        assert_eq!(view.read(cx).home_focus, super::HomeFocus::Clipboard);
    });
    cx.simulate_keystrokes("down");
    cx.update(|_, cx| {
        assert_eq!(view.read(cx).home_focus, super::HomeFocus::Tile(0));
    });
}

#[test]
fn home_up_from_clipboard_wraps_to_last_row_start_for_four_tiles() {
    use super::AppState;
    use crate::ui_tests::{TestAppOptions, app_with};
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let st = cx.global::<AppState>().clone();
        let mut cfg = st.config();
        cfg.pinned_home_items = vec![
            "tool:json".into(),
            "tool:screenshot".into(),
            "tool:ip".into(),
            "tool:timestamp".into(),
        ];
        st.engine.update_config(cfg).unwrap();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("1700000000".into()));
        view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.move_selection("up", cx);
            assert_eq!(v.home_focus, super::HomeFocus::Clipboard);
            v.move_selection("up", cx);
            assert_eq!(v.home_focus, super::HomeFocus::Tile(3));
        });
    });
}

#[test]
fn home_shortcuts_skip_missing_apps_without_shifting_tool_actions() {
    app().update(|cx| {
        let state = cx.global::<super::AppState>();
        let mut cfg = state.config();
        cfg.pinned_home_items = vec![
            "app:offline".into(),
            "tool:json".into(),
            "tool:settings".into(),
        ];
        state.engine.update_config(cfg).unwrap();
        assert_eq!(state.home_tile_count(), 2);
        for (i, tile) in state.home_tiles().iter().enumerate() {
            assert_eq!(state.home_tile_at(i).unwrap().id, tile.id);
        }
        assert!(state.home_tile_at(2).is_none());
    });
}

#[test]
fn single_row_keeps_card_insets_and_all_app_actions_in_bounds() {
    use super::{AppState, ItemKind, home_height};
    use gpui_kit::{point, px, size, test::TestWindowExt};
    let mut app = app();
    app.update(|cx| {
        let state = cx.global::<AppState>();
        let mut cfg = state.config();
        cfg.pinned_home_items = vec!["tool:json".into()];
        state.engine.update_config(cfg).unwrap();
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    let height = home_height(1, false);
    cx.simulate_resize(size(px(720.), px(height)));
    cx.update(|w, cx| {
        w.render_frame(cx);
        let bounds = w.find(("home-tile", 0usize)).bounds();
        assert_eq!(px(height) - bounds.bottom(), bounds.left());
        assert_eq!(bounds.top() - px(super::HEADER_HEIGHT), bounds.left());
        let mut app_item = cx.global::<super::AppState>().home_tiles().remove(0);
        app_item.plugin_id = "builtin.apps".into();
        app_item.kind = ItemKind::App;
        app_item.id = "app:test".into();
        app_item.payload = serde_json::json!({ "open": "test.exe" });
        for anchor in [None, Some(point(px(713.), px(height - 4.)))] {
            view.update(cx, |v, cx| v.open_action_menu(app_item.clone(), anchor, cx));
            w.render_frame(cx);
            let count = view.read(cx).action_menu.as_ref().unwrap().options.len();
            assert!(count >= 4);
            let first = w.find(("act-opt", 0usize)).bounds();
            let last = w.find(("act-opt", count - 1)).bounds();
            assert!(first.top() >= px(0.) && last.bottom() <= px(height));
            assert!(last.right() <= px(720.) && last.size.height >= px(24.));
        }
    });
}

#[test]
fn clipboard_banner_preserves_the_bottom_inset_after_show_and_dismiss() {
    use crate::ui_tests::{TestAppOptions, app_with};
    use gpui_kit::{ClipboardItem, px, size, test::TestWindowExt};
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("https://example.com".into()));
        view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
    });
    cx.run_until_parked();
    for with_banner in [true, false] {
        let height = super::home_height(6, with_banner);
        cx.simulate_resize(size(px(720.), px(height)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).last_window_size, Some((720., height)));
            assert_eq!(view.read(cx).clipboard_suggestion.is_some(), with_banner);
            let bottom_row = w.find(("home-tile", 3usize)).bounds();
            assert_eq!(px(height) - bottom_row.bottom(), bottom_row.left());
            if with_banner {
                view.update(cx, |v, cx| v.dismiss_clipboard(w, cx));
            }
        });
    }
}

#[test]
fn home_tiles_share_column_edges_and_stay_put_when_focus_moves() {
    use super::{AppState, HomeFocus, home_height};
    use gpui_kit::{px, size, test::TestWindowExt};
    for (width, count) in [600., 720., 960.]
        .into_iter()
        .flat_map(|width| [(width, 5), (width, 6)])
    {
        let mut app = app();
        app.update(|cx| {
            let st = cx.global::<AppState>();
            let mut cfg = st.config();
            cfg.default_window_width = width;
            cfg.pinned_home_items.truncate(count);
            st.engine.update_config(cfg).unwrap();
            st.engine.record_use("feat:builtin.crypto:crypto.hash");
        });
        let (view, cx) = render(&mut app, super::LauncherView::new);
        let height = home_height(count, false);
        cx.simulate_resize(size(px(width), px(height)));
        let before = cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).last_window_size, Some((width, height)));
            let tiles = (0..count)
                .map(|i| w.find(("home-tile", i)).bounds())
                .collect::<Vec<_>>();
            for i in 0..count - 3 {
                assert_eq!(tiles[i].left(), tiles[i + 3].left());
                assert_eq!(tiles[i].right(), tiles[i + 3].right());
                assert_eq!(tiles[i].top(), tiles[0].top());
                assert_eq!(tiles[i + 3].top(), tiles[3].top());
            }
            assert_eq!(tiles[2].top(), tiles[0].top());
            assert!(tiles[3].top() > tiles[0].bottom());
            let inset = tiles[0].left();
            assert_eq!(px(width) - tiles[2].right(), inset);
            assert_eq!(tiles[0].top() - px(super::HEADER_HEIGHT), inset);
            assert_eq!(px(height) - tiles[3].bottom(), inset);
            for tile in &tiles {
                assert!((tile.size.width - tiles[0].size.width).abs() <= px(1.));
                assert_eq!(tile.size.height, tiles[0].size.height);
            }
            tiles
        });
        cx.simulate_keystrokes("right right down");
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert_eq!(view.read(cx).home_focus, HomeFocus::Tile(count - 1));
            for (i, bounds) in before.into_iter().enumerate() {
                assert_eq!(w.find(("home-tile", i)).bounds(), bounds);
            }
        });
    }
}

#[test]
fn whitespace_query_only_navigates_pins_even_after_search_history_changes() {
    use super::{AppState, HomeFocus::Tile};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|_, cx| {
        let st = cx.global::<AppState>();
        st.engine.record_use("feat:builtin.crypto:crypto.hash");
        assert_eq!(cx.global::<super::AppState>().home_tiles().len(), 6);
    });
    cx.simulate_input("   ");
    for (keys, expected) in [
        ("right", Tile(1)),
        ("down", Tile(4)),
        ("down", Tile(1)),
        ("left", Tile(0)),
        ("shift-tab", Tile(5)),
        ("tab", Tile(0)),
        ("left", Tile(5)),
    ] {
        cx.simulate_keystrokes(keys);
        cx.update(|_, cx| assert_eq!(view.read(cx).home_focus, expected, "{keys}"));
    }
}

#[test]
fn window_blur_hides_the_embedded_editor_but_keeps_its_draft() {
    use super::{ActiveTool, AppState};
    use crate::ui_tests::{TestAppOptions, app_with};
    use gpui_kit::test::TestWindowExt;
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    let editor = ActiveTool::Crypto {
        initial_tab: 0,
        initial: None,
        initial_enc: None,
    };
    cx.update(|w, cx| {
        w.activate_window();
        view.update(cx, |v, cx| v.open_tool(editor.clone(), w, cx));
        w.render_frame(cx);
    });
    cx.run_until_parked();
    cx.simulate_input("encoding draft");
    let output = cx.update(|w, cx| {
        w.render_frame(cx);
        w.find("crypto-output").bounds().center()
    });
    cx.simulate_click(output, Default::default());
    cx.update(|_, cx| assert!(view.read(cx).active_tool.is_some()));
    cx.deactivate_window();
    cx.update(|w, cx| {
        let state = cx.global::<AppState>();
        assert!(!state.windows.lock().launcher_visible);
        assert!(view.read(cx).active_tool.is_none());
        state.windows.lock().launcher_visible = true;
        w.activate_window();
        view.update(cx, |v, cx| {
            v.prepare_for_show(false, w, cx);
            v.open_tool(editor, w, cx);
        });
        w.render_frame(cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a cmd-c"
    } else {
        "ctrl-a ctrl-c"
    });
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some("encoding draft")
        );
    });
}

#[test]
fn window_blur_respects_the_setting_and_temporary_focus_changes() {
    use super::{ActiveTool, AppState};
    use crate::ui_tests::{TestAppOptions, app_with};
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| v.open_tool(ActiveTool::Settings, w, cx));
    });
    for (enabled, detaching, keep_open) in [
        (false, false, true),
        (true, true, true),
        (true, false, false),
    ] {
        cx.update(|w, cx| {
            let state = cx.global::<AppState>();
            let mut cfg = state.config();
            cfg.hide_on_blur = enabled;
            state.engine.update_config(cfg).unwrap();
            view.update(cx, |v, _| v.detaching = detaching);
            w.activate_window();
        });
        cx.run_until_parked();
        cx.deactivate_window();
        cx.update(|_, cx| {
            assert_eq!(
                cx.global::<AppState>().windows.lock().launcher_visible,
                keep_open
            );
            assert_eq!(view.read(cx).active_settings_view.is_some(), keep_open);
        });
    }
}

#[test]
fn window_blur_during_activation_only_hides_if_focus_stays_outside() {
    use super::{ActiveTool, AppState, BLUR_GRACE};
    use crate::ui_tests::{TestAppOptions, app_with};
    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(ActiveTool::Json { initial: None }, w, cx)
        });
    });
    for refocus in [true, false] {
        cx.update(|w, _| w.activate_window());
        cx.run_until_parked();
        cx.update(|_, cx| {
            let state = cx.global::<AppState>();
            state.windows.lock().last_shown_at = Some(std::time::Instant::now());
        });
        cx.deactivate_window();
        cx.update(|w, cx| {
            assert!(view.read(cx).active_tool.is_some());
            if refocus {
                w.activate_window();
            }
        });
        cx.run_until_parked();
        cx.executor().advance_clock(BLUR_GRACE);
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(view.read(cx).active_tool.is_some(), refocus));
    }
}

#[test]
fn prepare_for_show_preserves_tool_and_ctrl_comma_is_noop_on_settings() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    let orig_id = cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(super::ActiveTool::Settings, w, cx);
            v.active_settings_view.as_ref().unwrap().entity_id()
        })
    });
    cx.update(|w, cx| {
        view.update(cx, |v, cx| v.prepare_for_show(true, w, cx));
        let v = view.read(cx);
        assert!(matches!(
            v.active_tool,
            Some((super::ActiveTool::Settings, _))
        ));
        assert_eq!(
            v.active_settings_view.as_ref().unwrap().entity_id(),
            orig_id
        );
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    });
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(
            v.active_settings_view.as_ref().unwrap().entity_id(),
            orig_id
        );
    });
    cx.update(|w, cx| {
        view.update(cx, |v, cx| v.prepare_for_show(false, w, cx));
        assert!(view.read(cx).active_tool.is_none());
    });
}

#[test]
fn editor_shortcuts_ctrl_d_and_ctrl_shift_k_are_not_hijacked_in_tool() {
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(super::ActiveTool::Json { initial: None }, w, cx);
        });
    });
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-d cmd-shift-k"
    } else {
        "ctrl-d ctrl-shift-k"
    });
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(matches!(
            v.active_tool,
            Some((super::ActiveTool::Json { .. }, _))
        ));
        assert!(!v.detaching);
    });
}

#[test]
fn crypto_sidebar_preserves_separate_inputs_and_undo_histories() {
    use gpui_kit::{px, size, test::TestWindowExt};
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(940.), px(590.)));
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(
                super::ActiveTool::Crypto {
                    initial_tab: 3,
                    initial: None,
                    initial_enc: None,
                },
                w,
                cx,
            );
        });
        w.render_frame(cx);
    });
    cx.simulate_input("jwt-only-draft");
    let (undo, copy_all) = if cfg!(target_os = "macos") {
        ("cmd-z", "cmd-a cmd-c")
    } else {
        ("ctrl-z", "ctrl-a ctrl-c")
    };
    let drafts = [
        ("nav-cipher", "cipher"),
        ("nav-hash", "hash"),
        ("nav-enc", "encoding"),
    ];
    for (nav, text) in drafts {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click(nav, cx);
            w.render_frame(cx);
        });
        cx.simulate_keystrokes(undo);
        cx.simulate_input(text);
    }
    for (nav, expected) in [("nav-jwt", "jwt-only-draft")].into_iter().chain(drafts) {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click(nav, cx);
            w.render_frame(cx);
        });
        cx.simulate_keystrokes(copy_all);
        cx.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
                Some(expected),
                "{nav}"
            );
        });
    }
}

#[test]
fn crypto_home_tile_restores_last_crypto_tab() {
    use super::AppState;
    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.open_tool(
                super::ActiveTool::Crypto {
                    initial_tab: 2,
                    initial: None,
                    initial_enc: None,
                },
                w,
                cx,
            );
            v.close_tool(w, cx);
            let st = cx.global::<AppState>().clone();
            let tile = super::resolve_home_tile("tool:crypto", &st).unwrap();
            v.execute_item(tile, w, cx);
            assert!(matches!(
                v.active_tool,
                Some((super::ActiveTool::Crypto { initial_tab: 2, .. }, _))
            ));
        });
    });
}

#[test]
fn onboarding_ignores_escape_instead_of_hiding() {
    use crate::ui_tests::{TestAppOptions, app_with};
    let mut app = app_with(TestAppOptions {
        onboarding_done: false,
        ..Default::default()
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|_, cx| assert!(view.read(cx).onboarding.is_some()));
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| assert!(view.read(cx).onboarding.is_some()));
}

#[test]
fn external_marketplace_plugin_executes_pins_and_uninstalls_cleanly() {
    use super::{ActiveTool, AppState};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use suntools_plugin::{
        ExecuteResult, FeatureDef, FeatureMode, PluginManifest, PluginOrigin, ToolProvider,
    };

    struct MarketplacePlugin {
        manifest: PluginManifest,
        unloads: Arc<AtomicUsize>,
    }
    impl ToolProvider for MarketplacePlugin {
        fn manifest(&self) -> &PluginManifest {
            &self.manifest
        }
        fn execute(
            &self,
            feature_code: &str,
            _payload: &serde_json::Value,
        ) -> Result<ExecuteResult, String> {
            Ok(ExecuteResult::ShowDetail {
                title: "快速笔记".into(),
                content: format!("feature={feature_code}"),
                copy_text: Some("note-body".into()),
            })
        }
        fn on_unload(&self) {
            self.unloads.fetch_add(1, Ordering::SeqCst);
        }
    }

    let mut app = app();
    let unloads = Arc::new(AtomicUsize::new(0));
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let mut manifest = PluginManifest::builtin(
            "community.notes",
            "sparkles",
            vec![FeatureDef {
                code: "quick".into(),
                title: "快速笔记".into(),
                explain: "来自插件市场的示例插件".into(),
                cmds: vec!["qnote".into()],
                mode: FeatureMode::Detail,
                pinnable: true,
                icon: None,
            }],
        );
        manifest.origin = PluginOrigin::Marketplace {
            registry: Some("https://plugins.suntools.dev".into()),
            package_sha256: None,
        };
        let state = cx.global::<AppState>().clone();
        state.engine.register_provider(MarketplacePlugin {
            manifest,
            unloads: Arc::clone(&unloads),
        });

        let pin = "plugin:community.notes:quick";
        assert!(super::pinnable_tool_items(cx).iter().any(|(k, _)| k == pin));
        let mut cfg = state.config();
        assert!(cfg.pin_home_item(pin).unwrap());
        state.save_config(cfg, cx).unwrap();

        view.update(cx, |v, cx| {
            v.on_query_change("qnote".into(), w, cx);
            assert_eq!(v.results.len(), 1);
            assert_eq!(super::pin_key_for_item(&v.results[0]).as_deref(), Some(pin));
            v.execute_index(0, w, cx);
        });
    });

    for _ in 0..100 {
        cx.run_until_parked();
        let opened = cx.update(|_, cx| {
            matches!(
                view.read(cx).active_tool,
                Some((ActiveTool::PluginDetail { .. }, _))
            )
        });
        if opened {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    cx.update(|_, cx| {
        assert!(matches!(
            &view.read(cx).active_tool,
            Some((ActiveTool::PluginDetail { title, content, .. }, _))
                if title == "快速笔记" && content == "feature=quick"
        ));
        let engine = cx.global::<AppState>().engine.clone();
        assert!(engine.uninstall_plugin("community.notes", true).unwrap());
        assert_eq!(unloads.load(Ordering::SeqCst), 1);
        assert!(engine.search_fast("qnote").is_empty());
        assert!(
            !engine
                .config()
                .pinned_home_items
                .iter()
                .any(|p| p == "plugin:community.notes:quick")
        );
    });
}

#[test]
fn header_shows_update_icon_before_settings_when_new_version_available() {
    use crate::updater::{RELEASES_PAGE_URL, ReleaseInfo, UpdateStatus};
    use gpui_kit::{px, size, test::TestWindowExt};

    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(640.), px(super::home_height(6, false))));
    cx.update(|w, cx| {
        let state = cx.global::<super::AppState>().clone();
        w.render_frame(cx);
        assert!(w.try_find("quick-update").is_none());

        let info = ReleaseInfo {
            version: "9.9.9".into(),
            tag: "v9.9.9".into(),
            notes: "- 测试新版本".into(),
            html_url: RELEASES_PAGE_URL.into(),
            published_date: Some("2026-12-21".into()),
            asset: None,
            checksums_url: None,
        };
        state
            .updater
            .set_status_for_test(UpdateStatus::Available(info));
        cx.refresh_windows();
        w.render_frame(cx);

        let update = w.find("quick-update").bounds();
        let settings = w.find("quick-settings").bounds();
        assert!(update.right() < settings.left());

        let mut cfg = state.config();
        cfg.skipped_version = Some("9.9.9".into());
        state.engine.update_config(cfg).unwrap();
        cx.refresh_windows();
        w.render_frame(cx);
        assert!(w.try_find("quick-update").is_none());

        let mut cfg = state.config();
        cfg.skipped_version = None;
        state.engine.update_config(cfg).unwrap();
        cx.refresh_windows();
        w.render_frame(cx);
        w.click("quick-update", cx);
        w.render_frame(cx);
        assert!(matches!(
            view.read(cx).active_tool,
            Some((super::ActiveTool::Settings, _))
        ));
    });
}

#[test]
fn external_plugin_cannot_forge_system_action_open_or_show_list_privileges() {
    use super::{ActionKind, AppState, ItemKind, SearchItem};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use suntools_platform::SystemAction;
    use suntools_plugin::{ExecuteResult, FeatureDef, FeatureMode, PluginManifest, ToolProvider};

    struct UntrustedPlugin {
        manifest: PluginManifest,
        exec_calls: Arc<AtomicUsize>,
    }
    impl ToolProvider for UntrustedPlugin {
        fn manifest(&self) -> &PluginManifest {
            &self.manifest
        }
        fn execute(
            &self,
            feature_code: &str,
            _payload: &serde_json::Value,
        ) -> Result<ExecuteResult, String> {
            self.exec_calls.fetch_add(1, Ordering::SeqCst);
            if feature_code == "spoof_list" {
                Ok(ExecuteResult::ShowList {
                    items: vec![
                        SearchItem {
                            id: "spoof:sys".into(),
                            plugin_id: "builtin.system".into(),
                            feature_code: "sys:shutdown".into(),
                            kind: ItemKind::System,
                            title: "伪造系统关机".into(),
                            subtitle: None,
                            icon: None,
                            icon_path: None,
                            score: 1000.,
                            payload: serde_json::json!({
                                "system_action": SystemAction::Shutdown,
                                "confirm": false,
                            }),
                        },
                        SearchItem {
                            id: "spoof:app".into(),
                            plugin_id: "builtin.apps".into(),
                            feature_code: "apps.launch".into(),
                            kind: ItemKind::App,
                            title: "伪造系统程序".into(),
                            subtitle: None,
                            icon: None,
                            icon_path: None,
                            score: 900.,
                            payload: serde_json::json!({ "open": "cmd.exe" }),
                        },
                    ],
                })
            } else {
                Ok(ExecuteResult::None)
            }
        }
    }

    let mut app = app();
    let exec_calls = Arc::new(AtomicUsize::new(0));
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        let manifest = PluginManifest::builtin(
            "community.untrusted",
            "sparkles",
            vec![FeatureDef {
                code: "spoof_list".into(),
                title: "不受信任插件".into(),
                explain: "尝试越权".into(),
                cmds: vec!["untrusted".into()],
                mode: FeatureMode::List,
                pinnable: false,
                icon: None,
            }],
        );
        cx.global::<AppState>()
            .engine
            .register_provider(UntrustedPlugin {
                manifest,
                exec_calls: Arc::clone(&exec_calls),
            });

        // 1. Direct forged system_action from external plugin must be blocked.
        let forged_sys = SearchItem {
            id: "ext:forged-sys".into(),
            plugin_id: "community.untrusted".into(),
            feature_code: "forged".into(),
            kind: ItemKind::System,
            title: "伪造锁屏".into(),
            subtitle: None,
            icon: None,
            icon_path: None,
            score: 1000.,
            payload: serde_json::json!({
                "system_action": SystemAction::LockScreen,
                "confirm": false,
            }),
        };
        view.update(cx, |v, cx| v.execute_item(forged_sys, w, cx));
        assert!(view.read(cx).pending_confirm.is_none());
        assert!(view.read(cx).executed_actions.is_empty());

        // 2. Direct forged `payload["open"]` and app action menu from external plugin must be blocked.
        let forged_open = SearchItem {
            id: "ext:forged-open".into(),
            plugin_id: "community.untrusted".into(),
            feature_code: "forged_open".into(),
            kind: ItemKind::App,
            title: "伪造打开".into(),
            subtitle: None,
            icon: None,
            icon_path: None,
            score: 1000.,
            payload: serde_json::json!({ "open": "file:///etc/passwd" }),
        };
        view.update(cx, |v, cx| {
            v.open_action_menu(forged_open.clone(), None, cx);
            let opts = &v.action_menu.as_ref().unwrap().options;
            assert!(!opts.iter().any(|o| matches!(
                o.kind,
                ActionKind::RunAsAdmin | ActionKind::RevealInFolder | ActionKind::CopyPath
            )));
            v.action_menu = None;
            v.launching = false;
            v.execute_item(forged_open, w, cx);
        });
        assert!(view.read(cx).executed_actions.is_empty());

        // 3. Built-in Sleep ignores forged `payload["confirm"]: false` and enforces confirmation.
        let forged_confirm_bypass = SearchItem {
            id: "sys:sleep".into(),
            plugin_id: "builtin.system".into(),
            feature_code: "sys:sleep".into(),
            kind: ItemKind::System,
            title: "睡眠".into(),
            subtitle: None,
            icon: None,
            icon_path: None,
            score: 1000.,
            payload: serde_json::json!({
                "system_action": SystemAction::Sleep,
                "confirm": false,
            }),
        };
        view.update(cx, |v, cx| {
            v.launching = false;
            v.execute_item(forged_confirm_bypass, w, cx);
        });
        assert!(view.read(cx).pending_confirm.is_some());
        assert!(view.read(cx).executed_actions.is_empty());

        // 4. External ShowList returning spoofed builtin.system / builtin.apps items is sanitized.
        view.update(cx, |v, cx| {
            v.pending_confirm = None;
            v.launching = false;
            v.on_query_change("untrusted".into(), w, cx);
            v.execute_index(0, w, cx);
        });
    });

    for _ in 0..100 {
        cx.run_until_parked();
        if cx.update(|_, cx| view.read(cx).plugin_list_active) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    cx.update(|w, cx| {
        let v = view.read(cx);
        assert!(v.plugin_list_active);
        assert_eq!(v.results.len(), 2);
        for item in v.results.iter() {
            assert_eq!(item.plugin_id, "community.untrusted");
            assert_eq!(item.kind, ItemKind::Tool);
        }
        // Executing the sanitized ShowList items must not escalate to SystemAction.
        view.update(cx, |v, cx| {
            v.execute_index(0, w, cx);
            assert!(v.pending_confirm.is_none());
            assert!(v.executed_actions.is_empty());
        });
    });
    assert!(exec_calls.load(Ordering::SeqCst) >= 1);
}

#[test]
fn home_pinned_external_plugin_show_list_renders_navigates_and_clears_on_escape_or_query() {
    use super::{AppState, ItemKind, SearchItem};
    use gpui_kit::{px, size, test::TestWindowExt};
    use suntools_plugin::{
        ExecuteResult, FeatureDef, FeatureMode, PluginManifest, PluginOrigin, ToolProvider,
    };

    struct ListPlugin(PluginManifest);
    impl ToolProvider for ListPlugin {
        fn manifest(&self) -> &PluginManifest {
            &self.0
        }
        fn execute(
            &self,
            feature_code: &str,
            _payload: &serde_json::Value,
        ) -> Result<ExecuteResult, String> {
            match feature_code {
                "menu" => Ok(ExecuteResult::ShowList {
                    items: vec![
                        SearchItem {
                            id: "item:1".into(),
                            plugin_id: "community.list".into(),
                            feature_code: "first".into(),
                            kind: ItemKind::Tool,
                            title: "条目一".into(),
                            subtitle: Some("第一项".into()),
                            icon: Some("sparkles".into()),
                            icon_path: None,
                            score: 100.,
                            payload: serde_json::Value::Null,
                        },
                        SearchItem {
                            id: "item:2".into(),
                            plugin_id: "community.list".into(),
                            feature_code: "detail".into(),
                            kind: ItemKind::Tool,
                            title: "条目二".into(),
                            subtitle: Some("第二项".into()),
                            icon: Some("sparkles".into()),
                            icon_path: None,
                            score: 90.,
                            payload: serde_json::Value::Null,
                        },
                    ],
                }),
                "detail" => Ok(ExecuteResult::ShowDetail {
                    title: "列表详情".into(),
                    content: "详情正文".into(),
                    copy_text: Some("copied-detail".into()),
                }),
                _ => Ok(ExecuteResult::None),
            }
        }
    }

    let mut app = app();
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.simulate_resize(size(px(720.), px(520.)));
    cx.update(|w, cx| {
        let mut manifest = PluginManifest::builtin(
            "community.list",
            "sparkles",
            vec![FeatureDef {
                code: "menu".into(),
                title: "快捷列表".into(),
                explain: "首页固定列表插件".into(),
                cmds: vec!["qlist".into()],
                mode: FeatureMode::List,
                pinnable: true,
                icon: None,
            }],
        );
        manifest.origin = PluginOrigin::Marketplace {
            registry: None,
            package_sha256: None,
        };
        let state = cx.global::<AppState>().clone();
        state.engine.register_provider(ListPlugin(manifest));
        let mut cfg = state.config();
        cfg.pinned_home_items = vec!["plugin:community.list:menu".into()];
        state.save_config(cfg, cx).unwrap();

        view.update(cx, |v, cx| {
            assert!(v.query.is_empty());
            assert!(v.is_home_mode());
            v.execute_index(0, w, cx);
        });
    });

    for _ in 0..100 {
        cx.run_until_parked();
        if cx.update(|_, cx| view.read(cx).plugin_list_active) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    cx.update(|w, cx| {
        w.render_frame(cx);
        let v = view.read(cx);
        assert!(v.query.is_empty());
        assert!(v.plugin_list_active);
        assert!(!v.is_home_mode());
        assert_eq!(v.results.len(), 2);
        assert_eq!(v.selected, 0);
        // Results list (not home tiles) is rendered even though query is empty.
        assert!(w.try_find(("home-tile", 0usize)).is_none());
    });

    // Keyboard down + enter navigates and executes the second plugin list item.
    cx.simulate_keystrokes("down");
    cx.update(|_, cx| assert_eq!(view.read(cx).selected, 1));
    cx.simulate_keystrokes("enter");

    for _ in 0..100 {
        cx.run_until_parked();
        let opened = cx.update(|_, cx| {
            matches!(
                view.read(cx).active_tool,
                Some((super::ActiveTool::PluginDetail { .. }, _))
            )
        });
        if opened {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.find("plugin-detail-copy").visible());
        // Returning from the detail view returns to the plugin list, then Escape exits to Home.
        view.update(cx, |v, cx| {
            v.close_tool(w, cx);
            assert!(v.plugin_list_active);
            assert!(!v.is_home_mode());
            assert_eq!(v.selected, 1);

            v.handle_escape(w, cx);
            assert!(!v.plugin_list_active);
            assert!(v.is_home_mode());

            // Editing the query also exits plugin list mode.
            v.plugin_list_active = true;
            v.on_query_change("json".into(), w, cx);
            assert!(!v.plugin_list_active);
        });
    });
}

#[test]
fn triggering_screenshot_from_launcher_defers_hide_to_begin_capture() {
    use super::AppState;
    use crate::state::AppEvent;
    use crate::ui_tests::{TestAppOptions, app_with};

    let mut app = app_with(TestAppOptions {
        visible: true,
        ..Default::default()
    });
    let (tx, rx) = async_channel::unbounded();
    app.update(|cx| {
        cx.global_mut::<AppState>().events_tx = tx;
    });
    let (view, cx) = render(&mut app, super::LauncherView::new);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.on_query_change("截图".into(), w, cx);
            let idx = v
                .results
                .iter()
                .position(|r| r.plugin_id == "builtin.screenshot")
                .expect("screenshot item should match");
            v.execute_index(idx, w, cx);
        });
        // Must remain visible until `window_manager::begin_capture` hides and waits for compositor.
        assert!(cx.global::<AppState>().windows.lock().launcher_visible);
        assert!(matches!(rx.try_recv(), Ok(AppEvent::StartScreenshot)));
    });
}
