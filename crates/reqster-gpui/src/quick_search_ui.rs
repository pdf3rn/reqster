//! Quick search (Ctrl+K): a window with a text field and the list of
//! matching requests. Arrows to move, Enter to open.

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, input::{Input, InputState}, kbd::Kbd, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

use reqster_core::search::{self, Hit};
use reqster_core::{t, Item, RequestKind};

use crate::app::*;
use crate::palette;

type Cx<'a> = Context<'a, Reqster>;

/// Search index and the latest results.
#[derive(Default)]
pub struct PaletteCache {
    index: Option<Rc<search::SearchIndex>>,
    hits: Option<(String, Rc<Vec<Hit>>)>,
}

/// Maximum number of results shown.
const LIMIT: usize = 60;

fn badge(h: &Hit) -> (&'static str, Hsla) {
    match h.kind {
        RequestKind::WebSocket => ("WS", palette::cyan()),
        RequestKind::Grpc => ("gRPC", palette::violet()),
        RequestKind::Sse => ("SSE", palette::teal()),
        RequestKind::Http => (crate::ui::method_short(h.method), crate::ui::method_color(h.method)),
    }
}

impl Reqster {
    /// Results for the current text. The index is built once and the results
    /// are kept until the text changes, so redrawing or moving the selection
    /// does not search all the requests again.
    pub fn palette_hits(&self, cx: &App) -> Rc<Vec<Hit>> {
        let q = self.palette_input.read(cx).value().to_string();
        let mut cache = self.palette_cache.borrow_mut();
        if let Some((cached_q, hits)) = &cache.hits {
            if *cached_q == q {
                return hits.clone();
            }
        }
        let index = cache.index.get_or_insert_with(|| Rc::new(search::SearchIndex::new(&self.ws))).clone();
        let hits = Rc::new(index.search(&q, LIMIT));
        cache.hits = Some((q, hits.clone()));
        hits
    }

    /// Has to be called when the saved requests or the history change: the
    /// search and the side tree are rebuilt.
    pub fn forget_palette_index(&self) {
        *self.palette_cache.borrow_mut() = PaletteCache::default();
        *self.tree_cache.borrow_mut() = Default::default();
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Cx) {
        if window.has_active_dialog(cx) {
            return;
        }
        self.palette_sel = 0;
        self.forget_palette_index();
        self.palette_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        let view = cx.entity().downgrade();
        let input = self.palette_input.clone();
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            let back = view.clone();
            d.w(px(640.))
                .margin_top(px(90.))
                .on_close(move |_, w, cx| {
                    // When closing with Esc, the keyboard goes back to the app.
                    if let Some(this) = back.upgrade() {
                        let f = this.read(cx).focus.clone();
                        w.focus(&f, cx);
                    }
                })
                .close_button(false)
                .p_0()
                .child(this.update(cx, |this, cx| this.render_palette(&input, cx).into_any_element()))
        });
    }

    /// Moves the selection and keeps it in view.
    pub fn move_palette(&mut self, step: isize, cx: &mut Cx) {
        let n = self.palette_hits(cx).len();
        if n == 0 {
            return;
        }
        let cur = self.palette_sel.min(n - 1) as isize;
        self.palette_sel = (cur + step).rem_euclid(n as isize) as usize;
        self.palette_scroll.scroll_to_item(self.palette_sel);
        cx.notify();
    }

    pub fn open_palette_hit(&mut self, ix: usize, window: &mut Window, cx: &mut Cx) {
        let Some(h) = self.palette_hits(cx).get(ix).cloned() else { return };
        let req = self.ws.collection(h.collection).and_then(|c| c.find(h.request)).and_then(|it| match it {
            Item::Request(r) => Some(r.clone()),
            _ => None,
        });
        window.close_dialog(cx);
        if let Some(r) = req {
            // Show it in the tree.
            self.reveal_in_tree(h.collection, h.request, cx);
            self.open_request(r, Some(h.collection), window, cx);
            self.url.update(cx, |s, cx| s.focus(window, cx));
        } else {
            window.focus(&self.focus, cx);
        }
    }

    fn render_palette(&mut self, input: &Entity<InputState>, cx: &mut Cx) -> impl IntoElement {
        let hits = self.palette_hits(cx);
        let empty_query = self.palette_input.read(cx).value().trim().is_empty();
        let sel = self.palette_sel.min(hits.len().saturating_sub(1));
        let theme = cx.theme().clone();
        let view = cx.entity().downgrade();

        let mut list = v_flex()
            .id("palette-list")
            .track_scroll(&self.palette_scroll)
            .overflow_y_scroll()
            .max_h(px(380.))
            .px_2()
            .pb_2();

        let recent_count = if empty_query { hits.iter().take_while(|h| h.recent).count() } else { 0 };
        let section = |text: &'static str| {
            div().px_2().pt_2().pb_1().text_xs().text_color(theme.muted_foreground).child(text)
        };
        if hits.is_empty() {
            let text = if self.ws.collections.iter().all(|c| c.items.is_empty()) {
                t!("There are no saved requests in this space yet.")
            } else {
                t!("No requests match.")
            };
            list = list.child(div().px_2().py_6().text_sm().text_center().text_color(theme.muted_foreground).child(text));
        } else if recent_count > 0 {
            list = list.child(section(t!("Recently used")));
        }

        for (i, h) in hits.iter().enumerate() {
            if empty_query && i == recent_count && recent_count > 0 {
                list = list.child(section(t!("All requests")));
            }
            let (label, color) = badge(h);
            let on = i == sel;
            let v = view.clone();
            list = list.child(
                h_flex()
                    .id(("palette-hit", i))
                    .gap_3()
                    .px_2()
                    .py_1p5()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme.list_active))
                    .when(!on, |d| d.hover(|s| s.bg(theme.list_hover)))
                    .on_click(move |_, w, cx| {
                        let _ = v.update(cx, |this, cx| this.open_palette_hit(i, w, cx));
                    })
                    .child(
                        div()
                            .w(px(46.))
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(label),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(h.name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .truncate()
                                    .text_color(theme.muted_foreground)
                                    .child(if h.url.is_empty() { h.path.clone() } else { format!("{}  ·  {}", h.path, h.url) }),
                            ),
                    )
                    .when(on, |d| {
                        d.child(Icon::new(gpui_kit::assets::IconName::CornerDownLeft).xsmall().text_color(theme.muted_foreground))
                    }),
            );
        }

        let v_up = view.clone();
        v_flex()
            .w_full()
            .capture_key_down(move |ev: &KeyDownEvent, _, cx| {
                let step = match ev.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -8,
                    "pagedown" => 8,
                    _ => return,
                };
                cx.stop_propagation();
                let _ = v_up.update(cx, |this, cx| this.move_palette(step, cx));
            })
            .child(
                div().p_2().border_b_1().border_color(theme.border).child(
                    Input::new(input)
                        .appearance(false)
                        .prefix(Icon::new(IconName::Search).small().text_color(theme.muted_foreground))
                        .cleanable(true),
                ),
            )
            .child(list)
            .child(
                h_flex()
                    .gap_4()
                    .px_4()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(h_flex().gap_1().child(Kbd::label("↑")).child(Kbd::label("↓")).child(t!("move")))
                    .child(h_flex().gap_1().child(Kbd::label("Enter")).child(t!("open")))
                    .child(h_flex().gap_1().child(Kbd::label("Esc")).child(t!("close")))
                    .child(div().flex_1())
                    .child(t!("Name, URL, method or folder")),
            )
    }
}
