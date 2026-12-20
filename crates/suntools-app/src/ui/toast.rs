use crate::ui::{OVERLAY_EDGE_PAD, Palette, SPACE_2, SPACE_3, TEXT_SM, floating_shadow};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// Short confirmations stay visible this long.
const SHORT_TOAST: Duration = Duration::from_millis(2800);
/// Errors and longer messages (more than 24 characters) get extra reading time.
const LONG_TOAST: Duration = Duration::from_millis(4000);
/// Widest the toast pill may grow before the message is truncated with an ellipsis.
const TOAST_MAX_W: f32 = 520.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Success,
    Info,
    Error,
}

pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub expires_at: Instant,
}

/// Manages a single top-center status toast (one at a time; newer replaces older, Tip 016).
#[derive(Default)]
pub struct ToastState {
    next_id: u64,
    current: Option<Toast>,
}

impl ToastState {
    pub fn show_timed<V: 'static>(
        &mut self,
        kind: ToastKind,
        message: impl Into<String>,
        cx: &mut Context<V>,
        state: fn(&mut V) -> &mut Self,
    ) {
        let (id, duration) = self.show(kind, message);
        cx.notify();
        cx.spawn(async move |view, cx| {
            smol::Timer::after(duration).await;
            let _ = view.update(cx, |view, cx| {
                if state(view).dismiss_if(id) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show(&mut self, kind: ToastKind, message: impl Into<String>) -> (u64, Duration) {
        self.next_id += 1;
        let msg = message.into();
        let duration = display_duration(kind, &msg);
        let id = self.next_id;
        self.current = Some(Toast {
            id,
            kind,
            message: msg,
            expires_at: Instant::now() + duration,
        });
        (id, duration)
    }

    /// Keep the sequence so an outstanding timer cannot dismiss a new toast.
    pub fn clear(&mut self) {
        self.current = None;
    }

    fn dismiss_if(&mut self, id: u64) -> bool {
        if self.current.as_ref().is_some_and(|t| t.id == id) {
            self.current = None;
            true
        } else {
            false
        }
    }

    pub fn active(&self) -> Option<&Toast> {
        self.current
            .as_ref()
            .filter(|t| Instant::now() < t.expires_at)
    }
}

fn display_duration(kind: ToastKind, msg: &str) -> Duration {
    if kind == ToastKind::Error || msg.chars().count() > 24 {
        LONG_TOAST
    } else {
        SHORT_TOAST
    }
}

/// Renders the shared top-center toast pill (`38px` tall, fully rounded, `22px` round icon tile).
/// The pill is capped at `520px` (and inset from the window edges); longer messages are
/// truncated to a single line with an ellipsis.
/// Placed `top_offset` below the top header so it never collides with fixed headers or bottom bars (Tip 016 & 026).
pub fn render_toast_overlay(toast: &Toast, top_offset: f32, p: &Palette) -> impl IntoElement {
    let (icon, fg, bg_soft) = match toast.kind {
        ToastKind::Success => (LucideIcon::Check, p.success, p.success_soft),
        ToastKind::Info => (LucideIcon::Info, p.brand_text, p.brand_soft),
        ToastKind::Error => (LucideIcon::CircleAlert, p.danger, p.danger_soft),
    };

    let (grad_top, grad_bot): (Hsla, Hsla) = if p.is_dark {
        (rgb(0x343438).into(), rgb(0x28282B).into())
    } else {
        (rgb(0xFFFFFF).into(), rgb(0xF5F5F7).into())
    };

    div()
        .absolute()
        .top(px(top_offset))
        .left_0()
        .right_0()
        .px(px(OVERLAY_EDGE_PAD))
        .flex()
        .justify_center()
        .child(
            div()
                .id(("suntools-toast", toast.id))
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .min_w(px(0.))
                .max_w(px(TOAST_MAX_W))
                .h(px(38.))
                .pl(px(SPACE_2))
                .pr(px(SPACE_3 + 4.))
                .rounded_full()
                .border_1()
                .border_color(p.border_strong)
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(grad_top, 0.),
                    linear_color_stop(grad_bot, 1.),
                ))
                .shadow(floating_shadow(p))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(22.))
                        .rounded_full()
                        .bg(bg_soft)
                        .child(Icon::new(icon).size(px(13.)).text_color(fg)),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .text_size(px(TEXT_SM + 1.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .truncate()
                        .child(toast.message.clone()),
                )
                .with_animation(
                    ("toast-enter", toast.id),
                    Animation::new(Duration::from_millis(240)).with_easing(ease_out_quint()),
                    |el, delta| {
                        let dy = (1.0 - delta) * -8.0;
                        el.mt(px(dy)).opacity(delta.clamp(0.0, 1.0))
                    },
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{LONG_TOAST, SHORT_TOAST, ToastKind, ToastState};

    #[test]
    fn clearing_preserves_the_sequence_for_outstanding_timers() {
        let mut state = ToastState::default();
        let (old, _) = state.show(ToastKind::Info, "before");
        state.clear();
        assert!(state.active().is_none());
        let (new, _) = state.show(ToastKind::Info, "after");
        assert!(!state.dismiss_if(old));
        assert_eq!(state.active().unwrap().id, new);
    }

    #[test]
    fn show_returns_id_and_display_duration() {
        let mut state = ToastState::default();
        let (a, short) = state.show(ToastKind::Success, "已复制");
        assert_eq!(short, SHORT_TOAST);
        let (b, err) = state.show(ToastKind::Error, "失败");
        assert_eq!(err, LONG_TOAST);
        let (c, long) = state.show(ToastKind::Info, "x".repeat(25));
        assert_eq!(long, LONG_TOAST);
        assert!(a < b && b < c);
        assert!(!state.dismiss_if(a));
        assert!(state.active().is_some());
        assert!(state.dismiss_if(c));
        assert!(state.active().is_none());
    }
}
