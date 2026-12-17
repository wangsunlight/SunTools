use crate::state::{copy_image_to_clipboard, rgba_to_render_image, set_native_opacity};
use crate::ui::{FONT_MONO, Palette, RADIUS_ITEM, SPACE_1, SPACE_2, TEXT_XS, floating_shadow};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;
use image::RgbaImage;
use std::sync::Arc;
use suntools_capture::save_rgba;

/// Borderless always-on-top pinned screenshot window.
/// - Drag anywhere to move
/// - Scroll wheel to zoom (`0.25x..4.0x`)
/// - `Shift + Scroll` to adjust opacity (`20%..100%`)
/// - Double-click or `Esc` to close
pub struct PinView {
    rgba: Arc<RgbaImage>,
    render_image: Arc<RenderImage>,
    base_size: (f32, f32),
    scale: f32,
    opacity: f32,
    focus_handle: FocusHandle,
}

impl PinView {
    pub fn new(
        image: RgbaImage,
        logical_w: f32,
        logical_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let render_image = rgba_to_render_image(&image);
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self {
            rgba: Arc::new(image),
            render_image,
            base_size: (logical_w.max(40.0), logical_h.max(40.0)),
            scale: 1.0,
            opacity: 1.0,
            focus_handle,
        }
    }
}

impl Render for PinView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rgba_cp = Arc::clone(&self.rgba);
        let rgba_save = Arc::clone(&self.rgba);
        let dark_p = Palette::from_dark(true);

        div()
            .id("suntools-pin-window")
            .group("pin")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .border_1()
            .border_color(dark_p.brand_border)
            .overflow_hidden()
            .cursor_grab()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => window.remove_window(),
                    "0" | "r" | "R" => {
                        this.scale = 1.0;
                        this.opacity = 1.0;
                        set_native_opacity(window, 1.0);
                        window.resize(size(px(this.base_size.0), px(this.base_size.1)));
                        cx.notify();
                    }
                    _ => {}
                }
            }))
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _| {
                if ev.click_count >= 2 {
                    window.remove_window();
                } else {
                    window.start_window_move();
                }
            })
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(l) => l.y,
                    ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                };
                if dy.abs() < 0.01 {
                    return;
                }
                if ev.modifiers.shift {
                    let delta = if dy > 0.0 { 0.08 } else { -0.08 };
                    this.opacity = (this.opacity + delta).clamp(0.2, 1.0);
                    set_native_opacity(window, this.opacity);
                } else {
                    let factor = if dy > 0.0 { 1.08 } else { 1.0 / 1.08 };
                    this.scale = (this.scale * factor).clamp(0.25, 4.0);
                    let nw = (this.base_size.0 * this.scale).clamp(60.0, 2400.0);
                    let nh = (this.base_size.1 * this.scale).clamp(40.0, 1600.0);
                    window.resize(size(px(nw), px(nh)));
                }
                cx.notify();
            }))
            .child(
                img(self.render_image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            // Subtle hover-only mini toolbar
            .child(
                div()
                    .absolute()
                    .top(px(SPACE_2))
                    .right(px(SPACE_2))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_1))
                    .px(px(SPACE_2))
                    .py(px(SPACE_1))
                    .rounded(px(RADIUS_ITEM))
                    .border_1()
                    .border_color(dark_p.border_strong)
                    .bg(dark_p.surface_raised.opacity(0.92))
                    .shadow(floating_shadow(&dark_p))
                    .opacity(0.0)
                    .group_hover("pin", |s| s.opacity(1.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(SPACE_1))
                            .text_size(px(TEXT_XS))
                            .text_color(dark_p.text_secondary)
                            .font_family(FONT_MONO)
                            .child(format!(
                                "{}% · {}%",
                                (self.scale * 100.0).round() as i32,
                                (self.opacity * 100.0).round() as i32
                            )),
                    )
                    .child(
                        Button::new("pin-cp")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::Copy)
                            .tooltip("复制图片")
                            .on_click(move |_, _, _| {
                                let _ = copy_image_to_clipboard(&rgba_cp);
                            }),
                    )
                    .child(
                        Button::new("pin-save")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::Download)
                            .tooltip("保存图片")
                            .on_click(move |_, _, _| {
                                let img = Arc::clone(&rgba_save);
                                std::thread::spawn(move || {
                                    let name = format!(
                                        "SunTools_Pin_{}.png",
                                        chrono::Local::now().format("%Y%m%d_%H%M%S")
                                    );
                                    if let Some(p) = rfd::FileDialog::new()
                                        .set_file_name(&name)
                                        .add_filter("PNG", &["png"])
                                        .save_file()
                                    {
                                        let _ = save_rgba(&img, &p);
                                    }
                                });
                            }),
                    )
                    .child(
                        Button::new("pin-close")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::X)
                            .tooltip("关闭 (Esc / 双击)")
                            .on_click(|_, window, _| {
                                window.remove_window();
                            }),
                    ),
            )
    }
}

impl Focusable for PinView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
