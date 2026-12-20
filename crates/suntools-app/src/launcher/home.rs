use super::*;
use crate::ui::TEXT_SM;

const TILE_HEIGHT: f32 = 60.;
const TILE_GAP: f32 = 12.;
const INSET: f32 = 16.;
pub(super) const BANNER_HEIGHT: f32 = 58.;

fn grid_height(tile_count: usize) -> f32 {
    let rows = tile_count.div_ceil(HOME_COLS).max(1);
    rows as f32 * TILE_HEIGHT + (rows - 1) as f32 * TILE_GAP
}

pub(crate) fn home_height(tile_count: usize, has_clipboard: bool) -> f32 {
    let banner = if has_clipboard {
        BANNER_HEIGHT + TILE_GAP
    } else {
        0.
    };
    let frame = if cfg!(target_os = "macos") { 2. } else { 0. };
    (HEADER_HEIGHT + frame + INSET * 2. + grid_height(tile_count) + banner).min(520.)
}

impl AppState {
    fn visible_home_keys<'a>(&'a self, pins: &'a [String]) -> impl Iterator<Item = &'a str> {
        pins.iter().map(String::as_str).filter(|&key| {
            if key.starts_with("app:") {
                self.apps.contains_id(key)
            } else {
                key == "tool:settings" || self.engine.has_feature(key)
            }
        })
    }

    pub(crate) fn home_tile_count(&self) -> usize {
        self.engine
            .with_config(|cfg| self.visible_home_keys(&cfg.pinned_home_items).count())
    }

    pub(super) fn home_tile_at(&self, index: usize) -> Option<SearchItem> {
        self.engine.with_config(|cfg| {
            let key = self.visible_home_keys(&cfg.pinned_home_items).nth(index)?;
            resolve_home_tile(key, self)
        })
    }

    pub(super) fn home_tiles(&self) -> Vec<SearchItem> {
        self.engine.with_config(|cfg| {
            cfg.pinned_home_items
                .iter()
                .filter_map(|key| resolve_home_tile(key, self))
                .collect()
        })
    }
}

impl LauncherView {
    fn render_home_tile(
        i: usize,
        tile: SearchItem,
        selected: bool,
        compact: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tip = if i < 6 {
            let prefix = if cfg!(target_os = "macos") {
                "⌥"
            } else {
                "Alt+"
            };
            format!("{} · {prefix}{} 打开 · 右键管理固定项", tile.title, i + 1)
        } else {
            format!("{} · 右键管理固定项", tile.title)
        };
        let spacing = if compact { 8. } else { SPACE_3 };
        let tile = Arc::new(tile);
        let action = Arc::clone(&tile);
        let (hover, border, active) = (p.fill_secondary, p.border_strong, p.brand_soft);
        with_tip(
            div()
                .id(("home-tile", i))
                .flex()
                .items_center()
                .min_w_0()
                .h(px(TILE_HEIGHT))
                .px(px(spacing))
                .gap(px(spacing))
                .rounded(px(RADIUS_ITEM))
                .border_1()
                .border_color(if selected {
                    p.brand.opacity(0.85)
                } else {
                    p.border
                })
                .bg(if selected {
                    p.row_selected_bg
                } else {
                    p.surface
                })
                .when(!selected, |el| {
                    el.hover(move |s| s.bg(hover).border_color(border))
                })
                .active(move |s| s.bg(active))
                .cursor_pointer(),
            tip,
        )
        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
            if this.pointer_actually_moved(ev.position) && this.home_focus != HomeFocus::Tile(i) {
                this.home_focus = HomeFocus::Tile(i);
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, w, cx| {
            this.execute_item((*action).clone(), w, cx);
        }))
        .child(render_item_badge_with_path(
            if compact { 32. } else { 36. },
            tile.kind,
            tile.icon.as_deref(),
            tile.icon_path.as_deref(),
            None,
            p.is_dark,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(TEXT_MD))
                        .line_height(px(18.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text)
                        .truncate()
                        .child(tile.title.clone()),
                )
                .when_some(
                    tile.display_subtitle().filter(|s| !s.is_empty()),
                    |el, caption| {
                        el.child(
                            div()
                                .text_size(px(TEXT_XS))
                                .line_height(px(16.))
                                .text_color(p.text_secondary.opacity(0.84))
                                .truncate()
                                .child(caption.to_owned()),
                        )
                    },
                ),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.home_focus = HomeFocus::Tile(i);
                this.open_action_menu((*tile).clone(), Some(ev.position), cx);
                cx.stop_propagation();
            }),
        )
    }

    #[inline(never)]
    pub(super) fn render_home_body(
        &self,
        tiles: Vec<SearchItem>,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let count = tiles.len();
        let compact = window.viewport_size().width < px(660.);
        let selected = match self.home_focus {
            HomeFocus::Tile(i) if count > 0 => Some(i.min(count - 1)),
            _ => None,
        };
        // All rows share the same column tracks, including a partial last row.
        let content = if tiles.is_empty() {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(TILE_HEIGHT))
                .text_size(px(TEXT_SM))
                .text_color(p.text_secondary)
                .gap(px(12.))
                .child("右键搜索结果即可固定到首页")
                .child(
                    apple_filled_btn("restore-home", "恢复默认工具", p)
                        .on_click(cx.listener(|v, _, w, cx| {
                            let st = cx.global::<AppState>().clone();
                            let mut cfg = st.config();
                            cfg.pinned_home_items = cfg.home_preset.default_pins();
                            if let Err(e) = st.save_config(cfg, cx) {
                                v.show_toast(ToastKind::Error, format!("保存失败，{e}"), cx);
                                return;
                            }
                            v.home_focus = HomeFocus::Tile(0);
                            v.sync_window_size(w, true, cx);
                            v.focus_search(w, cx);
                            cx.notify();
                        }))
                        .test_support(),
                )
        } else {
            div()
                .grid()
                .grid_cols(HOME_COLS as u16)
                .grid_rows(count.div_ceil(HOME_COLS) as u16)
                .gap(px(TILE_GAP))
                .h(px(grid_height(count)))
                .children(tiles.into_iter().enumerate().map(|(i, tile)| {
                    Self::render_home_tile(i, tile, selected == Some(i), compact, p, cx)
                        .test_support()
                }))
        };
        div().flex().flex_col().flex_1().min_h_0().child(
            div()
                .id("home-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(INSET))
                .gap(px(TILE_GAP))
                .when_some(self.clipboard_suggestion.as_ref(), |el, s| {
                    el.child(self.render_clipboard_banner(s, p, window, cx))
                })
                .child(content.flex_shrink_0().w_full().my_auto()),
        )
    }
}
