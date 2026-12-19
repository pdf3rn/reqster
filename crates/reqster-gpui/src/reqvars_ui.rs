//! "This request" in the variables dialog: every variable the open
//! request uses, its value, where it comes from, where the request uses
//! it and whether it is secret. Missing ones come first.

use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _,
    button::{ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::model::{BodyMode, Request};
use reqster_core::t;
use reqster_core::vars::{self, ReqVar, ReqVarKind, VarPlace};

use crate::app::*;
use crate::ui::act;
use crate::vars_ui::{VarsView, place_look};

type Cx<'a> = Context<'a, Reqster>;

/// One row of the table while the dialog is open.
pub struct ReqVarRow {
    pub var: ReqVar,
    pub value: Entity<InputState>,
    /// Where the value is saved; `None` for vault and dynamic ones.
    pub place: Option<VarPlace>,
    pub secret: bool,
    /// Where the request uses it ("URL, Header"), or the variable whose
    /// value uses it.
    pub used: String,
}

const MASK: &str = "••••••";

impl ReqVarRow {
    /// It had no value when the dialog opened, so it is listed first.
    pub(crate) fn was_missing(&self) -> bool {
        match self.var.kind {
            ReqVarKind::Normal => self.var.place.is_none(),
            ReqVarKind::Path => self.var.value.is_empty(),
            _ => false,
        }
    }

    /// It still has no value.
    pub(crate) fn is_missing(&self, cx: &App) -> bool {
        self.was_missing() && self.value.read(cx).value().is_empty()
    }
}

/// The parts of the request whose text has `{{name}}`.
fn used_in(req: &Request, inherited: &[String], name: &str) -> String {
    let has = |t: &str| vars::names_in(t).iter().any(|n| n == name);
    let mut parts: Vec<&'static str> = Vec::new();
    if has(&req.url) || req.params.iter().filter(|k| k.enabled).any(|k| has(&k.key) || has(&k.value)) {
        parts.push(t!("URL"));
    }
    if req.headers.iter().filter(|k| k.enabled).any(|k| has(&k.key) || has(&k.value)) {
        parts.push(t!("Header"));
    }
    let body = match req.body.mode {
        BodyMode::Raw => has(&req.body.raw_to_send()),
        BodyMode::GraphQl => has(&req.body.graphql_query) || has(&req.body.graphql_variables),
        BodyMode::Binary => has(&req.body.binary_path),
        _ => false,
    } || req.body.urlencoded.iter().filter(|k| k.enabled).any(|k| has(&k.key) || has(&k.value))
        || req.body.form_data.iter().filter(|f| f.enabled).any(|f| has(&f.key) || has(&f.value))
        || has(&req.ws.message)
        || has(&req.grpc.message);
    if body {
        parts.push(t!("Body"));
    }
    if req.auth.text_fields().iter().any(|(_, t)| has(t)) || inherited.iter().any(|t| has(t)) {
        parts.push(t!("Auth"));
    }
    parts.join(", ")
}

/// Short name for the "From" tag.
pub(crate) fn chip_label(p: VarPlace, ws: &reqster_core::model::Workspace) -> String {
    match p {
        VarPlace::EnvCollection(_, c) => t!("Env · {name}", name = ws.collection(c).map(|c| c.name.clone()).unwrap_or_default()),
        VarPlace::Environment(_) => t!("Env · Shared").to_string(),
        _ => place_look(p, ws).2,
    }
}

impl Reqster {
    /// Builds the rows from the dialog's copy of the workspace.
    pub(crate) fn load_request_rows(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(d) = &self.vdlg else { return };
        let req = self.tab().req.clone();
        let inherited: Vec<String> = if matches!(req.auth, reqster_core::Auth::Inherit) {
            self.effective_auth(&req, d.req_coll).text_fields().into_iter().map(|(_, t)| t.to_string()).collect()
        } else {
            Vec::new()
        };
        let default = vars::default_place(&d.draft, d.req_coll);
        let list = vars::request_vars(&d.draft, d.req_coll, d.req_item, d.names.clone());
        let mut rows = Vec::new();
        // Path variables (`:id`) first: their values live in the request.
        let mut seen: Vec<String> = Vec::new();
        for tok in reqster_core::urlparts::url_tokens(&req.url) {
            if tok.kind != reqster_core::urlparts::UrlTokenKind::PathVariable || seen.contains(&tok.name) {
                continue;
            }
            seen.push(tok.name.clone());
            let text = req.path_vars.iter().find(|k| k.key == tok.name).map(|k| k.value.clone()).unwrap_or_default();
            let value = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Value for this request")).default_value(text.clone()));
            let var = ReqVar { name: tok.name, kind: ReqVarKind::Path, place: None, value: text, secret: false, hidden: Vec::new(), nested: false };
            rows.push(ReqVarRow { var, value, place: None, secret: false, used: t!("URL").to_string() });
        }
        for (ix, v) in list.iter().enumerate() {
            let used = if v.nested {
                let parent = list[..ix].iter().rev().find(|p| vars::names_in(&p.value).iter().any(|n| n == &v.name));
                parent.map(|p| t!("in {parent}", parent = p.name.clone())).unwrap_or_default()
            } else {
                used_in(&req, &inherited, &v.name)
            };
            let text = v.value.clone();
            let secret = v.secret;
            let value = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Value")).default_value(text).masked(secret));
            let place = (v.kind == ReqVarKind::Normal).then(|| v.place.unwrap_or(default));
            rows.push(ReqVarRow { var: v.clone(), value, place, secret, used });
        }
        self.dlg_reqvars = rows;
    }

    /// Writes the rows into the dialog's copy: new values, moves to another
    /// place (the old entry goes) and secret marks.
    pub(crate) fn stash_request_rows(&mut self, cx: &mut Cx) {
        let rows: Vec<(ReqVar, Option<VarPlace>, bool, String)> =
            self.dlg_reqvars.iter().map(|r| (r.var.clone(), r.place, r.secret, r.value.read(cx).value().to_string())).collect();
        let Some(d) = &mut self.vdlg else { return };
        for (v, place, secret, value) in rows {
            let Some(target) = place else { continue };
            if v.place == Some(target) && v.value == value && v.secret == secret {
                continue;
            }
            if v.place.is_none() && value.is_empty() {
                continue;
            }
            if let Some(old) = v.place.filter(|p| *p != target) {
                old.remove(&mut d.draft, &v.name);
            }
            target.put(&mut d.draft, &v.name, &value, secret);
        }
    }

    /// How many variables of the request have no value anywhere.
    pub(crate) fn request_missing(&self, cx: &App) -> usize {
        let Some(d) = &self.vdlg else { return 0 };
        if d.view == VarsView::Request {
            return self
                .dlg_reqvars
                .iter()
                .filter(|r| r.is_missing(cx))
                .count();
        }
        vars::request_vars(&d.draft, d.req_coll, d.req_item, d.names.clone())
            .iter()
            .filter(|v| v.kind == ReqVarKind::Normal && v.place.is_none())
            .count()
    }

    pub(crate) fn request_pane(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, border, fg) = (theme.muted_foreground, theme.border, theme.foreground);
        if self.dlg_reqvars.is_empty() {
            return div().pt_2().text_body().text_color(muted).child(t!("This request uses no variables.")).into_any_element();
        }
        let missing: Vec<usize> = (0..self.dlg_reqvars.len()).filter(|ix| self.dlg_reqvars[*ix].was_missing()).collect();
        let in_use: Vec<usize> = (0..self.dlg_reqvars.len()).filter(|ix| !missing.contains(ix)).collect();
        let head = |t: &'static str| div().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(t.to_uppercase());
        let group = |text: String, color: Hsla| {
            div().pt_3().pb_1().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(color).child(text)
        };
        let mut list = v_flex().child(
            h_flex()
                .gap_3()
                .pb_1()
                .border_b_1()
                .border_color(border)
                .child(div().w(px(150.)).flex_none().child(head(t!("Variable"))))
                .child(div().flex_1().child(head(t!("Value"))))
                .child(div().w(px(190.)).flex_none().child(head(t!("From"))))
                .child(div().w(px(100.)).flex_none().child(head(t!("Used in")))),
        );
        if !missing.is_empty() {
            list = list.child(group(t!("Missing · {n}", n = missing.len()), crate::palette::red()));
            for ix in &missing {
                list = list.child(self.reqvar_row(*ix, view, cx));
            }
            list = list.child(group(t!("In use").to_string(), muted));
        }
        for ix in &in_use {
            list = list.child(self.reqvar_row(*ix, view, cx));
        }
        let total = self.dlg_reqvars.len();
        let secrets = self.dlg_reqvars.iter().filter(|r| r.secret || r.var.kind == ReqVarKind::Vault).count();
        let mut line = if total == 1 { t!("1 variable").to_string() } else { t!("{n} variables", n = total) };
        if secrets > 0 {
            line = format!("{line} · {}", t!("{n} secret", n = secrets));
        }
        let _ = d;
        v_flex()
            .size_full()
            .child(div().pb_2().text_meta().text_color(muted).child(line))
            .child(div().id("reqvars-scroll").flex_1().min_h_0().overflow_y_scrollbar().pr_3().text_color(fg).child(list))
            .into_any_element()
    }

    fn reqvar_row(&self, ix: usize, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(d) = &self.vdlg else { return div().into_any_element() };
        let ws = &d.draft;
        let theme = cx.theme();
        let (muted, border, warning, mono) = (theme.muted_foreground, theme.border, theme.warning, theme.mono_font_family.clone());
        let row = &self.dlg_reqvars[ix];
        let v = &row.var;
        let missing = row.is_missing(cx);
        let places = vars::places(ws, d.req_coll, d.req_item);
        let rank = |p: VarPlace| places.iter().position(|q| *q == p).unwrap_or(usize::MAX);
        let name = div()
            .w(px(150.))
            .flex_none()
            .truncate()
            .text_body()
            .font_family(mono.clone())
            .when(missing, |d| d.text_color(crate::palette::red()))
            .child(if v.kind == ReqVarKind::Path { format!(":{}", v.name) } else { v.name.clone() });
        let note = |t: String| div().flex_1().min_w_0().truncate().text_body().text_color(muted).child(t);
        let others: Vec<&(VarPlace, String, bool)> = v.hidden.iter().filter(|(p, _, _)| Some(*p) != row.place).collect();
        let open = d.open_hidden.contains(&v.name);
        let (value, from) = match v.kind {
            ReqVarKind::Dynamic => (note(t!("A new value on each send").into()), div().w(px(190.)).flex_none()),
            ReqVarKind::Path => (
                div().flex_1().min_w_0().child(Input::new(&row.value).small()),
                div().w(px(190.)).flex_none().child(tag(Lucide::Send, crate::palette::teal(), t!("This request").to_string())),
            ),
            ReqVarKind::Vault => {
                let text = if v.value.is_empty() { t!("Not in the vault yet").to_string() } else { MASK.to_string() };
                (
                    note(text),
                    div().w(px(190.)).flex_none().child(tag(Lucide::KeyRound, crate::palette::amber(), t!("Vault").to_string())),
                )
            }
            ReqVarKind::Normal => {
                let target = row.place.unwrap_or(VarPlace::Globals);
                let (icon, color, _) = place_look(target, ws);
                let options: Vec<(VarPlace, Lucide, Hsla, String)> = places
                    .iter()
                    .map(|p| {
                        let (i, c, n) = place_look(*p, ws);
                        (*p, i, c, n)
                    })
                    .collect();
                let pview = view.clone();
                let variant = ButtonCustomVariant::new(cx)
                    .color(color.opacity(if v.place.is_none() { 0.06 } else { 0.14 }))
                    .foreground(color)
                    .hover_foreground(color)
                    .hover(color.opacity(0.22))
                    .active(color.opacity(0.3))
                    .shadow(false);
                let picker = crate::ui::btn(SharedString::from(format!("reqvars-place-{ix}")))
                    .icon(Icon::new(icon))
                    .label(chip_label(target, ws))
                    .custom(variant)
                    .xsmall()
                    .dropdown_caret(true)
                    .max_w(px(190.))
                    .tooltip(place_look(target, ws).2)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (p, i, c, l) in options.clone() {
                            let label = SharedString::from(l);
                            menu = menu.item(
                                PopupMenuItem::element(move |_, _| {
                                    h_flex().gap_2().child(Icon::new(i).small().text_color(c)).child(label.clone())
                                })
                                .checked(p == target)
                                .on_click(act(&pview, move |this, w, cx| this.set_reqvar_place(ix, p, w, cx))),
                            );
                        }
                        menu
                    });
                let secret = row.secret;
                let looks_secret = !secret && reqster_core::credentials::is_sensitive_name(&v.name);
                let lock = crate::ui::btn(SharedString::from(format!("reqvars-sec-{ix}")))
                    .icon(if secret { Lucide::Lock } else { Lucide::LockOpen })
                    .ghost()
                    .xsmall()
                    .text_color(if secret { crate::palette::amber() } else if looks_secret { warning } else { muted })
                    .tooltip(if secret {
                        t!("Secret: kept encrypted on this computer, never goes to the repo. Click to make it public.")
                    } else if looks_secret {
                        t!("Public, but the name looks like a credential. Click to make it secret.")
                    } else {
                        t!("Public: goes to the repo with the rest. Click to make it secret.")
                    })
                    .on_click(act(view, move |this, w, cx| this.set_reqvar_secret(ix, !secret, w, cx)));
                let more = (!others.is_empty()).then(|| {
                    let n = others.len();
                    let name = v.name.clone();
                    crate::ui::btn(SharedString::from(format!("reqvars-more-{ix}")))
                        .label(format!("+{n}"))
                        .ghost()
                        .xsmall()
                        .selected(open)
                        .tooltip(if n == 1 { t!("1 other place has it").to_string() } else { t!("{n} other places have it", n = n) })
                        .on_click(act(view, move |this, _, cx| this.toggle_reqvar_hidden(&name, cx)))
                });
                let suffix = h_flex().gap_0p5().children(more).child(lock);
                (
                    div().flex_1().min_w_0().child(Input::new(&row.value).small().suffix(suffix)),
                    h_flex().w(px(190.)).flex_none().child(picker),
                )
            }
        };
        let mut cell = v_flex().gap_1().py(px(5.)).border_b_1().border_color(border).child(
            h_flex()
                .gap_3()
                .child(name)
                .child(value)
                .child(from)
                .child(div().w(px(100.)).flex_none().truncate().text_meta().text_color(muted).child(row.used.clone())),
        );
        let indent = px(162.);
        if let (Some(old), Some(target)) = (v.place, row.place) {
            if old != target {
                cell = cell.child(
                    div().pl(indent).truncate().text_meta().text_color(muted).child(t!("Saving takes it out of {place}", place = place_look(old, ws).2)),
                );
            }
        }
        // A place that would still win over the chosen one is always
        // shown; the ones that lose, only when opened with "+N".
        if let Some(target) = row.place {
            for (p, val, sec) in others {
                let wins = rank(*p) < rank(target);
                if !wins && !open {
                    continue;
                }
                let shown = if *sec { MASK.to_string() } else if val.is_empty() { t!("(empty)").to_string() } else { val.clone() };
                let (icon, color, pname) = place_look(*p, ws);
                cell = cell.child(
                    h_flex()
                        .pl(indent)
                        .gap_2()
                        .text_meta()
                        .child(tag(icon, color, pname))
                        .when(wins, |d| d.child(div().text_color(warning).child(t!("wins over the chosen place"))))
                        .child(div().min_w_0().truncate().text_color(muted).when(!wins, |d| d.line_through()).child(shown)),
                );
            }
        }
        cell.into_any_element()
    }

    fn toggle_reqvar_hidden(&mut self, name: &str, cx: &mut Cx) {
        let Some(d) = &mut self.vdlg else { return };
        if let Some(i) = d.open_hidden.iter().position(|n| n == name) {
            d.open_hidden.remove(i);
        } else {
            d.open_hidden.push(name.to_string());
        }
        cx.notify();
    }

    /// Picks where the value comes from. When that place already has the
    /// variable, its value is the one shown and kept.
    fn set_reqvar_place(&mut self, ix: usize, place: VarPlace, window: &mut Window, cx: &mut Cx) {
        let Some(r) = self.dlg_reqvars.get_mut(ix) else { return };
        r.place = Some(place);
        let stored = if r.var.place == Some(place) {
            Some((r.var.value.clone(), r.var.secret))
        } else {
            r.var.hidden.iter().find(|(p, _, _)| *p == place).map(|(_, v, s)| (v.clone(), *s))
        };
        if let Some((value, secret)) = stored {
            r.secret = secret;
            r.value.update(cx, |s, cx| {
                s.set_value(value, window, cx);
                s.set_masked(secret, window, cx);
            });
        }
        cx.notify();
    }

    fn set_reqvar_secret(&mut self, ix: usize, secret: bool, window: &mut Window, cx: &mut Cx) {
        if let Some(r) = self.dlg_reqvars.get_mut(ix) {
            r.secret = secret;
            r.value.update(cx, |s, cx| s.set_masked(secret, window, cx));
        }
        cx.notify();
    }
}

/// A small colored tag with a place's icon and name.
fn tag(icon: Lucide, color: Hsla, name: String) -> Div {
    h_flex()
        .flex_none()
        .max_w(px(190.))
        .gap_1()
        .px_1p5()
        .py(px(1.))
        .rounded(px(5.))
        .bg(color.opacity(0.13))
        .text_color(color)
        .text_meta()
        .child(Icon::new(icon).xsmall())
        .child(div().truncate().child(name))
}
