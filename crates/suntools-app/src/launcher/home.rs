use super::*;

impl LauncherView {
    pub(super) fn home_tiles(&self, cx: &App) -> Vec<HomeTile> {
        let state = cx.global::<AppState>();
        let cfg = state.config();
        let mut tiles: Vec<HomeTile> = cfg
            .pinned_home_items
            .iter()
            .filter_map(|k| resolve_home_tile(k, state))
            .collect();
        if tiles.is_empty() {
            tiles = cfg
                .home_preset
                .default_pins()
                .iter()
                .filter_map(|k| resolve_home_tile(k, state))
                .collect();
        }
        tiles
    }

    pub(super) fn recent_home_items(&self, cx: &App) -> Vec<SearchItem> {
        let state = cx.global::<AppState>();
        let pinned: std::collections::HashSet<String> =
            state.config().pinned_home_items.into_iter().collect();
        let mut out = Vec::new();
        for id in state.engine.top_frecency_ids(6 + pinned.len()) {
            if pinned.contains(&id) {
                continue;
            }
            let item = if id.starts_with("app:") {
                state.apps.item_by_id(&id)
            } else if id.starts_with("feat:") {
                state.engine.feature_item_by_id(&id)
            } else {
                None
            };
            if let Some(it) = item {
                if let Some(pk) = pin_key_for_item(&it)
                    && pinned.contains(&pk)
                {
                    continue;
                }
                if !out.iter().any(|x: &SearchItem| x.id == it.id) {
                    out.push(it);
                }
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }

    #[inline(never)]
    pub(super) fn render_home_body(
        &self,
        shot_hotkey: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let tiles = self.home_tiles(cx);
        let tile_count = tiles.len();
        let selected = self.selected.min(tile_count.saturating_sub(1));
        let shot_short = shot_hotkey.replace(" + ", "+");
        let row_count = tile_count.div_ceil(HOME_COLS);
        let recent = self.recent_home_items(cx);

        let mut grid_rows = Vec::with_capacity(row_count);
        for row_idx in 0..row_count {
            let start = row_idx * HOME_COLS;
            let end = (start + HOME_COLS).min(tile_count);
            let mut row_el = div().flex().items_stretch().gap(px(10.));
            for (offset, tile) in tiles[start..end].iter().enumerate() {
                let i = start + offset;
                let is_sel = !self.clip_selected && i == selected;
                let hover_bg = p.row_selected_bg;
                let shortcut_tag: Option<String> = if matches!(tile.action, HomeAction::Screenshot)
                {
                    Some(shot_short.clone())
                } else if is_sel {
                    Some("↵".into())
                } else {
                    None
                };
                let act = tile.action.clone();
                row_el = row_el.child(
                    div()
                        .id(("home-tile", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .flex_1()
                        .min_w_0()
                        .h(px(56.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if is_sel { p.brand_border } else { p.border })
                        .bg(if is_sel { p.row_selected_bg } else { p.surface })
                        .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                        .cursor_pointer()
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if this.pointer_actually_moved(ev.position)
                                && (this.clip_selected || this.selected != i)
                            {
                                this.clip_selected = false;
                                this.selected = i;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.execute_home_action(act.clone(), w, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .flex_1()
                                .min_w_0()
                                .child(render_item_badge_with_path(
                                    34.,
                                    tile.kind,
                                    Some(&tile.icon_name),
                                    tile.icon_path.as_deref(),
                                    None,
                                    p.is_dark,
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.5))
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(tile.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(TEXT_2XS + 0.5))
                                                .text_color(p.text_muted)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(tile.caption.clone()),
                                        ),
                                ),
                        )
                        .when_some(shortcut_tag, |el, tag| el.child(kbd_chip(tag, &p))),
                );
            }
            for _ in (end - start)..HOME_COLS {
                row_el = row_el.child(div().flex_1());
            }
            grid_rows.push(row_el);
        }

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .px(px(16.))
            .py(px(16.))
            .gap(px(12.))
            .when_some(self.clipboard_suggestion.as_ref(), |el, s| {
                el.child(self.render_clipboard_banner(s, p, cx))
            })
            .child(div().flex().flex_col().gap(px(10.)).children(grid_rows))
            .when(!recent.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .pt(px(2.))
                        .child(section_label("最近使用", &p))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .overflow_hidden()
                                .children(recent.into_iter().enumerate().map(|(ri, item)| {
                                    let it_click = item.clone();
                                    let hover_bg = p.surface_hover;
                                    div()
                                        .id(("recent-item", ri))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .min_w_0()
                                        .h(px(28.))
                                        .px(px(8.))
                                        .max_w(px(136.))
                                        .rounded(px(7.))
                                        .bg(p.surface)
                                        .border_1()
                                        .border_color(p.border_subtle)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |t, _, w, cx| {
                                            t.execute_item(it_click.clone(), false, w, cx);
                                        }))
                                        .child(render_item_badge_with_path(
                                            18.,
                                            item.kind,
                                            item.icon.as_deref(),
                                            item.icon_path.as_deref(),
                                            None,
                                            p.is_dark,
                                        ))
                                        .child(
                                            div()
                                                .text_size(px(TEXT_XS))
                                                .text_color(p.text_secondary)
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .child(item.title),
                                        )
                                })),
                        ),
                )
            })
    }
}
