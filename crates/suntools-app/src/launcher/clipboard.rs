use super::*;
use crate::ui::preview_line;
use gpui_kit::component::Sizable as _;

// Estimates display width for clipboard banner inline values using character widths
// instead of UTF-8 byte lengths, capped so long/CJK values never overflow the banner.
fn estimate_banner_text_width(s: &str) -> f32 {
    let width: f32 = s
        .chars()
        .map(|c| if c.is_ascii() { 8.0 } else { 14.0 })
        .sum();
    (width + 6.0).clamp(32.0, 280.0)
}

// Only the visible launcher requests a snapshot. Never watch clipboard changes.
fn clipboard_allowed(visible: bool, cfg: &AppConfig) -> bool {
    visible && cfg.onboarding_done && !cfg.read_only && cfg.recovery_notice.is_none()
}

impl LauncherView {
    pub(super) fn clear_clipboard_suggestion(&mut self) {
        self.clipboard_gen += 1;
        self.clipboard_task = None;
        self.clipboard_suggestion = None;
        self.show_link_details = false;
        if self.home_focus == HomeFocus::Clipboard {
            self.home_focus = HomeFocus::Tile(0);
        }
    }

    pub(super) fn refresh_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_link_details = false;
        let state = cx.global::<AppState>();
        let visible = state.windows.lock().launcher_visible;
        if !state
            .engine
            .with_config(|cfg| clipboard_allowed(visible, cfg))
        {
            self.clear_clipboard_suggestion();
            return;
        }
        self.clipboard_gen += 1;
        let clip_gen = self.clipboard_gen;

        // Read the same plain text as an explicit paste, without probing the source app.
        #[cfg(not(test))]
        let read = || crate::state::read_clipboard_text_bounded(CLIPBOARD_MAX_BYTES);
        #[cfg(test)]
        let read = {
            let text = cx.read_from_clipboard().and_then(|item| item.text());
            move || text
        };
        let dismissed = self.dismissed_clipboard;
        self.clipboard_task = Some(cx.spawn_in(window, async move |this, cx| {
            let next = cx
                .background_executor()
                .spawn(async move {
                    let raw = read()?;
                    let fingerprint = crate::state::text_fingerprint(&raw);
                    if crate::state::is_self_copied(fingerprint) || Some(fingerprint) == dismissed {
                        return None;
                    }
                    detect_clipboard_suggestion(&raw, fingerprint)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.clipboard_gen != clip_gen
                    || this.active_tool.is_some()
                    || this.onboarding.is_some()
                    || !this.is_home_mode()
                    || !cx.global::<AppState>().windows.lock().launcher_visible
                {
                    return;
                }
                let prev_some = this.clipboard_suggestion.is_some();
                if this
                    .clipboard_suggestion
                    .as_ref()
                    .map(|s| s.source_fingerprint)
                    != next.as_ref().map(|s| s.source_fingerprint)
                {
                    this.show_link_details = false;
                }
                this.clipboard_suggestion = next;
                // Banner never auto-hijacks Enter on home; reset only if banner disappeared while focused.
                if this.clipboard_suggestion.is_none() && this.home_focus == HomeFocus::Clipboard {
                    this.home_focus = HomeFocus::Tile(0);
                }
                if prev_some != this.clipboard_suggestion.is_some() {
                    this.sync_window_size(window, true, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn dismiss_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.clipboard_suggestion.take() {
            self.dismissed_clipboard = Some(s.source_fingerprint);
        }
        self.clear_clipboard_suggestion();
        self.sync_window_size(window, true, cx);
        self.focus_search(window, cx);
        cx.notify();
    }

    fn current_suggestion(&self, fingerprint: [u8; 32]) -> bool {
        self.clipboard_suggestion
            .as_ref()
            .is_some_and(|s| s.source_fingerprint == fingerprint)
    }

    pub(super) fn run_clipboard_action(
        &mut self,
        source_fingerprint: [u8; 32],
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launching {
            return;
        }
        // Old frames must not run an action after the clipboard suggestion changes.
        let Some(suggestion) = self.clipboard_suggestion.take_if(|s| {
            s.source_fingerprint == source_fingerprint && (!secondary || s.secondary.is_some())
        }) else {
            return;
        };
        let action = if secondary {
            suggestion.secondary.unwrap()
        } else {
            suggestion.primary
        };
        self.dismissed_clipboard = Some(source_fingerprint);
        self.clear_clipboard_suggestion();
        match action {
            ClipAction::OpenJson(txt) => {
                self.open_tool(ActiveTool::Json { initial: Some(txt) }, window, cx);
            }
            ClipAction::OpenJwt(txt) => {
                self.open_tool(
                    ActiveTool::Crypto {
                        initial_tab: 3,
                        initial: Some(txt),
                        initial_enc: None,
                    },
                    window,
                    cx,
                );
            }
            ClipAction::OpenTimestamp(txt) => {
                self.open_tool(ActiveTool::Timestamp { initial: Some(txt) }, window, cx);
            }
            ClipAction::OpenIp(txt) => {
                self.open_tool(ActiveTool::Ip { initial: Some(txt) }, window, cx);
            }
            ClipAction::OpenUrlEncode(txt) => {
                self.open_tool(
                    ActiveTool::Crypto {
                        initial_tab: 0,
                        initial: Some(txt),
                        initial_enc: Some(EncodingKind::Url),
                    },
                    window,
                    cx,
                );
            }
            ClipAction::OpenUrl(url) => {
                self.spawn_launch_action(
                    None,
                    "打开链接失败",
                    true,
                    move || suntools_platform::open_target(&url),
                    window,
                    cx,
                );
            }
            ClipAction::Copy(value) => match copy_text_to_clipboard(&value) {
                Ok(()) => {
                    self.sync_window_size(window, true, cx);
                    self.focus_search(window, cx);
                    self.show_toast(ToastKind::Success, format!("已复制 {value}"), cx);
                }
                Err(err) => {
                    self.sync_window_size(window, true, cx);
                    self.show_toast(ToastKind::Error, format!("复制失败：{err}"), cx);
                }
            },
        }
    }

    #[inline(never)]
    pub(super) fn render_clipboard_banner(
        &self,
        s: &ClipboardSuggestion,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_sel = self.home_focus == HomeFocus::Clipboard;
        let link = if let ClipAction::OpenUrl(url) = &s.primary {
            Some(url)
        } else {
            None
        };
        let preview = match link {
            Some(url) if self.show_link_details => redact_url_preview(url),
            _ => s.preview.clone(),
        };
        // Only computed values are output fields. Keep redacted link and token previews intact.
        let mut title = div()
            .flex()
            .items_center()
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text);
        let mut detail = div()
            .font_family(font_mono())
            .text_size(px(TEXT_XS))
            .text_color(p.text_muted);
        if let ClipAction::Copy(value) = &s.primary {
            let (main, color) = match &s.secondary {
                Some(ClipAction::Copy(_)) => (&s.title, Some(&s.preview)),
                _ => (value, None),
            };
            title = title
                .min_w_0()
                .when_some(
                    s.title.strip_suffix(main).filter(|s| !s.is_empty()),
                    |el, prefix| el.child(prefix.to_owned()),
                )
                .child(
                    div()
                        .id("clip-output")
                        .test_support()
                        .min_w_0()
                        .w(px(estimate_banner_text_width(main)))
                        .max_w_full()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            preview_line("clip-main", "剪贴板转换结果", main, window, cx)
                                .xsmall()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text),
                        ),
                );
            detail = if let Some(rgb) = color {
                detail.child(
                    div()
                        .id("clip-rgb-output")
                        .test_support()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            preview_line("clip-rgb", "RGB 色值", rgb, window, cx)
                                .xsmall()
                                .text_size(px(TEXT_XS))
                                .text_color(p.text_muted),
                        ),
                )
            } else {
                detail.child(preview)
            };
        } else {
            title = title.whitespace_nowrap().child(s.title.clone());
            detail = detail.child(preview);
        }
        let primary_button = if is_sel {
            apple_primary_btn("clip-pri", s.primary_label, p)
        } else {
            apple_filled_btn("clip-pri", s.primary_label, p).text_color(p.brand_text)
        };
        let fingerprint = s.source_fingerprint;
        let secondary = s.secondary.as_ref();
        let sec_label = s.secondary_label;
        let swatch = s.swatch_hex.as_deref();
        let hover_bg = p.row_selected_bg;
        let (badge_lbl, tone) = s.badge;
        let (badge_fg, badge_bg) = match tone {
            BadgeTone::Brand => (p.brand_text, p.brand_soft),
            BadgeTone::Danger => (p.danger, p.danger_soft),
        };

        div()
            .id("clip-banner")
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(home::BANNER_HEIGHT))
            .flex_shrink_0()
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(if is_sel { p.brand_border } else { p.border })
            .bg(if is_sel { p.row_selected_bg } else { p.surface })
            .when(!is_sel, |el| el.hover(move |st| st.bg(hover_bg)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| {
                this.run_clipboard_action(fingerprint, false, w, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(11.))
                    .flex_1()
                    .min_w_0()
                    .child(render_item_badge_sized(
                        34.,
                        ItemKind::SmartTool,
                        Some(s.icon_name),
                        swatch,
                        p.is_dark,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(title)
                                    .child(status_badge(badge_lbl, badge_fg, badge_bg)),
                            )
                            .child(detail.whitespace_nowrap().overflow_hidden().text_ellipsis()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(link.is_some(), |el| {
                        el.child(
                            crate::ui::apple_ghost_btn(
                                "clip-details",
                                if self.show_link_details {
                                    "收起"
                                } else {
                                    "详情"
                                },
                                p,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.current_suggestion(fingerprint) {
                                    this.show_link_details = !this.show_link_details;
                                    cx.notify();
                                }
                            }))
                            .test_support(),
                        )
                    })
                    .when_some(sec_label.zip(secondary), |el, (lbl, _)| {
                        el.child(apple_filled_btn("clip-sec", lbl, p).on_click(cx.listener(
                            move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_action(fingerprint, true, w, cx);
                            },
                        )))
                    })
                    .child(primary_button.on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.run_clipboard_action(fingerprint, false, w, cx);
                    })))
                    .child(
                        with_tip(apple_icon_btn("clip-dismiss", LucideIcon::X, p), "忽略")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                if this.current_suggestion(fingerprint) {
                                    this.dismiss_clipboard(w, cx);
                                }
                            })),
                    ),
            )
    }
}

fn summarize_json_preview(trimmed: &str) -> Option<String> {
    if trimmed.len() < 6 {
        return None;
    }
    let summary = suntools_plugin::json::summarize_json(trimmed).ok()?;
    if !summary.keys.is_empty() {
        let mut keys = summary.keys;
        if summary.count > keys.len() {
            keys.push("…".into());
        }
        Some(format!(
            "{{ {} }} · {} 字段（值已脱敏）",
            keys.join(", "),
            summary.count
        ))
    } else if summary.count >= 2 || summary.first_is_container {
        Some(format!("数组 · {} 项（内容已脱敏）", summary.count))
    } else {
        None
    }
}

fn is_sensitive_query_key(key: &str) -> bool {
    let Some((decoded, _)) = url::form_urlencoded::parse(key.as_bytes()).next() else {
        return false;
    };
    let lower = decoded.to_ascii_lowercase().replace(['-', '_', ' '], "");
    matches!(
        lower.as_str(),
        "auth"
            | "authorization"
            | "key"
            | "pwd"
            | "pass"
            | "sig"
            | "signature"
            | "session"
            | "sessionid"
            | "sid"
            | "cookie"
            | "code"
            | "ticket"
            | "jwt"
            | "bearer"
            | "credential"
            | "credentials"
            | "privatekey"
    ) || ["token", "secret", "passwd", "password", "apikey"]
        .iter()
        .any(|word| lower.contains(word))
        || lower.starts_with("xamz")
}

fn redact_url_preview(raw_url: &str) -> String {
    let (without_frag, frag) = match raw_url.split_once('#') {
        Some((before, f)) => (before, Some(f)),
        None => (raw_url, None),
    };
    let (base, query) = match without_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (without_frag, None),
    };

    let redacted_base = if let Some((scheme, rest)) = base.split_once("://") {
        let (authority, path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        if let Some((_, host)) = authority.rsplit_once('@') {
            format!("{scheme}://***@{host}{path}")
        } else {
            base.to_string()
        }
    } else {
        base.to_string()
    };

    let mut out = redacted_base;
    if let Some(q) = query {
        out.push('?');
        for (i, part) in q.split('&').enumerate() {
            if i != 0 {
                out.push('&');
            }
            match part.split_once('=') {
                Some((k, v)) if v.len() > 16 || is_sensitive_query_key(k) => {
                    out.push_str(k);
                    out.push_str("=***");
                }
                _ => out.push_str(part),
            }
        }
    }
    if let Some(f) = frag {
        if f.contains('=') || f.len() > 16 {
            out.push_str("#***");
        } else {
            out.push('#');
            out.push_str(f);
        }
    }
    compact_snippet(&out, 52)
}

fn timestamp_suggestion(
    trimmed: &str,
    snap: timestamp::TimestampSnapshot,
    label: &'static str,
    source_fingerprint: [u8; 32],
) -> ClipboardSuggestion {
    let rel = timestamp::relative_time_zh(snap.seconds, Local::now().timestamp());
    ClipboardSuggestion {
        title: snap.local_str.clone(),
        badge: (label, BadgeTone::Brand),
        preview: format!("{trimmed} · {rel}"),
        primary_label: "复制时间",
        secondary_label: Some("转换工具"),
        icon_name: "clock",
        swatch_hex: None,
        source_fingerprint,
        primary: ClipAction::Copy(snap.local_str),
        secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
    }
}

fn detect_clipboard_suggestion(
    raw: &str,
    source_fingerprint: [u8; 32],
) -> Option<ClipboardSuggestion> {
    if raw.len() > CLIPBOARD_MAX_BYTES {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(ip) = trimmed.parse::<std::net::IpAddr>() {
        let special = suntools_tools::ip_tool::special_use(ip);
        return Some(ClipboardSuggestion {
            title: trimmed.into(),
            badge: ("剪贴板 · IP", BadgeTone::Brand),
            preview: special
                .unwrap_or_else(|| suntools_tools::ip_tool::online_hint(ip))
                .into(),
            primary_label: if special.is_some() {
                "查看类型"
            } else {
                "在线查询"
            },
            secondary_label: None,
            icon_name: "globe",
            swatch_hex: None,
            source_fingerprint,
            primary: ClipAction::OpenIp(trimmed.into()),
            secondary: None,
        });
    }

    // Clipboard detection runs in the background. Validate JSON once in the
    // preview builder, without applying the smaller per-keystroke search limit.
    let kind = if suntools_plugin::matcher::has_json_delimiters(trimmed) {
        Some(SmartMatchKind::Json)
    } else {
        detect_smart_kind(trimmed)
    };
    if let Some(kind) = kind {
        match kind {
            SmartMatchKind::Json => {
                let preview = summarize_json_preview(trimmed)?;
                return Some(ClipboardSuggestion {
                    title: format!("JSON · {}", format_bytes(trimmed.len() as u64)),
                    badge: ("剪贴板", BadgeTone::Brand),
                    preview,
                    primary_label: "格式化",
                    secondary_label: None,
                    icon_name: "braces",
                    swatch_hex: None,
                    source_fingerprint,
                    primary: ClipAction::OpenJson(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::Jwt => {
                let badge = match decode_jwt(trimmed).ok().and_then(|j| j.is_expired) {
                    Some(true) => ("已过期", BadgeTone::Danger),
                    Some(false) => ("未过期 · 未验签", BadgeTone::Brand),
                    None => ("剪贴板", BadgeTone::Brand),
                };
                return Some(ClipboardSuggestion {
                    title: "JWT Token".into(),
                    badge,
                    preview: format!("eyJ…（已脱敏 · {} 字符，点击解析查看）", trimmed.len()),
                    primary_label: "解析",
                    secondary_label: None,
                    icon_name: "key-round",
                    swatch_hex: None,
                    source_fingerprint,
                    primary: ClipAction::OpenJwt(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::Url(url) => {
                return Some(ClipboardSuggestion {
                    title: "网页链接".into(),
                    badge: ("剪贴板", BadgeTone::Brand),
                    // Only the origin is visible until the user asks for details.
                    preview: url.origin().unicode_serialization(),
                    primary_label: "打开链接",
                    secondary_label: Some("URL 编解码"),
                    icon_name: "globe",
                    swatch_hex: None,
                    source_fingerprint,
                    primary: ClipAction::OpenUrl(trimmed.to_string()),
                    secondary: Some(ClipAction::OpenUrlEncode(trimmed.to_string())),
                });
            }
        }
    }

    if let Some(color) = suntools_tools::color_tool::parse_color(trimmed) {
        let hex = color.to_hex();
        let rgb = color.to_rgb();
        let rgb_label = if color.a < 255 {
            "复制 RGBA"
        } else {
            "复制 RGB"
        };
        let (primary, secondary) = if trimmed.starts_with('#') {
            ((rgb_label, &rgb), ("复制 HEX", &hex))
        } else {
            (("复制 HEX", &hex), (rgb_label, &rgb))
        };
        return Some(ClipboardSuggestion {
            title: hex.clone(),
            badge: ("剪贴板 · 颜色", BadgeTone::Brand),
            preview: rgb.clone(),
            primary_label: primary.0,
            secondary_label: Some(secondary.0),
            icon_name: "palette",
            source_fingerprint,
            primary: ClipAction::Copy(primary.1.clone()),
            secondary: Some(ClipAction::Copy(secondary.1.clone())),
            swatch_hex: Some(hex),
        });
    }

    // Bare epochs require a nonzero leading digit. Explicit units also cover
    // instants near the epoch and sub-millisecond precision.
    if trimmed.ends_with(['s', 'S'])
        && let Some((snap, _)) = timestamp::inline_timestamp(trimmed)
    {
        return Some(timestamp_suggestion(
            trimmed,
            snap,
            "剪贴板 · 时间戳",
            source_fingerprint,
        ));
    }
    if matches!(trimmed.len(), 10 | 13)
        && !trimmed.starts_with('0')
        && trimmed.bytes().all(|b| b.is_ascii_digit())
    {
        let value = trimmed.parse().ok()?;
        let (snap, label) = if trimmed.len() == 10 {
            (timestamp::from_unix_seconds(value)?, "剪贴板 · 秒")
        } else {
            (timestamp::from_unix_millis(value)?, "剪贴板 · 毫秒")
        };
        return Some(timestamp_suggestion(
            trimmed,
            snap,
            label,
            source_fingerprint,
        ));
    }

    // Date string to the most compact lossless Unix representation.
    if (8..=40).contains(&trimmed.len())
        && trimmed.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && (trimmed.contains('-') || trimmed.contains('/'))
        && !trimmed.contains('\n')
        && let Ok(snap) = timestamp::parse_date_string(trimmed)
    {
        let (value, unit) = snap.unix_value();
        return Some(ClipboardSuggestion {
            title: value.clone(),
            badge: ("剪贴板 · 日期", BadgeTone::Brand),
            preview: format!("{} → Unix {unit}", snap.local_str),
            primary_label: "复制时间戳",
            secondary_label: Some("转换工具"),
            icon_name: "clock",
            swatch_hex: None,
            source_fingerprint,
            primary: ClipAction::Copy(value),
            secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
        });
    }

    if let Some(res) = calculator::evaluate_inline(trimmed) {
        return Some(ClipboardSuggestion {
            title: format!("{} {}", if res.exact { "=" } else { "≈" }, res.value),
            badge: ("剪贴板 · 计算", BadgeTone::Brand),
            preview: compact_snippet(trimmed, 46),
            primary_label: "复制结果",
            secondary_label: None,
            icon_name: "calculator",
            swatch_hex: None,
            source_fingerprint,
            primary: ClipAction::Copy(res.value),
            secondary: None,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{BadgeTone, CLIPBOARD_MAX_BYTES, ClipAction, ClipboardSuggestion};

    fn detect_clipboard_suggestion(raw: &str) -> Option<ClipboardSuggestion> {
        super::detect_clipboard_suggestion(raw, crate::state::text_fingerprint(raw))
    }

    #[cfg(feature = "ui-tests")]
    #[test]
    fn clipboard_conversion_values_are_readonly_and_selectable() {
        use crate::ui_tests::{app, check_readonly_result, render};
        use gpui_kit::{px, size, test::TestWindowExt};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        cx.simulate_resize(size(px(600.), px(super::home::home_height(6, true))));
        for raw in [
            "1700000000",
            "12345678+1",
            "1/3",
            "#2563EB",
            "rgba(37, 99, 235, 0.004)",
        ] {
            let suggestion = detect_clipboard_suggestion(raw).unwrap();
            let ClipAction::Copy(value) = &suggestion.primary else {
                panic!()
            };
            let mut fields = vec![("clip-output", value)];
            if suggestion.swatch_hex.is_some() {
                fields = vec![
                    ("clip-output", &suggestion.title),
                    ("clip-rgb-output", &suggestion.preview),
                ];
            }
            cx.update(|_, cx| {
                view.update(cx, |v, cx| {
                    v.clipboard_suggestion = Some(suggestion.clone());
                    cx.notify();
                })
            });
            for (id, text) in fields {
                let bounds = cx.update(|w, cx| {
                    w.render_frame(cx);
                    w.find(id).bounds()
                });
                check_readonly_result(cx, bounds, text);
                cx.update(|_, cx| assert!(view.read(cx).clipboard_suggestion.is_some()));
            }
        }
    }

    #[cfg(feature = "ui-tests")]
    #[test]
    fn stale_clipboard_actions_leave_the_new_suggestion_untouched() {
        use crate::ui_tests::{app, render};
        let mut app = app();
        let (view, cx) = render(&mut app, super::LauncherView::new);
        let old = detect_clipboard_suggestion("1700000000").unwrap();
        let latest = detect_clipboard_suggestion(r#"{"user":"current"}"#).unwrap();
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                let fingerprint = latest.source_fingerprint;
                v.clipboard_suggestion = Some(latest);
                for secondary in [false, true] {
                    v.run_clipboard_action(old.source_fingerprint, secondary, w, cx);
                    assert!(v.current_suggestion(fingerprint));
                    assert!(v.active_tool.is_none());
                }
                v.run_clipboard_action(fingerprint, false, w, cx);
                assert!(v.clipboard_suggestion.is_none());
                assert!(matches!(
                    v.active_tool,
                    Some((super::ActiveTool::Json { .. }, _))
                ));
            });
        });
    }

    #[test]
    fn auto_detection_requires_a_visible_ready_launcher() {
        let mut cfg = super::AppConfig::default();
        assert!(!super::clipboard_allowed(true, &cfg));
        cfg.onboarding_done = true;
        assert!(!super::clipboard_allowed(false, &cfg));
        assert!(super::clipboard_allowed(true, &cfg));
        cfg.read_only = true;
        assert!(!super::clipboard_allowed(true, &cfg));
        cfg.read_only = false;
        cfg.recovery_notice = Some("recovery".into());
        assert!(!super::clipboard_allowed(true, &cfg));
    }

    #[test]
    fn clipboard_json_uses_the_full_background_limit_and_redacts_values() {
        for len in [
            64 * 1024,
            64 * 1024 + 1,
            128 * 1024,
            CLIPBOARD_MAX_BYTES,
            CLIPBOARD_MAX_BYTES + 1,
        ] {
            let raw = format!(r#"{{"a":"{}"}}"#, "x".repeat(len - 8));
            assert_eq!(raw.len(), len);
            assert_eq!(super::detect_smart_kind(&raw).is_some(), len <= 64 * 1024);
            let suggestion = detect_clipboard_suggestion(&raw);
            if len <= CLIPBOARD_MAX_BYTES {
                let suggestion = suggestion.unwrap();
                assert!(!suggestion.preview.contains('x'));
                assert_eq!(suggestion.primary, ClipAction::OpenJson(raw));
            } else {
                assert!(suggestion.is_none());
            }
        }
        assert!(detect_clipboard_suggestion(r#"{"a":broken}"#).is_none());
    }

    #[test]
    fn previews_reject_invalid_json_and_preserve_numeric_tokens() {
        for invalid in [r#"{"k":1,"k":2}"#, r#"{"a":"\uD800"}"#] {
            assert!(detect_clipboard_suggestion(invalid).is_none());
        }
        let huge = r#"{"n":1e999}"#;
        assert_eq!(
            detect_clipboard_suggestion(huge).unwrap().primary,
            ClipAction::OpenJson(huge.into())
        );
        for n in [128, 129] {
            let text = format!("{}0{}", "[".repeat(n), "]".repeat(n));
            assert_eq!(detect_clipboard_suggestion(&text).is_some(), n == 128);
        }
    }

    #[test]
    fn link_details_redact_encoded_and_repeated_keys_without_changing_actions() {
        for key in [
            "%74oken",
            "api-key",
            "Api_Key",
            "aPi%2dKeY",
            "x-amz-date",
            "private%5Fkey",
        ] {
            let raw = format!("https://x.co?p=2&{key}=t&{key}=z");
            let detail = super::redact_url_preview(&raw);
            assert_eq!(detail, format!("https://x.co?p=2&{key}=***&{key}=***"));
            assert_eq!(
                detect_clipboard_suggestion(&raw).unwrap().primary,
                ClipAction::OpenUrl(raw)
            );
        }
    }

    #[test]
    fn truncated_links_redact_before_shortening_the_preview() {
        let raw = format!("https://x.co/?%74oken=hide&page=2&{}", "a".repeat(64));
        let detail = super::redact_url_preview(&raw);
        assert!(detail.starts_with("https://x.co/?%74oken=***&page=2&"));
        assert_eq!(detail.chars().count(), 53);
        assert!(detail.ends_with('…'));
    }

    #[test]
    fn clipboard_conversions_preserve_explicit_units_and_low_alpha() {
        for (date, value) in [
            ("1970-01-01T00:00:01.500Z", "1500ms"),
            ("1969-12-31T23:59:59.999999999Z", "-1ns"),
        ] {
            assert_eq!(
                detect_clipboard_suggestion(date).unwrap().primary,
                ClipAction::Copy(value.into())
            );
            let ClipAction::Copy(local) = detect_clipboard_suggestion(value).unwrap().primary
            else {
                panic!("expected a copyable time");
            };
            assert_eq!(
                detect_clipboard_suggestion(&local).unwrap().primary,
                ClipAction::Copy(value.into())
            );
        }
        let ClipAction::Copy(rgba) = detect_clipboard_suggestion("#00000001").unwrap().primary
        else {
            panic!("expected RGBA");
        };
        assert_eq!(suntools_tools::color_tool::parse_color(&rgba).unwrap().a, 1);
        assert_eq!(
            detect_clipboard_suggestion(&rgba).unwrap().primary,
            ClipAction::Copy("#00000001".into())
        );
        assert_eq!(
            detect_clipboard_suggestion("hsl(0 100% 50% / 50%)")
                .unwrap()
                .primary,
            ClipAction::Copy("#FF000080".into())
        );
        assert_eq!(
            detect_clipboard_suggestion("calc 1000/10/2")
                .unwrap()
                .primary,
            ClipAction::Copy("50".into())
        );
    }

    #[test]
    fn ip_clipboard_actions_distinguish_online_and_local_queries() {
        for ip in ["8.8.8.8", "2606:4700:4700::1111"] {
            let suggestion = detect_clipboard_suggestion(ip).unwrap();
            assert_eq!(suggestion.primary, ClipAction::OpenIp(ip.into()));
            assert_eq!(suggestion.primary_label, "在线查询");
            assert!(suggestion.preview.contains("ipwho.is"));
            assert_eq!(suggestion.preview.contains("cip.cc"), !ip.contains(':'));
        }
        let local = detect_clipboard_suggestion("::ffff:192.168.1.2").unwrap();
        assert_eq!(local.primary_label, "查看类型");
        assert!(!local.preview.contains("ipwho.is"));
        assert!(!local.preview.contains("cip.cc"));
        assert!(detect_clipboard_suggestion("8.8.8.8:53").is_none());
    }

    #[test]
    fn detects_clipboard_kinds_and_skips_plain_text() {
        let j = detect_clipboard_suggestion(r#"{"a":1,"b":"secret_val"}"#).unwrap();
        assert_eq!(j.icon_name, "braces");
        assert!(matches!(j.primary, ClipAction::OpenJson(_)));
        assert!(!j.preview.contains("secret_val"));

        let jwt = detect_clipboard_suggestion(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIiwiZXhwIjoxMDAwMDAwMDAwfQ.mysignature",
        )
        .unwrap();
        assert!(matches!(jwt.primary, ClipAction::OpenJwt(_)));
        assert_eq!(jwt.badge, ("已过期", BadgeTone::Danger));
        assert!(!jwt.preview.contains("mysignature"));
        assert!(!jwt.preview.contains("eyJzdWI"));

        let ts = detect_clipboard_suggestion("1700000000").unwrap();
        assert!(matches!(ts.primary, ClipAction::Copy(_)));
        assert!(matches!(ts.secondary, Some(ClipAction::OpenTimestamp(_))));

        let date = detect_clipboard_suggestion("2026-12-18").unwrap();
        assert!(matches!(date.primary, ClipAction::Copy(_)));

        let ClipAction::Copy(time) = detect_clipboard_suggestion("1700000000123")
            .unwrap()
            .primary
        else {
            panic!()
        };
        assert_eq!(
            detect_clipboard_suggestion(&time).unwrap().primary,
            ClipAction::Copy("1700000000123".into())
        );

        let col = detect_clipboard_suggestion("#0071e3").unwrap();
        assert_eq!(col.preview, "rgb(0, 113, 227)");
        assert_eq!(col.primary, ClipAction::Copy("rgb(0, 113, 227)".into()));
        assert_eq!(col.secondary, Some(ClipAction::Copy("#0071E3".into())));

        // 8-digit & 4-digit HEX retain alpha channel via color_tool::parse_color.
        let col8 = detect_clipboard_suggestion("#0071e380").unwrap();
        assert!(col8.preview.starts_with("rgba(0, 113, 227, "));
        assert_eq!(col8.primary_label, "复制 RGBA");
        assert_eq!(col8.secondary, Some(ClipAction::Copy("#0071E380".into())));
        let col4 = detect_clipboard_suggestion("#f0a8").unwrap();
        assert!(col4.preview.starts_with("rgba(255, 0, 170, "));

        let url = detect_clipboard_suggestion("https://example.com/a?b=1").unwrap();
        assert!(matches!(url.primary, ClipAction::OpenUrl(_)));
        assert!(matches!(url.secondary, Some(ClipAction::OpenUrlEncode(_))));
        assert_eq!(url.preview, "https://example.com");
        assert_eq!(
            url.primary,
            ClipAction::OpenUrl("https://example.com/a?b=1".into())
        );

        // Sensitive URL tokens, userinfo, and fragments are redacted in preview.
        let secret_url = detect_clipboard_suggestion(
            "https://alice:hunter2@api.example.com/cb?token=supersecret&ok=1#access_token=xyz",
        )
        .unwrap();
        assert!(!secret_url.preview.contains("hunter2"));
        assert!(!secret_url.preview.contains("supersecret"));
        assert!(!secret_url.preview.contains("xyz"));
        assert_eq!(secret_url.preview, "https://api.example.com");
        let ClipAction::OpenUrl(raw) = secret_url.primary else {
            panic!()
        };
        let details = super::redact_url_preview(&raw);
        assert!(!details.contains("hunter2") && !details.contains("supersecret"));
        assert!(details.contains("ok=1"));

        let calc = detect_clipboard_suggestion("(12 + 8) * 3").unwrap();
        assert_eq!(calc.primary, ClipAction::Copy("60".into()));
        assert_eq!(calc.title, "= 60");
        let approx = detect_clipboard_suggestion("1/3").unwrap();
        assert!(approx.title.starts_with("≈ "));

        // Reject trivial JSON, leading-zero / out-of-range timestamps, and plain text.
        assert!(detect_clipboard_suggestion("{}").is_none());
        assert!(detect_clipboard_suggestion("[]").is_none());
        assert!(detect_clipboard_suggestion("[1]").is_none());
        assert!(detect_clipboard_suggestion("0000000000").is_none());
        assert!(detect_clipboard_suggestion("0123456789").is_none());
        assert!(detect_clipboard_suggestion("0000000000000").is_none());
        assert!(detect_clipboard_suggestion("-42").is_none());
        assert!(detect_clipboard_suggestion("hello world").is_none());
        assert!(detect_clipboard_suggestion(&"a".repeat(CLIPBOARD_MAX_BYTES + 1)).is_none());
    }
}
