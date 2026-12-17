use crate::ui::{Palette, RADIUS_CHIP, RADIUS_PANEL, SPACE_2, SPACE_3, TEXT_SM, floating_shadow};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Icon;
use gpui_kit::*;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    #[allow(dead_code)]
    Warning,
    Error,
}

#[derive(Clone)]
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
    pub fn show(&mut self, kind: ToastKind, message: impl Into<String>) -> u64 {
        self.next_id += 1;
        let msg = message.into();
        let ms = if msg.chars().count() > 24 || kind == ToastKind::Error {
            4000
        } else {
            2800
        };
        let id = self.next_id;
        self.current = Some(Toast {
            id,
            kind,
            message: msg,
            expires_at: Instant::now() + Duration::from_millis(ms),
        });
        id
    }

    pub fn dismiss_if(&mut self, id: u64) -> bool {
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

/// Renders the shared concentric top-center toast (`40px` tall, `12px` radius, `24px` icon tile with `4px` radius).
/// Placed `top_offset` below the top header so it never collides with fixed headers or bottom bars (Tip 016 & 026).
pub fn render_toast_overlay(toast: &Toast, top_offset: f32, p: &Palette) -> impl IntoElement {
    let (icon, fg, bg_soft) = match toast.kind {
        ToastKind::Success => (LucideIcon::Check, p.success, p.success_soft),
        ToastKind::Info => (LucideIcon::Info, p.brand_text, p.brand_soft),
        ToastKind::Warning => (LucideIcon::TriangleAlert, p.warning, p.warning_soft),
        ToastKind::Error => (LucideIcon::CircleAlert, p.danger, p.danger_soft),
    };

    let (grad_top, grad_bot): (Hsla, Hsla) = if p.is_dark {
        (rgb(0x252933).into(), rgb(0x1C1F27).into())
    } else {
        (rgb(0xFFFFFF).into(), rgb(0xF6F8FB).into())
    };

    div()
        .absolute()
        .top(px(top_offset))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .id(("suntools-toast", toast.id))
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .h(px(40.))
                .pl(px(SPACE_2))
                .pr(px(SPACE_3 + 2.))
                .rounded(px(RADIUS_PANEL))
                .border_1()
                .border_color(p.border_strong)
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(grad_top, 0.),
                    linear_color_stop(grad_bot, 1.),
                ))
                .shadow(floating_shadow(p))
                .child(
                    // Concentric 24px icon tile: 12px outer - 8px padding = 4px radius
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(24.))
                        .rounded(px(RADIUS_CHIP))
                        .bg(bg_soft)
                        .child(Icon::new(icon).size(px(14.)).text_color(fg)),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SM + 1.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .whitespace_nowrap()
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
