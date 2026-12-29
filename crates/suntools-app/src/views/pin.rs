#[cfg(all(test, feature = "ui-tests"))]
use crate::state::into_render_image;
use crate::state::{
    AppState, copy_image_to_clipboard, copy_text_to_clipboard, render_image_to_rgba,
    rotate_render_image_90, set_native_topmost, spawn_native_dialog, spawn_shell_action,
};
use crate::ui::{
    Palette, RADIUS_ITEM, RADIUS_PANEL, TEXT_SM, TEXT_XS, floating_shadow, font_mono,
    readonly_output,
};
use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::TextareaState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
#[cfg(all(test, feature = "ui-tests"))]
use image::RgbaImage;
use std::sync::Arc;
use std::time::{Duration, Instant};
use suntools_capture::save_rgba;

const RESIZE_COALESCE_INTERVAL: Duration = Duration::from_millis(16);

/// Scale both axes together. For extreme aspect ratios the maximum wins.
pub(crate) fn scaled_size(
    base: (f32, f32),
    scale: f32,
    min: (f32, f32),
    max: (f32, f32),
) -> (f32, f32) {
    let (w, h) = (base.0.max(1.), base.1.max(1.));
    let lo = (min.0 / w).max(min.1 / h);
    let hi = (max.0 / w).min(max.1 / h);
    let factor = scale.max(lo).min(hi);
    (w * factor, h * factor)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinCommand {
    Copy,
    Save,
    Ocr,
    Rotate,
    Reset,
    Close,
}

impl PinCommand {
    const ITEMS: [(Self, &'static str); 6] = [
        (Self::Copy, "复制图片"),
        (Self::Save, "保存为 PNG…"),
        (Self::Ocr, "离线 OCR 识别"),
        (Self::Rotate, "顺时针旋转 90°"),
        (Self::Reset, "重置缩放与透明度"),
        (Self::Close, "关闭贴图"),
    ];

    fn menu_id(target: u64, index: usize) -> String {
        format!("pin.{target}.{index}")
    }

    pub(crate) fn from_menu_id(id: &str) -> Option<(u64, Self)> {
        let (target, index) = id.strip_prefix("pin.")?.split_once('.')?;
        let (command, _) = Self::ITEMS.get(index.parse::<usize>().ok()?)?;
        Some((target.parse().ok()?, *command))
    }

    fn native_menu(target: u64) -> muda::Result<muda::Menu> {
        let menu = muda::Menu::new();
        for (i, (command, label)) in Self::ITEMS.into_iter().enumerate() {
            if command == Self::Close {
                menu.append(&muda::PredefinedMenuItem::separator())?;
            }
            menu.append(&muda::MenuItem::with_id(
                Self::menu_id(target, i),
                label,
                true,
                None,
            ))?;
        }
        Ok(menu)
    }
}

/// Borderless always-on-top pinned window (V03-06, V03-07, V03-08).
/// - Drag the image to move the window
/// - Scroll wheel to zoom (`0.25x..4.0x`), `Shift + Scroll` to adjust opacity (`20%..100%`)
/// - Right-click for context menu (Copy, Save, OCR, Rotate 90°, Reset, Close)
/// - Double-click or `Esc` to close; `0` / `R` to reset zoom & opacity
pub struct PinView {
    /// Single BGRA pixel source shared with GPUI rendering; RGBA copies for Copy/Save/OCR are
    /// derived on demand off the UI thread so pins do not double resident memory.
    render_image: Arc<RenderImage>,
    base_size: (f32, f32),
    scale: f32,
    opacity: f32,
    last_applied_size: (f32, f32),
    last_resize_at: Option<Instant>,
    pending_resize_size: Option<(f32, f32)>,
    resize_flush_task: Option<Task<()>>,
    context_menu: Option<(f32, f32)>,
    ocr_result: Option<Entity<TextareaState>>,
    ocr_busy: bool,
    rotating: bool,
    copying: bool,
    saving: bool,
    status_hint: Option<String>,
    status_hint_gen: u64,
    focus_handle: FocusHandle,
}

impl PinView {
    /// Constructs a pin directly from a pre-built BGRA `RenderImage` (prepared off the UI thread).
    pub fn from_render_image(
        render_image: Arc<RenderImage>,
        logical_w: f32,
        logical_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The window owns the view. Registry entries and delayed menu actions
        // must not hold the image alive after the window closes.
        let handle = window.window_handle();
        {
            let mut reg = cx.global::<AppState>().windows.lock();
            reg.pins.push((handle, cx.weak_entity()));
            reg.pins_hidden = false;
        }
        cx.on_release(move |pin, cx| {
            cx.drop_image(pin.render_image.clone(), None);
            if let Some(state) = cx.try_global::<AppState>() {
                let should_trim = {
                    let mut reg = state.windows.lock();
                    reg.pins.retain(|(h, _)| *h != handle);
                    if reg.pins.is_empty() {
                        reg.pins_hidden = false;
                        reg.screenshots.is_empty() && reg.pending_screenshots == 0
                    } else {
                        false
                    }
                };
                if should_trim {
                    crate::window_manager::schedule_cold_pin_trim(cx);
                }
            }
        })
        .detach();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let base_size = (logical_w.max(1.0), logical_h.max(1.0));
        Self {
            render_image,
            base_size,
            scale: 1.0,
            opacity: 1.0,
            last_applied_size: base_size,
            last_resize_at: None,
            pending_resize_size: None,
            resize_flush_task: None,
            context_menu: None,
            ocr_result: None,
            ocr_busy: false,
            rotating: false,
            copying: false,
            saving: false,
            status_hint: None,
            status_hint_gen: 0,
            focus_handle,
        }
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub fn new(
        image: RgbaImage,
        logical_w: f32,
        logical_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::from_render_image(into_render_image(image), logical_w, logical_h, window, cx)
    }

    fn min_bounds(&self) -> (f32, f32) {
        (self.base_size.0.min(60.0), self.base_size.1.min(40.0))
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn base_size(&self) -> (f32, f32) {
        self.base_size
    }

    fn set_status_hint(
        &mut self,
        msg: impl Into<String>,
        auto_dismiss: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        self.status_hint_gen = self.status_hint_gen.wrapping_add(1);
        let generation = self.status_hint_gen;
        self.status_hint = Some(msg.into());
        cx.notify();
        if let Some(dur) = auto_dismiss {
            cx.spawn(async move |this, cx| {
                smol::Timer::after(dur).await;
                let _ = this.update(cx, |this, cx| {
                    if this.status_hint_gen == generation {
                        this.status_hint = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn clear_status_hint(&mut self, cx: &mut Context<Self>) {
        self.status_hint_gen = self.status_hint_gen.wrapping_add(1);
        if self.status_hint.take().is_some() {
            cx.notify();
        }
    }

    fn apply_window_resize_now(&mut self, nw: f32, nh: f32, force: bool, window: &mut Window) {
        let rw = nw.round().max(1.0);
        let rh = nh.round().max(1.0);
        if !force {
            let vp = window.viewport_size();
            let cur_w = f32::from(vp.width);
            let cur_h = f32::from(vp.height);
            let applied_matches = (rw - self.last_applied_size.0).abs() < 1.0
                && (rh - self.last_applied_size.1).abs() < 1.0;
            let viewport_matches = cur_w <= 1.0
                || cur_h <= 1.0
                || ((rw - cur_w).abs() < 1.0 && (rh - cur_h).abs() < 1.0);
            if applied_matches && viewport_matches {
                return;
            }
        }
        self.last_applied_size = (rw, rh);
        self.last_resize_at = Some(Instant::now());
        window.resize(size(px(rw), px(rh)));
    }

    fn close_window(&self, window: &mut Window) {
        if let Some(raw) = crate::state::raw_window_handle_of(window) {
            suntools_platform::clear_overlay_window_props(raw);
        }
        window.remove_window();
    }

    /// Applies the first wheel step immediately for zero initial latency, then coalesces rapid
    /// high-frequency wheel/trackpad bursts onto a ~60 Hz cadence so Windows D3D11 does not
    /// synchronously rebuild swapchains dozens of times per second.
    fn schedule_coalesced_resize(
        &mut self,
        nw: f32,
        nh: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ready_now = self
            .last_resize_at
            .is_none_or(|t| t.elapsed() >= RESIZE_COALESCE_INTERVAL);
        if ready_now {
            self.pending_resize_size = None;
            self.resize_flush_task = None;
            self.apply_window_resize_now(nw, nh, false, window);
            return;
        }
        self.pending_resize_size = Some((nw, nh));
        if self.resize_flush_task.is_some() {
            return;
        }
        let wait = self
            .last_resize_at
            .and_then(|t| RESIZE_COALESCE_INTERVAL.checked_sub(t.elapsed()))
            .unwrap_or(RESIZE_COALESCE_INTERVAL);
        self.resize_flush_task = Some(cx.spawn_in(window, async move |this, cx| {
            smol::Timer::after(wait).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.resize_flush_task = None;
                if let Some((pw, ph)) = this.pending_resize_size.take() {
                    this.apply_window_resize_now(pw, ph, false, window);
                    cx.notify();
                }
            });
        }));
    }

    fn rotate_90(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rotating {
            return;
        }
        self.rotating = true;
        self.context_menu = None;
        let current = Arc::clone(&self.render_image);
        cx.spawn_in(window, async move |this, cx| {
            let rotated = cx
                .background_executor()
                .spawn(async move { rotate_render_image_90(&current) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rotating = false;
                match rotated {
                    Ok(next_render) => {
                        cx.drop_image(this.render_image.clone(), Some(window));
                        this.render_image = next_render;
                        this.base_size = (this.base_size.1, this.base_size.0);
                        let (nw, nh) = scaled_size(
                            this.base_size,
                            this.scale,
                            this.min_bounds(),
                            (2400., 1600.),
                        );
                        this.scale = (nw / this.base_size.0.max(1.0)).clamp(0.01, 100.0);
                        this.pending_resize_size = None;
                        this.resize_flush_task = None;
                        this.apply_window_resize_now(nw, nh, true, window);
                        cx.notify();
                    }
                    Err(err) => {
                        tracing::warn!("pin rotate failed: {err:#}");
                        this.set_status_hint("旋转失败，请重试", Some(Duration::from_secs(3)), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn copy_image_async(&mut self, cx: &mut Context<Self>) {
        if self.copying {
            return;
        }
        self.copying = true;
        let img = Arc::clone(&self.render_image);
        let pending = spawn_shell_action(move || {
            let rgba = render_image_to_rgba(&img)?;
            copy_image_to_clipboard(&rgba)
        });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |this, cx| {
                this.copying = false;
                this.copy_status(result, "已复制图片", cx);
            });
        })
        .detach();
    }

    fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scale = 1.0;
        self.opacity = 1.0;
        self.pending_resize_size = None;
        self.resize_flush_task = None;
        let (bw, bh) = self.base_size;
        self.apply_window_resize_now(bw, bh, true, window);
        self.context_menu = None;
        self.set_status_hint("100%", Some(Duration::from_millis(900)), cx);
    }

    fn save_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.context_menu = None;
        cx.notify();
        let img = Arc::clone(&self.render_image);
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
                .map(|p| render_image_to_rgba(&img).and_then(|rgba| save_rgba(&rgba, &p)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.saving = false;
                set_native_topmost(window, true);
                match result {
                    Ok(Some(Ok(()))) => {
                        this.set_status_hint("图片已保存", Some(Duration::from_secs(2)), cx);
                    }
                    Ok(None) => {
                        this.clear_status_hint(cx);
                    }
                    _ => {
                        this.set_status_hint(
                            "保存失败，请更换目录后重试",
                            Some(Duration::from_secs(4)),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    fn copy_status(&mut self, result: anyhow::Result<()>, success: &str, cx: &mut Context<Self>) {
        if result.is_ok() {
            self.set_status_hint(success, Some(Duration::from_secs(2)), cx);
        } else {
            self.set_status_hint("复制失败，请重试", Some(Duration::from_secs(4)), cx);
        }
    }

    fn close_ocr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ocr_result = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn run_ocr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ocr_busy {
            return;
        }
        self.context_menu = None;
        self.ocr_busy = true;
        self.set_status_hint("正在识别文字…", None, cx);
        let img = Arc::clone(&self.render_image);
        cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let rgba = render_image_to_rgba(&img)?;
                    suntools_platform::recognize_text(rgba.as_raw(), rgba.width(), rgba.height())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.ocr_busy = false;
                match res {
                    Ok(txt) if !txt.trim().is_empty() => {
                        let copied = copy_text_to_clipboard(&txt);
                        this.ocr_result =
                            Some(cx.new(|cx| TextareaState::new(window, cx).default_value(txt)));
                        this.copy_status(copied, "已复制 OCR 识别文本", cx);
                    }
                    Ok(_) => {
                        this.set_status_hint("未识别到文字", Some(Duration::from_secs(3)), cx);
                    }
                    Err(err) => {
                        this.set_status_hint(
                            format!("OCR 失败：{err}"),
                            Some(Duration::from_secs(4)),
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_command(
        &mut self,
        command: PinCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        cx.notify();
        match command {
            PinCommand::Copy => self.copy_image_async(cx),
            PinCommand::Save => self.save_image(window, cx),
            PinCommand::Ocr => self.run_ocr(window, cx),
            PinCommand::Rotate => self.rotate_90(window, cx),
            PinCommand::Reset => self.reset_view(window, cx),
            PinCommand::Close => self.close_window(window),
        }
    }

    fn show_menu(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if crate::state::raw_window_handle_of(window).is_some()
            && let Ok(menu) = PinCommand::native_menu(cx.entity_id().as_u64())
        {
            use muda::ContextMenu as _;
            self.context_menu = None;
            // Run the system menu loop outside GPUI's mutable app borrow. The OS
            // places it within the work area even for a one-pixel crop.
            crate::state::run_native_deferred(window, cx, move |raw| {
                match raw {
                    #[cfg(target_os = "windows")]
                    raw_window_handle::RawWindowHandle::Win32(h) => {
                        // SAFETY: the deferred callback resolves the live owner HWND.
                        unsafe {
                            menu.show_context_menu_for_hwnd(h.hwnd.get(), None);
                        }
                    }
                    #[cfg(target_os = "macos")]
                    raw_window_handle::RawWindowHandle::AppKit(h) => {
                        // SAFETY: this callback runs on the UI thread with a live NSView.
                        unsafe {
                            menu.show_context_menu_for_nsview(h.ns_view.as_ptr(), None);
                        }
                    }
                    _ => {}
                }
            });
            return;
        }
        self.context_menu = Some((position.x.into(), position.y.into()));
        cx.notify();
    }
}

impl Render for PinView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark_p = Palette::from_dark(true);
        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);

        div()
            .id("suntools-pin-window")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .border_1()
            .border_color(dark_p.brand_border)
            .overflow_hidden()
            .cursor_grab()
            // Windows starts a move from the native caption hit test. GPUI's
            // imperative start_window_move() only works on macOS and Linux.
            .when(cfg!(target_os = "windows") && self.ocr_result.is_none(), |el| {
                el.window_control_area(WindowControlArea::Drag)
            })
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => {
                        if this.context_menu.is_some() {
                            this.context_menu = None;
                            cx.notify();
                        } else if this.ocr_result.is_some() {
                            this.close_ocr(window, cx);
                        } else {
                            this.close_window(window);
                        }
                    }
                    "0" | "r" | "R" if this.ocr_result.is_none() => this.reset_view(window, cx),
                    _ => {}
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.context_menu.take().is_some() {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if ev.click_count >= 2 {
                        cx.stop_propagation();
                        this.close_window(window);
                    } else if !cfg!(target_os = "windows") {
                        window.start_window_move();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    this.show_menu(ev.position, w, cx);
                }),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let dy = match ev.delta {
                    ScrollDelta::Lines(l) => l.y.clamp(-3.0, 3.0),
                    ScrollDelta::Pixels(p) => (f32::from(p.y) / 96.0).clamp(-1.5, 1.5),
                };
                if dy.abs() < 0.01 {
                    return;
                }
                if ev.modifiers.shift {
                    let delta = (dy * 0.08).clamp(-0.24, 0.24);
                    this.opacity = (this.opacity + delta).clamp(0.2, 1.0);
                    let pct = (this.opacity * 100.0).round() as u32;
                    this.set_status_hint(
                        format!("透明度 {pct}%"),
                        Some(Duration::from_millis(900)),
                        cx,
                    );
                } else {
                    let factor = 1.08_f32.powf(dy);
                    let target_scale = (this.scale * factor).clamp(0.25, 4.0);
                    let (nw, nh) = scaled_size(
                        this.base_size,
                        target_scale,
                        this.min_bounds(),
                        (2400., 1600.),
                    );
                    this.scale = (nw / this.base_size.0.max(1.0)).clamp(0.01, 100.0);
                    this.schedule_coalesced_resize(nw, nh, window, cx);
                    let pct = (this.scale * 100.0).round() as u32;
                    this.set_status_hint(format!("{pct}%"), Some(Duration::from_millis(900)), cx);
                }
            }))
            .child(
                img(self.render_image.clone())
                    .size_full()
                    .opacity(self.opacity)
                    .object_fit(ObjectFit::Contain),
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
            .when_some(self.ocr_result.as_ref(), |el, field| {
                let source = field.clone();
                let compact = vw < 240. || vh < 140.;
                el.child(
                    div()
                        .absolute()
                        .inset(px(if compact { 1. } else { 10. }))
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap(px(if compact { 2. } else { 6. }))
                        .p(px(if compact { 2. } else { 10. }))
                        .rounded(px(RADIUS_PANEL))
                        .bg(dark_p.surface_raised.opacity(0.96))
                        .border_1()
                        .border_color(dark_p.border_strong)
                        .cursor_default()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .capture_action(cx.listener(|t, _: &gpui_kit::base::input::Escape, w, cx| {
                            t.close_ocr(w, cx);
                            cx.stop_propagation();
                        }))
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .when(vh >= 62. && vw >= 64., |el| {
                            el.child(div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().flex_1().when(vw >= 170., |el| el
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(dark_p.text)
                                    .child("OCR 识别结果")))
                                .child(
                                    Button::new("pin-ocr-cp")
                                        .xsmall()
                                        .ghost()
                                        .icon(LucideIcon::Copy)
                                        .tooltip("复制文本")
                                        .on_click(cx.listener(move |t, _, _,cx| {
                                            t.copy_status(copy_text_to_clipboard(&source.read(cx).value()),"已复制 OCR 识别文本",cx);
                                        })),
                                )
                                .child(
                                    Button::new("pin-ocr-x")
                                        .xsmall()
                                        .ghost()
                                        .icon(LucideIcon::X)
                                        .tooltip("关闭 (Esc)")
                                        .on_click(cx.listener(|t, _, w, cx| t.close_ocr(w, cx))),
                                ))
                        })
                        .child(
                            div()
                                .id("pin-ocr-scroll")
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .child(readonly_output(field, "OCR 识别结果")
                                    .small()
                                    .h_full()
                                    .font_family(font_mono())
                                    .text_color(dark_p.text))
                                .test_support(),
                        ),
                )
            })
            // Fallback for windows without a native handle or menu creation failure.
            .when_some(self.context_menu, |el, (mx, my)| {
                let menu = div()
                    .id("pin-menu")
                    .w(px((vw - 8.).clamp(1., 160.)))
                    .max_h(px((vh - 8.).max(1.)))
                    .occlude()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .p(px(4.))
                    .rounded(px(RADIUS_ITEM))
                    .bg(dark_p.surface_raised)
                    .border_1()
                    .border_color(dark_p.border_strong)
                    .shadow(floating_shadow(&dark_p))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .children(PinCommand::ITEMS.into_iter().enumerate().map(|(i, (command, label))| {
                        div()
                            .id(("pin-action", i))
                            .flex_shrink_0()
                            .px(px(8.))
                            .py(px(5.))
                            .text_size(px(TEXT_SM))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .text_color(if command == PinCommand::Close {
                                dark_p.danger
                            } else {
                                dark_p.text
                            })
                            .hover(move |s| s.bg(dark_p.surface_hover))
                            .child(label)
                            .on_click(cx.listener(move |p, _, w, cx| p.run_command(command, w, cx)))
                    }))
                    .test_support();
                el.child(
                    anchored()
                        .position(point(px(mx), px(my)))
                        .snap_to_window_with_margin(px(4.))
                        .child(menu),
                )
            })
    }
}

impl Focusable for PinView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod size_tests {
    use super::{PinCommand, scaled_size};
    #[test]
    fn native_menu_ids_only_target_their_own_pin() {
        for (i, (cmd, _)) in PinCommand::ITEMS.into_iter().enumerate() {
            assert_eq!(
                PinCommand::from_menu_id(&PinCommand::menu_id(42, i)),
                Some((42, cmd))
            );
        }
        for id in ["tray.open", "pin.1.6", "pin.1.7", "pin.3.0.0", "pin.none.0"] {
            assert_eq!(PinCommand::from_menu_id(id), None);
        }
    }
    #[cfg(target_os = "windows")]
    #[test]
    fn native_menu_returns_all_six_commands_in_order() {
        let menu = PinCommand::native_menu(101).unwrap();
        let commands = menu
            .items()
            .into_iter()
            .filter_map(|item| PinCommand::from_menu_id(&item.id().0))
            .collect::<Vec<_>>();
        assert_eq!(commands, PinCommand::ITEMS.map(|(cmd, _)| (101, cmd)));
    }

    #[test]
    fn respects_aspect_ratio_when_zooming_and_rotating() {
        assert_eq!(
            scaled_size((2400., 600.), 1., (80., 60.), (1200., 800.)),
            (1200., 300.)
        );
        for base in [(2400., 600.), (600., 2400.), (1., 10000.), (60., 12.)] {
            for scale in [0.25, 1., 4.] {
                let (w, h) = scaled_size(base, scale, (60., 40.), (2400., 1600.));
                assert!((w / h - base.0 / base.1).abs() < 0.0001);
                assert!(w <= 2400. && h <= 1600.);
            }
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod interaction_tests {
    use super::{MouseButton, MouseDownEvent, PinView, PlatformInput, RgbaImage, point, px};
    use crate::ui_tests::{app, render};
    #[cfg(target_os = "windows")]
    use gpui_kit::VisualTestContext;

    #[test]
    fn pin_ocr_is_readonly_and_dragging_text_keeps_the_pin_open() {
        use gpui_kit::{AppContext, size, test::TestWindowExt};
        let mut app = app();
        let text = "SunTools OCR\n第二行测试";
        let (pin, cx) = render(&mut app, |w, cx| {
            let mut view = PinView::new(RgbaImage::new(216, 96), 216., 96., w, cx);
            view.ocr_result =
                Some(cx.new(|cx| super::TextareaState::new(w, cx).default_value(text)));
            view
        });
        cx.simulate_resize(size(px(216.), px(96.)));
        let bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("pin-ocr-scroll").bounds()
        });
        crate::ui_tests::check_readonly_result(cx, bounds, text);
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(pin.read(cx).ocr_result.is_none()));
    }

    #[test]
    fn fallback_menu_stays_within_a_small_pin_at_the_bottom_right() {
        use gpui_kit::{size, test::TestWindowExt};
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            PinView::new(RgbaImage::new(216, 96), 216., 96., w, cx)
        });
        cx.simulate_resize(size(px(216.), px(96.)));
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position: point(px(211.), px(92.)),
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            w.render_frame(cx);
            let menu = w.find("pin-menu").bounds();
            assert!(
                menu.left() >= px(4.) && menu.right() <= px(212.),
                "{menu:?}"
            );
            assert!(menu.top() >= px(4.) && menu.bottom() <= px(92.), "{menu:?}");
            assert!(menu.size.height > px(40.));
        });
    }

    #[test]
    fn closing_a_pin_releases_image_and_unregisters_the_window() {
        use std::sync::Arc;
        let mut app = app();
        let (pin, cx) = render(&mut app, |w, cx| {
            PinView::new(RgbaImage::new(160, 96), 160., 96., w, cx)
        });
        let texture = cx.update(|_, cx| {
            let pin = pin.read(cx);
            assert_eq!(cx.global::<super::AppState>().windows.lock().pins.len(), 1);
            Arc::downgrade(&pin.render_image)
        });
        drop(pin);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        app.update(|cx| {
            let reg = cx.global::<super::AppState>().windows.lock();
            assert!(reg.pins.is_empty());
            assert!(!reg.pins_hidden);
        });
        assert!(texture.upgrade().is_none());
    }

    #[test]
    fn menu_commands_only_change_the_target_pin() {
        use crate::window_manager::run_pin_command;
        let mut app = app();
        let mut open = || {
            let mut img = RgbaImage::new(160, 96);
            img.put_pixel(0, 0, image::Rgba([215, 45, 15, 255]));
            let (pin, _) = render(&mut app, |w, cx| PinView::new(img, 160., 96., w, cx));
            pin
        };
        let first = open();
        let second = open();
        app.update(|cx| {
            run_pin_command(first.entity_id().as_u64(), super::PinCommand::Rotate, cx);
        });
        app.run_until_parked();
        app.update(|cx| {
            assert_eq!(first.read(cx).base_size, (96., 160.));
            assert_eq!(second.read(cx).base_size, (160., 96.));
            // Rotating directly in BGRA space must preserve exact RGBA channels and move (0,0) -> (95,0).
            let rot_rgba = super::render_image_to_rgba(&first.read(cx).render_image).unwrap();
            assert_eq!(rot_rgba.dimensions(), (96, 160));
            assert_eq!(rot_rgba.get_pixel(95, 0).0, [215, 45, 15, 255]);
            run_pin_command(first.entity_id().as_u64(), super::PinCommand::Close, cx);
            run_pin_command(first.entity_id().as_u64(), super::PinCommand::Rotate, cx);
        });
        app.run_until_parked();
        app.update(|cx| {
            assert_eq!(second.read(cx).base_size, (160., 96.));
        });
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn only_a_single_image_press_reaches_the_windows_move_loop() {
        let mut app = app();
        let (pin, cx) = render(&mut app, |w, cx| {
            PinView::new(RgbaImage::new(640, 360), 640., 360., w, cx)
        });
        let image = point(px(80.), px(110.));
        let upper_right = cx.update(|w, _| point(w.viewport_size().width - px(24.), px(22.)));
        let press = |cx: &mut VisualTestContext, position, button, click_count| {
            let event = PlatformInput::MouseDown(MouseDownEvent {
                position,
                button,
                click_count,
                ..Default::default()
            });
            let propagate = cx.update(|w, cx| w.dispatch_event(event, cx).propagate);
            cx.run_until_parked();
            propagate
        };
        // Windows hands an unconsumed caption press to DefWindowProc.
        assert!(press(cx, image, MouseButton::Left, 1));
        assert!(press(cx, upper_right, MouseButton::Left, 1));
        assert!(!press(cx, image, MouseButton::Right, 1));
        cx.update(|_, cx| assert!(pin.read(cx).context_menu.is_some()));
        let outside = point(px(20.), px(70.));
        assert!(!press(cx, outside, MouseButton::Left, 1));
        cx.update(|_, cx| assert!(pin.read(cx).context_menu.is_none()));
        assert!(!press(cx, outside, MouseButton::Left, 2));
        assert!(cx.windows().is_empty());
    }

    #[test]
    fn scroll_burst_coalesces_resize_and_shows_zoom_hint() {
        use gpui_kit::{Modifiers, ScrollDelta, ScrollEvent, TouchPhase};
        let mut app = app();
        let (pin, cx) = render(&mut app, |w, cx| {
            PinView::new(RgbaImage::new(200, 100), 200., 100., w, cx)
        });
        let scroll = |cx: &mut gpui_kit::VisualTestContext, lines_y: f32, shift: bool| {
            let modifiers = Modifiers {
                shift,
                ..Default::default()
            };
            cx.update(|w, cx| {
                w.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(50.), px(50.)),
                        delta: ScrollDelta::Lines(point(0., lines_y)),
                        modifiers,
                        touch_phase: TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
            });
        };
        // First step resizes immediately; a rapid second burst within 16ms queues pending resize.
        scroll(cx, 1.0, false);
        cx.update(|_, cx| {
            let p = pin.read(cx);
            assert!(p.scale > 1.05);
            assert!(p.pending_resize_size.is_none());
            assert!(p.status_hint.as_deref().is_some_and(|h| h.ends_with('%')));
        });
        scroll(cx, 1.0, false);
        cx.update(|_, cx| {
            let p = pin.read(cx);
            assert!(p.scale > 1.15);
            assert!(p.pending_resize_size.is_some());
        });
        // Shift+scroll adjusts opacity and displays percentage hint.
        scroll(cx, -1.0, true);
        cx.update(|_, cx| {
            let p = pin.read(cx);
            assert!(p.opacity < 1.0);
            assert!(
                p.status_hint
                    .as_deref()
                    .is_some_and(|h| h.starts_with("透明度 "))
            );
        });
        // Manual window resize followed by pressing `0` must force-invoke `window.resize` even
        // when `last_applied_size` already equals `base_size`.
        cx.update(|_, cx| {
            pin.update(cx, |p, _| {
                p.last_applied_size = (200., 100.);
                p.last_resize_at = None;
            });
        });
        cx.simulate_resize(gpui_kit::size(px(360.), px(180.)));
        cx.simulate_keystrokes("0");
        cx.update(|_, cx| {
            let p = pin.read(cx);
            assert_eq!(p.scale, 1.0);
            assert_eq!(p.opacity, 1.0);
            assert_eq!(p.last_applied_size, (200., 100.));
            assert!(p.last_resize_at.is_some());
        });
    }
}
