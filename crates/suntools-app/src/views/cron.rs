use crate::state::copy_text_to_clipboard;
use crate::ui::{
    CONTROL_H, EmptyState, EmptyStateSize, INPUT_H, Palette, RADIUS_CONTROL, RADIUS_ITEM, SPACE_1,
    SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_2XS, TEXT_MD, TEXT_SM, TEXT_XS, ToastKind, ToastState,
    apple_filled_btn, apple_ghost_btn, apple_icon_btn, apple_input, apple_pill_chip,
    apple_primary_btn, apple_tool_header, font_mono, inline_error, readonly_line,
    render_toast_overlay, section_label, status_badge, surface_card, tool_header_h,
};
use chrono::{Local, Utc};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;
use suntools_tools::cron::{
    CronBuilder, CronFieldKind, CronSchedule, FieldRule, PRESETS, format_run_local, format_run_utc,
};
use suntools_tools::timestamp::relative_time_zh;

const DEFAULT_CRON: &str = "0 9 * * 1-5";
const DOW_SHORT: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

struct StepperSpec {
    id_prefix: &'static str,
    label: &'static str,
    value: u32,
    min: u32,
    max: u32,
    display: String,
}

pub struct CronView {
    embedded: bool,
    expr_input: Entity<InputState>,
    suppress_change: bool,
    parsed: Result<CronSchedule, String>,
    builder: CronBuilder,
    active_field: CronFieldKind,
    use_utc: bool,
    run_count: usize,
    cached_runs: Vec<(String, String)>,
    runs_computed_sec: i64,
    toast: ToastState,
    _sub: Subscription,
}

impl CronView {
    pub fn is_composing(&self, cx: &App) -> bool {
        self.expr_input.read(cx).is_composing()
    }

    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let init_expr = initial
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_CRON.to_owned());

        let expr_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入 5 位 Linux 或 6/7 位 Spring/Quartz Cron（如 0 9 * * 1-5）…")
                .default_value(init_expr.clone())
        });

        let sub = cx.subscribe_in(
            &expr_input,
            window,
            |this, state, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) && !this.suppress_change {
                    let raw = state.read(cx).value().to_string();
                    this.parse_from_text(&raw);
                    cx.notify();
                }
            },
        );

        expr_input.update(cx, |s, cx| s.focus(window, cx));

        let mut view = Self {
            embedded,
            expr_input,
            suppress_change: false,
            parsed: Err(String::new()),
            builder: CronBuilder::default(),
            active_field: CronFieldKind::Minute,
            use_utc: false,
            run_count: 10,
            cached_runs: Vec::new(),
            runs_computed_sec: i64::MIN,
            toast: ToastState::default(),
            _sub: sub,
        };
        view.parse_from_text(&init_expr);
        view
    }

    pub fn set_expression(&mut self, val: &str, window: &mut Window, cx: &mut Context<Self>) {
        let trimmed = val.trim();
        let target = if trimmed.is_empty() {
            DEFAULT_CRON
        } else {
            trimmed
        };
        self.suppress_change = true;
        self.expr_input.update(cx, |s, cx| {
            s.set_value(target.to_owned(), window, cx);
            s.focus(window, cx);
        });
        self.suppress_change = false;
        self.parse_from_text(target);
        cx.notify();
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.expr_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let expr = self.expr_input.read(cx).value().to_string();
        let use_utc = self.use_utc;
        let run_count = self.run_count;
        let active_field = self.active_field;
        Box::new(move |window, cx| {
            cx.new(|cx| {
                let mut view = Self::new(Some(expr), false, window, cx);
                view.use_utc = use_utc;
                view.run_count = run_count;
                view.active_field = active_field;
                view.recompute_runs(true);
                view
            })
            .into()
        })
    }

    fn parse_from_text(&mut self, raw: &str) {
        self.parsed = CronSchedule::parse(raw);
        if let Ok(sched) = &self.parsed {
            self.builder.sync_from_schedule(sched);
            if !self.builder.six_field && self.active_field == CronFieldKind::Second {
                self.active_field = CronFieldKind::Minute;
            }
        }
        self.recompute_runs(true);
    }

    fn apply_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expr = self.builder.to_expression();
        self.suppress_change = true;
        self.expr_input
            .update(cx, |s, cx| s.set_value(expr.clone(), window, cx));
        self.suppress_change = false;
        self.parsed = CronSchedule::parse(&expr);
        self.recompute_runs(true);
        cx.notify();
    }

    fn switch_format(&mut self, six_field: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.builder.six_field == six_field {
            return;
        }
        let next_expr = if let Ok(sched) = &self.parsed {
            sched.convert_to_six_field(six_field)
        } else {
            self.builder.six_field = six_field;
            self.builder.to_expression()
        };
        if !six_field && self.active_field == CronFieldKind::Second {
            self.active_field = CronFieldKind::Minute;
        }
        self.set_expression(&next_expr, window, cx);
    }

    fn recompute_runs(&mut self, force: bool) {
        let now_sec = Utc::now().timestamp();
        if !force && self.runs_computed_sec == now_sec {
            return;
        }
        self.runs_computed_sec = now_sec;
        let Ok(sched) = &self.parsed else {
            self.cached_runs.clear();
            return;
        };
        if self.use_utc {
            let now = Utc::now();
            self.cached_runs = sched
                .next_runs_utc(now, self.run_count)
                .into_iter()
                .map(|dt| {
                    let rel = relative_time_zh(dt.timestamp(), now.timestamp());
                    (format_run_utc(dt), rel)
                })
                .collect();
        } else {
            let now = Local::now();
            self.cached_runs = sched
                .next_runs_local(now, self.run_count)
                .into_iter()
                .map(|dt| {
                    let rel = relative_time_zh(dt.timestamp(), now.timestamp());
                    (format_run_local(dt), rel)
                })
                .collect();
        }
    }

    fn copy_text(&mut self, value: &str, label: &str, cx: &mut Context<Self>) {
        let (kind, msg) = match copy_text_to_clipboard(value) {
            Ok(()) => (ToastKind::Success, format!("已复制{label}")),
            Err(_) => (ToastKind::Error, "复制失败，请重试".into()),
        };
        self.toast.show_timed(kind, msg, cx, |v| &mut v.toast);
    }

    fn sync_readonly_field(
        id: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<InputState> {
        let field =
            window.use_keyed_state(id, cx, |w, cx| InputState::new(w, cx).default_value(value));
        let state = field.read(cx);
        let selecting =
            state.focus_handle(cx).is_focused(window) && !state.selected_range().is_empty();
        if !selecting && state.value().as_str() != value {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        field
    }

    fn value_label(kind: CronFieldKind, val: u32) -> String {
        match kind {
            CronFieldKind::DayOfWeek => DOW_SHORT.get(val as usize).copied().unwrap_or("?").into(),
            CronFieldKind::Month => format!("{val}月"),
            CronFieldKind::Second | CronFieldKind::Minute | CronFieldKind::Hour => {
                format!("{val:02}")
            }
            _ => val.to_string(),
        }
    }

    fn render_stepper(
        spec: StepperSpec,
        p: &Palette,
        on_change: impl Fn(&mut Self, u32, &mut Window, &mut Context<Self>) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let StepperSpec {
            id_prefix,
            label,
            value,
            min,
            max,
            display,
        } = spec;
        let dec = value.saturating_sub(1).max(min);
        let inc = value.saturating_add(1).min(max);
        div()
            .flex()
            .items_center()
            .gap(px(SPACE_2))
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(p.text_muted)
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_CONTROL))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.field_bg)
                    .p(px(2.))
                    .gap(px(2.))
                    .child(
                        apple_icon_btn(
                            SharedString::from(format!("{id_prefix}-dec")),
                            LucideIcon::Minus,
                        )
                        .size(px(22.))
                        .tooltip(format!("减少{label}"))
                        .on_click(cx.listener(move |t, _, w, cx| {
                            if value > min {
                                on_change(t, dec, w, cx);
                            }
                        })),
                    )
                    .child(
                        div()
                            .min_w(px(40.))
                            .px(px(6.))
                            .text_center()
                            .font_family(font_mono())
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text)
                            .child(display),
                    )
                    .child(
                        apple_icon_btn(
                            SharedString::from(format!("{id_prefix}-inc")),
                            LucideIcon::Plus,
                        )
                        .size(px(22.))
                        .tooltip(format!("增加{label}"))
                        .on_click(cx.listener(move |t, _, w, cx| {
                            if value < max {
                                on_change(t, inc, w, cx);
                            }
                        })),
                    ),
            )
    }

    fn render_builder_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut fields = Vec::with_capacity(6);
        if self.builder.six_field {
            fields.push(CronFieldKind::Second);
        }
        fields.extend([
            CronFieldKind::Minute,
            CronFieldKind::Hour,
            CronFieldKind::DayOfMonth,
            CronFieldKind::Month,
            CronFieldKind::DayOfWeek,
        ]);

        let active = self.active_field;
        let (min, max) = active.bounds();
        let current_rule = self.builder.field(active).clone();
        let is_dom = active == CronFieldKind::DayOfMonth;
        let is_dow = active == CronFieldKind::DayOfWeek;
        let supports_unspec = self.builder.six_field && (is_dom || is_dow);

        let mode_id = match &current_rule {
            FieldRule::Every => "every",
            FieldRule::Unspecified => "unspec",
            FieldRule::Step { .. } => "step",
            FieldRule::Range { .. } => "range",
            FieldRule::Specific(_) => "specific",
            FieldRule::LastDay => "last",
        };

        let every_label = match active {
            CronFieldKind::Second => "每秒 (*)",
            CronFieldKind::Minute => "每分钟 (*)",
            CronFieldKind::Hour => "每小时 (*)",
            CronFieldKind::DayOfMonth => "每天 (*)",
            CronFieldKind::Month => "每月 (*)",
            CronFieldKind::DayOfWeek => "每天 (*)",
            CronFieldKind::Year => "每年 (*)",
        };

        let mut mode_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                apple_pill_chip("cron-mode-every", every_label, mode_id == "every", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        t.builder.set_field(active, FieldRule::Every);
                        t.apply_builder(w, cx);
                    }),
                ),
            )
            .child(
                apple_pill_chip("cron-mode-step", "周期间隔", mode_id == "step", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        let default_step = match active {
                            CronFieldKind::Second | CronFieldKind::Minute => 5,
                            CronFieldKind::Hour => 2,
                            _ => 2,
                        };
                        t.builder.set_field(
                            active,
                            FieldRule::Step {
                                start: min,
                                step: default_step,
                            },
                        );
                        t.apply_builder(w, cx);
                    }),
                ),
            )
            .child(
                apple_pill_chip("cron-mode-range", "区间范围", mode_id == "range", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        let (s, e) = match active {
                            CronFieldKind::Hour => (9, 18),
                            CronFieldKind::DayOfWeek => (1, 5),
                            CronFieldKind::Month => (1, 6),
                            _ => (min, (min + 5).min(max)),
                        };
                        t.builder
                            .set_field(active, FieldRule::Range { start: s, end: e });
                        t.apply_builder(w, cx);
                    }),
                ),
            )
            .child(
                apple_pill_chip("cron-mode-spec", "指定值", mode_id == "specific", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        let init = match active {
                            CronFieldKind::Hour => 9,
                            CronFieldKind::DayOfWeek => 1,
                            _ => min,
                        };
                        t.builder
                            .set_field(active, FieldRule::Specific(BTreeSet::from([init])));
                        t.apply_builder(w, cx);
                    }),
                ),
            );

        if is_dom {
            mode_bar = mode_bar.child(
                apple_pill_chip("cron-mode-last", "月末 (L)", mode_id == "last", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        t.builder.set_field(active, FieldRule::LastDay);
                        t.apply_builder(w, cx);
                    }),
                ),
            );
        }
        if supports_unspec {
            mode_bar = mode_bar.child(
                apple_pill_chip("cron-mode-unspec", "不指定 (?)", mode_id == "unspec", p).on_click(
                    cx.listener(move |t, _, w, cx| {
                        t.builder.set_field(active, FieldRule::Unspecified);
                        t.apply_builder(w, cx);
                    }),
                ),
            );
        }

        let rule_body: Div = match current_rule {
            FieldRule::Every => div()
                .text_size(px(TEXT_SM))
                .text_color(p.text_secondary)
                .child(format!(
                    "匹配「{}」字段的每一个有效值（{}）。",
                    active.label(),
                    active.range_hint()
                )),
            FieldRule::Unspecified => div()
                .text_size(px(TEXT_SM))
                .text_color(p.text_secondary)
                .child("不指定此字段（6 位 Spring/Quartz 中用于与另一日期字段互斥）。"),
            FieldRule::LastDay => div()
                .text_size(px(TEXT_SM))
                .text_color(p.text_secondary)
                .child("在每月最后一天触发，自动适配 28 / 29 / 30 / 31 日（含闰年 2 月 29 日）。"),
            FieldRule::Step { start, step } => {
                let quick_steps: &[u32] = match active {
                    CronFieldKind::Second | CronFieldKind::Minute => &[2, 5, 10, 15, 20, 30],
                    CronFieldKind::Hour => &[2, 3, 4, 6, 8, 12],
                    CronFieldKind::DayOfMonth => &[2, 3, 5, 7, 10],
                    CronFieldKind::Month => &[2, 3, 4, 6],
                    _ => &[2, 3],
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_3))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_4))
                            .child(Self::render_stepper(
                                StepperSpec {
                                    id_prefix: "cron-step-start",
                                    label: "起始",
                                    value: start,
                                    min,
                                    max,
                                    display: Self::value_label(active, start),
                                },
                                p,
                                move |t, next, w, cx| {
                                    t.builder
                                        .set_field(active, FieldRule::Step { start: next, step });
                                    t.apply_builder(w, cx);
                                },
                                cx,
                            ))
                            .child(Self::render_stepper(
                                StepperSpec {
                                    id_prefix: "cron-step-val",
                                    label: "间隔",
                                    value: step,
                                    min: 1,
                                    max: (max - min + 1).max(1),
                                    display: format!("{step}"),
                                },
                                p,
                                move |t, next, w, cx| {
                                    t.builder
                                        .set_field(active, FieldRule::Step { start, step: next });
                                    t.apply_builder(w, cx);
                                },
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .child("常用间隔"),
                            )
                            .children(quick_steps.iter().copied().map(|s| {
                                apple_pill_chip(
                                    SharedString::from(format!("cron-qstep-{s}")),
                                    format!("每 {s} {}", active.label()),
                                    start == min && step == s,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |t, _, w, cx| {
                                        t.builder.set_field(
                                            active,
                                            FieldRule::Step {
                                                start: min,
                                                step: s,
                                            },
                                        );
                                        t.apply_builder(w, cx);
                                    },
                                ))
                            })),
                    )
            }
            FieldRule::Range { start, end } => {
                let mut box_div = div().flex().flex_col().gap(px(SPACE_3)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(SPACE_4))
                        .child(Self::render_stepper(
                            StepperSpec {
                                id_prefix: "cron-rng-start",
                                label: "从",
                                value: start,
                                min,
                                max: end,
                                display: Self::value_label(active, start),
                            },
                            p,
                            move |t, next, w, cx| {
                                t.builder.set_field(
                                    active,
                                    FieldRule::Range {
                                        start: next,
                                        end: end.max(next),
                                    },
                                );
                                t.apply_builder(w, cx);
                            },
                            cx,
                        ))
                        .child(Self::render_stepper(
                            StepperSpec {
                                id_prefix: "cron-rng-end",
                                label: "至",
                                value: end,
                                min: start,
                                max,
                                display: Self::value_label(active, end),
                            },
                            p,
                            move |t, next, w, cx| {
                                t.builder.set_field(
                                    active,
                                    FieldRule::Range {
                                        start: start.min(next),
                                        end: next,
                                    },
                                );
                                t.apply_builder(w, cx);
                            },
                            cx,
                        )),
                );
                if active == CronFieldKind::DayOfWeek {
                    box_div = box_div.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                apple_pill_chip(
                                    "cron-dow-workday",
                                    "工作日（周一至周五）",
                                    start == 1 && end == 5,
                                    p,
                                )
                                .on_click(cx.listener(
                                    |t, _, w, cx| {
                                        t.builder.set_field(
                                            CronFieldKind::DayOfWeek,
                                            FieldRule::Range { start: 1, end: 5 },
                                        );
                                        t.apply_builder(w, cx);
                                    },
                                )),
                            )
                            .child(
                                apple_pill_chip("cron-dow-weekend", "周末（周六、周日）", false, p)
                                    .on_click(cx.listener(|t, _, w, cx| {
                                        t.builder.set_field(
                                            CronFieldKind::DayOfWeek,
                                            FieldRule::Specific(BTreeSet::from([0, 6])),
                                        );
                                        t.apply_builder(w, cx);
                                    })),
                            ),
                    );
                } else if active == CronFieldKind::Hour {
                    box_div = box_div.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                apple_pill_chip(
                                    "cron-hr-work",
                                    "工作时间（09–18）",
                                    start == 9 && end == 18,
                                    p,
                                )
                                .on_click(cx.listener(
                                    |t, _, w, cx| {
                                        t.builder.set_field(
                                            CronFieldKind::Hour,
                                            FieldRule::Range { start: 9, end: 18 },
                                        );
                                        t.apply_builder(w, cx);
                                    },
                                )),
                            )
                            .child(
                                apple_pill_chip(
                                    "cron-hr-day",
                                    "白天（08–22）",
                                    start == 8 && end == 22,
                                    p,
                                )
                                .on_click(cx.listener(
                                    |t, _, w, cx| {
                                        t.builder.set_field(
                                            CronFieldKind::Hour,
                                            FieldRule::Range { start: 8, end: 22 },
                                        );
                                        t.apply_builder(w, cx);
                                    },
                                )),
                            ),
                    );
                }
                box_div
            }
            FieldRule::Specific(selected) => {
                // Order Monday..Sunday on weekday picker for natural Chinese reading.
                let ordered: Vec<u32> = if active == CronFieldKind::DayOfWeek {
                    vec![1, 2, 3, 4, 5, 6, 0]
                } else {
                    (min..=max).collect()
                };
                let chip_w = match active {
                    CronFieldKind::DayOfWeek | CronFieldKind::Month => 46.,
                    _ => 32.,
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_2))
                    .child(div().flex().flex_wrap().gap(px(SPACE_1)).children(
                        ordered.into_iter().map(|val| {
                            let is_on = selected.contains(&val);
                            let sel_clone = selected.clone();
                            apple_pill_chip(
                                SharedString::from(format!("cron-val-{}-{val}", active.label())),
                                Self::value_label(active, val),
                                is_on,
                                p,
                            )
                            .min_w(px(chip_w))
                            .px(px(6.))
                            .font_family(
                                if matches!(active, CronFieldKind::DayOfWeek | CronFieldKind::Month)
                                {
                                    crate::ui::font_sans()
                                } else {
                                    font_mono()
                                },
                            )
                            .on_click(cx.listener(
                                move |t, _, w, cx| {
                                    let mut next = sel_clone.clone();
                                    if !next.remove(&val) {
                                        next.insert(val);
                                    }
                                    let rule = if next.is_empty() {
                                        FieldRule::Every
                                    } else {
                                        FieldRule::Specific(next)
                                    };
                                    t.builder.set_field(active, rule);
                                    t.apply_builder(w, cx);
                                },
                            ))
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TEXT_2XS))
                                    .text_color(p.text_muted)
                                    .child(format!("已选 {} 项（点击切换）", selected.len())),
                            )
                            .child(apple_ghost_btn("cron-spec-reset", "改为通配 (*)").on_click(
                                cx.listener(move |t, _, w, cx| {
                                    t.builder.set_field(active, FieldRule::Every);
                                    t.apply_builder(w, cx);
                                }),
                            )),
                    )
            }
        };

        surface_card(p)
            .flex_1()
            .min_w_0()
            .gap(px(SPACE_3))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("可视化生成器", p))
                    .child(
                        div()
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_muted)
                            .child("修改任意字段实时同步表达式"),
                    ),
            )
            // Field selector tab bar
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(fields.into_iter().map(|kind| {
                        let is_active = kind == active;
                        let tok = self.builder.field(kind).to_token(kind);
                        let label = format!("{} · {tok}", kind.label());
                        apple_pill_chip(
                            SharedString::from(format!("cron-tab-{}", kind.label())),
                            label,
                            is_active,
                            p,
                        )
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.active_field = kind;
                            cx.notify();
                        }))
                    })),
            )
            .child(mode_bar)
            .child(
                div()
                    .p(px(SPACE_3))
                    .rounded(px(RADIUS_ITEM))
                    .bg(p.fill_tertiary)
                    .border_1()
                    .border_color(p.border_subtle)
                    .child(rule_body),
            )
    }

    fn render_runs_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut card = surface_card(p).flex_1().min_w_0().gap(px(SPACE_3)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .child(section_label("未来触发时间", p))
                        .child(status_badge(
                            if self.use_utc { "UTC" } else { "本地" },
                            p.text_secondary,
                            p.fill_secondary,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .children([5usize, 10, 20].into_iter().map(|cnt| {
                            apple_pill_chip(
                                SharedString::from(format!("cron-cnt-{cnt}")),
                                format!("{cnt} 条"),
                                self.run_count == cnt,
                                p,
                            )
                            .px(px(7.))
                            .on_click(cx.listener(
                                move |t, _, _, cx| {
                                    if t.run_count != cnt {
                                        t.run_count = cnt;
                                        t.recompute_runs(true);
                                        cx.notify();
                                    }
                                },
                            ))
                        }))
                        .when(!self.cached_runs.is_empty(), |el| {
                            let all_text = self
                                .cached_runs
                                .iter()
                                .map(|(ts, _)| ts.as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            el.child(apple_ghost_btn("cron-copy-all-runs", "复制全部").on_click(
                                cx.listener(move |t, _, _, cx| {
                                    t.copy_text(&all_text, "全部触发时间", cx);
                                }),
                            ))
                        }),
                ),
        );

        if self.parsed.is_err() {
            card = card.child(
                EmptyState::new(
                    EmptyStateSize::Page,
                    LucideIcon::CalendarClock,
                    "等待有效 Cron 表达式",
                )
                .description("输入表达式或使用左侧生成器，即可预览未来触发时间")
                .render(p),
            );
            return card;
        }

        if self.cached_runs.is_empty() {
            card = card.child(
                EmptyState::new(
                    EmptyStateSize::Page,
                    LucideIcon::CalendarClock,
                    "未来 100 年内无匹配日期",
                )
                .description("请检查日期/月份/年份约束（例如 2 月不存在 31 日）")
                .render(p),
            );
            return card;
        }

        const RUN_IDS: [&str; 20] = [
            "cron-run-0",
            "cron-run-1",
            "cron-run-2",
            "cron-run-3",
            "cron-run-4",
            "cron-run-5",
            "cron-run-6",
            "cron-run-7",
            "cron-run-8",
            "cron-run-9",
            "cron-run-10",
            "cron-run-11",
            "cron-run-12",
            "cron-run-13",
            "cron-run-14",
            "cron-run-15",
            "cron-run-16",
            "cron-run-17",
            "cron-run-18",
            "cron-run-19",
        ];

        let hover_bg = p.surface_hover;
        let mut rows = div()
            .flex()
            .flex_col()
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(p.border_subtle)
            .overflow_hidden();

        for (idx, (ts, rel)) in self.cached_runs.iter().take(RUN_IDS.len()).enumerate() {
            let field = Self::sync_readonly_field(RUN_IDS[idx], ts, window, cx);
            let ts_copy = ts.clone();
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("cron-run-row-{idx}")))
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(SPACE_2))
                    .when(idx > 0, |el| el.border_t_1().border_color(p.border_subtle))
                    .hover(move |s| s.bg(hover_bg))
                    .child(
                        div()
                            .w(px(24.))
                            .flex_shrink_0()
                            .font_family(font_mono())
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_placeholder)
                            .child(format!("#{}", idx + 1)),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("cron-run-val-{idx}")))
                            .flex_1()
                            .min_w_0()
                            .child(
                                readonly_line(&field, "触发时间")
                                    .small()
                                    .font_family(font_mono())
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.text),
                            )
                            .test_support(),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(TEXT_2XS))
                            .text_color(p.text_muted)
                            .whitespace_nowrap()
                            .child(rel.clone()),
                    )
                    .child(
                        apple_icon_btn(
                            SharedString::from(format!("cron-run-cp-{idx}")),
                            LucideIcon::Copy,
                        )
                        .size(px(22.))
                        .tooltip("复制此触发时间")
                        .on_click(cx.listener(move |t, _, _, cx| {
                            t.copy_text(&ts_copy, "触发时间", cx);
                        })),
                    ),
            );
        }

        card.child(rows)
    }
}

impl Render for CronView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.recompute_runs(false);
        let p = Palette::of(cx);
        let narrow = window.viewport_size().width < px(680.);
        let current_expr = self.expr_input.read(cx).value().to_string();
        let current_expr_trimmed = current_expr.trim().to_owned();

        let format_badge = match &self.parsed {
            Ok(sched) => Some(status_badge(
                sched.format().label(),
                p.brand_text,
                p.brand_soft,
            )),
            Err(_) => None,
        };

        let summary_field = self.parsed.as_ref().ok().map(|sched| {
            Self::sync_readonly_field("cron-summary-out", sched.description_zh(), window, cx)
        });

        let next_rel_badge = self
            .cached_runs
            .first()
            .map(|(_, rel)| status_badge(format!("下次：{rel}"), p.success, p.success_soft));

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            // Unified header
            .child(
                apple_tool_header(self.embedded, &p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_2))
                            .child(
                                div()
                                    .text_size(px(TEXT_MD))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text)
                                    .child("Cron 表达式"),
                            )
                            .when_some(format_badge, |el, b| el.child(b)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .occlude()
                            .child(
                                apple_pill_chip("cron-fmt-5", "5 位", !self.builder.six_field, &p)
                                    .tooltip("切换为标准 5 位 Linux / Crontab 格式")
                                    .on_click(cx.listener(|t, _, w, cx| {
                                        t.switch_format(false, w, cx);
                                    })),
                            )
                            .child(
                                apple_pill_chip("cron-fmt-6", "6 位", self.builder.six_field, &p)
                                    .tooltip("切换为 6 位 Spring / Quartz（含秒）格式")
                                    .on_click(cx.listener(|t, _, w, cx| {
                                        t.switch_format(true, w, cx);
                                    })),
                            )
                            .child(
                                apple_filled_btn(
                                    "cron-tz-toggle",
                                    if self.use_utc { "UTC" } else { "本地时区" },
                                )
                                .icon(LucideIcon::Globe)
                                .tooltip("切换未来执行时间的计算时区（本地 / UTC）")
                                .on_click(cx.listener(|t, _, _, cx| {
                                    t.use_utc = !t.use_utc;
                                    t.recompute_runs(true);
                                    cx.notify();
                                })),
                            )
                            .child(
                                apple_primary_btn("cron-copy-expr", "复制表达式")
                                    .icon(LucideIcon::Copy)
                                    .on_click(cx.listener(move |t, _, _, cx| {
                                        let v = t.expr_input.read(cx).value().trim().to_owned();
                                        if v.is_empty() {
                                            t.toast.show_timed(
                                                ToastKind::Info,
                                                "表达式为空",
                                                cx,
                                                |v| &mut v.toast,
                                            );
                                        } else {
                                            t.copy_text(&v, " Cron 表达式", cx);
                                        }
                                    })),
                            ),
                    ),
            )
            // Main scrollable body
            .child(
                div()
                    .id("cron-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(SPACE_5))
                    .gap(px(SPACE_4))
                    // Hero Expression + Human Summary + Field Breakdown Card
                    .child(
                        surface_card(&p)
                            .gap(px(SPACE_3))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            apple_input(
                                                "cron-expr-input",
                                                &self.expr_input,
                                                INPUT_H + 4.,
                                                &p,
                                            )
                                            .font_family(font_mono())
                                            .text_size(px(TEXT_MD)),
                                        ),
                                    )
                                    .child(
                                        apple_icon_btn("cron-clear", LucideIcon::X)
                                            .size(px(CONTROL_H + 4.))
                                            .tooltip("清空表达式")
                                            .on_click(cx.listener(|t, _, w, cx| {
                                                t.suppress_change = true;
                                                t.expr_input.update(cx, |s, cx| {
                                                    s.set_value("", w, cx);
                                                    s.focus(w, cx);
                                                });
                                                t.suppress_change = false;
                                                t.parse_from_text("");
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .when_some(summary_field, |el, s_field| {
                                let desc_copy = s_field.read(cx).value().to_string();
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_3))
                                        .px(px(SPACE_3))
                                        .py(px(SPACE_2))
                                        .rounded(px(RADIUS_ITEM))
                                        .bg(p.brand_soft)
                                        .border_1()
                                        .border_color(p.brand_border)
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_1()
                                                .min_w_0()
                                                .gap(px(SPACE_2))
                                                .child(
                                                    Icon::new(LucideIcon::CalendarClock)
                                                        .size(px(16.))
                                                        .flex_shrink_0()
                                                        .text_color(p.brand_text),
                                                )
                                                .child(
                                                    div()
                                                        .id("cron-human-summary")
                                                        .flex_1()
                                                        .min_w_0()
                                                        .child(
                                                            readonly_line(&s_field, "语义说明")
                                                                .small()
                                                                .text_size(px(TEXT_MD))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(p.text),
                                                        )
                                                        .test_support(),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .when_some(next_rel_badge, |e, b| e.child(b))
                                                .child(
                                                    apple_icon_btn(
                                                        "cron-copy-desc",
                                                        LucideIcon::Copy,
                                                    )
                                                    .tooltip("复制中文说明")
                                                    .on_click(cx.listener(move |t, _, _, cx| {
                                                        t.copy_text(&desc_copy, "中文说明", cx);
                                                    })),
                                                ),
                                        ),
                                )
                            })
                            .when_else(
                                self.parsed.is_ok(),
                                |el| {
                                    let Ok(sched) = &self.parsed else {
                                        return el;
                                    };
                                    let hover_bg = p.fill_secondary;
                                    let active_border = p.brand_border;
                                    el.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(SPACE_2))
                                            .children(sched.fields().iter().enumerate().map(
                                                |(idx, f)| {
                                                    let kind = f.kind;
                                                    let is_sel = kind == self.active_field
                                                        && kind != CronFieldKind::Year;
                                                    div()
                                                        .id(("cron-field-card", idx))
                                                        .flex()
                                                        .flex_col()
                                                        .flex_1()
                                                        .min_w(px(96.))
                                                        .px(px(10.))
                                                        .py(px(8.))
                                                        .gap(px(3.))
                                                        .rounded(px(RADIUS_ITEM))
                                                        .border_1()
                                                        .border_color(if is_sel {
                                                            active_border
                                                        } else {
                                                            p.border_subtle
                                                        })
                                                        .bg(if is_sel {
                                                            p.row_selected_bg
                                                        } else {
                                                            p.fill_tertiary
                                                        })
                                                        .when(kind != CronFieldKind::Year, |d| {
                                                            d.cursor_pointer()
                                                                .hover(move |s| s.bg(hover_bg))
                                                                .on_click(cx.listener(
                                                                    move |t, _, _, cx| {
                                                                        t.active_field = kind;
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                        })
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .child(
                                                                    div()
                                                                        .text_size(px(TEXT_2XS))
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(p.text_muted)
                                                                        .child(f.label),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .font_family(font_mono())
                                                                        .text_size(px(TEXT_SM))
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                        .text_color(p.brand_text)
                                                                        .child(f.raw.clone()),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(TEXT_XS))
                                                                .text_color(p.text_secondary)
                                                                .truncate()
                                                                .child(f.meaning_zh.clone()),
                                                        )
                                                },
                                            )),
                                    )
                                },
                                |el| {
                                    if let Err(err) = &self.parsed {
                                        el.child(inline_error(err.clone(), &p))
                                    } else {
                                        el
                                    }
                                },
                            ),
                    )
                    // Quick Presets Strip
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.text_muted)
                                    .mr(px(2.))
                                    .child("常用模板"),
                            )
                            .children(PRESETS.iter().enumerate().map(|(idx, preset)| {
                                let target = if self.builder.six_field {
                                    preset.expr_6
                                } else {
                                    preset.expr_5
                                };
                                let active = current_expr_trimmed == target;
                                apple_pill_chip(
                                    SharedString::from(format!("cron-preset-{idx}")),
                                    preset.label,
                                    active,
                                    &p,
                                )
                                .tooltip(target)
                                .on_click(cx.listener(move |t, _, w, cx| {
                                    t.set_expression(target, w, cx);
                                }))
                            })),
                    )
                    // Two-column Builder + Upcoming Runs
                    .child(
                        div()
                            .flex()
                            .when(narrow, |el| el.flex_col())
                            .items_start()
                            .gap(px(SPACE_4))
                            .child(self.render_builder_card(&p, cx))
                            .child(self.render_runs_card(&p, window, cx)),
                    ),
            )
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(
                    t,
                    tool_header_h(self.embedded) + 12.,
                    &p,
                ))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::CronView;
    use crate::ui_tests::{app, check_readonly_result, render};
    use gpui_kit::{px, size, test::TestWindowExt};

    #[test]
    fn cron_view_parses_switches_formats_and_exposes_readonly_outputs() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            CronView::new(Some("0 9 * * 1-5".into()), true, w, cx)
        });
        cx.simulate_resize(size(px(900.), px(640.)));

        let summary_bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            let v = view.read(cx);
            assert!(v.parsed.is_ok());
            assert_eq!(v.cached_runs.len(), 10);
            w.find("cron-human-summary").bounds()
        });
        check_readonly_result(cx, summary_bounds, "每周一至周五 09:00");

        // Switch 5-field -> 6-field via header chip.
        cx.update(|w, cx| {
            w.click("cron-fmt-6", cx);
            w.render_frame(cx);
            let v = view.read(cx);
            assert!(v.builder.six_field);
            assert_eq!(v.expr_input.read(cx).value().as_str(), "0 0 9 * * 1-5");
            assert_eq!(v.cached_runs.len(), 10);
        });

        // Apply a preset and verify expression & description update immediately.
        cx.update(|w, cx| {
            w.click("cron-preset-1", cx); // 每 5 分钟
            w.render_frame(cx);
            let v = view.read(cx);
            assert_eq!(v.expr_input.read(cx).value().as_str(), "0 */5 * * * ?");
            assert_eq!(v.parsed.as_ref().unwrap().description_zh(), "每 5 分钟");
        });
    }

    #[test]
    fn cron_builder_updates_expression_and_detach_preserves_state() {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| CronView::new(None, true, w, cx));
        cx.simulate_resize(size(px(900.), px(640.)));

        // Switch builder to Hour tab -> Step mode -> quick every 4 hours.
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.click("cron-tab-时", cx);
            w.render_frame(cx);
            w.click("cron-mode-step", cx);
            w.render_frame(cx);
            w.click("cron-qstep-4", cx);
            w.render_frame(cx);
            w.click("cron-tz-toggle", cx);
            w.click("cron-cnt-5", cx);
            w.render_frame(cx);

            let v = view.read(cx);
            assert_eq!(v.expr_input.read(cx).value().as_str(), "0 */4 * * 1-5");
            assert!(v.use_utc);
            assert_eq!(v.run_count, 5);
            assert_eq!(v.cached_runs.len(), 5);
        });

        let builder = cx.update(|_, cx| view.read(cx).detach(cx));
        cx.update(|w, cx| {
            let detached = builder(w, cx).downcast::<CronView>().unwrap();
            let d = detached.read(cx);
            assert!(!d.embedded);
            assert_eq!(d.expr_input.read(cx).value().as_str(), "0 */4 * * 1-5");
            assert!(d.use_utc);
            assert_eq!(d.run_count, 5);
            assert_eq!(d.cached_runs.len(), 5);
        });
    }
}
