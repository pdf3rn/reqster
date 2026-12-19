//! The variables dialog: one place for every variable. At the left, what
//! the open request uses, then each part of the environment, the
//! collection and its folders, and the globals. Changes are kept in a copy
//! of the workspace until Save, so moving between parts loses nothing.

use crate::palette::TextScale as _;
use crate::toast::Toast as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::model::{Environment, Item, KeyValue, Workspace};
use reqster_core::t;
use reqster_core::vars::{self, VarPlace};
use uuid::Uuid;

use crate::app::Reqster;
use crate::kv::DragVar;
use crate::ui::act;
use crate::ui_help::confirm_danger;

type Cx<'a> = Context<'a, Reqster>;

/// What the right side of the dialog shows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VarsView {
    /// The variables the open request uses.
    Request,
    /// The list of one place.
    Place(VarPlace),
}

/// State of the open dialog.
pub struct VarsDlg {
    /// Copy of the workspace where every change goes until Save.
    pub draft: Workspace,
    pub view: VarsView,
    /// Environment shown in the menu.
    pub env: Option<Uuid>,
    /// Collection and folder (or request) whose variables are in the menu.
    pub coll: Option<Uuid>,
    pub item: Option<Uuid>,
    /// The open request: its collection, its item and the names it uses.
    pub req_coll: Option<Uuid>,
    pub req_item: Option<Uuid>,
    pub names: Vec<String>,
    /// The environment's name is being edited in the menu.
    pub renaming: bool,
    /// Rows of the request table with their other values open.
    pub open_hidden: Vec<String>,
    /// Opened before a send: saving also sends, and it can go as it is.
    pub send: bool,
}

/// Icon, color and short name of a place, like "Dev · Billing API".
pub fn place_look(p: VarPlace, ws: &Workspace) -> (Lucide, Hsla, String) {
    let env = |id: Uuid| ws.environments.iter().find(|e| e.id == id).map(|e| e.name.clone()).unwrap_or_default();
    let coll = |id: Uuid| ws.collection(id).map(|c| c.name.clone()).unwrap_or_default();
    match p {
        VarPlace::Folder(c, f) => {
            let name = ws.collection(c).and_then(|c| c.find(f)).map(|it| it.name().to_string()).unwrap_or_default();
            (Lucide::Folder, crate::palette::amber(), name)
        }
        VarPlace::Collection(c) => (Lucide::Library, crate::palette::blue(), coll(c)),
        VarPlace::EnvCollection(e, c) => (Lucide::Library, crate::palette::green(), format!("{} · {}", env(e), coll(c))),
        VarPlace::Environment(e) => (Lucide::Layers, crate::palette::cyan(), format!("{} · {}", env(e), t!("Shared"))),
        VarPlace::Globals => (Lucide::Earth, crate::palette::purple(), t!("Globals").to_string()),
    }
}

impl Reqster {
    /// The variables the open request uses, with the ones of the
    /// authorization it inherits, like {{token}}.
    pub fn request_names(&self) -> Vec<String> {
        let coll = self.tab().coll;
        let mut names = self.tab().req.variable_names();
        if matches!(self.tab().req.auth, reqster_core::Auth::Inherit) {
            for (_, text) in self.effective_auth(&self.tab().req, coll).text_fields() {
                for n in vars::names_in(text) {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
        }
        names
    }

    /// Opens the dialog on what the open request uses.
    pub fn open_vars_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        self.open_variables(VarsView::Request, None, window, cx);
    }

    /// Opens the dialog on an environment: its part for the open
    /// request's collection, or its shared variables.
    pub fn open_env_vars(&mut self, env: Uuid, window: &mut Window, cx: &mut Cx) {
        let coll = self.tab().coll.filter(|c| self.ws.collection(*c).is_some());
        let place = match coll {
            Some(c) => VarPlace::EnvCollection(env, c),
            None => VarPlace::Environment(env),
        };
        self.open_variables(VarsView::Place(place), None, window, cx);
    }

    /// Opens the dialog with a new environment, its name ready to type.
    pub fn open_new_env(&mut self, window: &mut Window, cx: &mut Cx) {
        self.open_variables(VarsView::Request, None, window, cx);
        self.add_draft_env(window, cx);
    }

    /// Opens the dialog on a place. `ctx` is the collection and the folder
    /// whose variables go in the menu; by default, the open request's.
    pub fn open_variables(&mut self, view: VarsView, ctx: Option<(Uuid, Option<Uuid>)>, window: &mut Window, cx: &mut Cx) {
        let mut draft = self.ws.clone();
        let req_coll = self.tab().coll.filter(|c| draft.collection(*c).is_some());
        let req_item = self.tab_item(req_coll);
        let (coll, item) = match ctx {
            Some((c, f)) => (Some(c), f),
            None => (req_coll, req_item),
        };
        let env = match view {
            VarsView::Place(VarPlace::Environment(id) | VarPlace::EnvCollection(id, _)) => Some(id),
            _ => draft.active_env().map(|e| e.id).or_else(|| draft.environments.first().map(|e| e.id)),
        };
        // The request's values are worked out with the environment shown.
        draft.active_environment = env;
        let names = self.request_names();
        self.vars_pick.clear();
        self.dlg_enter = None;
        self.vdlg = Some(VarsDlg { draft, view, env, coll, item, req_coll, req_item, names, renaming: false, open_hidden: Vec::new(), send: false });
        self.vars_load(window, cx);
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(v) = view.upgrade() else { return d };
            let this = v.read(cx);
            if this.vdlg.is_none() {
                return d;
            }
            let title = this.vars_title(&view);
            let body = this.vars_body(&view, cx);
            let send = this.vdlg.as_ref().is_some_and(|d| d.send);
            let (v3, v4, v5, v6, v7) = (view.clone(), view.clone(), view.clone(), view.clone(), view.clone());
            d.title(title)
                // Enter does not close the dialog; it ends a rename.
                .on_ok(move |_, _, cx| {
                    let _ = v3.update(cx, |this, cx| this.vars_end_rename(cx));
                    false
                })
                // Escape, the X or a click outside: ask first when there
                // are changes.
                .on_cancel(move |_, w, cx| v4.update(cx, |this, cx| this.vars_may_close(w, cx)).unwrap_or(true))
                .w(px(1000.))
                .child(body)
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when(send, |f| {
                            f.child(crate::ui::btn("vars-send-anyway").label(t!("Send anyway")).ghost().on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v7.update(cx, |this, cx| {
                                    this.vdlg = None;
                                    this.dlg_reqvars.clear();
                                    this.send_now(w, cx);
                                });
                            }))
                        })
                        .child(div().flex_1())
                        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(move |_, w, cx| {
                            if v5.update(cx, |this, cx| this.vars_may_close(w, cx)).unwrap_or(true) {
                                w.close_dialog(cx);
                            }
                        }))
                        .child(
                            crate::ui::btn("dlg-ok")
                                .label(if send { t!("Save and send") } else { t!("Save") })
                                .primary()
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = v6.update(cx, |this, cx| this.vars_save_and_maybe_send(send, w, cx));
                                }),
                        ),
                )
        });
    }

    /// Opens the dialog on the open request with the variables that have no
    /// value first, the cursor in the first one. With `send`, it comes
    /// before a send: saving also sends, and the request can go as it is.
    pub fn open_missing_vars(&mut self, send: bool, window: &mut Window, cx: &mut Cx) {
        self.open_variables(VarsView::Request, None, window, cx);
        if let Some(d) = &mut self.vdlg {
            d.send = send;
        }
        if let Some(r) = self.dlg_reqvars.iter().find(|r| r.was_missing()) {
            focus_later(&r.value, window, cx);
        }
        cx.notify();
    }

    /// Saves, and sends when the dialog came before a send. The send waits
    /// for the dialog to close, so the response shows.
    fn vars_save_and_maybe_send(&mut self, send: bool, window: &mut Window, cx: &mut Cx) {
        self.vars_save(window, cx);
        if send {
            let (view, handle) = (cx.entity().downgrade(), window.window_handle());
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, w, cx| {
                    let _ = view.update(cx, |this, cx| this.send_now(w, cx));
                });
            });
        }
    }

    /// Whether the dialog has anything that Save would write.
    fn vars_dirty(&mut self, cx: &mut Cx) -> bool {
        self.vars_end_rename(cx);
        self.vars_stash(cx);
        let paths = self
            .dlg_reqvars
            .iter()
            .any(|r| r.var.kind == vars::ReqVarKind::Path && r.value.read(cx).value() != r.var.value);
        let Some(d) = &self.vdlg else { return false };
        if paths {
            return true;
        }
        let clean = |l: &[KeyValue]| l.iter().filter(|k| !k.is_blank()).cloned().collect::<Vec<_>>();
        let draft = &d.draft;
        if clean(&draft.globals) != clean(&self.ws.globals) || draft.environments.len() != self.ws.environments.len() {
            return true;
        }
        for e in &draft.environments {
            let Some(w) = self.ws.environments.iter().find(|x| x.id == e.id) else { return true };
            if w.name != e.name || w.color != e.color || clean(&w.variables) != clean(&e.variables) {
                return true;
            }
            for s in &e.collections {
                let other = w.collections.iter().find(|x| x.collection == s.collection).map(|x| clean(&x.variables)).unwrap_or_default();
                if clean(&s.variables) != other {
                    return true;
                }
            }
        }
        for c in &draft.collections {
            let Some(w) = self.ws.collection(c.id) else { continue };
            if clean(&c.variables) != clean(&w.variables) {
                return true;
            }
            for (fid, _, _) in c.folders() {
                let a = match c.find(fid) {
                    Some(Item::Folder(f)) => clean(&f.variables),
                    _ => Vec::new(),
                };
                let b = match w.find(fid) {
                    Some(Item::Folder(f)) => clean(&f.variables),
                    _ => Vec::new(),
                };
                if a != b {
                    return true;
                }
            }
        }
        false
    }

    /// Called when the dialog is about to close without Save. Returns true
    /// to let it close; with changes, asks first and keeps it open.
    fn vars_may_close(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        if self.vdlg.is_none() || !self.vars_dirty(cx) {
            return true;
        }
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, _| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let (v1, v2) = (view.clone(), view.clone());
            d.title(t!("Save the changes to the variables?"))
                .w(px(440.))
                .child(div().text_body().child(t!("If you close without saving, the changes are lost.")))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        // Reversed in code so focus starts on Save.
                        .flex_row_reverse()
                        .child(crate::ui::btn("vars-close-save").label(t!("Save")).primary().on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            w.close_dialog(cx);
                            let _ = v1.update(cx, |this, cx| this.vars_save_and_maybe_send(false, w, cx));
                        }))
                        .child(crate::ui::btn("vars-close-keep").label(t!("Keep editing")).on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(div().flex_1())
                        .child(crate::ui::btn("vars-close-discard").label(t!("Discard changes")).danger().on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            w.close_dialog(cx);
                            let _ = v2.update(cx, |this, cx| {
                                this.vdlg = None;
                                this.dlg_reqvars.clear();
                                cx.notify();
                            });
                        })),
                )
        });
        false
    }

    /// Fills the right side from the copy.
    fn vars_load(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(d) = &self.vdlg else { return };
        match d.view {
            VarsView::Request => self.load_request_rows(window, cx),
            VarsView::Place(p) => {
                let rows = p.list(&d.draft).cloned().unwrap_or_default();
                let over: Vec<String> = match p {
                    VarPlace::EnvCollection(e, _) => d
                        .draft
                        .environments
                        .iter()
                        .find(|x| x.id == e)
                        .map(|x| x.variables.iter().filter(|k| !k.key.trim().is_empty()).map(|k| k.key.clone()).collect())
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                self.dlg_kv.update(cx, |e, cx| {
                    e.set_overrides(over, t!("overrides Shared"));
                    e.reset(&rows, window, cx);
                });
            }
        }
    }

    /// Puts what the right side shows back into the copy.
    fn vars_stash(&mut self, cx: &mut Cx) {
        let Some(view) = self.vdlg.as_ref().map(|d| d.view) else { return };
        match view {
            VarsView::Request => self.stash_request_rows(cx),
            VarsView::Place(p) => {
                let rows = self.dlg_kv.read(cx).rows(cx);
                if let Some(d) = &mut self.vdlg {
                    if let Some(list) = p.list_mut(&mut d.draft) {
                        *list = rows;
                    }
                }
            }
        }
    }

    pub fn vars_switch(&mut self, to: VarsView, window: &mut Window, cx: &mut Cx) {
        if self.vdlg.as_ref().is_none_or(|d| d.view == to) {
            return;
        }
        self.vars_stash(cx);
        if let Some(d) = &mut self.vdlg {
            d.view = to;
        }
        self.vars_load(window, cx);
        cx.notify();
    }

    /// Shows another environment in the menu, on the same kind of part.
    fn vars_pick_env(&mut self, env: Uuid, window: &mut Window, cx: &mut Cx) {
        self.vars_end_rename(cx);
        self.vars_stash(cx);
        let Some(d) = &mut self.vdlg else { return };
        d.env = Some(env);
        d.draft.active_environment = Some(env);
        d.view = match d.view {
            VarsView::Place(VarPlace::Environment(_)) => VarsView::Place(VarPlace::Environment(env)),
            VarsView::Place(VarPlace::EnvCollection(_, c)) => VarsView::Place(VarPlace::EnvCollection(env, c)),
            v => v,
        };
        self.vars_load(window, cx);
        cx.notify();
    }

    /// Adds an environment to the copy and starts naming it.
    fn add_draft_env(&mut self, window: &mut Window, cx: &mut Cx) {
        self.vars_end_rename(cx);
        self.vars_stash(cx);
        let Some(d) = &mut self.vdlg else { return };
        let e = Environment::new(t!("New environment"));
        let id = e.id;
        d.draft.environments.push(e);
        d.env = Some(id);
        d.draft.active_environment = Some(id);
        d.view = VarsView::Place(VarPlace::Environment(id));
        d.renaming = true;
        self.dlg_name.update(cx, |s, cx| s.set_value(t!("New environment"), window, cx));
        focus_later(&self.dlg_name, window, cx);
        self.vars_load(window, cx);
        cx.notify();
    }

    fn vars_start_rename(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(d) = &mut self.vdlg else { return };
        let Some(name) = d.env.and_then(|id| d.draft.environments.iter().find(|e| e.id == id)).map(|e| e.name.clone()) else { return };
        d.renaming = true;
        self.dlg_name.update(cx, |s, cx| s.set_value(name, window, cx));
        focus_later(&self.dlg_name, window, cx);
        cx.notify();
    }

    pub(crate) fn vars_end_rename(&mut self, cx: &mut Cx) {
        let name = self.dlg_name.read(cx).value().trim().to_string();
        let Some(d) = &mut self.vdlg else { return };
        if !d.renaming {
            return;
        }
        d.renaming = false;
        if let Some(e) = d.env.and_then(|id| d.draft.environments.iter_mut().find(|e| e.id == id)) {
            if !name.is_empty() {
                e.name = name;
            }
        }
        cx.notify();
    }

    fn vars_set_color(&mut self, color: Option<&'static str>, cx: &mut Cx) {
        let Some(d) = &mut self.vdlg else { return };
        if let Some(e) = d.env.and_then(|id| d.draft.environments.iter_mut().find(|e| e.id == id)) {
            e.color = color.map(str::to_string);
        }
        cx.notify();
    }

    /// Writes the copy's variables back: environments (new ones too),
    /// globals, collections and folders.
    fn vars_save(&mut self, window: &mut Window, cx: &mut Cx) {
        self.vars_end_rename(cx);
        self.vars_stash(cx);
        // Path variables are saved in the request itself.
        let paths: Vec<(String, String)> = self
            .dlg_reqvars
            .iter()
            .filter(|r| r.var.kind == vars::ReqVarKind::Path)
            .map(|r| (r.var.name.clone(), r.value.read(cx).value().to_string()))
            .filter(|(n, v)| self.dlg_reqvars.iter().any(|r| &r.var.name == n && &r.var.value != v))
            .collect();
        let Some(d) = self.vdlg.take() else { return };
        self.dlg_reqvars.clear();
        if !paths.is_empty() {
            let tab = self.tab_mut();
            for (name, value) in paths {
                match tab.req.path_vars.iter_mut().find(|k| k.key == name) {
                    Some(k) => {
                        k.value = value;
                        k.enabled = true;
                    }
                    None => tab.req.path_vars.push(KeyValue::new(name, value)),
                }
            }
            tab.dirty = true;
            let pv = self.tab().req.path_vars.clone();
            self.path_vars.update(cx, |e, cx| e.set_rows(&pv, window, cx));
        }
        let draft = d.draft;
        let colls: Vec<Uuid> = self.ws.collections.iter().map(|c| c.id).collect();
        let mut changed = false;
        for mut e in draft.environments {
            e.tidy_sections(&colls);
            match self.ws.environments.iter_mut().find(|x| x.id == e.id) {
                Some(w) => {
                    if w.name != e.name || w.color != e.color || w.variables != e.variables || w.collections != e.collections {
                        w.name = e.name;
                        w.color = e.color;
                        w.variables = e.variables;
                        w.collections = e.collections;
                        changed = true;
                    }
                }
                None => {
                    if self.ws.active_environment.is_none() {
                        self.ws.active_environment = Some(e.id);
                    }
                    self.ws.environments.push(e);
                    changed = true;
                }
            }
        }
        if self.ws.globals != draft.globals {
            self.ws.globals = draft.globals;
            changed = true;
        }
        for c in &draft.collections {
            let folders: Vec<(Uuid, Vec<KeyValue>)> = c
                .folders()
                .into_iter()
                .filter_map(|(fid, _, _)| match c.find(fid) {
                    Some(Item::Folder(f)) => Some((fid, f.variables.clone())),
                    _ => None,
                })
                .collect();
            let Some(w) = self.ws.collection_mut(c.id) else { continue };
            if w.variables != c.variables {
                w.variables = c.variables.clone();
                changed = true;
            }
            for (fid, list) in folders {
                if let Some(f) = w.folder_mut(fid) {
                    if f.variables != list {
                        f.variables = list;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.persist();
        }
        cx.notify();
    }

    /// Title row: the name of the dialog and the environment picker.
    fn vars_title(&self, view: &WeakEntity<Reqster>) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let envs: Vec<(Uuid, String)> = d.draft.environments.iter().map(|e| (e.id, e.name.clone())).collect();
        let current = d.env;
        let shown = d.draft.environments.iter().find(|e| Some(e.id) == current);
        let v = view.clone();
        let picker = match shown {
            Some(e) => {
                let color = e.color.as_deref().and_then(crate::palette::env_color);
                crate::ui::btn("vars-env")
                    .small()
                    .outline()
                    .dropdown_caret(true)
                    .when(color.is_none(), |b| b.icon(Lucide::Earth))
                    .child(h_flex().gap_1p5().when_some(color, |d, c| d.child(crate::ui::env_dot(c, 8.))).child(e.name.clone()))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                        for (id, name) in &envs {
                            let id = *id;
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(Some(id) == current)
                                    .on_click(act(&v, move |this, w, cx| this.vars_pick_env(id, w, cx))),
                            );
                        }
                        menu.separator().item(
                            PopupMenuItem::new(t!("New environment"))
                                .icon(IconName::Plus)
                                .on_click(act(&v, |this, w, cx| this.add_draft_env(w, cx))),
                        )
                    })
                    .into_any_element()
            }
            None => crate::ui::btn("vars-env-new")
                .icon(IconName::Plus)
                .label(t!("New environment"))
                .small()
                .outline()
                .on_click(act(&v, |this, w, cx| this.add_draft_env(w, cx)))
                .into_any_element(),
        };
        h_flex().w_full().pr_8().gap_2().child(t!("Variables")).child(div().flex_1()).child(picker).into_any_element()
    }

    fn vars_body(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let pane = match d.view {
            VarsView::Request => self.request_pane(view, cx),
            VarsView::Place(p) => self.place_pane(p, view, cx),
        };
        h_flex()
            .w_full()
            .h(px(480.))
            .items_start()
            .child(self.vars_nav(view, cx))
            .child(v_flex().flex_1().min_w_0().h_full().pl_4().child(pane))
            .into_any_element()
    }

    /// The menu at the left.
    fn vars_nav(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let theme = cx.theme();
        let (active, hover, fg, muted, border) = (theme.list_active, theme.list_hover, theme.foreground, theme.muted_foreground, theme.border);
        let drop_bg = crate::palette::blue().opacity(0.22);
        let count = |p: VarPlace| -> usize {
            if d.view == VarsView::Place(p) {
                return self.dlg_kv.read(cx).rows(cx).iter().filter(|k| !k.key.trim().is_empty()).count();
            }
            p.list(&d.draft).map(|l| l.iter().filter(|k| !k.key.trim().is_empty()).count()).unwrap_or(0)
        };
        let item = |id: SharedString, to: VarsView, icon: Lucide, color: Hsla, name: String, badge: Option<AnyElement>| {
            let on = d.view == to;
            let v = view.clone();
            h_flex()
                .id(id)
                .h(px(28.))
                .px_2()
                .gap_2()
                .rounded(px(6.))
                .text_body()
                .text_color(fg)
                .when(on, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                .when(!on, |d| d.cursor_pointer().hover(move |d| d.bg(hover)))
                .when_some(match to {
                    VarsView::Place(p) if !on => Some(p),
                    _ => None,
                }, |d, p| {
                    let v = view.clone();
                    d.drag_over::<DragVar>(move |s, _, _, _| s.bg(drop_bg))
                        .on_drop(move |dv: &DragVar, w, cx| {
                            let dv = dv.clone();
                            let _ = v.update(cx, |this, cx| this.vars_drop_on(p, dv, w, cx));
                        })
                })
                .child(Icon::new(icon).small().text_color(color))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .children(badge)
                .on_click(move |_, w, cx| {
                    let _ = v.update(cx, |this, cx| this.vars_switch(to, w, cx));
                })
        };
        let num = |n: usize| (n > 0).then(|| div().text_meta().text_color(muted).child(n.to_string()).into_any_element());
        let label = |text: String| div().px_2().pt_3().pb_1().text_meta().text_color(muted).truncate().child(text);

        let missing = self.request_missing(cx);
        let warn = (missing > 0).then(|| {
            div()
                .px_1p5()
                .rounded_full()
                .bg(crate::palette::red().opacity(0.18))
                .text_color(crate::palette::red())
                .text_meta()
                .font_weight(FontWeight::SEMIBOLD)
                .child(missing.to_string())
                .into_any_element()
        });
        let mut nav = v_flex()
            .gap(px(2.))
            .child(item("vn-req".into(), VarsView::Request, Lucide::List, muted, t!("This request").to_string(), warn));

        // The environment, with a menu to rename it and pick its color.
        if let Some(env) = d.env.and_then(|id| d.draft.environments.iter().find(|e| e.id == id)) {
            let id = env.id;
            let color = env.color.as_deref().and_then(crate::palette::env_color);
            let picked = env.color.clone();
            let v = view.clone();
            let head = if d.renaming {
                h_flex()
                    .px_1()
                    .pt_3()
                    .pb_1()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.dlg_name).xsmall()))
                    .child(
                        crate::ui::btn("vn-rename-ok")
                            .icon(IconName::Check)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Done"))
                            .on_click(act(view, |this, _, cx| this.vars_end_rename(cx))),
                    )
            } else {
                h_flex()
                    .pl_2()
                    .pt_3()
                    .pb_1()
                    .gap_1p5()
                    .text_meta()
                    .text_color(muted)
                    .when_some(color, |d, c| d.child(crate::ui::env_dot(c, 7.)))
                    .child(div().flex_1().min_w_0().truncate().child(env.name.clone()))
                    .child(
                        crate::ui::btn("vn-env-more")
                            .icon(IconName::Ellipsis)
                            .xsmall()
                            .ghost()
                            .tooltip(t!("Name and color"))
                            .dropdown_menu(move |mut menu, _, _| {
                                menu = menu
                                    .item(PopupMenuItem::new(t!("Rename…")).on_click(act(&v, |this, w, cx| this.vars_start_rename(w, cx))))
                                    .separator()
                                    .item(
                                        PopupMenuItem::new(t!("No color"))
                                            .checked(picked.is_none())
                                            .on_click(act(&v, |this, _, cx| this.vars_set_color(None, cx))),
                                    );
                                for name in Environment::COLORS {
                                    let Some(c) = crate::palette::env_color(name) else { continue };
                                    let label = SharedString::from(color_name(name));
                                    menu = menu.item(
                                        PopupMenuItem::element(move |_, _| h_flex().gap_2().child(crate::ui::env_dot(c, 9.)).child(label.clone()))
                                            .checked(picked.as_deref() == Some(name))
                                            .on_click(act(&v, move |this, _, cx| this.vars_set_color(Some(name), cx))),
                                    );
                                }
                                menu
                            }),
                    )
            };
            nav = nav.child(head);
            let shared = VarPlace::Environment(id);
            nav = nav.child(item("vn-shared".into(), VarsView::Place(shared), Lucide::Layers, crate::palette::cyan(), t!("Shared").to_string(), num(count(shared))));
            for c in &d.draft.collections {
                let p = VarPlace::EnvCollection(id, c.id);
                nav = nav.child(item(
                    SharedString::from(format!("vn-envc-{}", c.id)),
                    VarsView::Place(p),
                    Lucide::Library,
                    crate::palette::green(),
                    c.name.clone(),
                    num(count(p)),
                ));
            }
        }

        // The collection and the folders on the way to the request.
        if let Some(c) = d.coll.and_then(|id| d.draft.collection(id)) {
            nav = nav.child(label(c.name.clone()));
            let p = VarPlace::Collection(c.id);
            nav = nav.child(item("vn-coll".into(), VarsView::Place(p), Lucide::Library, crate::palette::blue(), t!("Collection").to_string(), num(count(p))));
            let mut folders: Vec<VarPlace> = vars::places(&d.draft, Some(c.id), d.item).into_iter().filter(|p| matches!(p, VarPlace::Folder(..))).collect();
            folders.reverse();
            if let Some(Item::Folder(f)) = d.item.and_then(|i| c.find(i)) {
                let own = VarPlace::Folder(c.id, f.id);
                if !folders.contains(&own) {
                    folders.push(own);
                }
            }
            for p in folders {
                let VarPlace::Folder(_, fid) = p else { continue };
                let (_, _, name) = place_look(p, &d.draft);
                nav = nav.child(item(SharedString::from(format!("vn-f-{fid}")), VarsView::Place(p), Lucide::Folder, crate::palette::amber(), name, num(count(p))));
            }
        }

        nav = nav.child(label(t!("Everywhere").to_string())).child(item(
            "vn-glob".into(),
            VarsView::Place(VarPlace::Globals),
            Lucide::Earth,
            crate::palette::purple(),
            t!("Globals").to_string(),
            num(count(VarPlace::Globals)),
        ));
        div()
            .id("vars-nav")
            .w(px(210.))
            .flex_none()
            .h_full()
            .pr_2()
            .border_r_1()
            .border_color(border)
            .overflow_y_scrollbar()
            .child(nav)
            .into_any_element()
    }

    /// One place's list: a row of tools, a line on who sees it, the table.
    fn place_pane(&self, p: VarPlace, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let kv = self.dlg_kv.read(cx);
        let in_bulk = kv.in_bulk();
        let mut bar = h_flex().gap_3().pb_2();
        if let (Some(search), false) = (kv.search_input(), in_bulk) {
            bar = bar.child(div().w(px(240.)).child(Input::new(search).small().cleanable(true).prefix(Icon::new(IconName::Search).small().text_color(muted))));
        }
        if let Some(s) = kv.summary(cx) {
            bar = bar.child(div().text_meta().text_color(muted).child(s));
        }
        let kv_entity = self.dlg_kv.clone();
        bar = bar
            .child(div().flex_1())
            .child(
                crate::ui::btn("vars-bulk")
                    .icon(Lucide::FileText)
                    .small()
                    .ghost()
                    .selected(in_bulk)
                    .tooltip(if in_bulk { t!("Back to the table") } else { t!("Edit as text") })
                    .on_click(move |_, w, cx| kv_entity.update(cx, |e, cx| e.toggle_bulk(w, cx))),
            )
            .child(vars_add_button(p, view));
        let (_, _, name) = place_look(p, &d.draft);
        let coll_name = |c: Uuid| d.draft.collection(c).map(|c| c.name.clone()).unwrap_or_default();
        let who = match p {
            VarPlace::Environment(_) => t!("every collection sees these").to_string(),
            VarPlace::EnvCollection(_, c) => t!("only {name} sees these, and they win over Shared", name = coll_name(c)),
            VarPlace::Collection(_) => t!("they win over the environment").to_string(),
            VarPlace::Folder(..) => t!("requests in this folder; they win over the collection").to_string(),
            VarPlace::Globals => t!("with any environment; every other place wins over these").to_string(),
        };
        v_flex()
            .size_full()
            .child(bar)
            .child(
                h_flex()
                    .pb_2()
                    .gap_1()
                    .text_meta()
                    .text_color(muted)
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(name))
                    .child("·")
                    .child(div().min_w_0().truncate().child(who)),
            )
            .child(div().id("vars-kv").flex_1().min_h_0().w_full().overflow_y_scrollbar().pr_3().child(self.dlg_kv.clone()))
            .into_any_element()
    }

    /// Copies into the list the variables of the same part of another
    /// environment, or the globals. Names already in the list keep theirs.
    fn vars_copy_from(&mut self, from: Option<Uuid>, window: &mut Window, cx: &mut Cx) {
        let Some(d) = &self.vdlg else { return };
        let VarsView::Place(p) = d.view else { return };
        let src: Vec<KeyValue> = match (from, p) {
            (None, _) => d.draft.globals.clone(),
            (Some(e), VarPlace::Environment(_)) => VarPlace::Environment(e).list(&d.draft).cloned().unwrap_or_default(),
            (Some(e), VarPlace::EnvCollection(_, c)) => VarPlace::EnvCollection(e, c).list(&d.draft).cloned().unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut rows = self.dlg_kv.read(cx).rows(cx);
        let (mut added, mut kept) = (0, 0);
        for kv in src.into_iter().filter(|k| !k.key.trim().is_empty()) {
            if rows.iter().any(|r| r.key == kv.key) {
                kept += 1;
            } else {
                rows.push(kv);
                added += 1;
            }
        }
        self.dlg_kv.update(cx, |e, cx| e.reset(&rows, window, cx));
        let msg = match (added, kept) {
            (0, _) => t!("This list already has all of them.").to_string(),
            (1, 0) => t!("1 variable copied.").to_string(),
            (n, 0) => t!("{n} variables copied.", n = n),
            (n, k) => t!("{n} copied; {k} were already here and kept their value.", n = n, k = k),
        };
        window.toast(msg, cx);
        cx.notify();
    }

    /// A row dropped on another place in the menu. When that place already
    /// has the name with another value, asks before replacing it.
    fn vars_drop_on(&mut self, to: VarPlace, dv: DragVar, window: &mut Window, cx: &mut Cx) {
        let Some(VarsView::Place(from)) = self.vdlg.as_ref().map(|d| d.view) else { return };
        if from == to || dv.kv.key.trim().is_empty() {
            return;
        }
        self.vars_stash(cx);
        let Some(d) = &self.vdlg else { return };
        let kv = dv.kv;
        let there = to.list(&d.draft).and_then(|l| l.iter().find(|k| k.key == kv.key)).cloned();
        match there {
            Some(t) if t.value != kv.value || t.secret != kv.secret => {
                let place = to.label(&d.draft);
                confirm_danger(
                    cx.entity().downgrade(),
                    window,
                    cx,
                    t!("{place} already has {name}", place = place, name = kv.key.clone()),
                    t!("Replace it with the one you are moving, or cancel to leave both as they are.").to_string(),
                    t!("Replace"),
                    move |this, w, cx| this.vars_move(from, to, kv.clone(), w, cx),
                );
            }
            _ => self.vars_move(from, to, kv, window, cx),
        }
    }

    /// Takes the variable out of one place and puts it in another, where it
    /// replaces one of the same name.
    fn vars_move(&mut self, from: VarPlace, to: VarPlace, kv: KeyValue, window: &mut Window, cx: &mut Cx) {
        let Some(d) = &mut self.vdlg else { return };
        if let Some(src) = from.list_mut(&mut d.draft) {
            let at = src.iter().position(|k| k.key == kv.key && k.value == kv.value).or_else(|| src.iter().position(|k| k.key == kv.key));
            if let Some(i) = at {
                src.remove(i);
            }
        }
        if let Some(dst) = to.list_mut(&mut d.draft) {
            match dst.iter_mut().find(|k| k.key == kv.key) {
                Some(k) => *k = kv.clone(),
                None => dst.push(kv.clone()),
            }
        }
        let place = to.label(&d.draft);
        self.vars_load(window, cx);
        window.toast(t!("Moved {name} to {place}", name = kv.key, place = place), cx);
        cx.notify();
    }

    /// Adds, empty, the ticked variables that are not in the list yet.
    fn add_picked_vars(&mut self, window: &mut Window, cx: &mut Cx) {
        let mut rows = self.dlg_kv.read(cx).rows(cx);
        let names: Vec<String> = std::mem::take(&mut self.vars_pick).into_iter().filter(|n| !rows.iter().any(|r| &r.key == n)).collect();
        if names.is_empty() {
            return;
        }
        let n = names.len();
        rows.extend(names.into_iter().map(|name| KeyValue::new(name, "")));
        self.dlg_kv.update(cx, |e, cx| e.reset(&rows, window, cx));
        let msg = if n == 1 { t!("1 variable added. Fill in its value.").to_string() } else { t!("{n} variables added. Fill in their values.", n = n) };
        window.toast(msg, cx);
        cx.notify();
    }
}

/// Focuses a text box once the menu that asked for it has closed, since
/// closing gives the focus back to the menu's button.
fn focus_later(input: &Entity<gpui_kit::component::input::InputState>, window: &mut Window, cx: &mut App) {
    let input = input.clone();
    window.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
}

fn color_name(name: &str) -> &'static str {
    match name {
        "red" => t!("Red"),
        "amber" => t!("Amber"),
        "green" => t!("Green"),
        "teal" => t!("Teal"),
        "blue" => t!("Blue"),
        "purple" => t!("Purple"),
        "pink" => t!("Pink"),
        _ => "",
    }
}

/// "Add": a new row, the variables the requests use with no value, or a
/// copy from another environment.
fn vars_add_button(p: VarPlace, view: &WeakEntity<Reqster>) -> AnyElement {
    let v = view.clone();
    Popover::new("vars-add-pop")
        .anchor(Anchor::TopRight)
        .trigger(crate::ui::btn("vars-add").icon(IconName::Plus).label(t!("Add")).small().outline().dropdown_caret(true))
        .content(move |_, _, cx| add_menu(&v, p, cx))
        .into_any_element()
}

/// What "Add" opens.
fn add_menu(view: &WeakEntity<Reqster>, p: VarPlace, cx: &mut Context<PopoverState>) -> AnyElement {
    let pop = cx.entity();
    let Some(this) = view.upgrade() else { return div().into_any_element() };
    let muted = cx.theme().muted_foreground;
    let (sources, has_globals, skip) = {
        let r = this.read(cx);
        let Some(d) = &r.vdlg else { return div().into_any_element() };
        // A variable the environment already has, in either of its parts,
        // is not missing for it.
        let skip: Vec<String> = match p {
            VarPlace::Environment(e) | VarPlace::EnvCollection(e, _) => d
                .draft
                .environments
                .iter()
                .find(|x| x.id == e)
                .map(|x| {
                    let mut names: Vec<String> = x.variables.iter().map(|k| k.key.clone()).collect();
                    if let VarPlace::EnvCollection(_, c) = p {
                        names.extend(x.section(c).into_iter().flatten().map(|k| k.key.clone()));
                    }
                    names
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let sources: Vec<(Uuid, String)> = match p {
            VarPlace::Environment(own) | VarPlace::EnvCollection(own, _) => d
                .draft
                .environments
                .iter()
                .filter(|e| e.id != own)
                .filter(|e| {
                    let other = match p {
                        VarPlace::EnvCollection(_, c) => VarPlace::EnvCollection(e.id, c),
                        _ => VarPlace::Environment(e.id),
                    };
                    other.list(&d.draft).is_some_and(|l| l.iter().any(|k| !k.is_blank()))
                })
                .map(|e| (e.id, e.name.clone()))
                .collect(),
            _ => Vec::new(),
        };
        (sources, p != VarPlace::Globals && d.draft.globals.iter().any(|k| !k.is_blank()), skip)
    };
    let only = match p {
        VarPlace::EnvCollection(_, c) | VarPlace::Collection(c) | VarPlace::Folder(c, _) => Some(c),
        _ => None,
    };
    let head = |text: &'static str| div().pt_1().text_meta().text_color(muted).child(text);
    let (v0, p0) = (view.clone(), pop.clone());
    let hover = cx.theme().list_hover;
    let mut menu = v_flex().w(px(360.)).gap_1().child(menu_row("vars-add-new".into(), IconName::Plus, t!("New variable").to_string(), hover, move |w, cx| {
        p0.update(cx, |s, cx| s.dismiss(w, cx));
        let v0 = v0.clone();
        w.defer(cx, move |w, cx| {
            let _ = v0.update(cx, |this, cx| this.dlg_kv.update(cx, |e, cx| e.focus_new(w, cx)));
        });
    }));
    menu = menu.child(head(t!("Used by requests, with no value"))).child(missing_list(view, only, &skip, cx));
    if !sources.is_empty() || has_globals {
        let mut copy = v_flex().gap_0p5();
        let mut entries: Vec<(Option<Uuid>, String)> = sources.into_iter().map(|(id, n)| (Some(id), n)).collect();
        if has_globals {
            entries.push((None, t!("Globals").to_string()));
        }
        for (ix, (id, name)) in entries.into_iter().enumerate() {
            let (v, pp) = (view.clone(), pop.clone());
            copy = copy.child(menu_row(SharedString::from(format!("vars-copy-{ix}")), Lucide::Copy, name, hover, move |w, cx| {
                pp.update(cx, |s, cx| s.dismiss(w, cx));
                let _ = v.update(cx, |this, cx| this.vars_copy_from(id, w, cx));
            }));
        }
        menu = menu.child(head(t!("Copy from"))).child(copy);
    }
    menu.into_any_element()
}

/// The variables the requests use with no value, each with a box and the
/// requests that use it, so only the wanted ones get added.
fn missing_list(view: &WeakEntity<Reqster>, only: Option<Uuid>, skip: &[String], cx: &mut Context<PopoverState>) -> AnyElement {
    let pop = cx.entity();
    let Some(this) = view.upgrade() else { return div().into_any_element() };
    let (items, picked) = {
        let r = this.read(cx);
        let rows = r.dlg_kv.read(cx).rows(cx);
        let ws = r.vdlg.as_ref().map(|d| &d.draft).unwrap_or(&r.ws);
        let items: Vec<vars::MissingVar> = vars::missing_vars(ws, only).into_iter().filter(|m| !rows.iter().any(|k| k.key == m.name) && !skip.contains(&m.name)).collect();
        let picked: Vec<String> = r.vars_pick.iter().filter(|n| items.iter().any(|m| &m.name == *n)).cloned().collect();
        (items, picked)
    };
    let muted = cx.theme().muted_foreground;
    if items.is_empty() {
        return div().px_2().pb_1().text_body().text_color(muted).child(t!("None")).into_any_element();
    }
    let mut list = v_flex().gap_1p5();
    for m in &items {
        let name = m.name.clone();
        let on = picked.contains(&m.name);
        let shown: Vec<&str> = m.places.iter().take(2).map(String::as_str).collect();
        let mut where_ = shown.join(", ");
        if m.places.len() > 2 {
            where_ = t!("{places} and {n} more", places = where_, n = m.places.len() - 2);
        }
        let v = view.clone();
        let p = pop.clone();
        list = list.child(
            v_flex()
                .child(Checkbox::new(SharedString::from(format!("miss-{}", m.name))).label(m.name.clone()).checked(on).on_click(
                    move |now: &bool, _, cx| {
                        let now = *now;
                        let name = name.clone();
                        let _ = v.update(cx, |this, cx| {
                            this.vars_pick.retain(|n| n != &name);
                            if now {
                                this.vars_pick.push(name);
                            }
                            cx.notify();
                        });
                        p.update(cx, |_, cx| cx.notify());
                    },
                ))
                .child(div().pl(px(24.)).text_meta().text_color(muted).truncate().child(where_)),
        );
    }
    let all: Vec<String> = items.iter().map(|m| m.name.clone()).collect();
    let n = picked.len();
    let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
    let (p1, p2, p3) = (pop.clone(), pop.clone(), pop.clone());
    v_flex()
        .px_2()
        .gap_2()
        .child(div().id("miss-scroll").max_h(px(200.)).overflow_y_scrollbar().child(list))
        .child(
            h_flex()
                .gap_1()
                .child(crate::ui::btn("miss-all").label(t!("All")).xsmall().ghost().on_click(move |_, _, cx| {
                    let all = all.clone();
                    let _ = v1.update(cx, |this, cx| {
                        this.vars_pick = all;
                        cx.notify();
                    });
                    p1.update(cx, |_, cx| cx.notify());
                }))
                .child(crate::ui::btn("miss-none").label(t!("None")).xsmall().ghost().on_click(move |_, _, cx| {
                    let _ = v2.update(cx, |this, cx| {
                        this.vars_pick.clear();
                        cx.notify();
                    });
                    p2.update(cx, |_, cx| cx.notify());
                }))
                .child(div().flex_1())
                .child(
                    crate::ui::btn("miss-add")
                        .label(if n == 0 { t!("Add").to_string() } else { t!("Add {n}", n = n) })
                        .xsmall()
                        .primary()
                        .disabled(n == 0)
                        .on_click(move |_, w, cx| {
                            let _ = v3.update(cx, |this, cx| this.add_picked_vars(w, cx));
                            p3.update(cx, |s, cx| s.dismiss(w, cx));
                        }),
                ),
        )
        .into_any_element()
}

/// A line in the "Add" menu: icon and text, left aligned.
fn menu_row(id: SharedString, icon: impl Into<Icon>, label: String, hover: Hsla, f: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(28.))
        .px_2()
        .gap_2()
        .rounded(px(6.))
        .text_body()
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .child(icon.into().small())
        .child(label)
        .on_click(move |_, w, cx| f(w, cx))
}
