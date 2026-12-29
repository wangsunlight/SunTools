use crate::ui_tests::{app, render};
use gpui_kit::Focusable as _;
use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, Pixels, Point, VisualTestContext, point, px, size,
};
use image::RgbaImage;
use std::cell::RefCell;
use suntools_capture::{CapturedMonitor, Rect2D};

thread_local! {
    static COPIES: RefCell<Vec<RgbaImage>> = const { RefCell::new(Vec::new()) };
    static TEXT_COPIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

// Holding a read borrow simulates the OS clipboard being busy during a copy.
pub(super) fn copy_text_to_clipboard(value: &str) -> anyhow::Result<()> {
    TEXT_COPIES.with(|values| {
        values.try_borrow_mut()?.push(value.to_owned());
        Ok(())
    })
}

pub(super) fn copy_image_to_clipboard(image: &RgbaImage) -> anyhow::Result<()> {
    COPIES.with(|images| {
        images.try_borrow_mut()?.push(image.clone());
        Ok(())
    })
}

fn monitor() -> CapturedMonitor {
    CapturedMonitor {
        x: 0,
        y: 0,
        logical_width: 640,
        logical_height: 480,
        scale_factor: 1.,
        is_primary: true,
        rgba: RgbaImage::new(640, 480).into(),
        snap_rects: Vec::new(),
    }
}

fn double_click(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_click(position, Modifiers::default());
    cx.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
}

#[test]
fn qr_region_returns_only_the_high_dpi_crop_without_copying() {
    use crate::state::AppState;
    let mut app = app();
    let (tx, rx) = async_channel::bounded(1);
    let mut frame = monitor();
    frame.scale_factor = 2.;
    let mut screen = RgbaImage::from_pixel(1280, 960, image::Rgba([255; 4]));
    let code = suntools_tools::qr_tool::qr_image("selected").unwrap();
    image::imageops::replace(&mut screen, &code, 260, 200);
    image::imageops::replace(
        &mut screen,
        &suntools_tools::qr_tool::qr_image("outside").unwrap(),
        830,
        250,
    );
    frame.rgba = screen.into();
    let (view, cx) = render(&mut app, |w, cx| {
        cx.global::<AppState>().windows.lock().qr_capture = Some(tx);
        super::ScreenshotOverlayView::new(frame.into(), None, (0., 0.), Some(0), w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    let start = point(px(330.), px(300.));
    cx.simulate_keystrokes("3 enter");
    cx.simulate_click(start, Modifiers::default());
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert!(v.tool == super::DrawTool::Select);
        assert!(v.selection.is_none() && !v.closing);
    });
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(px(130.), px(90.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(110.), px(80.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let result = rx.try_recv().unwrap().unwrap();
    assert_eq!(result.dimensions(), (440, 440));
    assert_eq!(suntools_capture::decode_qr_codes(&result), ["selected"]);
    assert!(cx.windows().is_empty());
    assert!(COPIES.take().is_empty());
}

#[test]
fn qr_escape_and_right_click_cancel_without_export() {
    use crate::state::AppState;
    for right_click in [false, true] {
        let mut app = app();
        let (tx, rx) = async_channel::bounded(1);
        let (_, cx) = render(&mut app, |w, cx| {
            cx.global::<AppState>().windows.lock().qr_capture = Some(tx);
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), Some(0), w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        if right_click {
            cx.simulate_mouse_down(
                point(px(30.), px(60.)),
                MouseButton::Right,
                Modifiers::default(),
            );
        } else {
            cx.simulate_keystrokes("escape");
        }
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        assert!(rx.is_closed() && rx.is_empty());
        assert!(COPIES.take().is_empty());
    }
}

#[test]
fn scan_popup_is_readonly_and_keeps_text_selection_inside_the_overlay() {
    use gpui_kit::test::TestWindowExt;
    for (text, is_url) in [
        ("SunTools OCR\n第二行", false),
        ("https://example.org/qr", true),
    ] {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let mut view =
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
            view.selection = Some(Rect2D {
                x: 20.,
                y: 24.,
                w: 590.,
                h: 300.,
            });
            view.scan_popup = Some(super::ScanPopup {
                title: "识别结果",
                content: text.into(),
                field: None,
                is_url,
            });
            view
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        let bounds = cx.update(|w, cx| {
            w.render_frame(cx);
            w.find("pop-text-scroll").bounds()
        });
        crate::ui_tests::check_readonly_result(cx, bounds, text);
        double_click(cx, bounds.origin + point(px(30.), px(15.)));
        assert!(COPIES.take().is_empty());
        assert!(TEXT_COPIES.take().is_empty());
        cx.update(|_, cx| assert!(view.read(cx).scan_popup.is_some()));
        if is_url {
            TEXT_COPIES.with_borrow(|_| cx.simulate_keystrokes("enter"));
            cx.update(|_, cx| {
                let popup = view.read(cx).scan_popup.as_ref().unwrap();
                assert_eq!(popup.content, text);
                assert_eq!(popup.title, "复制失败，请重试");
            });
            cx.simulate_keystrokes("enter");
            assert_eq!(TEXT_COPIES.take(), [text]);
            assert!(cx.windows().is_empty());
            continue;
        }
        cx.simulate_keystrokes("escape");
        cx.update(|w, cx| {
            assert!(view.read(cx).scan_popup.is_none());
            assert!(view.read(cx).focus_handle.is_focused(w));
        });
    }
}

#[test]
fn double_click_copies_once_and_closes_with_every_tool() {
    for key in ["1", "2", "3", "4", "5", "6", "7", "8"] {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        let rect = Rect2D {
            x: 40.,
            y: 50.,
            w: 450.,
            h: 260.,
        };
        cx.update(|_, cx| {
            view.update(cx, |t, cx| {
                t.selection = Some(rect);
                cx.notify();
            })
        });
        // Preserve a real, previously placed badge. The double-click must
        // not add a second badge or leave an empty text editor open.
        cx.simulate_keystrokes("8");
        cx.simulate_click(point(px(95.), px(105.)), Modifiers::default());
        let expected = cx.update(|_, cx| {
            let t = view.read(cx);
            assert_eq!(t.stack.items().len(), 1);
            let bgra = t.render_image.as_bytes(0).unwrap_or(&[]);
            super::render_annotated_crop_bgra(
                bgra,
                t.monitor.physical_width(),
                t.monitor.physical_height(),
                rect,
                1.,
                1.,
                t.stack.items(),
            )
            .unwrap()
        });
        cx.simulate_keystrokes(key);
        double_click(cx, point(px(200.), px(150.)));
        assert!(cx.windows().is_empty(), "tool {key} did not close");
        let copies = COPIES.take();
        assert_eq!(copies.len(), 1, "tool {key}");
        assert!(copies[0] == expected, "tool {key} changed the screenshot");
    }
}

#[test]
fn toolbar_buttons_fit_regular_and_compact_displays() {
    use gpui_kit::test::TestWindowExt;

    for (width, edge, caret_width) in [(700., 28., 18.), (640., 28., 15.), (560., 26., 12.)] {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
        });
        cx.simulate_resize(size(px(width), px(480.)));
        cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
        let caret_id = ("shot-caret", super::DrawTool::Arrow as usize);
        let face_id = ("shot-caret-face", super::DrawTool::Arrow as usize);
        let (arrow, caret) = cx.update(|w, cx| {
            w.render_frame(cx);
            let caret = w.find(caret_id).bounds();
            assert_eq!(caret.size, size(px(caret_width), px(edge)));
            (w.find("t-arr").bounds().center(), caret)
        });
        cx.simulate_click(arrow, Modifiers::default());
        let (green, cancel) = cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("shot-palette").is_none());
            assert_eq!(w.find(caret_id).bounds(), caret);
            let face = w.find(face_id).bounds();
            assert_eq!(face.origin, caret.origin);
            assert_eq!(face.size, size(px(caret_width.min(14.)), px(edge)));
            w.click_at(caret_id, point(px(caret_width - 1.), px(edge / 2.)), cx);
            w.render_frame(cx);
            assert_eq!(w.find(caret_id).bounds(), caret);
            assert_eq!(w.find(face_id).bounds(), face);
            let bar = w.find("shot-toolbar").bounds();
            let palette = w.find("shot-palette").bounds();
            let swatch = w.find("c-g").bounds();
            let cancel = w.find("t-no").bounds();
            let pad = px(super::OVERLAY_EDGE_PAD);
            assert_eq!(bar.size.height, px(48.));
            assert!(bar.left() >= pad && bar.right() <= px(width) - pad);
            assert!(bar.bottom() <= px(480.) - pad);
            assert!(
                palette.bottom() < bar.top()
                    && palette.left() >= px(0.)
                    && palette.right() <= px(width),
                "{palette:?} / {bar:?}"
            );
            assert_eq!(swatch.size, size(px(28.), px(28.)));
            assert_eq!(cancel.size, size(px(edge), px(edge)));
            assert!(cancel.right() <= bar.right());
            (swatch.center(), cancel.center())
        });
        cx.simulate_click(green, Modifiers::default());
        cx.update(|_, cx| assert_eq!(view.read(cx).color.to_u32_rgb(), 0x91d000));
        cx.simulate_click(cancel, Modifiers::default());
        assert!(cx.windows().is_empty(), "cancel out of reach at {width}");
        assert!(COPIES.take().is_empty());
    }
}

#[test]
fn palette_carets_toggle_without_changing_the_style_or_drawing() {
    use super::DrawTool;
    use gpui_kit::test::TestWindowExt;

    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(560.), px(480.)));
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.selection = Some(Rect2D {
                x: 16.,
                y: 438.,
                w: 528.,
                h: 42.,
            });
            cx.notify();
        });
        w.render_frame(cx);
        for tool in [DrawTool::Select, DrawTool::Mosaic] {
            assert!(w.try_find(("shot-caret", tool as usize)).is_none());
        }
    });
    for (tool, id) in [
        (DrawTool::Rect, "t-rect"),
        (DrawTool::Ellipse, "t-ell"),
        (DrawTool::Arrow, "t-arr"),
        (DrawTool::Brush, "t-bru"),
        (DrawTool::Text, "t-txt"),
        (DrawTool::Badge, "t-num"),
    ] {
        let caret = cx.update(|w, cx| {
            w.render_frame(cx);
            let caret = w.find(("shot-caret", tool as usize)).bounds();
            let button = w.find(id).bounds();
            assert_eq!(caret.left(), button.right());
            assert_eq!(caret.center().y, button.center().y);
            caret.center()
        });
        cx.simulate_click(caret, Modifiers::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(view.read(cx).tool == tool);
            let bar = w.find("shot-toolbar").bounds();
            assert!(w.find("shot-palette").bounds().bottom() < bar.top());
            assert!(w.find("shot-dimensions").bounds().top() > bar.bottom());
            w.click("size-l", cx);
            w.click("c-b", cx);
        });
        cx.simulate_click(caret, Modifiers::default());
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("shot-palette").is_none());
            let v = view.read(cx);
            assert!(v.tool == tool && v.stack.items().is_empty());
            assert_eq!(v.color.to_u32_rgb(), 0x10aeff);
            assert_eq!(v.mark_size.stroke_width, 6.);
        });
    }
    assert!(COPIES.take().is_empty());
}

#[test]
fn only_the_caret_opens_the_palette() {
    use super::DrawTool;
    use gpui_kit::test::TestWindowExt;

    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
    cx.update(|w, cx| {
        w.render_frame(cx);
        for (tool, id) in [
            (DrawTool::Rect, "t-rect"),
            (DrawTool::Ellipse, "t-ell"),
            (DrawTool::Arrow, "t-arr"),
            (DrawTool::Brush, "t-bru"),
            (DrawTool::Text, "t-txt"),
            (DrawTool::Badge, "t-num"),
        ] {
            w.click(id, cx);
            assert!(view.read(cx).tool == tool);
            assert!(w.try_find("shot-palette").is_none(), "{id}");
            w.click(("shot-caret", tool as usize), cx);
            assert!(w.try_find("shot-palette").is_some());
        }
        // A different caret moves the panel. Clicking its tool hides it.
        w.click(("shot-caret", DrawTool::Rect as usize), cx);
        assert!(view.read(cx).tool == DrawTool::Rect);
        assert!(w.try_find("shot-palette").is_some());
        w.click("t-rect", cx);
        assert!(w.try_find("shot-palette").is_none());
        assert!(view.read(cx).stack.items().is_empty());
    });
    assert!(COPIES.take().is_empty());
}

#[test]
fn palette_follows_the_tool_and_preserves_the_style_of_finished_marks() {
    use gpui_kit::test::TestWindowExt;
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.update(|_, cx| {
        view.update(cx, |t, cx| {
            t.selection = Some(Rect2D {
                x: 0.,
                y: 0.,
                w: 600.,
                h: 240.,
            });
            cx.notify();
        })
    });
    for key in ["1", "6", "2", "3", "4", "7", "8", "5"] {
        cx.simulate_keystrokes(key);
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("shot-palette").is_none(), "shortcut {key}");
            if !matches!(key, "1" | "6") {
                let tool = view.read(cx).tool;
                w.click(("shot-caret", tool as usize), cx);
                let panel = w.find("shot-palette").bounds();
                assert!(panel.top() > w.find("shot-toolbar").bounds().bottom());
                assert!(panel.left() >= px(0.) && panel.right() <= px(640.));
            }
        });
    }
    let control = |cx: &mut VisualTestContext, id: &'static str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find(id).bounds().center()
        })
    };
    let large = control(cx, "size-l");
    double_click(cx, large);
    cx.simulate_mouse_up(large, MouseButton::Left, Modifiers::default());
    assert!(COPIES.take().is_empty());
    let blue = control(cx, "c-b");
    cx.simulate_click(blue, Modifiers::default());
    let start = point(px(40.), px(80.));
    let end = point(px(140.), px(80.));
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());

    cx.simulate_keystrokes("8");
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("shot-palette").is_none());
        w.click(("shot-caret", super::DrawTool::Badge as usize), cx);
    });
    for id in ["size-s", "c-y"] {
        let pos = control(cx, id);
        cx.simulate_click(pos, Modifiers::default());
    }
    cx.simulate_click(point(px(200.), px(90.)), Modifiers::default());
    cx.simulate_keystrokes("7");
    cx.simulate_click(point(px(250.), px(100.)), Modifiers::default());
    cx.simulate_input("Hello");
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let marks = view.read(cx).stack.items();
        assert_eq!(marks.len(), 3);
        assert_eq!(marks[0].stroke_width, 6.);
        assert_eq!(marks[0].color.to_u32_rgb(), 0x10aeff);
        assert_eq!(marks[1].color.to_u32_rgb(), 0xffc300);
        assert!(matches!(
            marks[1].kind,
            super::AnnotationKind::Badge { radius: 10., .. }
        ));
        assert!(matches!(
            marks[2].kind,
            super::AnnotationKind::Text { font_size: 12., .. }
        ));
    });
    cx.simulate_keystrokes("enter");
    let copies = COPIES.take();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].get_pixel(80, 82).0, [0x10, 0xae, 0xff, 255]);
    assert_eq!(copies[0].get_pixel(80, 84).0[3], 0);
}

#[test]
fn toolbar_clicks_stay_local_and_double_clicking_the_editor_keeps_typed_text() {
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.simulate_click(point(px(80.), px(100.)), Modifiers::default());
    // With a full-screen selection the toolbar sits inside the crop.
    use gpui_kit::test::TestWindowExt;
    let first_tool = cx.update(|w, cx| {
        w.render_frame(cx);
        let bar = w.find("shot-toolbar").bounds();
        assert!(
            (f32::from(bar.right()) - 624.).abs() <= 1.,
            "toolbar bounds {bar:?}"
        );
        point(bar.left() + px(20.), bar.center().y)
    });
    double_click(cx, first_tool);
    assert!(!cx.windows().is_empty());
    assert!(COPIES.take().is_empty());
    cx.simulate_mouse_up(first_tool, MouseButton::Left, Modifiers::default());
    cx.simulate_keystrokes("7");
    cx.simulate_click(point(px(100.), px(100.)), Modifiers::default());
    cx.update(|w, cx| {
        let editor = view.read(cx).pending_text.as_ref().unwrap();
        assert!(editor.input.read(cx).focus_handle(cx).is_focused(w));
    });
    cx.simulate_input("suntools");
    cx.update(|_, cx| {
        let editor = view.read(cx).pending_text.as_ref().unwrap();
        assert_eq!(editor.input.read(cx).value().as_ref(), "suntools");
    });
    double_click(cx, point(px(130.), px(115.)));
    assert!(cx.windows().is_empty());
    let copies = COPIES.take();
    assert_eq!(copies.len(), 1);
    assert!(copies[0].pixels().any(|pixel| pixel[3] > 0));
}

#[test]
fn failed_export_keeps_selection_available_for_retry() {
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    let rect = Rect2D {
        x: 5.,
        y: 10.,
        w: 100.,
        h: 100.,
    };
    cx.update(|w, cx| {
        view.update(cx, |t, cx| {
            t.selection = Some(rect);
            t.closing = true;
            t.complete_export(Err(anyhow::anyhow!("read-only")), "保存", w, cx);
            assert!(!t.closing);
            assert_eq!(t.selection, Some(rect));
            assert!(t.toast.as_deref().unwrap().contains("重试"));
        })
    });
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(640.), gpui_kit::px(480.)));
    cx.simulate_keystrokes("right");
    cx.update(|_, cx| assert_eq!(view.read(cx).selection.unwrap().x, 6.));
    cx.update(|_, cx| {
        view.update(cx, |t, _| {
            for scale in [1., 1.25, 1.5, 2.] {
                t.view_size = (640. / scale, 480. / scale);
                t.selection = Some(rect);
                let origin = |r: Rect2D| ((r.x * scale).floor(), (r.y * scale).floor());
                let (x, y) = origin(rect);
                t.nudge_selection(1., 10.);
                assert_eq!(origin(t.selection.unwrap()), (x + 1., y + 10.));
                t.nudge_selection(-1., -10.);
                assert_eq!(origin(t.selection.unwrap()), (x, y));
            }
        })
    });
    // Invalidate the fixture session before the worker can open a native pin.
    cx.update(|w, cx| {
        use gpui_kit::{KeyDownEvent, Keystroke, PlatformInput};
        w.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: Keystroke::parse("p").unwrap(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        assert!(view.read(cx).closing);
        cx.global::<crate::state::AppState>()
            .windows
            .lock()
            .invalidate_screenshots();
    });
}

#[test]
fn plain_c_does_not_pick_color_while_secondary_c_copies_selection() {
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    let _ = TEXT_COPIES.take();
    let _ = COPIES.take();
    cx.simulate_keystrokes("c");
    assert!(TEXT_COPIES.take().is_empty());
    cx.update(|_, cx| assert!(view.read(cx).toast.is_none()));

    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.selection = Some(Rect2D {
                x: 20.,
                y: 20.,
                w: 120.,
                h: 80.,
            });
            cx.notify();
        });
    });
    cx.simulate_keystrokes("secondary-c");
    cx.run_until_parked();
    assert_eq!(COPIES.take().len(), 1);
    assert!(cx.windows().is_empty());
}

#[test]
fn global_pin_hotkey_pins_selected_screenshot_and_closes_all_overlays() {
    use crate::state::AppState;
    use crate::window_manager;

    let mut app = app();
    let (v1, cx1) = render(&mut app, |w, cx| {
        let view = super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
        cx.global::<AppState>()
            .windows
            .lock()
            .screenshots
            .push((w.window_handle(), cx.weak_entity()));
        view
    });
    cx1.simulate_resize(size(px(640.), px(480.)));

    let (v2, cx2) = render(&mut app, |w, cx| {
        let mut view =
            super::ScreenshotOverlayView::new(monitor().into(), None, (640., 0.), None, w, cx);
        view.selection = Some(Rect2D {
            x: 40.,
            y: 50.,
            w: 200.,
            h: 120.,
        });
        cx.global::<AppState>()
            .windows
            .lock()
            .screenshots
            .push((w.window_handle(), cx.weak_entity()));
        view
    });
    cx2.simulate_resize(size(px(640.), px(480.)));
    let _ = (v1, v2);

    app.update(window_manager::pin_clipboard_content);
    app.run_until_parked();

    app.update(|cx| {
        let reg = cx.global::<AppState>().windows.lock();
        assert!(reg.screenshots.is_empty());
        assert_eq!(reg.pins.len(), 1);
        let pin = reg.pins[0].1.upgrade().unwrap();
        assert_eq!(pin.read(cx).base_size(), (200., 120.));
    });
    assert_eq!(app.windows().len(), 1);
    assert!(COPIES.take().is_empty());
}

#[test]
fn global_pin_hotkey_pins_full_monitor_when_no_selection_exists() {
    use crate::state::AppState;
    use crate::window_manager;

    let mut app = app();
    let (_, cx) = render(&mut app, |w, cx| {
        let view = super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
        cx.global::<AppState>()
            .windows
            .lock()
            .screenshots
            .push((w.window_handle(), cx.weak_entity()));
        view
    });
    cx.simulate_resize(size(px(640.), px(480.)));

    let handled = app.update(window_manager::pin_active_screenshot);
    assert!(handled);
    app.run_until_parked();

    app.update(|cx| {
        let reg = cx.global::<AppState>().windows.lock();
        assert!(reg.screenshots.is_empty());
        assert_eq!(reg.pins.len(), 1);
        let pin = reg.pins[0].1.upgrade().unwrap();
        assert_eq!(pin.read(cx).base_size(), (640., 480.));
    });
}

#[test]
fn global_pin_hotkey_suppresses_qr_closing_pending_and_cleans_stale_screenshots() {
    use crate::state::AppState;
    use crate::window_manager;

    // QR capture mode: suppress without closing or pinning.
    {
        let mut app = app();
        let (view, cx) = render(&mut app, |w, cx| {
            let view =
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), Some(0), w, cx);
            cx.global::<AppState>()
                .windows
                .lock()
                .screenshots
                .push((w.window_handle(), cx.weak_entity()));
            view
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        assert!(app.update(window_manager::pin_active_screenshot));
        app.run_until_parked();
        app.update(|cx| {
            assert!(!view.read(cx).closing);
            assert!(cx.global::<AppState>().windows.lock().pins.is_empty());
        });
    }

    // Already closing overlay: suppress without opening a second pin.
    {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            let mut view =
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
            view.closing = true;
            cx.global::<AppState>()
                .windows
                .lock()
                .screenshots
                .push((w.window_handle(), cx.weak_entity()));
            view
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        assert!(app.update(window_manager::pin_active_screenshot));
        app.run_until_parked();
        app.update(|cx| assert!(cx.global::<AppState>().windows.lock().pins.is_empty()));
    }

    // Pending screenshot capture: suppress clipboard fallback.
    {
        let app = app();
        app.update(|cx| {
            cx.global::<AppState>().windows.lock().pending_screenshots = 1;
            assert!(window_manager::pin_active_screenshot(cx));
        });
    }

    // Stale closed screenshot handle: clean up and fall back to clipboard pinning.
    {
        let mut app = app();
        let (_, cx) = render(&mut app, |w, cx| {
            let view =
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
            cx.global::<AppState>()
                .windows
                .lock()
                .screenshots
                .push((w.window_handle(), cx.weak_entity()));
            view
        });
        cx.update(|w, _| w.remove_window());
        app.run_until_parked();
        app.update(|cx| {
            assert!(!window_manager::pin_active_screenshot(cx));
            assert!(
                cx.global::<AppState>()
                    .windows
                    .lock()
                    .screenshots
                    .is_empty()
            );
        });
    }
}

#[test]
fn configured_pin_hotkey_keystroke_pins_screenshot_and_skips_qr_mode() {
    use crate::state::AppState;

    for (spec, stroke) in [("Alt+KeyP", "alt-p"), ("F3", "f3")] {
        let mut app = app();
        app.update(|cx| {
            let state = cx.global::<AppState>().clone();
            let mut cfg = state.config();
            cfg.pin_clipboard_hotkey = spec.into();
            state.save_config(cfg, cx).unwrap();
        });

        let (_, cx) = render(&mut app, |w, cx| {
            let mut view =
                super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
            view.selection = Some(Rect2D {
                x: 24.,
                y: 32.,
                w: 180.,
                h: 96.,
            });
            view
        });
        cx.simulate_resize(size(px(640.), px(480.)));
        cx.simulate_keystrokes(stroke);
        cx.run_until_parked();

        app.update(|cx| {
            let reg = cx.global::<AppState>().windows.lock();
            assert_eq!(reg.pins.len(), 1, "spec {spec}");
            let pin = reg.pins[0].1.upgrade().unwrap();
            assert_eq!(pin.read(cx).base_size(), (180., 96.), "spec {spec}");
        });
    }

    // QR mode ignores the configured pin hotkey keystroke too.
    let mut app = app();
    app.update(|cx| {
        let state = cx.global::<AppState>().clone();
        let mut cfg = state.config();
        cfg.pin_clipboard_hotkey = "F3".into();
        state.save_config(cfg, cx).unwrap();
    });
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), Some(0), w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.simulate_keystrokes("f3");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert!(!view.read(cx).closing);
        assert!(cx.global::<AppState>().windows.lock().pins.is_empty());
    });
}

#[test]
fn cached_vector_paths_reuse_arc_until_stack_mutates() {
    use gpui_kit::test::TestWindowExt;
    use std::sync::Arc;
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        let mut v =
            super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx);
        v.selection = Some(Rect2D {
            x: 20.,
            y: 20.,
            w: 400.,
            h: 300.,
        });
        v
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    cx.simulate_keystrokes("5"); // Brush
    cx.simulate_mouse_down(
        point(px(60.), px(60.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(120.), px(100.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(160.), px(120.)),
        MouseButton::Left,
        Modifiers::default(),
    );

    let first_ops = cx.update(|w, cx| {
        w.render_frame(cx);
        let v = view.read(cx);
        assert_eq!(v.vector_cache.revision, v.stack.revision());
        assert_eq!(v.vector_cache.ops.len(), 1);
        Arc::clone(&v.vector_cache.ops)
    });

    // Moving the cursor without changing committed annotations must reuse the cached Arc.
    cx.simulate_mouse_move(point(px(220.), px(180.)), None, Modifiers::default());
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(Arc::ptr_eq(&first_ops, &view.read(cx).vector_cache.ops));
    });

    // Undo bumps the stack revision and rebuilds the cache.
    cx.simulate_keystrokes("secondary-z");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let v = view.read(cx);
        assert_eq!(v.vector_cache.revision, v.stack.revision());
        assert!(v.vector_cache.ops.is_empty());
        assert!(!Arc::ptr_eq(&first_ops, &v.vector_cache.ops));
    });
}

#[test]
fn space_pan_moves_new_selection_without_changing_dimensions() {
    use gpui_kit::{KeyUpEvent, Keystroke, PlatformInput};
    let mut app = app();
    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(monitor().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));

    cx.simulate_mouse_down(
        point(px(50.), px(60.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(150.), px(140.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).selection.unwrap(),
            Rect2D {
                x: 50.,
                y: 60.,
                w: 100.,
                h: 80.
            }
        );
    });

    // Hold Space while dragging past the left edge so clamping absorbs pointer overshoot.
    cx.simulate_keystrokes("space");
    cx.simulate_mouse_move(
        point(px(200.), px(170.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).selection.unwrap(),
            Rect2D {
                x: 100.,
                y: 90.,
                w: 100.,
                h: 80.
            }
        );
    });
    // Push past x=0 by 30px (clamped to x=0), then release Space and drag right by 20px:
    // selection width must grow smoothly by +20px without jumping.
    cx.simulate_mouse_move(
        point(px(70.), px(170.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).selection.unwrap(),
            Rect2D {
                x: 0.,
                y: 90.,
                w: 100.,
                h: 80.
            }
        );
    });

    // Releasing Space resumes resizing smoothly from the clamped corner.
    cx.update(|w, cx| {
        w.dispatch_event(
            PlatformInput::KeyUp(KeyUpEvent {
                keystroke: Keystroke::parse("space").unwrap(),
            }),
            cx,
        );
    });
    cx.simulate_mouse_move(
        point(px(90.), px(210.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(90.), px(210.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).selection.unwrap(),
            Rect2D {
                x: 0.,
                y: 90.,
                w: 120.,
                h: 120.
            }
        );
    });
}

#[test]
fn loupe_renders_and_shift_c_copies_pixel_hex_and_r_repeats_last_selection() {
    use gpui_kit::test::TestWindowExt;
    let mut app = app();
    let mut frame = monitor();
    let mut screen = RgbaImage::from_pixel(640, 480, image::Rgba([0x12, 0x34, 0x56, 255]));
    screen.put_pixel(100, 80, image::Rgba([0x0A, 0x84, 0xFF, 255]));
    frame.rgba = screen.into();

    let (view, cx) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(frame.clone().into(), None, (0., 0.), None, w, cx)
    });
    cx.simulate_resize(size(px(640.), px(480.)));
    let _ = TEXT_COPIES.take();
    let _ = COPIES.take();

    cx.simulate_mouse_move(point(px(100.), px(80.)), None, Modifiers::default());
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("shot-loupe-info").is_some());
    });
    cx.simulate_keystrokes("shift-c");
    assert_eq!(TEXT_COPIES.take(), ["#0A84FF"]);

    // Commit a selection so it is remembered in memory.
    let saved = Rect2D {
        x: 30.,
        y: 40.,
        w: 220.,
        h: 140.,
    };
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.selection = Some(saved);
            cx.notify();
        });
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(COPIES.take().len(), 1);

    // Next overlay restores the remembered selection on plain `r` before selecting.
    let (view2, cx2) = render(&mut app, |w, cx| {
        super::ScreenshotOverlayView::new(frame.into(), None, (0., 0.), None, w, cx)
    });
    cx2.simulate_resize(size(px(640.), px(480.)));
    cx2.simulate_keystrokes("r");
    cx2.update(|_, cx| {
        assert_eq!(view2.read(cx).selection, Some(saved));
    });
}
