use super::*;

impl LauncherView {
    pub(super) fn refresh_clipboard(&mut self, cx: &App) {
        let cfg = cx.global::<AppState>().config();
        if !cfg.clipboard_smart_detect || suntools_platform::is_clipboard_concealed() {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        if suntools_platform::clipboard_source_ignored(&cfg.ignored_clipboard_apps) {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        let Some(raw) = read_clipboard_text_bounded(CLIPBOARD_MAX_BYTES) else {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        };
        if self.dismissed_clipboard.as_deref() == Some(raw.as_str()) {
            self.clipboard_suggestion = None;
            self.clip_selected = false;
            return;
        }
        let next = detect_clipboard_suggestion(&raw);
        let changed = self
            .clipboard_suggestion
            .as_ref()
            .map(|s| s.raw_text.as_str())
            != next.as_ref().map(|s| s.raw_text.as_str());
        self.clipboard_suggestion = next;
        if self.clipboard_suggestion.is_some() {
            if changed {
                self.clip_selected = true;
            }
        } else {
            self.clip_selected = false;
        }
    }

    pub(super) fn dismiss_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.clipboard_suggestion.take() {
            self.dismissed_clipboard = Some(s.raw_text);
        }
        self.clip_selected = false;
        self.sync_window_size(window, true, cx);
        cx.notify();
    }

    pub(super) fn run_clipboard_action(
        &mut self,
        action: ClipAction,
        raw_text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismissed_clipboard = Some(raw_text);
        self.clipboard_suggestion = None;
        self.clip_selected = false;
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
            ClipAction::OpenUrl(url) => match suntools_platform::open_target(&url) {
                Ok(()) => self.hide_self(false, false, window, cx),
                Err(err) => {
                    self.sync_window_size(window, true, cx);
                    self.show_toast(ToastKind::Error, format!("打开链接失败：{err}"), cx);
                }
            },
            ClipAction::Copy(value) => match copy_text_to_clipboard(&value) {
                Ok(()) => {
                    self.dismissed_clipboard = Some(value.clone());
                    self.sync_window_size(window, true, cx);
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
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_sel = self.clip_selected;
        let primary = s.primary.clone();
        let raw_primary = s.raw_text.clone();
        let secondary = s.secondary.clone();
        let raw_secondary = s.raw_text.clone();
        let sec_label = s.secondary_label;
        let swatch = s.swatch_hex.as_deref();
        let hover_bg = p.row_selected_bg;
        let (badge_lbl, tone) = s.badge;
        let (badge_fg, badge_bg) = match tone {
            BadgeTone::Brand => (p.brand_text, p.brand_soft),
            BadgeTone::Success => (p.success, p.success_soft),
            BadgeTone::Danger => (p.danger, p.danger_soft),
        };

        div()
            .id("clip-banner")
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(58.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(if is_sel { p.brand_border } else { p.border })
            .bg(if is_sel { p.row_selected_bg } else { p.surface })
            .when(!is_sel, |el| el.hover(move |st| st.bg(hover_bg)))
            .cursor_pointer()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.pointer_actually_moved(ev.position) && !this.clip_selected {
                    this.clip_selected = true;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, w, cx| {
                this.run_clipboard_action(primary.clone(), raw_primary.clone(), w, cx);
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
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text)
                                            .whitespace_nowrap()
                                            .child(s.title.clone()),
                                    )
                                    .child(status_badge(badge_lbl, badge_fg, badge_bg)),
                            )
                            .child(
                                div()
                                    .font_family(font_mono())
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(s.preview.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when_some(sec_label.zip(secondary), |el, (lbl, act)| {
                        el.child(apple_filled_btn("clip-sec", lbl, &p).on_click(cx.listener(
                            move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_action(
                                    act.clone(),
                                    raw_secondary.clone(),
                                    w,
                                    cx,
                                );
                            },
                        )))
                    })
                    .child(apple_primary_btn("clip-pri", s.primary_label, &p).on_click(
                        cx.listener({
                            let act = s.primary.clone();
                            let raw = s.raw_text.clone();
                            move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.run_clipboard_action(act.clone(), raw.clone(), w, cx);
                            }
                        }),
                    ))
                    .child(
                        with_tip(apple_icon_btn("clip-dismiss", LucideIcon::X, &p), "忽略")
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.dismiss_clipboard(w, cx);
                            })),
                    ),
            )
    }
}

fn hex_to_rgb_label(hex: &str) -> Option<String> {
    let body = hex.strip_prefix('#')?;
    let (r, g, b) = match body.len() {
        3 | 4 => {
            let expand = |i: usize| u8::from_str_radix(&body[i..=i].repeat(2), 16).ok();
            (expand(0)?, expand(1)?, expand(2)?)
        }
        6 | 8 => (
            u8::from_str_radix(&body[0..2], 16).ok()?,
            u8::from_str_radix(&body[2..4], 16).ok()?,
            u8::from_str_radix(&body[4..6], 16).ok()?,
        ),
        _ => return None,
    };
    Some(format!("rgb({r}, {g}, {b})"))
}

fn detect_clipboard_suggestion(raw: &str) -> Option<ClipboardSuggestion> {
    if raw.len() > CLIPBOARD_MAX_BYTES {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(kind) = detect_smart_kind(trimmed).into_iter().next() {
        match kind {
            SmartMatchKind::Json => {
                return Some(ClipboardSuggestion {
                    title: format!("JSON · {}", format_bytes(trimmed.len() as u64)),
                    badge: ("剪贴板", BadgeTone::Brand),
                    preview: compact_snippet(trimmed, 56),
                    primary_label: "格式化",
                    secondary_label: None,
                    icon_name: "braces",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenJson(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::Jwt => {
                let badge = match decode_jwt(trimmed).ok().and_then(|j| j.is_expired) {
                    Some(true) => ("已过期", BadgeTone::Danger),
                    Some(false) => ("有效期内", BadgeTone::Success),
                    None => ("剪贴板", BadgeTone::Brand),
                };
                return Some(ClipboardSuggestion {
                    title: "JWT Token".into(),
                    badge,
                    preview: compact_snippet(trimmed, 48),
                    primary_label: "解析",
                    secondary_label: None,
                    icon_name: "key-round",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenJwt(trimmed.to_string()),
                    secondary: None,
                });
            }
            SmartMatchKind::TimestampSeconds(sec) => {
                let snap = timestamp::from_unix_seconds(sec)?;
                let rel = timestamp::relative_time_zh(snap.seconds, Local::now().timestamp());
                return Some(ClipboardSuggestion {
                    title: snap.local_str.clone(),
                    badge: ("剪贴板 · 秒", BadgeTone::Brand),
                    preview: format!("{trimmed} · {rel}"),
                    primary_label: "复制时间",
                    secondary_label: Some("转换工具"),
                    icon_name: "clock",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(snap.local_str),
                    secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
                });
            }
            SmartMatchKind::TimestampMillis(ms) => {
                let snap = timestamp::from_unix_millis(ms)?;
                let rel = timestamp::relative_time_zh(snap.seconds, Local::now().timestamp());
                return Some(ClipboardSuggestion {
                    title: snap.local_str.clone(),
                    badge: ("剪贴板 · 毫秒", BadgeTone::Brand),
                    preview: format!("{trimmed} · {rel}"),
                    primary_label: "复制时间",
                    secondary_label: Some("转换工具"),
                    icon_name: "clock",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(snap.local_str),
                    secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
                });
            }
            SmartMatchKind::HexColor => {
                let upper = trimmed.to_uppercase();
                let rgb_str = hex_to_rgb_label(&upper);
                let (primary_label, primary_val, sec_label, sec_act) = match rgb_str.clone() {
                    Some(rgb) => (
                        "复制 RGB",
                        rgb,
                        Some("复制 HEX"),
                        Some(ClipAction::Copy(upper.clone())),
                    ),
                    None => ("复制色值", upper.clone(), None, None),
                };
                return Some(ClipboardSuggestion {
                    title: upper.clone(),
                    badge: ("剪贴板 · 颜色", BadgeTone::Brand),
                    preview: rgb_str.unwrap_or_else(|| upper.clone()),
                    primary_label,
                    secondary_label: sec_label,
                    icon_name: "palette",
                    swatch_hex: Some(upper),
                    raw_text: raw.to_string(),
                    primary: ClipAction::Copy(primary_val),
                    secondary: sec_act,
                });
            }
            SmartMatchKind::Url => {
                return Some(ClipboardSuggestion {
                    title: "网页链接".into(),
                    badge: ("剪贴板", BadgeTone::Brand),
                    preview: compact_snippet(trimmed, 46),
                    primary_label: "打开链接",
                    secondary_label: Some("URL 编解码"),
                    icon_name: "globe",
                    swatch_hex: None,
                    raw_text: raw.to_string(),
                    primary: ClipAction::OpenUrl(trimmed.to_string()),
                    secondary: Some(ClipAction::OpenUrlEncode(trimmed.to_string())),
                });
            }
        }
    }

    // Date string like `2026-12-18` or `2026-12-18 09:30:00` -> instant Unix seconds copy
    if (8..=32).contains(&trimmed.len())
        && trimmed.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && (trimmed.contains('-') || trimmed.contains('/'))
        && !trimmed.contains('\n')
        && let Ok(snap) = timestamp::parse_date_string(trimmed)
    {
        let secs = snap.seconds.to_string();
        return Some(ClipboardSuggestion {
            title: secs.clone(),
            badge: ("剪贴板 · 日期", BadgeTone::Brand),
            preview: format!("{} → Unix 秒", snap.local_str),
            primary_label: "复制时间戳",
            secondary_label: Some("转换工具"),
            icon_name: "clock",
            swatch_hex: None,
            raw_text: raw.to_string(),
            primary: ClipAction::Copy(secs),
            secondary: Some(ClipAction::OpenTimestamp(trimmed.to_string())),
        });
    }

    if let Some(res) = calculator::evaluate_inline(trimmed) {
        return Some(ClipboardSuggestion {
            title: format!("= {}", res.value),
            badge: ("剪贴板 · 计算", BadgeTone::Brand),
            preview: compact_snippet(trimmed, 46),
            primary_label: "复制结果",
            secondary_label: None,
            icon_name: "calculator",
            swatch_hex: None,
            raw_text: raw.to_string(),
            primary: ClipAction::Copy(res.value),
            secondary: None,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{BadgeTone, CLIPBOARD_MAX_BYTES, ClipAction, detect_clipboard_suggestion};

    #[test]
    fn detects_clipboard_kinds_and_skips_plain_text() {
        let j = detect_clipboard_suggestion(r#"{"a":1,"b":"ok"}"#).unwrap();
        assert_eq!(j.icon_name, "braces");
        assert!(matches!(j.primary, ClipAction::OpenJson(_)));

        let jwt = detect_clipboard_suggestion(
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIiwiZXhwIjoxMDAwMDAwMDAwfQ.sig",
        )
        .unwrap();
        assert!(matches!(jwt.primary, ClipAction::OpenJwt(_)));
        assert_eq!(jwt.badge, ("已过期", BadgeTone::Danger));

        let ts = detect_clipboard_suggestion("1700000000").unwrap();
        assert!(matches!(ts.primary, ClipAction::Copy(_)));
        assert!(matches!(ts.secondary, Some(ClipAction::OpenTimestamp(_))));

        let date = detect_clipboard_suggestion("2026-12-18").unwrap();
        assert!(matches!(date.primary, ClipAction::Copy(_)));

        let col = detect_clipboard_suggestion("#0071e3").unwrap();
        assert_eq!(col.preview, "rgb(0, 113, 227)");
        assert_eq!(col.primary, ClipAction::Copy("rgb(0, 113, 227)".into()));
        assert_eq!(col.secondary, Some(ClipAction::Copy("#0071E3".into())));

        let url = detect_clipboard_suggestion("https://example.com/a?b=1").unwrap();
        assert!(matches!(url.primary, ClipAction::OpenUrl(_)));
        assert!(matches!(url.secondary, Some(ClipAction::OpenUrlEncode(_))));

        let calc = detect_clipboard_suggestion("(12 + 8) * 3").unwrap();
        assert_eq!(calc.primary, ClipAction::Copy("60".into()));

        assert!(detect_clipboard_suggestion("-42").is_none());
        assert!(detect_clipboard_suggestion("hello world").is_none());
        assert!(detect_clipboard_suggestion(&"a".repeat(CLIPBOARD_MAX_BYTES + 1)).is_none());
    }
}
