use crate::state::copy_text_to_clipboard;
use crate::ui::{
    Palette, SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_2XS, TEXT_BASE, TEXT_MD, TEXT_SM,
    TEXT_XS, ToastKind, ToastState, apple_field_shell, apple_filled_btn, apple_icon_btn,
    apple_pill_chip, apple_tool_header, font_mono, inline_error, render_toast_overlay,
    surface_card, with_tip,
};
use chrono::{Local, TimeZone};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::timestamp::{
    TimestampSnapshot, from_unix_millis, from_unix_seconds, now_snapshot, parse_date_string,
    relative_time_zh,
};

pub struct TimestampView {
    embedded: bool,
    now: TimestampSnapshot,
    paused: bool,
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
        let converted = convert_any(&init_val);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入秒/毫秒时间戳，或日期如 2026-12-18 09:30:00…")
                .default_value(init_val)
        });

        let sub = cx.subscribe_in(&input, window, |this, state, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                let raw = state.read(cx).value().to_string();
                this.converted = convert_any(&raw);
                cx.notify();
            }
        });

        cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_secs(1)).await;
                if this
                    .update(cx, |this, cx| {
                        if !this.paused {
                            this.now = now_snapshot();
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            embedded,
            converted,
            now,
            paused: false,
            input,
            toast: ToastState::default(),
            _sub: sub,
        }
    }

    fn copy_value(&mut self, val: &str, cx: &mut Context<Self>) {
        let id = match copy_text_to_clipboard(val) {
            Ok(()) => self.toast.show(ToastKind::Success, format!("已复制 {val}")),
            Err(_) => self.toast.show(ToastKind::Error, "复制失败，请重试"),
        };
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
                }
                view
            })
            .into()
        })
    }

    fn current_value(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn set_value(&mut self, val: String, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = val.trim().to_string();
        self.input
            .update(cx, |i, cx| i.set_value(trimmed.clone(), window, cx));
        self.converted = convert_any(&trimmed);
        cx.notify();
    }

    fn fill_seconds(&mut self, secs: i64, window: &mut Window, cx: &mut Context<Self>) {
        let s = secs.to_string();
        self.input.update(cx, |i, cx| i.set_value(s, window, cx));
        self.converted = from_unix_seconds(secs).ok_or_else(|| "时间戳超出范围".into());
        cx.notify();
    }

    fn copy_row(
        id: &'static str,
        label: &'static str,
        value: String,
        p: &Palette,
        first: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let val_row = value.clone();
        let val_cp = value.clone();
        let hover_bg = p.surface_hover;
        div()
            .id(SharedString::from(format!("ts-row-{id}")))
            .flex()
            .items_center()
            .justify_between()
            .h(px(40.))
            .pl(px(16.))
            .pr(px(10.))
            .when(!first, |el| el.border_t_1().border_color(p.border_subtle))
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.copy_value(&val_row, cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_3))
                    .child(
                        div()
                            .w(px(116.))
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_muted)
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(font_mono())
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(value),
                    ),
            )
            .child(
                with_tip(
                    apple_icon_btn(id, LucideIcon::Copy, p),
                    format!("复制{label}"),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_value(&val_cp, cx);
                })),
            )
    }
}

fn convert_any(raw: &str) -> Result<TimestampSnapshot, String> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("now") {
        return Ok(now_snapshot());
    }
    if let Ok(n) = s.parse::<i64>() {
        if s.trim_start_matches('-').len() >= 12 {
            return from_unix_millis(n).ok_or_else(|| "毫秒时间戳超出范围".into());
        }
        return from_unix_seconds(n).ok_or_else(|| "秒级时间戳超出范围".into());
    }
    parse_date_string(s).map_err(|e| e.to_string())
}

impl Render for TimestampView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let now_sec = self.now.seconds;
        let now_sec_str = now_sec.to_string();
        let now_ms_str = self.now.millis.to_string();
        let _ = SPACE_1;

        // Split `2026-12-18 03:59:56 +08:00` cleanly into date+time and offset
        let (clock_main, clock_tz) = match self.now.local_str.rsplit_once(' ') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (self.now.local_str.clone(), String::new()),
        };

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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                apple_filled_btn(
                                    "pause-clk",
                                    if self.paused { "继续计时" } else { "暂停" },
                                    &p,
                                )
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.paused = !t.paused;
                                    if !t.paused {
                                        t.now = now_snapshot();
                                    }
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
                            .p(px(22.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_4))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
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
                                                div()
                                                    .font_family(font_mono())
                                                    .text_size(px(28.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(p.text)
                                                    .child(clock_main),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.))
                                            .child(
                                                div()
                                                    .id("cp-now-s")
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .w(px(196.))
                                                    .h(px(30.))
                                                    .px(px(12.))
                                                    .rounded(px(7.))
                                                    .bg(p.fill_secondary)
                                                    .hover({
                                                        let h = p.fill_secondary_hover;
                                                        move |s| s.bg(h)
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener({
                                                        let v = now_sec_str.clone();
                                                        move |t, _, _, cx| {
                                                            t.copy_value(&v,cx);
                                                        }
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_XS))
                                                            .text_color(p.text_muted)
                                                            .child("秒"),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(font_mono())
                                                            .text_size(px(TEXT_SM))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(p.text)
                                                            .child(now_sec_str),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("cp-now-ms")
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .w(px(196.))
                                                    .h(px(30.))
                                                    .px(px(12.))
                                                    .rounded(px(7.))
                                                    .bg(p.fill_secondary)
                                                    .hover({
                                                        let h = p.fill_secondary_hover;
                                                        move |s| s.bg(h)
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener({
                                                        let v = now_ms_str.clone();
                                                        move |t, _, _, cx| {
                                                            t.copy_value(&v,cx);
                                                        }
                                                    }))
                                                    .child(
                                                        div()
                                                            .text_size(px(TEXT_XS))
                                                            .text_color(p.text_muted)
                                                            .child("毫秒"),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(font_mono())
                                                            .text_size(px(TEXT_SM))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(p.text)
                                                            .child(now_ms_str),
                                                    ),
                                            ),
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
                                apple_field_shell(&p)
                                    .h(px(36.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .child(
                                        div().flex_1().child(
                                            Input::new(&self.input)
                                                .small()
                                                .appearance(false)
                                                .cleanable(true),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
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
                                                        if let Some(dt) =
                                                            Local.from_local_datetime(&today).earliest()
                                                        {
                                                            t.fill_seconds(dt.timestamp(), w, cx);
                                                        }
                                                    })),
                                            )
                                            .child(
                                                apple_pill_chip("p-1d", "+1 天", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        let base = t
                                                            .converted
                                                            .as_ref()
                                                            .map(|s| s.seconds)
                                                            .unwrap_or(t.now.seconds);
                                                        t.fill_seconds(base + 86_400, w, cx);
                                                    })),
                                            )
                                            .child(
                                                apple_pill_chip("p-m7d", "-7 天", false, &p)
                                                    .on_click(cx.listener(|t, _, w, cx| {
                                                        let base = t
                                                            .converted
                                                            .as_ref()
                                                            .map(|s| s.seconds)
                                                            .unwrap_or(t.now.seconds);
                                                        t.fill_seconds(base - 7 * 86_400, w, cx);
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
                            .child(Self::copy_row(
                                "r-sec",
                                "Unix 秒",
                                snap.seconds.to_string(),
                                &p,
                                true,
                                cx,
                            ))
                            .child(Self::copy_row(
                                "r-ms",
                                "Unix 毫秒",
                                snap.millis.to_string(),
                                &p,
                                false,
                                cx,
                            ))
                            .child(Self::copy_row("r-loc", "本地时间", snap.local_str, &p, false, cx))
                            .child(Self::copy_row("r-utc", "UTC 时间", snap.utc_str, &p, false, cx))
                            .child(Self::copy_row("r-rfc", "RFC 3339", snap.rfc3339, &p, false, cx)),
                    }),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 62.0, &p))
            })
    }
}
