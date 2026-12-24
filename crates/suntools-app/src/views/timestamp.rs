use crate::state::copy_text_to_clipboard;
use crate::ui::{
    INPUT_H, Palette, SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM,
    TEXT_XS, ToastKind, ToastState, apple_filled_btn, apple_icon_btn, apple_input, apple_pill_chip,
    apple_tool_header, inline_error, readonly_line, render_toast_overlay, surface_card,
};
use chrono::{Local, TimeZone};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::timestamp::{
    TimestampSnapshot, from_unix_seconds, now_snapshot, parse_date_string, parse_unix_timestamp,
    relative_time_zh,
};

pub struct TimestampView {
    embedded: bool,
    active: bool,
    now: TimestampSnapshot,
    paused: bool,
    live_input: bool,
    render_pending: bool,
    tick_task: Option<Task<()>>,
    input: Entity<InputState>,
    converted: Result<TimestampSnapshot, String>,
    toast: ToastState,
    _sub: Subscription,
}

impl TimestampView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let now = now_snapshot();
        let init_val = initial.unwrap_or_else(|| now.seconds.to_string());
        let (live_input, converted) = convert_input(&init_val, &now);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入时间戳（可带 s、ms、us、ns，如 1500ms）或日期时间…")
                .default_value(init_val)
        });

        let sub = cx.subscribe_in(&input, window, |this, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                (this.live_input, this.converted) =
                    convert_input(&state.read(cx).value(), &this.now);
                cx.notify();
            }
        });

        input.update(cx, |s, cx| s.focus(window, cx));
        let mut view = Self {
            embedded,
            active: true,
            converted,
            now,
            paused: false,
            live_input,
            render_pending: false,
            tick_task: None,
            input,
            toast: ToastState::default(),
            _sub: sub,
        };
        view.sync_ticker(cx);
        view
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active && !self.paused {
            self.now = now_snapshot();
            if self.live_input {
                self.converted = Ok(self.now.clone());
            }
            self.render_pending = false;
        }
        self.sync_ticker(cx);
        if active {
            cx.notify();
        }
    }

    fn sync_ticker(&mut self, cx: &mut Context<Self>) {
        if self.paused || !self.active {
            self.tick_task = None;
            return;
        }
        if self.tick_task.is_some() {
            return;
        }
        self.tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_secs(1)).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        if this.paused || !this.active {
                            this.tick_task = None;
                            return false;
                        }
                        if this.embedded {
                            let visible = cx
                                .try_global::<crate::state::AppState>()
                                .is_none_or(|s| s.windows.lock().launcher_visible);
                            if !visible {
                                this.active = false;
                                this.tick_task = None;
                                return false;
                            }
                        }
                        if this.render_pending {
                            return true;
                        }
                        this.now = now_snapshot();
                        if this.live_input {
                            this.converted = Ok(this.now.clone());
                        }
                        this.render_pending = true;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn copy_value(&mut self, val: &str, cx: &mut Context<Self>) {
        let (kind, message) = match copy_text_to_clipboard(val) {
            Ok(()) => (ToastKind::Success, format!("已复制 {val}")),
            Err(_) => (ToastKind::Error, "复制失败，请重试".into()),
        };
        self.toast.show_timed(kind, message, cx, |v| &mut v.toast);
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let raw = self.current_value(cx);
        let paused = self.paused.then(|| self.now.clone());
        Box::new(move |window, cx| {
            cx.new(|cx| {
                let mut view = Self::new(Some(raw), false, window, cx);
                if let Some(now) = paused {
                    view.now = now;
                    view.paused = true;
                    view.sync_ticker(cx);
                    if view.live_input {
                        view.converted = Ok(view.now.clone());
                    }
                }
                view
            })
            .into()
        })
    }

    fn current_value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_value(&mut self, val: &str, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = val.trim();
        (self.live_input, self.converted) = convert_input(trimmed, &self.now);
        self.input
            .update(cx, |i, cx| i.set_value(trimmed.to_owned(), window, cx));
        cx.notify();
    }

    fn fill_seconds(&mut self, secs: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_snapshot(from_unix_seconds(secs), window, cx);
    }

    fn shift_days(&mut self, days: i64, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.converted.as_ref().unwrap_or(&self.now);
        self.fill_snapshot(base.shifted_seconds(days * 86_400), window, cx);
    }

    fn fill_snapshot(
        &mut self,
        snap: Option<TimestampSnapshot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(snap) = snap {
            let (value, _) = snap.unix_value();
            self.live_input = false;
            self.converted = Ok(snap);
            self.input.update(cx, |i, cx| {
                i.set_value(value, window, cx);
                i.focus(window, cx);
            });
        } else {
            self.converted = Err("时间戳超出范围".into());
        }
        cx.notify();
    }

    fn time_field(
        id: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<InputState> {
        let field =
            window.use_keyed_state(id, cx, |w, cx| InputState::new(w, cx).default_value(value));
        let state = field.read(cx);
        // A ticking field must keep the selected value until the user is done copying it.
        let selecting =
            state.focus_handle(cx).is_focused(window) && !state.selected_range().is_empty();
        if !selecting && state.value().as_str() != value {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        field
    }

    fn copy_row(
        id: &'static str,
        label: &'static str,
        value: &str,
        p: &Palette,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let field = Self::time_field(id, value, window, cx);
        let hover_bg = if compact {
            p.fill_secondary_hover
        } else {
            p.surface_hover
        };
        div()
            .id(SharedString::from(format!("ts-row-{id}")))
            .flex()
            .items_center()
            .when(compact, |el| {
                el.w(px(196.))
                    .h(px(30.))
                    .pl(px(10.))
                    .pr(px(2.))
                    .gap(px(4.))
                    .rounded(px(7.))
                    .bg(p.fill_secondary)
            })
            .when(!compact, |el| {
                el.h(px(40.))
                    .pl(px(16.))
                    .pr(px(10.))
                    .gap(px(SPACE_3))
                    .when(id != "r-sec", |el| {
                        el.border_t_1().border_color(p.border_subtle)
                    })
            })
            .hover(move |s| s.bg(hover_bg))
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(if compact { 26. } else { 116. }))
                    .text_size(px(if compact { TEXT_XS } else { TEXT_SM }))
                    .text_color(p.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .id(SharedString::from(format!("ts-output-{id}")))
                    .flex_1()
                    .min_w_0()
                    .child(
                        readonly_line(&field, label)
                            .small()
                            .text_size(px(if compact { TEXT_SM } else { TEXT_BASE }))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .when(compact, |el| el.text_right()),
                    )
                    .test_support(),
            )
            .child(
                apple_icon_btn(id, LucideIcon::Copy)
                    .tooltip(format!("复制{label}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_value(&field.read(cx).value(), cx);
                    })),
            )
    }
}

fn convert_input(raw: &str, now: &TimestampSnapshot) -> (bool, Result<TimestampSnapshot, String>) {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("now") {
        return (true, Ok(now.clone()));
    }
    let converted =
        parse_unix_timestamp(s).unwrap_or_else(|| parse_date_string(s).map_err(|e| e.to_string()));
    (false, converted)
}

impl Render for TimestampView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.paused && chrono::Utc::now().timestamp() != self.now.seconds {
            self.now = now_snapshot();
            if self.live_input {
                self.converted = Ok(self.now.clone());
            }
        }
        self.render_pending = false;
        let p = Palette::of(cx);
        let now_sec = self.now.seconds;
        let now_sec_str = now_sec.to_string();
        let now_ms_str = self.now.millis.to_string();

        // Split `2026-12-18 03:59:56 +08:00` cleanly into date+time and offset
        let (clock_main, clock_tz) = match self.now.local_str.rsplit_once(' ') {
            Some((a, b)) => (
                a.split_once('.').map_or(a, |(whole, _)| whole).to_string(),
                b.to_string(),
            ),
            None => (self.now.local_str.clone(), String::new()),
        };
        let narrow = window.viewport_size().width < px(580.);
        let clock_font = if window.viewport_size().width < px(640.) {
            22.
        } else {
            26.
        };

        let clock = Self::time_field("ts-clock", &clock_main, window, cx);

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            // Single unified 52px header
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .text_size(px(TEXT_MD + 0.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("时间戳"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .occlude()
                            .child(
                                apple_filled_btn(
                                    "pause-clk",
                                    if self.paused { "继续计时" } else { "暂停" },
                                )
                                .icon(if self.paused {
                                    LucideIcon::Play
                                } else {
                                    LucideIcon::Pause
                                })
                                .tooltip(if self.paused {
                                    "恢复实时时钟"
                                } else {
                                    "暂停实时时钟"
                                })
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.paused = !t.paused;
                                    if !t.paused {
                                        t.now = now_snapshot();
                                        if t.live_input {
                                            t.converted = Ok(t.now.clone());
                                        }
                                    }
                                    t.sync_ticker(cx);
                                    cx.notify();
                                })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("ts-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(SPACE_5 + 4.))
                    .gap(px(SPACE_4 + 2.))
                    // Hero Apple Clock Card
                    .child(
                        surface_card(&p)
                            .rounded(px(16.))
                            .p(px(if narrow { 16. } else { 22. }))
                            .child(
                                div()
                                    .flex()
                                    .when(narrow, |el| el.flex_col().items_stretch())
                                    .when(!narrow, |el| el.items_center().justify_between())
                                    .gap(px(SPACE_4))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.))
                                                    .child(div().size(px(7.)).rounded_full().bg(
                                                        if self.paused {
                                                            p.warning
                                                        } else {
                                                            p.success
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_XS))
                                                            .text_color(p.text_muted)
                                                            .child(if self.paused {
                                                                format!("已暂停 · {clock_tz}")
                                                            } else {
                                                                format!("当前时间 · {clock_tz}")
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div().id("ts-clock-text").test_support().child(
                                                    Styled::h(
                                                        readonly_line(&clock, "当前时间")
                                                            .text_size(px(clock_font))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(p.text),
                                                        px(40.),
                                                    ),
                                                ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .when(!narrow, |el| el.flex_col())
                                            .when(narrow, |el| el.flex_wrap())
                                            .flex_shrink_0()
                                            .gap(px(6.))
                                            .child(Self::copy_row(
                                                "cp-now-s",
                                                "秒",
                                                &now_sec_str,
                                                &p,
                                                true,
                                                window,
                                                cx,
                                            ))
                                            .child(Self::copy_row(
                                                "cp-now-ms",
                                                "毫秒",
                                                &now_ms_str,
                                                &p,
                                                true,
                                                window,
                                                cx,
                                            )),
                                    ),
                            ),
                    )
                    // Input + presets
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2))
                            .child(
                                apple_input("ts-input", &self.input, INPUT_H, &p)
                                    .aria_label("时间戳或日期时间")
                                    .cleanable(true)
                                    .w_full(),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap(px(SPACE_2))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.))
                                            .child(
                                                apple_pill_chip("p-now", "现在", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        let n = now_snapshot();
                                                        t.now = n.clone();
                                                        t.fill_seconds(n.seconds, w, cx);
                                                    })),
                                            )
                                            .child(
                                                apple_pill_chip("p-today", "今日 00:00", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        let today = Local::now()
                                                            .date_naive()
                                                            .and_hms_opt(0, 0, 0)
                                                            .unwrap();
                                                        let local_res =
                                                            Local.from_local_datetime(&today);
                                                        let dt = local_res
                                                            .earliest()
                                                            .or_else(|| local_res.latest())
                                                            .or_else(|| {
                                                                today
                                                                    .checked_add_signed(
                                                                        chrono::TimeDelta::hours(1),
                                                                    )
                                                                    .and_then(|next| {
                                                                        Local
                                                                            .from_local_datetime(
                                                                                &next,
                                                                            )
                                                                            .earliest()
                                                                    })
                                                            });
                                                        if let Some(dt) = dt {
                                                            t.fill_seconds(dt.timestamp(), w, cx);
                                                        }
                                                    })),
                                            )
                                            .child(
                                                apple_pill_chip("p-1d", "+1 天", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        t.shift_days(1, w, cx);
                                                    })),
                                            )
                                            .child(
                                                apple_pill_chip("p-m7d", "-7 天", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        t.shift_days(-7, w, cx);
                                                    })),
                                            ),
                                    )
                                    .when_some(self.converted.as_ref().ok().cloned(), |el, snap| {
                                        el.child(
                                            div()
                                                .text_size(px(TEXT_2XS + 0.5))
                                                .text_color(p.text_muted)
                                                .child(format!(
                                                    "相对当前：{}",
                                                    relative_time_zh(snap.seconds, now_sec)
                                                )),
                                        )
                                    }),
                            ),
                    )
                    // Results table or inline error
                    .child(match self.converted.clone() {
                        Err(err) => div().child(inline_error(err, &p)),
                        Ok(snap) => surface_card(&p)
                            .p_0()
                            .child(Self::copy_row("r-sec", "Unix 秒", &snap.seconds_text(), &p, false, window, cx))
                            .child(Self::copy_row("r-ms", "Unix 毫秒", &snap.millis_text(), &p, false, window, cx))
                            .when(snap.has_submillis(), |el| {
                                let (value, unit) = snap.unix_value();
                                let label = if unit == "微秒" { "Unix 微秒" } else { "Unix 纳秒" };
                                el.child(Self::copy_row("r-precise", label, &value, &p, false, window, cx))
                            })
                            .child(Self::copy_row("r-loc", "本地时间", &snap.local_str, &p, false, window, cx))
                            .child(Self::copy_row("r-utc", "UTC 时间", &snap.utc_str, &p, false, window, cx))
                            .child(match &snap.rfc3339 {
                                Some(text) => Self::copy_row("r-rfc", "RFC 3339", text, &p, false, window, cx).into_any_element(),
                                None => inline_error("年份超出 RFC 3339 的四位范围", &p).into_any_element(),
                            }),
                    }),
            )
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 62.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{TimestampView, from_unix_seconds};
    use crate::ui_tests::{app, check_readonly_result, render};
    use gpui_kit::{ClipboardItem, px, size, test::TestWindowExt};

    #[test]
    fn date_presets_keep_subsecond_precision_and_units() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            TimestampView::new(Some("1500ms".into()), true, w, cx)
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                assert_eq!(v.converted.as_ref().unwrap().millis_text(), "1500ms");
                v.shift_days(1, w, cx);
                assert_eq!(v.current_value(cx), "86401500ms");
                v.set_value("-1ns", w, cx);
                v.shift_days(-7, w, cx);
                assert_eq!(v.current_value(cx), "-604800000000001ns");
                assert!(
                    v.converted
                        .as_ref()
                        .unwrap()
                        .utc_str
                        .ends_with(".999999999 UTC")
                );
            });
        });
    }

    #[test]
    fn timestamp_outputs_are_readonly_and_selection_survives_ticks() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let mut v = TimestampView::new(Some("now".into()), true, w, cx);
            v.paused = true;
            v.now = from_unix_seconds(1700000000).unwrap();
            v.converted = Ok(v.now.clone());
            v
        });
        cx.simulate_resize(size(px(752.), px(640.)));
        let snap = cx.update(|_, cx| view.read(cx).now.clone());
        for (id, expected) in [
            ("ts-clock-text", snap.local_str.rsplit_once(' ').unwrap().0),
            ("ts-output-cp-now-s", "1700000000"),
            ("ts-output-cp-now-ms", "1700000000000"),
            ("ts-output-r-loc", &snap.local_str),
            ("ts-output-r-utc", &snap.utc_str),
            ("ts-output-r-rfc", snap.rfc3339.as_ref().unwrap()),
            ("ts-output-r-ms", "1700000000000"),
            ("ts-output-r-sec", "1700000000"),
        ] {
            let bounds = cx.update(|w, cx| {
                w.render_frame(cx);
                w.find(id).bounds()
            });
            if id.starts_with("ts-output-cp-now") {
                crate::ui_tests::check_readonly_at(cx, bounds.center(), expected);
            } else {
                check_readonly_result(cx, bounds, expected);
            }
        }
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.now = from_unix_seconds(1700000001).unwrap();
                v.converted = Ok(v.now.clone());
                cx.notify();
            });
            w.render_frame(cx);
            cx.write_to_clipboard(ClipboardItem::new_string("tick".into()));
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-c"
        });
        let bounds = cx.update(|w, cx| {
            assert_eq!(
                cx.read_from_clipboard().unwrap().text().unwrap(),
                "1700000000"
            );
            view.update(cx, |v, cx| {
                v.focus_input(w, cx);
                cx.notify();
            });
            w.render_frame(cx);
            w.find("ts-output-r-sec").bounds()
        });
        check_readonly_result(cx, bounds, "1700000001");
        let bounds = cx.update(|w, cx| {
            view.update(cx, |v, cx| v.fill_seconds(1700086401, w, cx));
            w.render_frame(cx);
            w.find("ts-output-r-sec").bounds()
        });
        check_readonly_result(cx, bounds, "1700086401");
    }

    #[test]
    fn ticker_stops_when_paused_or_inactive_and_resumes_when_active() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| TimestampView::new(None, true, w, cx));
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                assert!(v.tick_task.is_some());
                v.paused = true;
                v.sync_ticker(cx);
                assert!(v.tick_task.is_none());

                v.paused = false;
                v.sync_ticker(cx);
                assert!(v.tick_task.is_some());

                v.set_active(false, cx);
                assert!(v.tick_task.is_none());

                v.set_active(true, cx);
                assert!(v.tick_task.is_some());
            });
        });
    }

    #[test]
    fn narrow_viewport_stacks_clock_card_without_horizontal_overflow() {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            let mut v = TimestampView::new(Some("1700000000".into()), false, w, cx);
            v.paused = true;
            v.now = from_unix_seconds(1700000000).unwrap();
            v
        });
        cx.simulate_resize(size(px(480.), px(620.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            let clock = w.find("ts-clock-text").bounds();
            let sec = w.find("ts-output-cp-now-s").bounds();
            let ms = w.find("ts-output-cp-now-ms").bounds();
            assert!(clock.right() <= px(480.), "clock overflow: {clock:?}");
            assert!(sec.right() <= px(480.), "sec overflow: {sec:?}");
            assert!(ms.right() <= px(480.), "ms overflow: {ms:?}");
            assert!(
                sec.top() >= clock.bottom(),
                "expected compact copy rows stacked below clock: sec={sec:?} clock={clock:?}"
            );
        });
    }
}
