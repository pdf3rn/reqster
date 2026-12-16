//! Collections tree of the sidebar. A flat list of what is visible is built
//! and only the rows that fit on screen are drawn, so the app stays quick
//! even with thousands of saved requests.

use crate::palette::TextScale as _;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    h_flex,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::{DropPlace, Item, Method, Request, RequestKind, Workspace, count_requests, fold_text, request_matches, t};
use uuid::Uuid;

use crate::app::*;
use crate::coll_ui::CollSection;
use crate::ui::{NameDialog, act};

type Cx<'a> = Context<'a, Reqster>;

fn kind_badge(kind: RequestKind, method: Method) -> (&'static str, Hsla) {
    crate::ui::kind_badge(kind, method)
}

/// What is dragged in the tree: a request or a folder. It is also drawn as
/// the label that follows the pointer.
#[derive(Clone)]
pub struct DragTreeItem {
    pub cid: Uuid,
    pub id: Uuid,
    pub label: SharedString,
    pub badge: Option<(&'static str, Hsla)>,
    /// Where the row was grabbed; the label is offset so it does not cover the target.
    pub grab: Point<Pixels>,
}

impl Render for DragTreeItem {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pill = h_flex()
            .gap_2()
            .h(px(28.))
            .px_3()
            .max_w(px(280.))
            .rounded(px(5.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_body()
            .text_color(theme.foreground)
            .child(match self.badge {
                Some((t, c)) => div().text_meta().font_weight(FontWeight::BOLD).text_color(c).child(t).into_any_element(),
                None => Icon::new(IconName::FolderOpen).small().into_any_element(),
            })
            .child(div().truncate().child(self.label.clone()));
        div().pl(self.grab.x + px(14.)).pt(self.grab.y + px(10.)).child(pill)
    }
}

/// Where the dragged item would land, given the row under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropHint {
    Before(Uuid),
    After(Uuid),
    /// Inside a folder, or the collection if it is its id.
    Into(Uuid),
}

/// Fixed height of each tree row.
const ROW_H: f32 = 24.;

#[derive(Clone)]
pub enum TreeRow {
    Coll { cid: Uuid, name: SharedString, count: usize, open: bool },
    Folder { cid: Uuid, fid: Uuid, name: SharedString, depth: usize, open: bool, scripts: bool },
    /// Method and kind are stored without color: color depends on the theme
    /// and is worked out when drawing.
    Req { cid: Uuid, rid: Uuid, name: SharedString, method: Method, kind: RequestKind, depth: usize },
    /// Collection with nothing inside.
    Empty,
}

fn words_match(text: &str, q: &str) -> bool {
    let t = fold_text(text);
    q.split_whitespace().all(|w| t.contains(w))
}

/// Adds the rows of `items` and returns how many requests remained.
/// With `q` it filters; without `q` it respects closed folders.
fn walk(
    items: &[Item],
    cid: Uuid,
    depth: usize,
    q: Option<&str>,
    force_open: bool,
    expanded: &HashSet<Uuid>,
    out: &mut Vec<TreeRow>,
) -> usize {
    let mut n = 0;
    for it in items {
        match it {
            Item::Request(r) => {
                if q.is_none_or(|q| request_matches(r, q)) {
                    out.push(TreeRow::Req {
                        cid,
                        rid: r.id,
                        name: r.name.clone().into(),
                        method: r.method,
                        kind: r.kind,
                        depth,
                    });
                    n += 1;
                }
            }
            Item::Folder(f) => {
                // If the folder matches by name it is shown in full.
                let q_kids = q.filter(|q| !words_match(&f.name, q));
                let open = force_open || expanded.contains(&f.id);
                let at = out.len();
                let kids = if open {
                    walk(&f.items, cid, depth + 1, q_kids, force_open, expanded, out)
                } else {
                    count_requests(&f.items)
                };
                if q.is_some() && q_kids.is_some() && kids == 0 {
                    out.truncate(at);
                    continue;
                }
                out.insert(
                    at,
                    TreeRow::Folder {
                        cid,
                        fid: f.id,
                        name: f.name.clone().into(),
                        depth,
                        open,
                        scripts: !f.scripts.is_empty(),
                    },
                );
                n += kids;
            }
        }
    }
    n
}

/// Visible tree rows. `q` comes already normalized (it may be empty).
pub fn tree_rows(ws: &Workspace, expanded: &HashSet<Uuid>, q: &str) -> Vec<TreeRow> {
    let searching = !q.trim().is_empty();
    let mut out = Vec::new();
    for c in &ws.collections {
        let q_items = if searching && !words_match(&c.name, q) { Some(q) } else { None };
        let open = searching || expanded.contains(&c.id);
        let at = out.len();
        let count = if open { walk(&c.items, c.id, 1, q_items, searching, expanded, &mut out) } else { count_requests(&c.items) };
        if q_items.is_some() && count == 0 {
            out.truncate(at);
            continue;
        }
        let empty = open && c.items.is_empty();
        out.insert(at, TreeRow::Coll { cid: c.id, name: c.name.clone().into(), count, open });
        if empty {
            out.push(TreeRow::Empty);
        }
    }
    out
}

/// Folders that contain the request, from the outside in.
fn folders_to(items: &[Item], rid: Uuid, out: &mut Vec<Uuid>) -> bool {
    for it in items {
        match it {
            Item::Request(r) if r.id == rid => return true,
            Item::Folder(f) => {
                out.push(f.id);
                if folders_to(&f.items, rid, out) {
                    return true;
                }
                out.pop();
            }
            _ => {}
        }
    }
    false
}

/// Last rows built, so the whole tree is not walked on every frame.
#[derive(Default)]
pub struct TreeCache {
    key: Option<(u64, String)>,
    rows: Rc<Vec<TreeRow>>,
}

impl Reqster {
    /// Tree rows, rebuilt only if something saved, what is open or the
    /// filter text changed.
    pub(crate) fn cached_tree_rows(&self, q: &str) -> Rc<Vec<TreeRow>> {
        use std::hash::{Hash, Hasher};
        let mut ids: Vec<&Uuid> = self.expanded.iter().collect();
        ids.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ids.hash(&mut h);
        let key = (h.finish(), q.to_string());
        let mut cache = self.tree_cache.borrow_mut();
        if cache.key.as_ref() != Some(&key) {
            cache.rows = Rc::new(tree_rows(&self.ws, &self.expanded, q));
            cache.key = Some(key);
        }
        cache.rows.clone()
    }

    /// Opens the collection and folders of a request and brings it into
    /// view in the tree.
    pub(crate) fn reveal_in_tree(&mut self, cid: Uuid, rid: Uuid, cx: &App) {
        let mut path = Vec::new();
        if let Some(c) = self.ws.collection(cid) {
            folders_to(&c.items, rid, &mut path);
        }
        self.expanded.insert(cid);
        for f in path {
            self.expanded.insert(f);
        }
        let q = fold_text(self.side_search.read(cx).value().trim());
        let rows = self.cached_tree_rows(&q);
        if let Some(ix) = rows.iter().position(|r| matches!(r, TreeRow::Req { rid: x, .. } if *x == rid)) {
            self.side_tree_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    /// Drops the dragged item where the pointer last pointed.
    pub(crate) fn drop_tree_item(&mut self, d: &DragTreeItem, to: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let place = match self.drop_hint.take() {
            Some(DropHint::Before(t)) => DropPlace::Before(t),
            Some(DropHint::After(t)) => DropPlace::After(t),
            Some(DropHint::Into(id)) if id == to => DropPlace::Into(None),
            Some(DropHint::Into(id)) => DropPlace::Into(Some(id)),
            None => return,
        };
        if !self.ws.move_item_to(d.cid, d.id, to, place) {
            if d.badge.is_none() && matches!(place, DropPlace::After(_) | DropPlace::Before(_) | DropPlace::Into(Some(_))) && d.cid == to {
                // Dropping a folder on itself or inside it does nothing.
            }
            cx.notify();
            return;
        }
        if d.cid != to {
            let mut ids = Vec::new();
            fn walk(it: &Item, out: &mut Vec<Uuid>) {
                match it {
                    Item::Request(r) => out.push(r.id),
                    Item::Folder(f) => f.items.iter().for_each(|i| walk(i, out)),
                }
            }
            if let Some(it) = self.ws.collection(to).and_then(|c| c.find(d.id)) {
                walk(it, &mut ids);
            }
            for t in &mut self.tabs {
                if t.coll == Some(d.cid) && ids.contains(&t.req.id) {
                    t.coll = Some(to);
                }
            }
        }
        self.expanded.insert(to);
        if let DropPlace::Into(Some(f)) = place {
            self.expanded.insert(f);
        }
        self.persist();
        let _ = window;
        cx.notify();
    }

    fn saved_request(&self, cid: Uuid, rid: Uuid) -> Option<Request> {
        match self.ws.collection(cid)?.find(rid)? {
            Item::Request(r) => Some(r.clone()),
            _ => None,
        }
    }

    pub(crate) fn render_tree_row(
        &self,
        row: &TreeRow,
        targets: &Rc<Vec<(Uuid, Option<Uuid>, String)>>,
        cx: &mut Cx,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let muted = cx.theme().muted_foreground;
        let hover = cx.theme().list_hover;
        let accent = crate::palette::accent();
        let dragging = cx.has_active_drag();
        let hint = if dragging { self.drop_hint } else { None };
        // Line or box that shows where the dragged item will land.
        let marks = move |d: Stateful<Div>, me: Uuid| -> Stateful<Div> {
            match hint {
                Some(DropHint::Before(t)) if t == me => {
                    d.child(div().absolute().left(px(6.)).right(px(6.)).top_0().h(px(2.)).rounded_full().bg(accent))
                }
                Some(DropHint::After(t)) if t == me => {
                    d.child(div().absolute().left(px(6.)).right(px(6.)).bottom_0().h(px(2.)).rounded_full().bg(accent))
                }
                Some(DropHint::Into(t)) if t == me => d.bg(accent.opacity(0.12)).border_1().border_color(accent.opacity(0.6)),
                _ => d,
            }
        };
        let base = |id: String| {
            h_flex()
                .id(SharedString::from(id))
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .overflow_hidden()
                .relative()
                .text_body()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
        };
        match row.clone() {
            TreeRow::Coll { cid, name, count, open } => {
                let v = view.clone();
                let mock_on = self.mocks.contains_key(&cid);
                let mock_tip = self.mock_url(cid).map(|u| t!("Mock server at {url}", url = u));
                let success = cx.theme().success;
                marks(base(format!("coll-{cid}")), cid)
                    .gap_1()
                    .px_2()
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DragTreeItem>, _, cx| {
                        if ev.bounds.contains(&ev.event.position) && this.drop_hint != Some(DropHint::Into(cid)) {
                            this.drop_hint = Some(DropHint::Into(cid));
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &DragTreeItem, w, cx| this.drop_tree_item(d, cid, w, cx)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        if ev.click_count() >= 2 {
                            // The first click of the pair already folded or
                            // unfolded it; undo that and open the settings.
                            if !this.expanded.remove(&cid) {
                                this.expanded.insert(cid);
                            }
                            this.open_collection_dialog(cid, CollSection::General, w, cx);
                            return;
                        }
                        if !this.expanded.remove(&cid) {
                            this.expanded.insert(cid);
                        }
                        cx.notify();
                    }))
                    .child(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .child(IconName::Folder)
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                    .when_some(mock_tip, |d, tip| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("mock-on-{cid}")))
                                .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                                .child(gpui_kit::component::Icon::new(Lucide::Server).xsmall().text_color(success)),
                        )
                    })
                    .child(div().text_meta().text_color(muted).child(count.to_string()))
                    .child(
                        crate::ui::btn(SharedString::from(format!("coll-menu-{cid}")))
                            .icon(IconName::Ellipsis)
                            .ghost()
                            .xsmall()
                            .tooltip(t!("More options"))
                            .dropdown_menu(move |menu, _, _| {
                                menu.item(PopupMenuItem::new(t!("New request")).icon(IconName::Plus).on_click(act(&v, move |this, w, cx| this.add_request_to(cid, w, cx))))
                                    .item(PopupMenuItem::new(t!("New folder…")).icon(Lucide::FolderPlus).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::NewFolder(cid), w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new(t!("Run collection…")).icon(IconName::Play).on_click(act(&v, move |this, w, cx| this.open_run_setup_dialog(cid, w, cx))))
                                    .map(|m| {
                                        if mock_on {
                                            m.item(PopupMenuItem::new(t!("Stop mock server")).icon(Lucide::ServerOff).on_click(act(&v, move |this, w, cx| this.toggle_mock(cid, w, cx))))
                                                .item(PopupMenuItem::new(t!("Copy mock server address")).icon(IconName::Copy).on_click(act(&v, move |this, w, cx| this.copy_mock_url(cid, w, cx))))
                                        } else {
                                            m.item(PopupMenuItem::new(t!("Start mock server")).icon(Lucide::Server).on_click(act(&v, move |this, w, cx| this.toggle_mock(cid, w, cx))))
                                        }
                                    })
                                    .item(PopupMenuItem::new(t!("Collection settings…")).icon(Lucide::Settings2).on_click(act(&v, move |this, w, cx| this.open_collection_dialog(cid, CollSection::General, w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new(t!("Rename…")).icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::Rename(cid), w, cx))))
                                    .item(PopupMenuItem::new(t!("Export collection…")).icon(Lucide::Download).on_click(act(&v, move |this, w, cx| this.export_collection(cid, w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new(t!("Delete collection…")).icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_collection(cid, w, cx))))
                            }),
                    )
                    .into_any_element()
            }
            TreeRow::Folder { cid, fid, name, depth, open, scripts } => {
                let v = view.clone();
                let tg = targets.clone();
                let drag = DragTreeItem { cid, id: fid, label: name.clone(), badge: None, grab: Point::default() };
                let fmenu: MenuFn = Rc::new(move |menu: PopupMenu, w: &mut Window, cx: &mut Context<PopupMenu>| {
                        let menu = menu
                            .item(PopupMenuItem::new(t!("New request")).icon(IconName::Plus).on_click(act(&v, move |this, w, cx| this.add_request_to_folder(cid, fid, w, cx))))
                            .item(PopupMenuItem::new(t!("Folder settings…")).icon(Lucide::Settings2).on_click(act(&v, move |this, w, cx| this.open_folder_dialog(cid, fid, CollSection::General, w, cx))))
                            .separator()
                            .item(PopupMenuItem::new(t!("Rename…")).icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::RenameFolder(cid, fid), w, cx))));
                        let v2 = v.clone();
                        let tg = tg.clone();
                        menu.submenu_with_icon(Some(Icon::new(Lucide::FolderInput)), t!("Move to"), w, cx, move |mut sub, _, _| {
                            for (to_c, to_f, label) in tg.iter().cloned() {
                                if to_f == Some(fid) {
                                    continue;
                                }
                                sub = sub.item(PopupMenuItem::new(label).on_click(act(&v2, move |this, w, cx| this.move_item(cid, fid, to_c, to_f, w, cx))));
                            }
                            sub
                        })
                        .separator()
                        .item(PopupMenuItem::new(t!("Delete folder…")).icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_folder(cid, fid, w, cx))))
                });
                marks(base(format!("fold-{fid}")), fid)
                    .group(SharedString::from(format!("fold-{fid}")))
                    .gap_1()
                    .pl(px(8. + depth as f32 * 12.))
                    .pr_2()
                    .on_drag(drag, |d, grab, _, cx| {
                        let d = DragTreeItem { grab, ..d.clone() };
                        cx.new(|_| d)
                    })
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DragTreeItem>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let rel = f32::from(ev.event.position.y - ev.bounds.top()) / f32::from(ev.bounds.size.height);
                        let h = if rel < 0.25 {
                            DropHint::Before(fid)
                        } else if rel > 0.75 && !open {
                            DropHint::After(fid)
                        } else {
                            DropHint::Into(fid)
                        };
                        if this.drop_hint != Some(h) {
                            this.drop_hint = Some(h);
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &DragTreeItem, w, cx| this.drop_tree_item(d, cid, w, cx)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        if ev.click_count() >= 2 {
                            this.open_name_dialog(NameDialog::RenameFolder(cid, fid), w, cx);
                            return;
                        }
                        if !this.expanded.remove(&fid) {
                            this.expanded.insert(fid);
                        }
                        cx.notify();
                    }))
                    .child(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .child(IconName::FolderOpen)
                    .child(div().flex_1().truncate().child(name))
                    .when(scripts, |d| d.child(div().text_color(muted).child(Icon::new(Lucide::CodeXml).xsmall())))
                    .child(row_more(format!("fold-{fid}"), fmenu.clone()))
                    .context_menu(move |m, w, cx| fmenu(m, w, cx))
                    .into_any_element()
            }
            TreeRow::Req { cid, rid, name, method, kind, depth } => {
                let badge = kind_badge(kind, method);
                let t = self.tab();
                let is_active = t.coll == Some(cid) && t.req.id == rid;
                let v = view.clone();
                let tg = targets.clone();
                let drag = DragTreeItem { cid, id: rid, label: name.clone(), badge: Some(badge), grab: Point::default() };
                let rmenu: MenuFn = Rc::new(move |menu: PopupMenu, w: &mut Window, cx: &mut Context<PopupMenu>| {
                        let menu = menu
                            .item(PopupMenuItem::new(t!("Open")).icon(Lucide::ExternalLink).on_click(act(&v, move |this, w, cx| {
                                if let Some(r) = this.saved_request(cid, rid) {
                                    this.open_request(r, Some(cid), w, cx);
                                }
                            })))
                            .item(PopupMenuItem::new(t!("Rename…")).icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::RenameItem(cid, rid), w, cx))))
                            .item(PopupMenuItem::new(t!("Duplicate")).icon(Lucide::CopyPlus).on_click(act(&v, move |this, w, cx| this.duplicate_item(cid, rid, w, cx))))
                            .item(PopupMenuItem::new(t!("Copy as cURL")).icon(IconName::SquareTerminal).on_click(act(&v, move |this, w, cx| this.copy_curl_of(cid, rid, w, cx))));
                        let v2 = v.clone();
                        let tg = tg.clone();
                        menu.submenu_with_icon(Some(Icon::new(Lucide::FolderInput)), t!("Move to"), w, cx, move |mut sub, _, _| {
                            for (to_c, to_f, label) in tg.iter().cloned() {
                                sub = sub.item(PopupMenuItem::new(label).on_click(act(&v2, move |this, w, cx| this.move_item(cid, rid, to_c, to_f, w, cx))));
                            }
                            sub
                        })
                        .separator()
                        .item(PopupMenuItem::new(t!("Delete…")).icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_item(cid, rid, w, cx))))
                });
                marks(base(format!("req-{rid}")), rid)
                    .group(SharedString::from(format!("req-{rid}")))
                    .gap_1()
                    .pl(px(22. + depth as f32 * 12.))
                    .pr_2()
                    .on_drag(drag, |d, grab, _, cx| {
                        let d = DragTreeItem { grab, ..d.clone() };
                        cx.new(|_| d)
                    })
                    .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DragTreeItem>, _, cx| {
                        if !ev.bounds.contains(&ev.event.position) {
                            return;
                        }
                        let mid = ev.bounds.top() + ev.bounds.size.height / 2.;
                        let h = if ev.event.position.y < mid { DropHint::Before(rid) } else { DropHint::After(rid) };
                        if this.drop_hint != Some(h) {
                            this.drop_hint = Some(h);
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(move |this, d: &DragTreeItem, w, cx| this.drop_tree_item(d, cid, w, cx)))
                    .when(is_active, |d| d.bg(cx.theme().list_active))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        if let Some(r) = this.saved_request(cid, rid) {
                            this.open_request(r, Some(cid), w, cx);
                        }
                        if ev.click_count() >= 2 {
                            this.open_name_dialog(NameDialog::RenameItem(cid, rid), w, cx);
                        }
                    }))
                    .child(div().w(crate::palette::badge_w(32.)).flex_shrink_0().whitespace_nowrap().text_size(gpui_kit::component::text_scale::text_px(10.)).font_weight(FontWeight::BOLD).text_color(badge.1).child(badge.0))
                    .child(div().flex_1().truncate().child(name))
                    .child(row_more(format!("req-{rid}"), rmenu.clone()))
                    .context_menu(move |m, w, cx| rmenu(m, w, cx))
                    .into_any_element()
            }
            TreeRow::Empty => div()
                .w_full()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .pl(px(34.))
                .text_meta()
                .text_color(muted)
                .child(t!("Empty"))
                .into_any_element(),
        }
    }
}

type MenuFn = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// "..." button that shows while the pointer is over the row and opens the
/// same menu as a right click.
fn row_more(group: String, menu: MenuFn) -> impl IntoElement {
    div().flex_none().invisible().group_hover(SharedString::from(group.clone()), |d| d.visible()).child(
        crate::ui::btn(SharedString::from(format!("{group}-more")))
            .icon(IconName::Ellipsis)
            .ghost()
            .xsmall()
            .tooltip(t!("More options"))
            .dropdown_menu(move |m, w, cx| menu(m, w, cx)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqster_core::{Collection, Folder};

    fn ws() -> Workspace {
        let mut c = Collection::new("Shop");
        let mut r = Request::new(Method::Get, "{{base}}/users");
        r.name = "List users".into();
        c.items.push(Item::Request(r));
        let mut f = Folder::new("Orders");
        for n in ["View order", "Cancel"] {
            let mut r = Request::new(Method::Get, "{{base}}/orders");
            r.name = n.into();
            f.items.push(Item::Request(r));
        }
        c.items.push(Item::Folder(f));
        Workspace { collections: vec![c, Collection::new("Empty")], ..Default::default() }
    }

    fn shape(rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                TreeRow::Coll { name, count, .. } => format!("C {name} {count}"),
                TreeRow::Folder { name, .. } => format!("F {name}"),
                TreeRow::Req { name, .. } => format!("R {name}"),
                TreeRow::Empty => "empty".into(),
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn starts_closed_and_opens_what_is_expanded_or_searched() {
        let w = ws();
        let shop = w.collections[0].id;
        let empty = w.collections[1].id;
        let fid = w.collections[0].folders()[0].0;
        // Nothing open: only the collections show.
        assert_eq!(shape(&tree_rows(&w, &HashSet::new(), "")), ["C Shop 3", "C Empty 0"]);
        let all = tree_rows(&w, &HashSet::from([shop, fid, empty]), "");
        assert_eq!(shape(&all), ["C Shop 3", "R List users", "F Orders", "R View order", "R Cancel", "C Empty 0", "empty"]);
        let closed = tree_rows(&w, &HashSet::from([shop]), "");
        assert_eq!(shape(&closed), ["C Shop 3", "R List users", "F Orders", "C Empty 0"]);
        // While searching, everything opens and only matches remain.
        assert_eq!(shape(&tree_rows(&w, &HashSet::new(), "cancel")), ["C Shop 1", "F Orders", "R Cancel"]);
        // If the folder matches, it shows in full.
        assert_eq!(shape(&tree_rows(&w, &HashSet::new(), "orders")), ["C Shop 2", "F Orders", "R View order", "R Cancel"]);
        assert!(tree_rows(&w, &HashSet::new(), "nothing").is_empty());
    }
}
