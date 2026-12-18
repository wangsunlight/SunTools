use crate::ui::{RADIUS_CHIP, SPACE_1, SPACE_2, SPACE_3};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::*;
use std::time::{Duration, Instant};

/// Tracks a loading indicator using Tip 017 thresholds:
/// - Never flashes for waits under `300ms`
/// - Once visible, stays visible for at least `500ms` so transitions feel calm.
#[derive(Default)]
pub struct DelayedLoader {
    token: u64,
    busy: bool,
    visible: bool,
    shown_at: Option<Instant>,
}

impl DelayedLoader {
    pub fn reset(&mut self) {
        self.token += 1;
        self.busy = false;
        self.visible = false;
        self.shown_at = None;
    }

    pub fn begin(&mut self) -> u64 {
        self.token += 1;
        self.busy = true;
        self.token
    }

    /// Marks the loader visible if `token` is still the active busy operation.
    pub fn on_delay_elapsed(&mut self, token: u64) -> bool {
        if self.busy && self.token == token && !self.visible {
            self.visible = true;
            self.shown_at = Some(Instant::now());
            true
        } else {
            false
        }
    }

    /// Ends the operation. Returns `Some(remaining_delay)` if the skeleton should remain visible
    /// briefly to honor the 500ms minimum duration.
    pub fn finish(&mut self, token: u64) -> Option<Duration> {
        if self.token != token {
            return None;
        }
        self.busy = false;
        if !self.visible {
            return None;
        }
        let elapsed = self.shown_at.map(|t| t.elapsed()).unwrap_or_default();
        let min_show = Duration::from_millis(500);
        if elapsed >= min_show {
            self.visible = false;
            self.shown_at = None;
            None
        } else {
            Some(min_show - elapsed)
        }
    }

    pub fn hide_if(&mut self, token: u64) -> bool {
        if !self.busy && self.token == token && self.visible {
            self.visible = false;
            self.shown_at = None;
            true
        } else {
            false
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

/// Real-sized skeleton rows matching `FileSearchView` rows (no layout jump).
pub fn file_list_skeleton(rows: usize) -> Div {
    let widths = [160.0_f32, 210.0, 140.0, 190.0, 175.0, 150.0];
    div()
        .flex()
        .flex_col()
        .py(px(SPACE_1))
        .children((0..rows).map(|i| {
            let w = widths[i % widths.len()];
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_2))
                .h(px(44.))
                .px(px(SPACE_3))
                .mx(px(SPACE_2))
                .child(Skeleton::new().size(px(20.)).rounded(px(RADIUS_CHIP)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .flex_1()
                        .child(Skeleton::new().w(px(w)).h(px(12.)).rounded(px(RADIUS_CHIP)))
                        .child(
                            Skeleton::new()
                                .secondary()
                                .w(px((w + 48.0).min(240.0)))
                                .h(px(10.))
                                .rounded(px(RADIUS_CHIP)),
                        ),
                )
        }))
}

/// Skeleton lines for the file preview pane.
pub fn preview_skeleton() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(SPACE_2))
        .p(px(SPACE_1))
        .child(
            Skeleton::new()
                .w(px(220.))
                .h(px(12.))
                .rounded(px(RADIUS_CHIP)),
        )
        .child(
            Skeleton::new()
                .w(px(300.))
                .h(px(12.))
                .rounded(px(RADIUS_CHIP)),
        )
        .child(
            Skeleton::new()
                .secondary()
                .w(px(260.))
                .h(px(12.))
                .rounded(px(RADIUS_CHIP)),
        )
        .child(
            Skeleton::new()
                .secondary()
                .w(px(190.))
                .h(px(12.))
                .rounded(px(RADIUS_CHIP)),
        )
        .child(
            Skeleton::new()
                .secondary()
                .w(px(240.))
                .h(px(12.))
                .rounded(px(RADIUS_CHIP)),
        )
}

/// Keep index counters current while the scanner is active. One timer per
/// visible view, stopped on completion or when the view is dropped.
#[derive(Default)]
pub(crate) struct IndexProgress(Option<Task<()>>);

impl IndexProgress {
    pub(crate) fn watch<V: 'static>(&mut self, running: bool, cx: &mut Context<V>) {
        if !running {
            self.0 = None;
            return;
        }
        if self.0.is_some() {
            return;
        }
        self.0 = Some(cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(750)).await;
                if !matches!(
                    this.update(cx, |_, cx| {
                        cx.notify();
                        cx.global::<crate::state::AppState>()
                            .files
                            .status()
                            .indexing
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::DelayedLoader;
    #[test]
    fn cleared_requests_cannot_show_or_hide_a_later_loader() {
        let mut state = DelayedLoader::default();
        let a = state.begin();
        state.reset();
        let b = state.begin();
        assert!(!state.on_delay_elapsed(a));
        assert!(state.on_delay_elapsed(b));
        assert!(state.finish(a).is_none());
        assert!(state.is_busy() && state.is_visible());
        assert!(!state.hide_if(a));
        state.reset();
        assert!(!state.is_visible() && !state.is_busy());
    }
}
