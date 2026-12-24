use crate::state::copy_text_to_clipboard;
use crate::ui::{
    EmptyState, EmptyStateSize, INPUT_H, Palette, SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_BASE,
    TEXT_MD, TEXT_SM, ToastKind, ToastState, apple_filled_btn, apple_icon_btn, apple_input,
    apple_primary_btn, apple_tool_header, icon_label_btn, inline_error, preview_line,
    render_toast_overlay, surface_card,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::net::IpAddr;
use suntools_tools::ip_tool::{IpDetails, IpSource, lookup, special_use};

type Row = (&'static str, String);
type Fetch = fn(IpAddr, IpSource) -> Result<IpDetails, &'static str>;

enum Lookup {
    Idle,
    Loading { _task: Task<()> },
    Failed(&'static str),
    Ready { rows: Vec<Row>, local: bool },
}

// Both tabs belong to one submitted address. Detached windows keep this entity.
struct Queries {
    selected: IpSource,
    ip: Option<IpAddr>,
    states: [Lookup; 2],
    fallback: bool,
    fetch: Fetch,
}

impl Queries {
    fn new(fetch: Fetch) -> Self {
        Self {
            selected: IpSource::default(),
            ip: None,
            states: [Lookup::Idle, Lookup::Idle],
            fallback: false,
            fetch,
        }
    }

    fn current(&self) -> &Lookup {
        &self.states[self.selected as usize]
    }

    fn local(&self) -> bool {
        matches!(self.current(), Lookup::Ready { local: true, .. })
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        // Drop pending tasks with the old results. A tab explicitly chosen before
        // entering an address stays selected while the user types it.
        if self.ip.take().is_some() {
            self.selected = IpSource::default();
        }
        self.states = [Lookup::Idle, Lookup::Idle];
        self.fallback = false;
        cx.notify();
    }

    fn submit(&mut self, text: &str, cx: &mut Context<Self>) {
        let Ok(ip) = text.trim().parse::<IpAddr>() else {
            self.states[self.selected as usize] =
                Lookup::Failed("请输入完整的 IPv4 或 IPv6 地址，不含端口或网址。");
            cx.notify();
            return;
        };
        if matches!(self.current(), Lookup::Loading { .. }) {
            return;
        }
        self.ip = Some(ip);
        self.fallback = false;
        if let Some(kind) = special_use(ip) {
            self.states[self.selected as usize] = Lookup::Ready {
                rows: result_rows(ip, IpDetails::Special(kind)),
                local: true,
            };
        } else {
            self.selected = self.selected.for_ip(ip);
            self.start(ip, self.selected, cx);
        }
        cx.notify();
    }

    fn select(&mut self, source: IpSource, cx: &mut Context<Self>) {
        if self.selected == source
            || self.local()
            || self.ip.is_some_and(|ip| source.for_ip(ip) != source)
        {
            return;
        }
        self.selected = source;
        self.fallback = false;
        if let Some(ip) = self.ip
            && matches!(self.current(), Lookup::Idle)
        {
            self.start(ip, source, cx);
        }
        cx.notify();
    }

    fn start(&mut self, ip: IpAddr, source: IpSource, cx: &mut Context<Self>) {
        let fetch = self.fetch;
        self.states[source as usize] = Lookup::Loading {
            _task: super::background(
                cx,
                false,
                move || fetch(ip, source),
                move |state, result, cx| {
                    // A late reply only updates its own tab, even if the user switched.
                    let fallback =
                        result.is_err() && source == IpSource::Cip && state.selected == source;
                    state.states[source as usize] = match result {
                        Ok(details) => Lookup::Ready {
                            rows: result_rows(ip, details),
                            local: false,
                        },
                        Err(message) => Lookup::Failed(message),
                    };
                    if fallback {
                        state.selected = IpSource::IpWho;
                        state.fallback = true;
                        if matches!(state.current(), Lookup::Idle | Lookup::Failed(_)) {
                            state.start(ip, IpSource::IpWho, cx);
                        }
                    }
                    cx.notify();
                },
            ),
        };
    }
}

fn result_rows(ip: IpAddr, details: IpDetails) -> Vec<Row> {
    let version = if ip.is_ipv4() { "IPv4" } else { "IPv6" };
    let kind = match &details {
        IpDetails::Special(kind) => *kind,
        _ => "公网地址",
    };
    let mut rows = vec![
        ("IP 地址", ip.to_string()),
        ("地址类型", format!("{version} · {kind}")),
    ];
    let mut field = |label, value: String| {
        rows.push((
            label,
            if value.is_empty() {
                "暂无数据".into()
            } else {
                value
            },
        ));
    };
    match details {
        IpDetails::Special(_) => {}
        IpDetails::Cip {
            location,
            isp,
            data_two,
            data_three,
        } => {
            field("归属地", location);
            field("运营商", isp);
            if !data_two.is_empty() {
                field("数据二", data_two);
            }
            if !data_three.is_empty() {
                field("数据三", data_three);
            }
        }
        IpDetails::IpWho {
            location,
            isp,
            organization,
            asn,
        } => {
            field("归属地", location);
            field("运营商", isp);
            field("所属机构", organization);
            if let Some(asn) = asn {
                field("自治系统号", format!("AS{asn}"));
            }
        }
    }
    rows
}

pub struct IpView {
    embedded: bool,
    input: Entity<InputState>,
    lookup: Entity<Queries>,
    toast: ToastState,
    _subscriptions: [Subscription; 2],
}

impl IpView {
    pub fn new(
        initial: Option<String>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let lookup = cx.new(|_| Queries::new(lookup));
        let submitted = initial.is_some();
        let mut view = Self::build(initial.unwrap_or_default(), lookup, embedded, window, cx);
        if submitted {
            view.submit(cx);
        }
        view
    }

    fn build(
        text: String,
        lookup: Entity<Queries>,
        embedded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入 IPv4 或 IPv6 地址")
                .default_value(text)
        });
        let mut previous = input.read(cx).value();
        let events = cx.subscribe(
            &input,
            move |view, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    // Single-line inputs can emit Change after Enter without editing the text.
                    let value = input.read(cx).value();
                    if previous == value {
                        return;
                    }
                    previous = value;
                    view.lookup.update(cx, Queries::clear);
                    view.toast.clear();
                }
                InputEvent::PressEnter { .. } if !input.read(cx).is_composing() => view.submit(cx),
                _ => {}
            },
        );
        let changes = cx.observe(&lookup, |_, _, cx| cx.notify());
        input.update(cx, |s, cx| s.focus(window, cx));
        Self {
            embedded,
            input,
            lookup,
            toast: ToastState::default(),
            _subscriptions: [events, changes],
        }
    }

    pub fn is_composing(&self, cx: &App) -> bool {
        self.input.read(cx).is_composing()
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn detach(&self, cx: &App) -> super::ToolBuilder {
        let text = self.input.read(cx).value().to_string();
        // Transfer the result or in-flight request without sending a second query.
        let lookup = self.lookup.clone();
        Box::new(move |w, cx| cx.new(|cx| Self::build(text, lookup, false, w, cx)).into())
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        self.toast.clear();
        self.lookup.update(cx, |state, cx| state.submit(&text, cx));
    }

    fn copy(&mut self, value: &str, cx: &mut Context<Self>) {
        let (kind, message) = match copy_text_to_clipboard(value) {
            Ok(()) => (ToastKind::Success, "已复制"),
            Err(_) => (ToastKind::Error, "复制失败，请重试"),
        };
        self.toast.show_timed(kind, message, cx, |v| &mut v.toast);
    }

    fn results(rows: &[Row], p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut card = surface_card(p).p_0().flex_shrink_0();
        for (i, (label, value)) in rows.iter().enumerate() {
            let field = preview_line(label, label, value, window, cx)
                .small()
                .text_size(px(TEXT_BASE))
                .text_color(p.text);
            let value = value.clone();
            card = card.child(
                div()
                    .flex()
                    .h(px(42.))
                    .items_center()
                    .gap(px(SPACE_3))
                    .pl(px(SPACE_4))
                    .pr(px(SPACE_2))
                    .when(i > 0, |el| el.border_t_1().border_color(p.border_subtle))
                    .child(
                        div()
                            .w(px(84.))
                            .flex_shrink_0()
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_secondary)
                            .child(*label),
                    )
                    .child(
                        div()
                            .id(("ip-row", i))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(field),
                    )
                    .child(
                        apple_icon_btn(("ip-copy", i), LucideIcon::Copy)
                            .tooltip(format!("复制{label}"))
                            .on_click(cx.listener(move |view, _, _, cx| view.copy(&value, cx))),
                    ),
            );
        }
        card
    }
}

impl Render for IpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        let queries = self.lookup.read(cx);
        let source = queries.selected;
        let loading = matches!(queries.current(), Lookup::Loading { .. });
        let local = queries.local();
        let ipv6 = queries.ip.is_some_and(|ip| ip.to_canonical().is_ipv6());
        let has_parsed_ip = queries.ip.is_some();
        let input_empty = self.input.read(cx).value().trim().is_empty();
        let hint = if local {
            "内网和保留地址仅在本地识别。"
        } else if ipv6 {
            "公网 IPv6 地址仅通过 ipwho.is 查询。"
        } else if queries.fallback {
            "cip.cc 查询失败，已自动切换至 ipwho.is。"
        } else if source == IpSource::Cip {
            "公网 IPv4 优先通过 cip.cc 查询，失败后改用 ipwho.is。公网 IPv6 直接使用 ipwho.is。"
        } else {
            "公网 IP 将发送至 ipwho.is，内网和保留地址仅在本地识别。"
        };
        let tabs = TabBar::new("ip-source-tabs")
            .segmented()
            .xsmall()
            .selected_index(source as usize)
            .on_click(cx.listener(|view, idx: &usize, _, cx| {
                let source = if *idx == 0 {
                    IpSource::Cip
                } else {
                    IpSource::IpWho
                };
                view.toast.clear();
                view.lookup
                    .update(cx, |queries, cx| queries.select(source, cx));
            }))
            .child(
                Tab::new()
                    .label(IpSource::Cip.name())
                    .disabled(local || ipv6),
            )
            .child(Tab::new().label(IpSource::IpWho.name()).disabled(local));
        let mut header = apple_tool_header(self.embedded, &p).child(
            div()
                .flex()
                .items_center()
                .gap(px(14.))
                .text_size(px(TEXT_MD + 0.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text)
                .child("IP 地址查询")
                .child(div().id("ip-sources").test_support().occlude().child(tabs)),
        );
        let body = match self.lookup.read(cx).current() {
            Lookup::Idle => EmptyState::new(
                EmptyStateSize::Page,
                LucideIcon::Globe,
                "查询归属地和运营商",
            )
            .description("输入 IP 地址后按 Enter 查询，例如 8.8.8.8。")
            .render(&p),
            Lookup::Loading { .. } => div()
                .id("ip-loading")
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(SPACE_3))
                .pb(px(32.))
                .child(Spinner::new())
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.text_secondary)
                        .child(format!("正在通过 {} 查询…", source.name())),
                )
                .into_any_element(),
            Lookup::Failed(message) => div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(SPACE_3))
                .child(inline_error(*message, &p))
                .when(has_parsed_ip, |el| {
                    el.child(
                        apple_filled_btn("ip-retry", "重试")
                            .icon(LucideIcon::RotateCw)
                            .on_click(cx.listener(|v, _, _, cx| v.submit(cx))),
                    )
                })
                .into_any_element(),
            Lookup::Ready { rows, .. } => {
                let rows = rows.clone();
                header = header.child(
                    icon_label_btn("ip-copy-all", LucideIcon::Copy, "复制全部")
                        .occlude()
                        .on_click(cx.listener(|view, _, _, cx| {
                            if let Lookup::Ready { rows, .. } = view.lookup.read(cx).current() {
                                let text = rows
                                    .iter()
                                    .map(|(label, value)| format!("{label}\t{value}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                view.copy(&text, cx);
                            }
                        })),
                );
                div()
                    .child(Self::results(&rows, &p, window, cx))
                    .child(
                        div()
                            .mt(px(SPACE_3))
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_secondary)
                            .child(if local {
                                "此地址没有公网归属地。".to_owned()
                            } else {
                                format!("数据来自 {}，归属地仅供参考。", source.name())
                            }),
                    )
                    .into_any_element()
            }
        };
        let input = apple_input("ip-input", &self.input, INPUT_H, &p)
            .aria_label("IP 地址")
            .cleanable(true)
            .flex_1()
            .min_w_0();
        let button = apple_primary_btn("ip-submit", if loading { "查询中…" } else { "查询" })
            .h(px(INPUT_H))
            .w(px(80.))
            .disabled(input_empty && !loading)
            .loading(loading)
            .on_click(cx.listener(|v, _, _, cx| v.submit(cx)));
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .p(px(SPACE_5))
                    .gap(px(SPACE_2))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_3))
                            .child(input)
                            .child(button),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .text_color(p.text_secondary)
                            .child(hint),
                    )
                    .child(
                        div()
                            .id("ip-result-scroll")
                            .mt(px(SPACE_2))
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    ),
            )
            .when_some(self.toast.active(), |el, t| {
                el.child(render_toast_overlay(t, 62.0, &p))
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{IpAddr, IpDetails, IpSource, IpView, Lookup, Queries};
    use crate::ui_tests::{TestAppOptions, app, app_with, check_readonly_result, render};
    use gpui_kit::{AppContext, point, px, size, test::TestWindowExt};

    fn mock_lookup(ip: IpAddr, source: IpSource) -> IpDetails {
        match source {
            IpSource::Cip => {
                assert!(ip.is_ipv4());
                IpDetails::Cip {
                    location: "美国 加利福尼亚州".into(),
                    isp: "示例运营商".into(),
                    data_two: "洛杉矶 | 示例运营商".into(),
                    data_three: "Washington, D.C. | Example Network".into(),
                }
            }
            IpSource::IpWho => IpDetails::IpWho {
                location: "美国 · 加利福尼亚州".into(),
                isp: "Example Network".into(),
                organization: "Example LLC".into(),
                asn: Some(64500),
            },
        }
    }

    #[test]
    fn ip_submit_validates_locally_and_edits_clear_results() {
        let mut app = app();
        let (page, cx) = render(&mut app, |w, cx| IpView::new(None, true, w, cx));
        cx.simulate_input("8.8.8.8");
        cx.update(|_, cx| {
            assert!(matches!(
                page.read(cx).lookup.read(cx).current(),
                Lookup::Idle
            ))
        });
        cx.simulate_input(":53");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let view = page.read(cx);
            assert!(matches!(view.lookup.read(cx).current(), Lookup::Failed(_)));
            assert_eq!(view.input.read(cx).value().as_str(), "8.8.8.8:53");
        });
        let select_all = if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        };
        cx.simulate_keystrokes(select_all);
        cx.simulate_input("192.168.0.12");
        cx.update(|w, cx| {
            assert!(matches!(
                page.read(cx).lookup.read(cx).current(),
                Lookup::Idle
            ));
            w.render_frame(cx);
            w.click("ip-submit", cx);
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            let view = page.read(cx);
            let Lookup::Ready { rows, local } = view.lookup.read(cx).current() else {
                panic!()
            };
            assert!(*local);
            assert_eq!(rows[0].1, "192.168.0.12");
            assert!(rows[1].1.contains("私有地址"));
            page.update(cx, |v, cx| v.focus_input(w, cx));
        });
        cx.simulate_keystrokes(select_all);
        cx.simulate_input("::1");
        cx.update(|_, cx| {
            assert!(matches!(
                page.read(cx).lookup.read(cx).current(),
                Lookup::Idle
            ))
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let Lookup::Ready { rows, .. } = page.read(cx).lookup.read(cx).current() else {
                panic!()
            };
            assert_eq!(rows[1].1, "IPv6 · 本机回环地址");
        });
    }

    #[test]
    fn ip_cip_failure_switches_once_and_edits_reset_both_tabs() {
        let mut app = app();
        let (page, cx) = render(&mut app, |w, cx| {
            let lookup = cx.new(|_| {
                Queries::new(|ip, source| match source {
                    IpSource::Cip => Err("cip unavailable"),
                    IpSource::IpWho if ip == IpAddr::from([8, 8, 8, 8]) => {
                        Ok(mock_lookup(ip, source))
                    }
                    IpSource::IpWho => Err("ipwho unavailable"),
                })
            });
            IpView::build("8.8.8.8".into(), lookup, true, w, cx)
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let lookup = cx.update(|_, cx| page.read(cx).lookup.clone());
        cx.update(|_, cx| {
            lookup.update(cx, |q, cx| {
                assert!(q.fallback);
                assert_eq!(q.selected, IpSource::IpWho);
                assert!(matches!(q.current(), Lookup::Ready { .. }));
                q.select(IpSource::Cip, cx);
                assert!(!q.fallback);
                assert!(matches!(q.current(), Lookup::Failed("cip unavailable")));
                q.select(IpSource::IpWho, cx);
                assert!(matches!(q.current(), Lookup::Ready { .. }));
            });
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        });
        cx.simulate_input("1.1.1.1");
        cx.update(|_, cx| {
            let q = lookup.read(cx);
            assert_eq!(q.selected, IpSource::Cip);
            assert!(matches!(q.states, [Lookup::Idle, Lookup::Idle]));
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let q = lookup.read(cx);
            assert!(q.fallback);
            assert_eq!(q.selected, IpSource::IpWho);
            assert!(matches!(q.current(), Lookup::Failed("ipwho unavailable")));
        });
    }

    #[test]
    fn ip_manual_selection_and_ipv6_skip_cip() {
        let mut app = app();
        let (page, cx) = render(&mut app, |w, cx| {
            let lookup = cx.new(|_| Queries::new(|ip, source| Ok(mock_lookup(ip, source))));
            IpView::build(String::new(), lookup, true, w, cx)
        });
        let lookup = cx.update(|_, cx| page.read(cx).lookup.clone());
        cx.update(|_, cx| lookup.update(cx, |q, cx| q.select(IpSource::IpWho, cx)));
        cx.simulate_input("38.47.118.44");
        cx.update(|_, cx| {
            let q = lookup.read(cx);
            assert_eq!(q.selected, IpSource::IpWho);
            assert!(matches!(q.states, [Lookup::Idle, Lookup::Idle]));
        });
        for addr in ["38.47.118.44", "2606:4700:4700::1111"] {
            if addr.contains(':') {
                cx.simulate_keystrokes(if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                });
                cx.simulate_input(addr);
            }
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            cx.update(|_, cx| {
                lookup.update(cx, |q, cx| {
                    if addr.contains(':') {
                        q.select(IpSource::Cip, cx);
                    }
                    assert_eq!(q.ip, Some(addr.parse().unwrap()));
                    assert_eq!(q.selected, IpSource::IpWho);
                    assert!(!q.fallback);
                    assert!(matches!(q.states, [Lookup::Idle, Lookup::Ready { .. }]));
                });
            });
        }
    }

    #[test]
    fn ip_switch_during_request_does_not_overwrite_active_tab_or_new_input() {
        let mut app = app();
        let (page, cx) = render(&mut app, |w, cx| {
            let lookup = cx.new(|_| Queries::new(|ip, source| Ok(mock_lookup(ip, source))));
            IpView::build("8.8.8.8".into(), lookup, true, w, cx)
        });
        let lookup = cx.update(|_, cx| page.read(cx).lookup.clone());
        cx.update(|_, cx| {
            lookup.update(cx, |q, cx| {
                q.submit("8.8.8.8", cx);
                q.select(IpSource::IpWho, cx);
                assert!(matches!(
                    q.states,
                    [Lookup::Loading { .. }, Lookup::Loading { .. }]
                ));
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            lookup.update(cx, |q, cx| {
                assert_eq!(q.selected, IpSource::IpWho);
                assert!(matches!(
                    q.states,
                    [Lookup::Ready { .. }, Lookup::Ready { .. }]
                ));
                q.select(IpSource::Cip, cx);
                let Lookup::Ready { rows, .. } = q.current() else {
                    panic!()
                };
                assert_eq!(rows[3].1, "示例运营商");
                q.submit("8.8.8.8", cx);
                q.clear(cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let q = lookup.read(cx);
            assert!(q.ip.is_none());
            assert!(matches!(q.states, [Lookup::Idle, Lookup::Idle]));
        });
    }

    #[test]
    fn ip_result_is_selectable_and_detach_keeps_the_same_lookup() {
        let mut app = app_with(TestAppOptions {
            theme: suntools_core::ThemeMode::Light,
            ..Default::default()
        });
        let (page, cx) = render(&mut app, |w, cx| {
            let lookup = cx.new(|_| Queries::new(|ip, source| Ok(mock_lookup(ip, source))));
            IpView::build("8.8.8.8".into(), lookup, true, w, cx)
        });
        cx.simulate_resize(size(px(752.), px(540.)));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let tabs = cx.update(|w, cx| {
            w.render_frame(cx);
            let queries = page.read(cx).lookup.read(cx);
            assert_eq!(queries.selected, IpSource::Cip);
            assert!(matches!(queries.states[1], Lookup::Idle));
            let Lookup::Ready { rows, .. } = queries.current() else {
                panic!()
            };
            assert_eq!(rows[3].1, "示例运营商");
            assert_eq!(rows[4].0, "数据二");
            assert_eq!(rows[5].0, "数据三");
            w.find("ip-sources").bounds()
        });
        cx.simulate_click(
            point(tabs.right() - px(20.), tabs.center().y),
            Default::default(),
        );
        cx.run_until_parked();
        let bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            let queries = page.read(cx).lookup.read(cx);
            assert_eq!(queries.selected, IpSource::IpWho);
            let Lookup::Ready { rows, .. } = queries.current() else {
                panic!()
            };
            assert_eq!(rows[4].1, "Example LLC");
            assert_eq!(rows[5].1, "AS64500");
            assert!(w.find(("ip-row", 5usize)).bounds().bottom() < px(540.));
            w.find(("ip-row", 3usize)).bounds()
        });
        check_readonly_result(cx, bounds, "Example Network");
        let (build, id) = cx.update(|_, cx| {
            let view = page.read(cx);
            (view.detach(cx), view.lookup.entity_id())
        });
        let (shell, cx) = render(&mut app, |w, cx| {
            crate::views::DetachedToolShell::new(build, w, cx)
        });
        cx.update(|_, cx| {
            let entity = shell
                .read(cx)
                .inner
                .clone()
                .downcast::<IpView>()
                .ok()
                .unwrap();
            let view = entity.read(cx);
            assert!(!view.embedded);
            assert_eq!(view.lookup.entity_id(), id);
            assert_eq!(view.input.read(cx).value().as_str(), "8.8.8.8");
            assert_eq!(view.lookup.read(cx).selected, IpSource::IpWho);
            assert!(matches!(
                view.lookup.read(cx).states,
                [Lookup::Ready { .. }, Lookup::Ready { .. }]
            ));
        });
    }
}
