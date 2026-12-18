use crate::state::{
    copy_image_to_clipboard, copy_text_to_clipboard, rgba_to_render_image,
    set_native_click_through, set_native_opacity, set_native_topmost, spawn_native_dialog,
};
use crate::ui::{
    Palette, RADIUS_ITEM, RADIUS_PANEL, SPACE_1, SPACE_2, TEXT_SM, TEXT_XS, floating_shadow,
    font_mono,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use image::RgbaImage;
use std::sync::Arc;
use suntools_capture::save_rgba;

/// Borderless always-on-top pinned window (V03-06, V03-07, V03-08).
/// - Drag anywhere to move
/// - Scroll wheel to zoom (`0.25x..4.0x`), `Shift + Scroll` to adjust opacity (`20%..100%`)
/// - Right-click for context menu (Copy, Save, OCR, Rotate 90°, Click-through, Reset, Close)
/// - Double-click or `Esc` to close; `0` / `R` to reset zoom & opacity
pub struct PinView {
    rgba: Arc<RgbaImage>,
    render_image: Arc<RenderImage>,
    base_size: (f32, f32),
    scale: f32,
    opacity: f32,
    context_menu: Option<(f32, f32)>,
    ocr_result: Option<String>,
    ocr_busy: bool,
    status_hint: Option<String>,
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
            base_size: (logical_w.max(60.0), logical_h.max(40.0)),
            scale: 1.0,
            opacity: 1.0,
            context_menu: None,
            ocr_result: None,
            ocr_busy: false,
            status_hint: None,
            focus_handle,
        }
    }

    fn rotate_90(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rotated = image::imageops::rotate90(self.rgba.as_ref());
        self.render_image = rgba_to_render_image(&rotated);
        self.rgba = Arc::new(rotated);
        self.base_size = (self.base_size.1, self.base_size.0);
        let nw = (self.base_size.0 * self.scale).clamp(60.0, 2400.0);
        let nh = (self.base_size.1 * self.scale).clamp(40.0, 1600.0);
        window.resize(size(px(nw), px(nh)));
        self.context_menu = None;
        cx.notify();
    }

    fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scale = 1.0;
        self.opacity = 1.0;
        set_native_opacity(window, 1.0);
        window.resize(size(px(self.base_size.0), px(self.base_size.1)));
        self.context_menu = None;
        cx.notify();
    }

    fn save_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        let img = Arc::clone(&self.rgba);
        set_native_topmost(window, false);
        let rx = spawn_native_dialog(move || {
            let name = format!(
                "SunTools_Pin_{}.png",
                chrono::Local::now().format("%Y%m%d_%H%M%S")
            );
            rfd::FileDialog::new()
                .set_file_name(&name)
                .add_filter("PNG", &["png"])
                .save_file()
                .map(|p| save_rgba(&img, &p))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                set_native_topmost(window, true);
                this.status_hint = match result {
                    Ok(Some(Ok(()))) => Some("图片已保存".into()),
                    Ok(None) => None,
                    _ => Some("保存失败，请更换目录后重试".into()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_status(&mut self, result: anyhow::Result<()>, success: &str, cx: &mut Context<Self>) {
        self.status_hint = Some(if result.is_ok() {
            success.into()
        } else {
            "复制失败，请重试".into()
        });
        cx.notify();
    }

    fn enable_click_through(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_menu = None;
        set_native_click_through(window, true);
        self.status_hint = Some("已开启鼠标穿透（可在系统托盘取消）".into());
        cx.notify();
    }

    fn run_ocr(&mut self, cx: &mut Context<Self>) {
        if self.ocr_busy {
            return;
        }
        self.context_menu = None;
        self.ocr_busy = true;
        self.status_hint = Some("正在识别文字…".into());
        cx.notify();
        let img = self.rgba.as_ref().clone();
        let w = img.width();
        let h = img.height();
        let raw = img.into_raw();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { suntools_platform::recognize_text(&raw, w, h) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.ocr_busy = false;
                match res {
                    Ok(txt) if !txt.trim().is_empty() => {
                        this.copy_status(copy_text_to_clipboard(&txt), "已复制 OCR 识别文本", cx);
                        this.ocr_result = Some(txt);
                    }
                    Ok(_) => {
                        this.status_hint = Some("未识别到文字".into());
                    }
                    Err(err) => {
                        this.status_hint = Some(format!("OCR 失败：{err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn menu_item(id: &'static str, label: &'static str, dark_p: &Palette) -> Stateful<Div> {
        let hover = dark_p.surface_hover;
        div()
            .id(id)
            .px(px(10.))
            .py(px(6.))
            .rounded(px(5.))
            .text_size(px(TEXT_SM))
            .text_color(dark_p.text)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(label)
    }
}

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rgba_cp = Arc::clone(&self.rgba);
        let dark_p = Palette::from_dark(true);
        let vp = window.viewport_size();
        let vw = f32::from(vp.width).max(160.0);
        let vh = f32::from(vp.height).max(120.0);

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
                    "escape" => {
                        if this.context_menu.is_some() {
                            this.context_menu = None;
                            cx.notify();
                        } else if this.ocr_result.is_some() {
                            this.ocr_result = None;
                            cx.notify();
                        } else {
                            window.remove_window();
                        }
                    }
                    "0" | "r" | "R" => this.reset_view(window, cx),
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.context_menu.is_some() {
                        this.context_menu = None;
                        cx.notify();
                        return;
                    }
                    if ev.click_count >= 2 {
                        window.remove_window();
                    } else {
                        window.start_window_move();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.context_menu = Some((f32::from(ev.position.x), f32::from(ev.position.y)));
                    cx.notify();
                }),
            )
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
                    .opacity(self.opacity)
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
                            .font_family(font_mono())
                            .child(format!(
                                "{}% · {}%",
                                (self.scale * 100.0).round() as i32,
                                (self.opacity * 100.0).round() as i32
                            )),
                    )
                    .child(
                        Button::new("pin-ocr")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::ScanText)
                            .tooltip("离线 OCR 识别")
                            .on_click(cx.listener(|t, _, _, cx| t.run_ocr(cx))),
                    )
                    .child(
                        Button::new("pin-rot")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::RotateCw)
                            .tooltip("顺时针旋转 90°")
                            .on_click(cx.listener(|t, _, w, cx| t.rotate_90(w, cx))),
                    )
                    .child(
                        Button::new("pin-cp")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::Copy)
                            .tooltip("复制图片")
                            .on_click({
                                let img = Arc::clone(&rgba_cp);
                                cx.listener(move |t, _, _, cx| {
                                    t.copy_status(copy_image_to_clipboard(&img),"已复制图片",cx);
                                })
                            }),
                    )
                    .child(
                        Button::new("pin-save")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::Download)
                            .tooltip("保存图片")
                            .on_click(cx.listener(|t, _, w, cx| t.save_image(w, cx))),
                    )
                    .child(
                        Button::new("pin-close")
                            .xsmall()
                            .ghost()
                            .icon(LucideIcon::X)
                            .tooltip("关闭 (Esc / 双击)")
                            .on_click(|_, window, _| window.remove_window()),
                    ),
            )
            // Status hint strip
            .when_some(self.status_hint.as_ref(), |el, hint| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(8.))
                        .left(px(8.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(dark_p.surface_raised.opacity(0.92))
                        .text_size(px(TEXT_XS))
                        .text_color(dark_p.text)
                        .child(hint.clone()),
                )
            })
            // OCR inline popup
            .when_some(self.ocr_result.as_ref(), |el, txt| {
                let txt_cp = txt.clone();
                el.child(
                    div()
                        .absolute()
                        .inset(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .p(px(10.))
                        .rounded(px(RADIUS_PANEL))
                        .bg(dark_p.surface_raised.opacity(0.96))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(TEXT_XS))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(dark_p.text)
                                        .child("OCR 识别结果"),
                                )
                                .child(
                                    Button::new("pin-ocr-x")
                                        .xsmall()
                                        .ghost()
                                        .icon(LucideIcon::X)
                                        .on_click(cx.listener(|t, _, _, cx| {
                                            t.ocr_result = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id("pin-ocr-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .font_family(font_mono())
                                .text_size(px(TEXT_XS))
                                .text_color(dark_p.text)
                                .child(txt.clone()),
                        )
                        .child(
                            div().flex().justify_end().child(
                                Button::new("pin-ocr-cp")
                                    .xsmall()
                                    .primary()
                                    .label("复制文本")
                                    .on_click(cx.listener(move |t, _, _,cx| {
                                        t.copy_status(copy_text_to_clipboard(&txt_cp),"已复制 OCR 识别文本",cx);
                                    })),
                            ),
                        ),
                )
            })
            // Right-click context menu
            .when_some(self.context_menu, |el, (mx, my)| {
                let menu_w = 152.0;
                let menu_h = 210.0;
                let lx = mx.clamp(4.0, (vw - menu_w - 4.0).max(4.0));
                let ly = my.clamp(4.0, (vh - menu_h - 4.0).max(4.0));
                let img_cp = Arc::clone(&rgba_cp);
                el.child(
                    div()
                        .absolute()
                        .left(px(lx))
                        .top(px(ly))
                        .w(px(menu_w))
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .rounded(px(RADIUS_ITEM))
                        .bg(dark_p.surface_raised.opacity(0.98))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .shadow(floating_shadow(&dark_p))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Self::menu_item("pm-cp", "复制图片", &dark_p).on_click(cx.listener(
                                move |t, _, _, cx| {
                                    t.context_menu = None;
                                    t.copy_status(copy_image_to_clipboard(&img_cp),"已复制图片",cx);
                                },
                            )),
                        )
                        .child(
                            Self::menu_item("pm-save", "保存为 PNG…", &dark_p)
                                .on_click(cx.listener(|t, _, w, cx| t.save_image(w, cx))),
                        )
                        .child(
                            Self::menu_item("pm-ocr", "离线 OCR 识别", &dark_p)
                                .on_click(cx.listener(|t, _, _, cx| t.run_ocr(cx))),
                        )
                        .child(
                            Self::menu_item("pm-rot", "顺时针旋转 90°", &dark_p)
                                .on_click(cx.listener(|t, _, w, cx| t.rotate_90(w, cx))),
                        )
                        .child(
                            Self::menu_item("pm-pass", "开启鼠标穿透", &dark_p).on_click(
                                cx.listener(|t, _, w, cx| t.enable_click_through(w, cx)),
                            ),
                        )
                        .child(
                            Self::menu_item("pm-reset", "重置缩放与透明度", &dark_p)
                                .on_click(cx.listener(|t, _, w, cx| t.reset_view(w, cx))),
                        )
                        .child(div().h(px(1.)).my(px(3.)).bg(dark_p.border))
                        .child(
                            Self::menu_item("pm-close", "关闭贴图", &dark_p)
                                .text_color(dark_p.danger)
                                .on_click(|_, w, _| w.remove_window()),
                        ),
                )
            })
    }
}

impl Focusable for PinView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}
