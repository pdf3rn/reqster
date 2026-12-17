//! The request's variables: one table with every variable the request
//! uses, its value, where it comes from and whether it is secret. The
//! value, the place and the secret mark can be changed right there.

use crate::palette::TextScale as _;
use crate::toast::Toast as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::t;
use reqster_core::vars::{self, ReqVar, ReqVarKind, VarPlace};

use crate::app::*;
use crate::ui::act;

type Cx<'a> = Context<'a, Reqster>;

/// One row of the table while the dialog is open.
pub struct ReqVarRow {
    pub var: ReqVar,
    pub value: Entity<InputState>,
    /// Where the value is saved; `None` for vault and dynamic ones.
    pub place: Option<VarPlace>,
    pub secret: bool,
}

const MASK: &str = "••••••";

impl Reqster {
    pub fn open_vars_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let coll = self.tab().coll;
        let item = self.tab_item(coll);
        let mut names = self.tab().req.variable_names();
        // The authorization it inherits uses variables too, like {{token}}.
        if matches!(self.tab().req.auth, reqster_core::Auth::Inherit) {
            for (_, text) in self.effective_auth(&self.tab().req, coll).text_fields() {
                for n in vars::names_in(text) {
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
            }
        }
        let default = vars::default_place(&self.ws, coll);
        self.dlg_reqvars = vars::request_vars(&self.ws, coll, item, names)
            .into_iter()
            .map(|v| {
                let text = v.value.clone();
                let secret = v.secret;
                let value = cx.new(|cx| InputState::new(window, cx).placeholder(t!("Value")).default_value(text).masked(secret));
                let place = (v.kind == ReqVarKind::Normal).then(|| v.place.unwrap_or(default));
                ReqVarRow { var: v, value, place, secret }
            })
            .collect();
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(v) = view.upgrade() else { return d };
            let this = v.read(cx);
            let body = this.reqvars_table(&view, cx);
            let uses_vault = this.dlg_reqvars.iter().any(|r| r.var.kind == ReqVarKind::Vault);
            let env = this.ws.active_env().map(|e| e.id);
            let coll = this.tab().coll.filter(|c| this.ws.collection(*c).is_some());
            let (v1, v2) = (view.clone(), view.clone());
            d.title(t!("Request variables"))
                .w(px(900.))
                .child(div().id("reqvars-scroll").max_h(px(460.)).overflow_y_scrollbar().pr_3().child(body))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when_some(env, |f, id| {
                            f.child(crate::ui::btn("reqvars-env").label(t!("Edit environment")).on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v1.update(cx, |this, cx| this.open_env_dialog_at(EnvTarget::Env(id), coll, w, cx));
                            }))
                        })
                        .when(uses_vault, |f| {
                            f.child(crate::ui::btn("reqvars-vault").icon(Lucide::KeyRound).label(t!("Vault")).on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v2.update(cx, |this, cx| this.open_vault_dialog(w, cx));
                            }))
                        })
                        .child(div().flex_1())
                        .child(crate::ui::footer(&view, t!("Save"), |this, w, cx| {
                            this.save_request_vars(w, cx);
                            true
                        })),
                )
        });
    }

    fn reqvars_table(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, warning, mono) = (theme.muted_foreground, theme.border, theme.warning, theme.mono_font_family.clone());
        if self.dlg_reqvars.is_empty() {
            return div().py_2().text_body().text_color(muted).child(t!("This request uses no variables.")).into_any_element();
        }
        let coll = self.tab().coll;
        let places = vars::places(&self.ws, coll, self.tab_item(coll));
        let rank = |p: VarPlace| places.iter().position(|q| *q == p).unwrap_or(usize::MAX);
        let head = |t: String| div().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(t.to_uppercase());
        let mut list = v_flex().child(
            h_flex()
                .gap_3()
                .pb_1()
                .border_b_1()
                .border_color(border)
                .child(div().w(px(170.)).flex_none().child(head(t!("Variable").into())))
                .child(div().flex_1().child(head(t!("Value").into())))
                .child(div().w(px(240.)).flex_none().child(head(t!("Comes from").into())))
                .child(div().w(px(24.)).flex_none()),
        );
        for (ix, row) in self.dlg_reqvars.iter().enumerate() {
            let v = &row.var;
            let missing = v.kind == ReqVarKind::Normal && v.place.is_none() && row.value.read(cx).value().is_empty();
            let name = div()
                .w(px(170.))
                .flex_none()
                .truncate()
                .text_body()
                .font_family(mono.clone())
                .when(v.nested, |d| d.pl_3())
                .when(missing, |d| d.text_color(crate::palette::red()))
                .child(v.name.clone());
            let note = |t: String| div().flex_1().min_w_0().truncate().text_body().text_color(muted).child(t);
            let (value, place_cell, toggle) = match v.kind {
                ReqVarKind::Dynamic => (note(t!("A new value on each send").into()), div().w(px(240.)).flex_none(), None),
                ReqVarKind::Vault => {
                    let text = if v.value.is_empty() { t!("Not in the vault yet").to_string() } else { MASK.to_string() };
                    (note(text), div().w(px(240.)).flex_none().text_body().text_color(muted).child(t!("Vault")), None)
                }
                ReqVarKind::Normal => {
                    let target = row.place.unwrap_or(VarPlace::Globals);
                    let label = target.label(&self.ws);
                    let options: Vec<(VarPlace, String)> = places.iter().map(|p| (*p, p.label(&self.ws))).collect();
                    let pview = view.clone();
                    let picker = crate::ui::btn(SharedString::from(format!("reqvars-place-{ix}")))
                        .label(label)
                        .outline()
                        .xsmall()
                        .dropdown_caret(true)
                        .w_full()
                        .dropdown_menu(move |mut menu, _, _| {
                            for (p, l) in options.clone() {
                                menu = menu.item(
                                    PopupMenuItem::new(l)
                                        .checked(p == target)
                                        .on_click(act(&pview, move |this, w, cx| this.set_reqvar_place(ix, p, w, cx))),
                                );
                            }
                            menu
                        });
                    let secret = row.secret;
                    let looks_secret = !secret && reqster_core::credentials::is_sensitive_name(&v.name);
                    let toggle = crate::ui::btn(SharedString::from(format!("reqvars-sec-{ix}")))
                        .icon(if secret { Lucide::KeyRound } else { Lucide::Earth })
                        .ghost()
                        .xsmall()
                        .selected(secret)
                        .when(looks_secret, |b| b.text_color(warning))
                        .tooltip(if secret {
                            t!("Secret: kept encrypted on this computer, never goes to the repo. Click to make it public.")
                        } else if looks_secret {
                            t!("Public, but the name looks like a credential. Click to make it secret.")
                        } else {
                            t!("Public: goes to the repo with the rest. Click to make it secret.")
                        })
                        .on_click(act(view, move |this, w, cx| this.set_reqvar_secret(ix, !secret, w, cx)));
                    (
                        div().flex_1().min_w_0().child(Input::new(&row.value).small()),
                        div().w(px(240.)).flex_none().child(picker),
                        Some(toggle),
                    )
                }
            };
            let mut cell = v_flex().gap_1().py(px(5.)).border_b_1().border_color(border).child(
                h_flex()
                    .gap_3()
                    .child(name)
                    .child(value)
                    .child(place_cell)
                    .child(div().w(px(24.)).flex_none().children(toggle)),
            );
            // Places that also have it: the ones that lose, and a warning
            // when one of them would still win over the chosen place.
            if let (Some(old), Some(target)) = (v.place, row.place) {
                if old != target {
                    cell = cell.child(
                        div()
                            .pl(px(182.))
                            .truncate()
                            .text_meta()
                            .text_color(muted)
                            .child(t!("Saving takes it out of {place}", place = old.label(&self.ws))),
                    );
                }
            }
            if let Some(target) = row.place {
                for (p, val, sec) in &v.hidden {
                    if *p == target {
                        continue;
                    }
                    let shown = if *sec { MASK.to_string() } else if val.is_empty() { t!("(empty)").to_string() } else { val.clone() };
                    let wins = rank(*p) < rank(target);
                    let text = if wins {
                        t!("{place} has it too and wins: {value}", place = p.label(&self.ws), value = shown)
                    } else {
                        t!("Also in {place}, not used: {value}", place = p.label(&self.ws), value = shown)
                    };
                    cell = cell.child(
                        div()
                            .pl(px(182.))
                            .truncate()
                            .text_meta()
                            .text_color(if wins { warning } else { muted })
                            .child(text),
                    );
                }
            }
            list = list.child(cell);
        }
        list.into_any_element()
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

    /// Writes what changed: new values, moves to another place (the old
    /// entry is removed) and secret marks.
    fn save_request_vars(&mut self, window: &mut Window, cx: &mut Cx) {
        let rows: Vec<(ReqVar, Option<VarPlace>, bool, String)> = self
            .dlg_reqvars
            .iter()
            .map(|r| (r.var.clone(), r.place, r.secret, r.value.read(cx).value().to_string()))
            .collect();
        let mut changed = false;
        for (v, place, secret, value) in rows {
            let Some(target) = place else { continue };
            if v.place == Some(target) && v.value == value && v.secret == secret {
                continue;
            }
            if v.place.is_none() && value.is_empty() {
                continue;
            }
            if let Some(old) = v.place.filter(|p| *p != target) {
                old.remove(&mut self.ws, &v.name);
            }
            if !target.put(&mut self.ws, &v.name, &value, secret) {
                window.toast(t!("Could not save it: {place} no longer exists.", place = target.label(&self.ws)), cx);
                continue;
            }
            changed = true;
        }
        self.dlg_reqvars.clear();
        if changed {
            self.persist();
        }
        cx.notify();
    }
}
