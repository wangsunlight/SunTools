use super::*;

/// One editor tree per tool, including its selection, undo history and background work.
/// The launcher supplies its own sidebar. A detached window renders the same pages as tabs.
#[derive(Default)]
pub(crate) struct CryptoTabs {
    pages: [Option<Entity<CryptoView>>; 4],
    current: usize,
}

impl CryptoTabs {
    pub fn current(&self) -> usize {
        self.current
    }

    pub fn get(&self, tab: usize) -> Option<&Entity<CryptoView>> {
        self.pages.get(tab)?.as_ref()
    }

    pub(crate) fn is_picking_file(&self, cx: &App) -> bool {
        self.pages
            .iter()
            .flatten()
            .any(|page| page.read(cx).picking_file)
    }

    pub fn activate(
        &mut self,
        tab: usize,
        initial: Option<String>,
        encoding: Option<EncodingKind>,
        embedded: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<CryptoView> {
        let tab = tab.min(self.pages.len() - 1);
        self.current = tab;
        if let Some(page) = &self.pages[tab] {
            page.update(cx, |v, cx| v.activate(initial, encoding, window, cx));
            return page.clone();
        }
        let page = cx.new(|cx| CryptoView::new(tab, initial, encoding, embedded, window, cx));
        self.pages[tab] = Some(page.clone());
        page
    }

    pub fn release(&mut self, id: EntityId) {
        for slot in &mut self.pages {
            if slot.as_ref().is_some_and(|page| page.entity_id() == id) {
                *slot = None;
                break;
            }
        }
        if self.pages[self.current].is_none() {
            self.current = 0;
        }
    }

    pub fn wrap(page: Entity<CryptoView>, cx: &mut App) -> AnyView {
        if page.read(cx).embedded {
            return page.into();
        }
        let current = page.read(cx).tab;
        cx.new(|_| {
            let mut tabs = Self {
                current,
                ..Default::default()
            };
            tabs.pages[current] = Some(page);
            tabs
        })
        .into()
    }
}

impl Render for CryptoTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::of(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .justify_center()
                    .py(px(8.))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .child(
                        TabBar::new("crypto-det-tabs")
                            .segmented()
                            .small()
                            .selected_index(self.current)
                            .on_click(cx.listener(|this, idx: &usize, w, cx| {
                                this.activate(*idx, None, None, false, w, cx);
                                cx.notify();
                            }))
                            .child(Tab::new().label("编解码"))
                            .child(Tab::new().label("哈希校验"))
                            .child(Tab::new().label("对称加密"))
                            .child(Tab::new().label("JWT 解析")),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .children(self.get(self.current).cloned()),
            )
    }
}
