//! JSON response as a collapsible tree with a filter, and search inside the
//! response. Only the rows that fit on screen are drawn, so a huge response
//! does not freeze the window.

use crate::palette::TextScale as _;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::Input,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::json_tree::{self, Kind, Row};
use reqster_core::t;
use serde_json::Value;

use crate::app::*;
use crate::palette;

/// Most rows built; past this, filter.
const MAX_ROWS: usize = 100_000;

pub struct JsonTree {
    /// `None` if the body is not valid JSON.
    pub value: Option<Rc<Value>>,
    pub collapsed: HashSet<String>,
    pub rows: Rc<Vec<Row>>,
    /// Filter `rows` were built with; `None` forces a rebuild.
    built_for: Option<String>,
    hits: usize,
}

impl Reqster {
    /// Is the current response shown as a tree?
    pub fn tree_view_active(&self) -> bool {
        self.ws.settings.json_tree
            && !self.resp_hex
            && matches!(&self.tab().response, Some(RespState::Ok(r)) if !r.is_binary() && r.syntax() == "json")
    }

    /// Builds the tree if needed and says whether the body could be read.
    fn ensure_json_tree(&mut self, cx: &App) -> bool {
        if self.jt.is_none() {
            let (value, big) = match &self.tab().response {
                Some(RespState::Ok(r)) => (serde_json::from_str::<Value>(&r.body_text()).ok(), r.body.len() > 200_000),
                _ => (None, false),
            };
            // Large responses start with the first level open and the rest
            // collapsed.
            let collapsed = match (&value, big) {
                (Some(v), true) => json_tree::container_pointers(v)
                    .into_iter()
                    .filter(|p| p.matches('/').count() > 1)
                    .collect(),
                _ => HashSet::new(),
            };
            self.jt = Some(JsonTree { value: value.map(Rc::new), collapsed, rows: Rc::new(Vec::new()), built_for: None, hits: 0 });
        }
        let filter = self.jt_filter.read(cx).value().trim().to_string();
        let Some(jt) = self.jt.as_mut() else { return false };
        let Some(value) = jt.value.clone() else { return false };
        if jt.built_for.as_deref() != Some(filter.as_str()) {
            let rows = json_tree::rows(&value, &jt.collapsed, &filter, MAX_ROWS);
            jt.hits = rows.iter().filter(|r| r.hit).count();
            jt.rows = Rc::new(rows);
            jt.built_for = Some(filter);
        }
        true
    }

    fn json_tree_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(jt) = self.jt.as_mut() {
            jt.built_for = None;
        }
        cx.notify();
    }

    pub fn toggle_json_node(&mut self, pointer: &str, cx: &mut Context<Self>) {
        if let Some(jt) = self.jt.as_mut() {
            if !jt.collapsed.remove(pointer) {
                jt.collapsed.insert(pointer.to_string());
            }
        }
        self.json_tree_changed(cx);
    }

    pub fn expand_json_tree(&mut self, cx: &mut Context<Self>) {
        if let Some(jt) = self.jt.as_mut() {
            jt.collapsed.clear();
        }
        self.json_tree_changed(cx);
    }

    pub fn collapse_json_tree(&mut self, cx: &mut Context<Self>) {
        if let Some(jt) = self.jt.as_mut() {
            if let Some(v) = &jt.value {
                jt.collapsed = json_tree::container_pointers(v);
            }
        }
        self.jt_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.json_tree_changed(cx);
    }

    /// Picks how to show the body: 0 formatted, 1 raw, 2 tree,
    /// 3 page preview. The choice
    /// is remembered for the next responses.
    /// Views: 0 pretty, 1 raw, 2 tree, 3 page preview, 4 hex, 5 back
    /// from hex to the view the settings keep.
    pub fn set_response_view(&mut self, view: usize, window: &mut Window, cx: &mut Context<Self>) {
        let hex = view == 4;
        if self.resp_hex != hex {
            self.resp_hex = hex;
            self.show_response(window, cx);
        }
        if view >= 4 {
            cx.notify();
            return;
        }
        let preview = view == 3;
        if self.ws.settings.html_preview != preview {
            self.ws.settings.html_preview = preview;
            self.persist();
        }
        if preview {
            cx.notify();
            return;
        }
        let tree = view == 2;
        if self.ws.settings.json_tree != tree {
            self.ws.settings.json_tree = tree;
            self.persist();
        }
        if !tree {
            self.set_pretty_response(view == 0, window, cx);
        }
        cx.notify();
    }

    /// Opens body search: the filter in the tree, or the editor's search
    /// bar in the text.
    pub fn open_response_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resp_section = 0;
        if self.tree_view_active() {
            self.jt_filter.update(cx, |s, cx| s.focus(window, cx));
        } else {
            self.resp_body.update(cx, |s, cx| {
                s.focus(window, cx);
                s.open_search(false, cx);
            });
        }
        cx.notify();
    }

    fn copy_json_value(&mut self, pointer: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.jt.as_ref().and_then(|jt| jt.value.as_ref()).and_then(|v| json_tree::value_text(v, pointer));
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            window.push_notification(t!("Value copied."), cx);
        }
    }

    fn copy_json_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
        window.push_notification(t!("Path copied: {path}", path = path), cx);
    }

    /// The tree with its filter bar. `None` if the body is not valid JSON
    /// (the text is shown instead).
    pub fn render_json_tree(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.ensure_json_tree(cx) {
            return None;
        }
        let jt = self.jt.as_ref()?;
        let rows = jt.rows.clone();
        let hits = jt.hits;
        let count = rows.len();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let filtering = !self.jt_filter.read(cx).value().trim().is_empty();

        let toolbar = h_flex()
            .gap_2()
            .pb_2()
            .child(
                div().w(px(280.)).child(
                    Input::new(&self.jt_filter)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).xsmall().text_color(muted)),
                ),
            )
            .when(filtering, |d| {
                d.child(div().text_meta().text_color(muted).child(match hits {
                    0 => t!("Nothing matches").to_string(),
                    1 => t!("1 match").to_string(),
                    n => t!("{n} matches", n = n),
                }))
            })
            .child(div().flex_1())
            .when(!filtering, |d| {
                d.child(
                    crate::ui::btn("jt-expand")
                        .icon(Lucide::ChevronsUpDown)
                        .label(t!("Expand all"))
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.expand_json_tree(cx))),
                )
                .child(
                    crate::ui::btn("jt-collapse")
                        .icon(Lucide::ChevronsDownUp)
                        .label(t!("Collapse all"))
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_json_tree(cx))),
                )
            });

        let body: AnyElement = if count == 0 {
            v_flex()
                .p_2()
                .gap_1()
                .text_color(muted)
                .child(if filtering { t!("No key or value matches the filter.") } else { t!("The JSON is empty.") })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "json-tree",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _w, cx| {
                            range.map(|i| this.render_json_row(&rows[i], i, cx)).collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.jt_scroll)
                    .size_full(),
                )
                .vertical_scrollbar(&self.jt_scroll)
                .into_any_element()
        };

        Some(
            v_flex()
                .size_full()
                .child(toolbar)
                .child(body)
                .when(count >= MAX_ROWS, |d| {
                    d.child(
                        div()
                            .pt_1()
                            .text_meta()
                            .text_color(muted)
                            .child(t!("Showing the first 100,000 rows. Use the filter to find the rest.")),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_json_row(&self, row: &Row, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let mono = theme.mono_font_family.clone();
        let value_color = match row.kind {
            Kind::String => palette::green(),
            Kind::Number => palette::blue(),
            Kind::Bool => palette::amber(),
            Kind::Null | Kind::Object | Kind::Array => muted,
        };
        let pointer = row.pointer.clone();
        let p_copy = row.pointer.clone();
        let path = row.path.clone();
        let expandable = row.expandable;
        let preview = match (row.kind, row.expanded) {
            (Kind::Object, false) => format!("{{…}} {}", row.preview),
            (Kind::Array, false) => format!("[…] {}", row.preview),
            _ => row.preview.clone(),
        };
        h_flex()
            .id(("jrow", ix))
            .group("jrow")
            .h(px(24.))
            .w_full()
            .pl(px(4. + row.depth as f32 * 16.))
            .pr_1()
            .gap_1()
            .rounded_sm()
            .font_family(mono)
            .text_body()
            .hover(|s| s.bg(theme.list_hover))
            .when(row.hit, |d| d.bg(theme.warning.opacity(0.14)))
            .when(expandable, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle_json_node(&pointer, cx)))
            })
            .child(
                div()
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(muted)
                    .when(expandable, |d| {
                        d.child(Icon::new(if row.expanded { IconName::ChevronDown } else { IconName::ChevronRight }).xsmall())
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .child(
                        div()
                            .max_w(px(320.))
                            .truncate()
                            .text_color(if row.index { muted } else { palette::purple() })
                            .child(row.label.clone()),
                    )
                    .child(div().text_color(muted).child(":")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(value_color)
                    .when(row.kind == Kind::Null, |d| d.italic())
                    .child(preview),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .opacity(0.)
                    .group_hover("jrow", |s| s.opacity(1.))
                    .child(
                        crate::ui::btn(("jt-copy", ix))
                            .icon(IconName::Copy)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Copy value"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.copy_json_value(&p_copy, w, cx);
                            })),
                    )
                    .child(
                        crate::ui::btn(("jt-path", ix))
                            .icon(Lucide::Route)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Copy path"))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.copy_json_path(&path, w, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}
