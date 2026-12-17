use crate::state::copy_text_to_clipboard;
use crate::ui::{
    FONT_MONO, Palette, RADIUS_ITEM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BASE, TEXT_LG,
    TEXT_SM, TEXT_XS, ToastKind, ToastState, inline_error, render_toast_overlay, section_label,
    status_badge, surface_card,
};
use chrono::{Local, TimeZone};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;
use suntools_tools::timestamp::{
    TimestampSnapshot, from_unix_millis, from_unix_seconds, now_snapshot, parse_date_string,
    relative_time_zh,
};

pub struct TimestampView {
    now: TimestampSnapshot,
    paused: bool,
    input: Entity<InputState>,
    converted: Result<TimestampSnapshot, String>,
    toast: ToastState,
    _sub: Subscription,
}

impl TimestampView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = now_snapshot();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入秒/毫秒时间戳，或日期如 2026-12-18 09:30:00")
                .default_value(now.seconds.to_string())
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

        Self {
            converted: Ok(now.clone()),
            now,
            paused: false,
            input,
            toast: ToastState::default(),
            _sub: sub,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let id = self.toast.show(ToastKind::Success, msg);
        cx.notify();
        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(2800)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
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
        let val_cp = value.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(SPACE_3))
            .py(px(10.))
            .when(!first, |el| el.border_t_1().border_color(p.border_subtle))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_3))
                    .child(
                        div()
                            .w(px(120.))
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_muted)
                            .child(label),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(value),
                    ),
            )
            .child(
                Button::new(id)
                    .ghost()
                    .xsmall()
                    .icon(LucideIcon::Copy)
                    .tooltip(format!("复制{label}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = copy_text_to_clipboard(&val_cp);
                        this.show_toast(format!("已复制 {val_cp}"), cx);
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

        div()
            .relative()
            .size_full()
            .bg(p.canvas)
            .child(
                div()
                    .id("ts-scroll")
                    .flex()
                    .flex_col()
                    .size_full()
                    .overflow_y_scroll()
                    .p(px(SPACE_4))
                    .gap(px(SPACE_4))
                    // Live clock card
                    .child(
                        surface_card(&p).child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_3))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_1))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_2))
                                                .child(section_label("当前时间", &p))
                                                .when(self.paused, |el| {
                                                    el.child(status_badge(
                                                        "已暂停",
                                                        p.warning,
                                                        p.warning_soft,
                                                    ))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .font_family(FONT_MONO)
                                                .text_size(px(TEXT_LG + 2.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(p.text)
                                                .child(self.now.local_str.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_2))
                                        .child(
                                            Button::new("pause-clk")
                                                .small()
                                                .ghost()
                                                .icon(if self.paused {
                                                    LucideIcon::Play
                                                } else {
                                                    LucideIcon::Pause
                                                })
                                                .tooltip(if self.paused {
                                                    "继续计时"
                                                } else {
                                                    "暂停计时"
                                                })
                                                .on_click(cx.listener(|t, _, _, cx| {
                                                    t.paused = !t.paused;
                                                    if !t.paused {
                                                        t.now = now_snapshot();
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("cp-now-s")
                                                .small()
                                                .outline()
                                                .label(format!("秒 {now_sec_str}"))
                                                .on_click(cx.listener({
                                                    let v = now_sec_str.clone();
                                                    move |t, _, _, cx| {
                                                        let _ = copy_text_to_clipboard(&v);
                                                        t.show_toast(format!("已复制 {v}"), cx);
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new("cp-now-ms")
                                                .small()
                                                .outline()
                                                .label(format!("毫秒 {now_ms_str}"))
                                                .on_click(cx.listener({
                                                    let v = now_ms_str.clone();
                                                    move |t, _, _, cx| {
                                                        let _ = copy_text_to_clipboard(&v);
                                                        t.show_toast(format!("已复制 {v}"), cx);
                                                    }
                                                })),
                                        ),
                                ),
                        ),
                    )
                    // Input + quick presets
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_2))
                            .child(Input::new(&self.input).cleanable(true))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_1))
                                            .child(Button::new("p-now").xsmall().ghost().label("现在").on_click(cx.listener(|t, _, w, cx| {
                                                let n = now_snapshot();
                                                t.now = n.clone();
                                                t.fill_seconds(n.seconds, w, cx);
                                            })))
                                            .child(Button::new("p-today").xsmall().ghost().label("今日 00:00").on_click(cx.listener(|t, _, w, cx| {
                                                let today = Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap();
                                                if let Some(dt) = Local.from_local_datetime(&today).earliest() {
                                                    t.fill_seconds(dt.timestamp(), w, cx);
                                                }
                                            })))
                                            .child(Button::new("p-1h").xsmall().ghost().label("+1 小时").on_click(cx.listener(|t, _, w, cx| {
                                                let base = t.converted.as_ref().map(|s| s.seconds).unwrap_or(t.now.seconds);
                                                t.fill_seconds(base + 3600, w, cx);
                                            })))
                                            .child(Button::new("p-1d").xsmall().ghost().label("+1 天").on_click(cx.listener(|t, _, w, cx| {
                                                let base = t.converted.as_ref().map(|s| s.seconds).unwrap_or(t.now.seconds);
                                                t.fill_seconds(base + 86_400, w, cx);
                                            })))
                                            .child(Button::new("p-m7d").xsmall().ghost().label("-7 天").on_click(cx.listener(|t, _, w, cx| {
                                                let base = t.converted.as_ref().map(|s| s.seconds).unwrap_or(t.now.seconds);
                                                t.fill_seconds(base - 7 * 86_400, w, cx);
                                            }))),
                                    )
                                    .when_some(self.converted.as_ref().ok().cloned(), |el, snap| {
                                        el.child(
                                            div()
                                                .text_size(px(TEXT_XS))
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
                        Ok(snap) => div()
                            .flex()
                            .flex_col()
                            .rounded(px(RADIUS_ITEM))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.surface)
                            .child(Self::copy_row("r-sec", "Unix 秒", snap.seconds.to_string(), &p, true, cx))
                            .child(Self::copy_row("r-ms", "Unix 毫秒", snap.millis.to_string(), &p, false, cx))
                            .child(Self::copy_row("r-loc", "本地时间", snap.local_str, &p, false, cx))
                            .child(Self::copy_row("r-utc", "UTC 时间", snap.utc_str, &p, false, cx))
                            .child(Self::copy_row("r-rfc", "RFC 3339", snap.rfc3339, &p, false, cx))
                            .child(Self::copy_row("r-tyo", "东京 (+09:00)", snap.tokyo_str, &p, false, cx))
                            .child(Self::copy_row("r-nyc", "纽约 (-05:00)", snap.new_york_str, &p, false, cx)),
                    }),
            )
            .when_some(self.toast.active().cloned(), |el, t| {
                el.child(render_toast_overlay(&t, 12.0, &p))
            })
    }
}
