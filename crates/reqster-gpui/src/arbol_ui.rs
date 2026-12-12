//! Árbol de colecciones de la barra lateral. Se arma una lista plana con lo
//! que está a la vista y se dibujan solo las filas que entran en pantalla,
//! así la app sigue ágil aunque haya miles de peticiones guardadas.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    h_flex,
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::{DropPlace, Item, Method, Request, RequestKind, Workspace, count_requests, fold_text, request_matches};
use uuid::Uuid;

use crate::app::*;
use crate::ui::{NameDialog, act};

type Cx<'a> = Context<'a, Reqster>;

fn kind_badge(kind: RequestKind, method: Method) -> (&'static str, Hsla) {
    use crate::palette;
    match kind {
        RequestKind::WebSocket => ("WS", palette::cyan()),
        RequestKind::Grpc => ("gRPC", palette::violet()),
        RequestKind::Sse => ("SSE", palette::teal()),
        RequestKind::Http => (crate::ui::method_short(method), crate::ui::method_color(method)),
    }
}

/// Lo que se arrastra en el árbol: una petición o una carpeta. También se
/// dibuja como la etiqueta que sigue al puntero.
#[derive(Clone)]
pub struct DragTreeItem {
    pub cid: Uuid,
    pub id: Uuid,
    pub label: SharedString,
    pub badge: Option<(&'static str, Hsla)>,
    /// Dónde se tomó la fila; la etiqueta se corre para no tapar el destino.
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
            .rounded(px(7.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_md()
            .text_sm()
            .text_color(theme.foreground)
            .child(match self.badge {
                Some((t, c)) => div().text_xs().font_weight(FontWeight::BOLD).text_color(c).child(t).into_any_element(),
                None => Icon::new(IconName::FolderOpen).small().into_any_element(),
            })
            .child(div().truncate().child(self.label.clone()));
        div().pl(self.grab.x + px(14.)).pt(self.grab.y + px(10.)).child(pill)
    }
}

/// Dónde caería lo arrastrado según la fila bajo el puntero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropHint {
    Before(Uuid),
    After(Uuid),
    /// Dentro de una carpeta, o de la colección si es su id.
    Into(Uuid),
}

/// Alto fijo de cada fila del árbol.
const ROW_H: f32 = 30.;

#[derive(Clone)]
pub enum TreeRow {
    Coll { cid: Uuid, name: SharedString, count: usize, open: bool },
    Folder { cid: Uuid, fid: Uuid, name: SharedString, depth: usize, open: bool, scripts: bool },
    /// El método y el tipo se guardan sin color: el color depende del tema y
    /// se calcula al dibujar.
    Req { cid: Uuid, rid: Uuid, name: SharedString, method: Method, kind: RequestKind, depth: usize },
    /// Colección sin nada adentro.
    Empty,
}

fn words_match(text: &str, q: &str) -> bool {
    let t = fold_text(text);
    q.split_whitespace().all(|w| t.contains(w))
}

/// Agrega las filas de `items` y devuelve cuántas peticiones quedaron.
/// Con `q` filtra; sin `q` respeta las carpetas cerradas.
fn walk(
    items: &[Item],
    cid: Uuid,
    depth: usize,
    q: Option<&str>,
    force_open: bool,
    collapsed: &HashSet<Uuid>,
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
                // Si la carpeta coincide por nombre se muestra completa.
                let q_kids = q.filter(|q| !words_match(&f.name, q));
                let open = force_open || !collapsed.contains(&f.id);
                let at = out.len();
                let kids = if open {
                    walk(&f.items, cid, depth + 1, q_kids, force_open, collapsed, out)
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

/// Filas visibles del árbol. `q` ya viene normalizado (puede ser vacío).
pub fn tree_rows(ws: &Workspace, collapsed: &HashSet<Uuid>, q: &str) -> Vec<TreeRow> {
    let searching = !q.trim().is_empty();
    let mut out = Vec::new();
    for c in &ws.collections {
        let q_items = if searching && !words_match(&c.name, q) { Some(q) } else { None };
        let open = searching || !collapsed.contains(&c.id);
        let at = out.len();
        let count = if open { walk(&c.items, c.id, 1, q_items, searching, collapsed, &mut out) } else { count_requests(&c.items) };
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

/// Carpetas que contienen la petición, de afuera hacia adentro.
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

/// Últimas filas armadas, para no recorrer todo el árbol en cada cuadro.
#[derive(Default)]
pub struct TreeCache {
    key: Option<(u64, String)>,
    rows: Rc<Vec<TreeRow>>,
}

impl Reqster {
    /// Filas del árbol, armadas de nuevo solo si cambió algo guardado, qué
    /// está abierto o el texto del filtro.
    pub(crate) fn cached_tree_rows(&self, q: &str) -> Rc<Vec<TreeRow>> {
        use std::hash::{Hash, Hasher};
        let mut ids: Vec<&Uuid> = self.collapsed.iter().collect();
        ids.sort();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        ids.hash(&mut h);
        let key = (h.finish(), q.to_string());
        let mut cache = self.tree_cache.borrow_mut();
        if cache.key.as_ref() != Some(&key) {
            cache.rows = Rc::new(tree_rows(&self.ws, &self.collapsed, q));
            cache.key = Some(key);
        }
        cache.rows.clone()
    }

    /// Abre la colección y las carpetas de una petición y la deja a la vista
    /// en el árbol.
    pub(crate) fn reveal_in_tree(&mut self, cid: Uuid, rid: Uuid, cx: &App) {
        let mut path = Vec::new();
        if let Some(c) = self.ws.collection(cid) {
            folders_to(&c.items, rid, &mut path);
        }
        self.collapsed.remove(&cid);
        for f in path {
            self.collapsed.remove(&f);
        }
        let q = fold_text(self.side_search.read(cx).value().trim());
        let rows = self.cached_tree_rows(&q);
        if let Some(ix) = rows.iter().position(|r| matches!(r, TreeRow::Req { rid: x, .. } if *x == rid)) {
            self.side_tree_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
    }

    /// Suelta lo arrastrado según la última indicación del puntero.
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
                // Soltar una carpeta sobre sí misma o adentro no hace nada.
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
        self.collapsed.remove(&to);
        if let DropPlace::Into(Some(f)) = place {
            self.collapsed.remove(&f);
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
        // Línea o recuadro que muestra dónde va a caer lo arrastrado.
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
                .rounded_md()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
        };
        match row.clone() {
            TreeRow::Coll { cid, name, count, open } => {
                let v = view.clone();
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
                            this.open_name_dialog(NameDialog::Rename(cid), w, cx);
                            return;
                        }
                        if !this.collapsed.remove(&cid) {
                            this.collapsed.insert(cid);
                        }
                        cx.notify();
                    }))
                    .child(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .child(IconName::Folder)
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                    .child(div().text_xs().text_color(muted).child(count.to_string()))
                    .child(
                        crate::ui::boton(SharedString::from(format!("coll-menu-{cid}")))
                            .icon(IconName::Ellipsis)
                            .ghost()
                            .xsmall()
                            .tooltip("Más opciones")
                            .dropdown_menu(move |menu, _, _| {
                                menu.item(PopupMenuItem::new("Nueva petición").icon(IconName::Plus).on_click(act(&v, move |this, w, cx| this.add_request_to(cid, w, cx))))
                                    .item(PopupMenuItem::new("Nueva carpeta…").icon(Lucide::FolderPlus).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::NewFolder(cid), w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new("Ejecutar colección…").icon(IconName::Play).on_click(act(&v, move |this, w, cx| this.open_run_setup_dialog(cid, w, cx))))
                                    .item(PopupMenuItem::new("Autorización de la colección…").icon(Lucide::KeyRound).on_click(act(&v, move |this, w, cx| this.open_auth_dialog(cid, None, w, cx))))
                                    .item(PopupMenuItem::new("Scripts de la colección…").icon(Lucide::CodeXml).on_click(act(&v, move |this, w, cx| this.open_scripts_dialog(cid, None, w, cx))))
                                    .item(PopupMenuItem::new("Documentación…").icon(Lucide::BookOpenText).on_click(act(&v, move |this, w, cx| this.open_docs_dialog(cid, w, cx))))
                                    .item(PopupMenuItem::new("Variables de la colección…").icon(Lucide::Variable).on_click(act(&v, move |this, w, cx| this.open_env_dialog(EnvTarget::CollectionVars(cid), w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new("Renombrar…").icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::Rename(cid), w, cx))))
                                    .item(PopupMenuItem::new("Exportar colección…").icon(Lucide::Download).on_click(act(&v, move |this, w, cx| this.export_collection(cid, w, cx))))
                                    .separator()
                                    .item(PopupMenuItem::new("Eliminar colección…").icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_collection(cid, w, cx))))
                            }),
                    )
                    .into_any_element()
            }
            TreeRow::Folder { cid, fid, name, depth, open, scripts } => {
                let v = view.clone();
                let tg = targets.clone();
                let drag = DragTreeItem { cid, id: fid, label: name.clone(), badge: None, grab: Point::default() };
                marks(base(format!("fold-{fid}")), fid)
                    .gap_1()
                    .pl(px(10. + depth as f32 * 14.))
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
                        if !this.collapsed.remove(&fid) {
                            this.collapsed.insert(fid);
                        }
                        cx.notify();
                    }))
                    .child(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                    .child(IconName::FolderOpen)
                    .child(div().flex_1().truncate().child(name))
                    .when(scripts, |d| d.child(div().text_color(muted).child(Icon::new(Lucide::CodeXml).xsmall())))
                    .context_menu(move |menu, w, cx| {
                        let menu = menu
                            .item(PopupMenuItem::new("Nueva petición").icon(IconName::Plus).on_click(act(&v, move |this, w, cx| this.add_request_to_folder(cid, fid, w, cx))))
                            .item(PopupMenuItem::new("Autorización de la carpeta…").icon(Lucide::KeyRound).on_click(act(&v, move |this, w, cx| this.open_auth_dialog(cid, Some(fid), w, cx))))
                            .item(PopupMenuItem::new("Scripts de la carpeta…").icon(Lucide::CodeXml).on_click(act(&v, move |this, w, cx| this.open_scripts_dialog(cid, Some(fid), w, cx))))
                            .separator()
                            .item(PopupMenuItem::new("Renombrar…").icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::RenameFolder(cid, fid), w, cx))));
                        let v2 = v.clone();
                        let tg = tg.clone();
                        menu.submenu_with_icon(Some(Icon::new(Lucide::FolderInput)), "Mover a", w, cx, move |mut sub, _, _| {
                            for (to_c, to_f, label) in tg.iter().cloned() {
                                if to_f == Some(fid) {
                                    continue;
                                }
                                sub = sub.item(PopupMenuItem::new(label).on_click(act(&v2, move |this, w, cx| this.move_item(cid, fid, to_c, to_f, w, cx))));
                            }
                            sub
                        })
                        .separator()
                        .item(PopupMenuItem::new("Eliminar carpeta…").icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_folder(cid, fid, w, cx))))
                    })
                    .into_any_element()
            }
            TreeRow::Req { cid, rid, name, method, kind, depth } => {
                let badge = kind_badge(kind, method);
                let t = self.tab();
                let is_active = t.coll == Some(cid) && t.req.id == rid;
                let v = view.clone();
                let tg = targets.clone();
                let drag = DragTreeItem { cid, id: rid, label: name.clone(), badge: Some(badge), grab: Point::default() };
                marks(base(format!("req-{rid}")), rid)
                    .gap_2()
                    .pl(px(26. + depth as f32 * 14.))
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
                    .child(div().w(px(42.)).text_xs().font_weight(FontWeight::BOLD).text_color(badge.1).child(badge.0))
                    .child(div().flex_1().truncate().child(name))
                    .context_menu(move |menu, w, cx| {
                        let menu = menu
                            .item(PopupMenuItem::new("Abrir").icon(Lucide::ExternalLink).on_click(act(&v, move |this, w, cx| {
                                if let Some(r) = this.saved_request(cid, rid) {
                                    this.open_request(r, Some(cid), w, cx);
                                }
                            })))
                            .item(PopupMenuItem::new("Renombrar…").icon(Lucide::Pencil).on_click(act(&v, move |this, w, cx| this.open_name_dialog(NameDialog::RenameItem(cid, rid), w, cx))))
                            .item(PopupMenuItem::new("Duplicar").icon(Lucide::CopyPlus).on_click(act(&v, move |this, w, cx| this.duplicate_item(cid, rid, w, cx))))
                            .item(PopupMenuItem::new("Copiar como cURL").icon(IconName::SquareTerminal).on_click(act(&v, move |this, w, cx| this.copy_curl_of(cid, rid, w, cx))));
                        let v2 = v.clone();
                        let tg = tg.clone();
                        menu.submenu_with_icon(Some(Icon::new(Lucide::FolderInput)), "Mover a", w, cx, move |mut sub, _, _| {
                            for (to_c, to_f, label) in tg.iter().cloned() {
                                sub = sub.item(PopupMenuItem::new(label).on_click(act(&v2, move |this, w, cx| this.move_item(cid, rid, to_c, to_f, w, cx))));
                            }
                            sub
                        })
                        .separator()
                        .item(PopupMenuItem::new("Eliminar…").icon(Lucide::Trash).danger().on_click(act(&v, move |this, w, cx| this.ask_delete_item(cid, rid, w, cx))))
                    })
                    .into_any_element()
            }
            TreeRow::Empty => div()
                .w_full()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .pl(px(34.))
                .text_xs()
                .text_color(muted)
                .child("Vacía")
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqster_core::{Collection, Folder};

    fn ws() -> Workspace {
        let mut c = Collection::new("Tienda");
        let mut r = Request::new(Method::Get, "{{base}}/usuarios");
        r.name = "Listar usuarios".into();
        c.items.push(Item::Request(r));
        let mut f = Folder::new("Pedidos");
        for n in ["Ver pedido", "Cancelar"] {
            let mut r = Request::new(Method::Get, "{{base}}/pedidos");
            r.name = n.into();
            f.items.push(Item::Request(r));
        }
        c.items.push(Item::Folder(f));
        Workspace { collections: vec![c, Collection::new("Vacía")], ..Default::default() }
    }

    fn shape(rows: &[TreeRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                TreeRow::Coll { name, count, .. } => format!("C {name} {count}"),
                TreeRow::Folder { name, .. } => format!("F {name}"),
                TreeRow::Req { name, .. } => format!("R {name}"),
                TreeRow::Empty => "vacía".into(),
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn flattens_respecting_closed_folders_and_search() {
        let w = ws();
        let all = tree_rows(&w, &HashSet::new(), "");
        assert_eq!(shape(&all), ["C Tienda 3", "R Listar usuarios", "F Pedidos", "R Ver pedido", "R Cancelar", "C Vacía 0", "vacía"]);
        let fid = w.collections[0].folders()[0].0;
        let closed = tree_rows(&w, &HashSet::from([fid]), "");
        assert_eq!(shape(&closed)[..3], ["C Tienda 3", "R Listar usuarios", "F Pedidos"]);
        assert_eq!(closed.len(), 5);
        // Buscando, las carpetas se abren y solo queda lo que coincide.
        assert_eq!(shape(&tree_rows(&w, &HashSet::from([fid]), "cancel")), ["C Tienda 1", "F Pedidos", "R Cancelar"]);
        // Si coincide la carpeta, se ve completa.
        assert_eq!(shape(&tree_rows(&w, &HashSet::new(), "pedidos")), ["C Tienda 2", "F Pedidos", "R Ver pedido", "R Cancelar"]);
        assert!(tree_rows(&w, &HashSet::new(), "nada").is_empty());
    }
}
