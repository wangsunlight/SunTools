use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::*;

/// Output fields keep the standard selection, copy shortcuts and context menu.
pub fn readonly_output(field: &Entity<TextareaState>, label: &'static str) -> Textarea {
    Textarea::new(field)
        .aria_label(label)
        .readonly(true)
        .appearance(false)
        .bordered(false)
}

pub fn readonly_line(field: &Entity<InputState>, label: &'static str) -> Input {
    Input::new(field)
        .aria_label(label)
        .readonly(true)
        .appearance(false)
        .bordered(false)
        .font_family(super::font_mono())
        .p_0()
}

// Retain selection across redraws. Replacing a result clears the previous selection.
pub fn preview_line(
    id: &'static str,
    label: &'static str,
    value: &str,
    window: &mut Window,
    cx: &mut App,
) -> Input {
    let field = window.use_keyed_state(id, cx, |w, cx| InputState::new(w, cx).default_value(value));
    if field.read(cx).value().as_str() != value {
        field.update(cx, |s, cx| s.set_value(value, window, cx));
    }
    readonly_line(&field, label)
}

pub fn preview_text(
    label: &'static str,
    value: &str,
    rows: usize,
    window: &mut Window,
    cx: &mut App,
) -> Textarea {
    let field = window.use_keyed_state(label, cx, |w, cx| {
        TextareaState::new(w, cx)
            .auto_grow(1, rows)
            .default_value(value)
    });
    if field.read(cx).value().as_str() != value {
        field.update(cx, |s, cx| s.set_value(value, window, cx));
    }
    readonly_output(&field, label)
}
