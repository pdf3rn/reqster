//! Colors the variables of the URL bar and lets you fill in the ones that
//! have no value from one dialog.
//!
//! `{{name}}` and `:name` are tinted with one color when they have a value
//! and with red when they don't. The strip under the URL lists the missing
//! ones, and its button opens a dialog with one field per variable.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use std::rc::Rc;

use gpui_kit::component::input::{EditorState, Input, InputState, TextDecoration};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::component::button::ButtonVariants as _;
use reqster_core::t;
use reqster_core::vars::{self, VarPlace};
use reqster_core::urlparts::{UrlTokenKind, url_tokens};

use crate::app::{EnterAction, Reqster};
use crate::palette;
use crate::ui::footer;

/// A variable that has no value yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingVar {
    pub kind: UrlTokenKind,
    pub name: String,
}

impl MissingVar {
    /// How the variable is written in the request.
    pub fn written(&self) -> String {
        match self.kind {
            UrlTokenKind::Variable => format!("{{{{{}}}}}", self.name),
            UrlTokenKind::PathVariable => format!(":{}", self.name),
        }
    }
}

/// Variables without a value inside the value of `name`, at any depth:
/// `{{base_url}}` set to `{{api_host}}/v1` with no `api_host` gives `api_host`.
fn nested_missing(scope: &reqster_core::vars::VarScope, name: &str) -> Vec<String> {
    scope
        .unresolved(&format!("{{{{{name}}}}}"))
        .into_iter()
        .filter(|n| n != name && !n.starts_with('$'))
        .collect()
}

impl Reqster {
    fn path_var_has_value(&self, name: &str) -> bool {
        self.tab().req.path_vars.iter().any(|v| v.enabled && v.key == name && !v.value.trim().is_empty())
    }

    /// Colors each variable of the URL bar. Cheap to call on every render:
    /// the input only redraws when the colors change.
    pub fn refresh_url_marks(&mut self, cx: &mut Context<Self>) {
        let text = self.url.read(cx).value().to_string();
        let scope = self.scope(self.tab().coll);
        let marks: Vec<TextDecoration> = url_tokens(&text)
            .into_iter()
            .map(|tok| {
                let has = match tok.kind {
                    UrlTokenKind::Variable => scope.has_value(&tok.name),
                    UrlTokenKind::PathVariable => self.path_var_has_value(&tok.name),
                };
                let color = match (has, tok.kind) {
                    (false, _) => palette::red(),
                    (true, UrlTokenKind::Variable) => palette::amber(),
                    (true, UrlTokenKind::PathVariable) => palette::teal(),
                };
                TextDecoration::new(
                    tok.range,
                    HighlightStyle { color: Some(color), background_color: Some(color.opacity(0.14)), ..Default::default() },
                )
            })
            .collect();
        if self.url.read(cx).decorations() != marks.as_slice() {
            self.url.update(cx, |s, cx| s.set_decorations(marks, cx));
        }
    }

    /// Variables of the request with no value: first the URL ones (path
    /// variables included) in order, then those of headers, body and the rest.
    pub fn missing_vars(&self, cx: &App) -> Vec<MissingVar> {
        let scope = self.scope(self.tab().coll);
        let text = self.url.read(cx).value().to_string();
        let mut out: Vec<MissingVar> = Vec::new();
        let mut push = |m: MissingVar| {
            if !out.contains(&m) {
                out.push(m);
            }
        };
        for tok in url_tokens(&text) {
            let has = match tok.kind {
                UrlTokenKind::Variable => scope.has_value(&tok.name),
                UrlTokenKind::PathVariable => self.path_var_has_value(&tok.name),
            };
            if !has {
                push(MissingVar { kind: tok.kind, name: tok.name });
            } else if tok.kind == UrlTokenKind::Variable {
                for inner in nested_missing(&scope, &tok.name) {
                    push(MissingVar { kind: UrlTokenKind::Variable, name: inner });
                }
            }
        }
        for name in self.tab().req.variable_names() {
            if !scope.has_value(&name) {
                push(MissingVar { kind: UrlTokenKind::Variable, name });
            } else {
                for inner in nested_missing(&scope, &name) {
                    push(MissingVar { kind: UrlTokenKind::Variable, name: inner });
                }
            }
        }
        out
    }

    /// What a send would leave unresolved: [`missing_vars`] plus the
    /// variables of the authorization the request inherits. Names that a
    /// pre-request script mentions are left out, since it may set them.
    pub fn missing_before_send(&self, cx: &App) -> Vec<MissingVar> {
        let (req, coll) = (&self.tab().req, self.tab().coll);
        let scope = self.scope(coll);
        let mut out = self.missing_vars(cx);
        let auth = self.effective_auth_for(req, coll);
        for (_, text) in auth.text_fields() {
            for name in reqster_core::vars::names_in(text) {
                let mut names = vec![name.clone()];
                if scope.has_value(&name) {
                    names = nested_missing(&scope, &name);
                }
                for name in names {
                    let m = MissingVar { kind: UrlTokenKind::Variable, name };
                    if !m.name.starts_with('$') && !scope.has_value(&m.name) && !out.contains(&m) {
                        out.push(m);
                    }
                }
            }
        }
        let mut scripts = vec![req.scripts.pre_request.clone()];
        scripts.extend(self.parent_scripts(req, coll).into_iter().map(|(_, s)| s.pre_request));
        out.retain(|m| {
            m.kind == UrlTokenKind::PathVariable
                || !scripts.iter().any(|s| s.contains(&format!("\"{}\"", m.name)) || s.contains(&format!("'{}'", m.name)) || s.contains(&format!("`{}`", m.name)))
        });
        out
    }

    /// Places the active request can read variables from, the one that
    /// wins first.
    pub(crate) fn var_places(&self) -> Vec<VarPlace> {
        let coll = self.tab().coll;
        vars::places(&self.ws, coll, self.tab_item(coll))
    }

    /// Where a new value goes unless another place is picked: the active
    /// environment for the collection, otherwise the collection, otherwise
    /// the globals.
    fn default_place(&self) -> VarPlace {
        let place = vars::default_place(&self.ws, self.tab().coll);
        if self.var_places().contains(&place) { place } else { VarPlace::Globals }
    }

    /// The place the missing-values dialog saves to.
    fn fill_target(&self) -> VarPlace {
        self.fill_place.filter(|p| self.var_places().contains(p)).unwrap_or_else(|| self.default_place())
    }

    /// Saves a variable's value in `place` (vault secrets go to the vault).
    /// Says why if it could not.
    fn save_var_value(&mut self, name: &str, value: &str, place: VarPlace) -> Option<String> {
        if let Some(secret) = name.strip_prefix(reqster_core::vault::PREFIX) {
            let res = reqster_core::vault::global().write().map_err(|e| e.to_string()).and_then(|mut v| v.set(secret, value));
            return res.err().map(|e| t!("Could not save it in the vault: {e}", e = e));
        }
        if !place.set(&mut self.ws, name, value) {
            return Some(t!("Could not save it: {place} no longer exists.", place = place.label(&self.ws)));
        }
        None
    }

    fn apply_filled_vars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filled: Vec<(MissingVar, String)> = self
            .fill_inputs
            .iter()
            .map(|(m, input)| (m.clone(), input.read(cx).value().trim().to_string()))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        if filled.is_empty() {
            return;
        }
        let mut vars_changed = false;
        let mut paths_changed = false;
        let place = self.fill_target();
        for (m, value) in filled {
            match m.kind {
                UrlTokenKind::Variable => {
                    if let Some(e) = self.save_var_value(&m.name, &value, place) {
                        window.toast(e, cx);
                    }
                    vars_changed = true;
                }
                UrlTokenKind::PathVariable => {
                    let tab = self.tab_mut();
                    if let Some(v) = tab.req.path_vars.iter_mut().find(|v| v.key == m.name) {
                        v.value = value;
                        v.enabled = true;
                        tab.dirty = true;
                        paths_changed = true;
                    }
                }
            }
        }
        if vars_changed {
            self.persist();
        }
        if paths_changed {
            let pv = self.tab().req.path_vars.clone();
            self.path_vars.update(cx, |e, cx| e.set_rows(&pv, window, cx));
        }
        self.fill_inputs.clear();
        cx.notify();
    }

    /// Opens the dialog with one field for each variable without a value.
    /// With `send`, it comes before a send: saving also sends, and the
    /// request can go as it is.
    pub fn open_fill_vars_dialog(&mut self, missing: Vec<MissingVar>, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        if missing.is_empty() {
            return;
        }
        self.fill_inputs = missing
            .iter()
            .map(|m| {
                let ph = match m.kind {
                    UrlTokenKind::Variable => t!("Value"),
                    UrlTokenKind::PathVariable => t!("Value for this request"),
                };
                let secret = m.name.starts_with(reqster_core::vault::PREFIX);
                (m.clone(), cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(secret)))
            })
            .collect();
        self.fill_subs = self
            .fill_inputs
            .iter()
            .map(|(_, input)| {
                cx.subscribe_in(input, window, move |this, _, ev: &gpui_kit::component::input::InputEvent, w, cx| {
                    if let gpui_kit::component::input::InputEvent::PressEnter { .. } = ev {
                        this.apply_filled_vars(w, cx);
                        w.close_dialog(cx);
                        if send {
                            this.send_now(w, cx);
                        }
                    }
                })
            })
            .collect();
        if let Some((_, first)) = self.fill_inputs.first() {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        let has_vars = missing.iter().any(|m| m.kind == UrlTokenKind::Variable && !m.name.starts_with(reqster_core::vault::PREFIX));
        let has_paths = missing.iter().any(|m| m.kind == UrlTokenKind::PathVariable);
        self.fill_place = Some(self.default_place());
        let mut notes: Vec<String> = Vec::new();
        if has_paths {
            notes.push(t!("Path variables are saved in this request.").to_string());
        }
        if send {
            let what = if missing.len() == 1 { t!("1 variable").to_string() } else { t!("{n} variables", n = missing.len()) };
            notes.insert(0, t!("This request uses {what} with nothing to fill them with. It would be sent with them written as they are.", what = what));
        }
        let note = notes.join(" ");
        let rows: Vec<(String, Entity<InputState>)> =
            self.fill_inputs.iter().map(|(m, i)| (m.written(), i.clone())).collect();
        let accept: EnterAction = Rc::new(move |this: &mut Reqster, w: &mut Window, cx: &mut Context<Reqster>| {
            this.apply_filled_vars(w, cx);
            if send {
                // After the dialog closes, so the response shows.
                let (view, handle) = (cx.entity().downgrade(), w.window_handle());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, w, cx| {
                        let _ = view.update(cx, |this, cx| this.send_now(w, cx));
                    });
                });
            }
            true
        });
        self.dlg_enter = Some(accept.clone());
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let places = view.upgrade().map(|v| {
                let this = v.read(cx);
                let target = this.fill_target();
                this.var_places().into_iter().map(|p| (p, p.label(&this.ws), p == target)).collect::<Vec<_>>()
            });
            let mut list = v_flex().gap_2();
            for (label, input) in &rows {
                list = list.child(
                    h_flex()
                        .gap_3()
                        .child(
                            div()
                                .w(px(230.))
                                .flex_none()
                                .truncate()
                                .text_body()
                                .font_family(mono.clone())
                                .text_color(palette::red())
                                .child(label.clone()),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(input).small())),
                );
            }
            let title = if send { t!("Some values are missing") } else { t!("Fill in missing values") };
            let footer_el = if send {
                let f = accept.clone();
                let v2 = view.clone();
                h_flex()
                    .gap_2()
                    .w_full()
                    .child(crate::ui::btn("fill-anyway").label(t!("Send anyway")).ghost().on_click(move |_, w, cx| {
                        w.close_dialog(cx);
                        let _ = v2.update(cx, |this, cx| {
                            this.fill_inputs.clear();
                            this.send_now(w, cx);
                        });
                    }))
                    .child(div().flex_1())
                    .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
                    .child(crate::ui::btn("dlg-ok").label(t!("Save and send")).primary().on_click({
                        let view = view.clone();
                        move |_, w, cx| {
                            let close = view.update(cx, |this, cx| f(this, w, cx)).unwrap_or(true);
                            if close {
                                w.close_dialog(cx);
                            }
                        }
                    }))
                    .into_any_element()
            } else {
                footer(&view, t!("Save"), {
                    let f = accept.clone();
                    move |this, w, cx| f(this, w, cx)
                })
                .into_any_element()
            };
            d.title(title)
                .w(px(620.))
                .child(
                    v_flex()
                        .gap_3()
                        .when(!note.is_empty(), |d| d.child(div().text_body().text_color(muted).child(note.clone())))
                        .child(div().id("fill-vars").max_h(px(360.)).overflow_y_scroll().child(list))
                        .when(has_vars, |d| {
                            d.when_some(places.clone(), |d, places| {
                                let mut chips = h_flex().gap_1().flex_wrap().child(div().text_meta().text_color(muted).mr_1().child(t!("Save in")));
                                for (ix, (p, label, on)) in places.into_iter().enumerate() {
                                    let v = view.clone();
                                    let b = crate::ui::btn(("fill-place", ix)).label(label).xsmall();
                                    let b = if on { b.primary() } else { b.outline() };
                                    chips = chips.child(b.on_click(move |_, _, cx| {
                                        let _ = v.update(cx, |this, cx| {
                                            this.fill_place = Some(p);
                                            cx.notify();
                                        });
                                    }));
                                }
                                d.child(chips)
                            })
                        }),
                )
                .footer(footer_el)
        });
    }

    /// The line under the URL bar that lists the variables without a value.
    pub fn render_missing_vars(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing = self.missing_before_send(cx);
        if missing.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let names: Vec<String> = missing.iter().map(|m| m.written()).collect();
        let n = missing.len();
        let text = if n == 1 {
            t!("{name} has no value", name = names[0])
        } else {
            t!("{n} variables have no value", n = n)
        };
        Some(
            h_flex()
                .gap_2()
                .text_meta()
                .text_color(theme.warning)
                .child(gpui_kit::component::Icon::new(IconName::TriangleAlert).xsmall())
                .child(div().min_w_0().truncate().child(text))
                .child(
                    crate::ui::btn("fill-vars")
                        .label(if n == 1 { t!("Add value") } else { t!("Add values") })
                        .xsmall()
                        .outline()
                        .on_click(cx.listener(|this, _, w, cx| {
                            let missing = this.missing_before_send(cx);
                            this.open_fill_vars_dialog(missing, false, w, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

/// The variable of the URL under the mouse, shown in a small card where its
/// value can be changed.
#[derive(Clone, PartialEq)]
pub struct UrlPop {
    pub kind: UrlTokenKind,
    pub name: String,
    pub range: std::ops::Range<usize>,
    /// The field the variable is written in.
    pub field: VarField,
}

/// A field whose `{{variables}}` are colored and open the card on hover:
/// the URL, a table cell, an authorization field or a body editor.
#[derive(Clone, PartialEq)]
pub enum VarField {
    Input(Entity<InputState>),
    Editor(Entity<EditorState>),
}

/// Fields longer than this are not colored, to keep drawing cheap.
const MARK_LIMIT: usize = 200_000;

impl VarField {
    fn text(&self, cx: &App) -> String {
        match self {
            VarField::Input(e) => e.read(cx).value().to_string(),
            VarField::Editor(e) => {
                let s = e.read(cx);
                if s.text().len() > MARK_LIMIT { String::new() } else { s.value().to_string() }
            }
        }
    }

    fn bounds(&self, range: &std::ops::Range<usize>, cx: &App) -> Option<Bounds<Pixels>> {
        match self {
            VarField::Input(e) => e.read(cx).range_to_bounds(range),
            VarField::Editor(e) => e.read(cx).range_to_bounds(range),
        }
    }

    fn masked(&self, cx: &App) -> bool {
        match self {
            VarField::Input(e) => e.read(cx).presentation().is_masked(),
            VarField::Editor(_) => false,
        }
    }
}

/// Where a `{{variable}}` takes its value from.
enum VarSource {
    Defined { value: String, secret: bool, origin: String },
    Dynamic(String),
    Missing,
}

impl Reqster {
    fn var_source(&self, name: &str) -> VarSource {
        if let Some(secret) = name.strip_prefix(reqster_core::vault::PREFIX) {
            let v = reqster_core::vault::global().read().unwrap_or_else(|e| e.into_inner());
            return match v.get(secret) {
                Some(value) => VarSource::Defined { value: value.to_string(), secret: true, origin: t!("Vault").to_string() },
                None => VarSource::Missing,
            };
        }
        let places = self.var_places();
        if let Some(place) = vars::used_place(&self.ws, &places, name) {
            if let Some(k) = place.entry(&self.ws, name) {
                return VarSource::Defined { value: k.value.clone(), secret: k.secret, origin: place.label(&self.ws) };
            }
        }
        if let Some((_, desc)) = reqster_core::vars::DYNAMIC_VARS.iter().find(|(n, _)| *n == name) {
            return VarSource::Dynamic(reqster_core::i18n::tr(desc).to_string());
        }
        VarSource::Missing
    }

    /// Follows the mouse over the URL bar and opens the card of the variable
    /// under it.
    pub fn url_hover(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.var_hover(VarField::Input(self.url.clone()), pos, window, cx);
    }

    /// The variables written in a field: the URL also has its `:path`
    /// variables, other fields only `{{variables}}`.
    fn field_tokens(&self, field: &VarField, text: &str) -> Vec<reqster_core::urlparts::UrlToken> {
        let is_url = *field == VarField::Input(self.url.clone());
        url_tokens(text).into_iter().filter(|t| is_url || t.kind == UrlTokenKind::Variable).collect()
    }

    /// Follows the mouse over a field and opens the card of the variable
    /// under it.
    pub fn var_hover(&mut self, field: VarField, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if field.masked(cx) {
            return;
        }
        let text = field.text(cx);
        let hit = self
            .field_tokens(&field, &text)
            .into_iter()
            .find(|tok| field.bounds(&tok.range, cx).is_some_and(|b| b.contains(&pos)));
        match hit {
            Some(tok) => {
                let pop = UrlPop { kind: tok.kind, name: tok.name, range: tok.range, field };
                if self.url_pop.as_ref() != Some(&pop) {
                    self.commit_url_pop(window, cx);
                    self.open_url_pop(pop, window, cx);
                }
            }
            None => {
                let Some(pop) = self.url_pop.clone() else { return };
                if pop.field != field || self.url_pop_input.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                // Moving down toward the card keeps it open.
                let keep = pop.field.bounds(&pop.range, cx).is_some_and(|b| {
                    pos.y >= b.origin.y && pos.x >= b.origin.x - px(12.) && pos.x <= b.origin.x + b.size.width + px(12.)
                });
                if !keep {
                    self.commit_url_pop(window, cx);
                    self.url_pop = None;
                    cx.notify();
                }
            }
        }
    }

    pub fn url_left(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.var_left(VarField::Input(self.url.clone()), window, cx);
    }

    /// The mouse left a field: the card closes a moment later unless the
    /// mouse is on the card or back on the variable, or its field is being
    /// edited.
    pub fn var_left(&mut self, field: VarField, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = self.url_pop.clone() else { return };
        if pop.field != field || self.url_pop_input.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let _ = this.update_in(cx, |this, w, cx| {
                if this.url_pop.as_ref() != Some(&pop) || this.url_pop_card_hover {
                    return;
                }
                if this.url_pop_input.read(cx).focus_handle(cx).is_focused(w) {
                    return;
                }
                let pos = w.mouse_position();
                if pop.field.bounds(&pop.range, cx).is_some_and(|b| b.contains(&pos)) {
                    return;
                }
                this.close_url_pop(w, cx);
            });
        })
        .detach();
    }

    /// A table cell's mouse events for the variable card. Returns true
    /// when the event was one of them.
    pub(crate) fn kv_var_event(&mut self, ev: &crate::kv::KvEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match ev {
            crate::kv::KvEvent::VarHover(input, pos) => self.var_hover(VarField::Input(input.clone()), *pos, window, cx),
            crate::kv::KvEvent::VarLeave(input) => self.var_left(VarField::Input(input.clone()), window, cx),
            crate::kv::KvEvent::Changed => return false,
        }
        true
    }

    /// A box around a body editor that opens the card of the variable
    /// under the mouse.
    pub(crate) fn var_hover_area(&self, id: &'static str, editor: &Entity<EditorState>, cx: &mut Context<Self>) -> Stateful<Div> {
        let (hv, lv) = (editor.clone(), editor.clone());
        div()
            .id(id)
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, w, cx| {
                this.var_hover(VarField::Editor(hv.clone()), e.position, w, cx)
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, w, cx| {
                if !*hovered {
                    this.var_left(VarField::Editor(lv.clone()), w, cx);
                }
            }))
    }

    /// Colors of `{{variables}}` in a field other than the URL.
    fn var_decorations(&self, field: &VarField, scope: &reqster_core::vars::VarScope, cx: &App) -> Vec<TextDecoration> {
        let text = field.text(cx);
        self.field_tokens(field, &text)
            .into_iter()
            .map(|tok| {
                let color = if scope.has_value(&tok.name) { palette::amber() } else { palette::red() };
                TextDecoration::new(
                    tok.range,
                    HighlightStyle { color: Some(color), background_color: Some(color.opacity(0.14)), ..Default::default() },
                )
            })
            .collect()
    }

    /// Fields of the request, besides the URL, that color their variables.
    pub(crate) fn var_fields(&self, cx: &App) -> Vec<VarField> {
        let mut out = Vec::new();
        for kv in [&self.params, &self.path_vars, &self.headers, &self.form] {
            out.extend(kv.read(cx).value_inputs().into_iter().map(VarField::Input));
        }
        out.extend(self.auth_inputs.iter().map(|(_, e)| VarField::Input(e.clone())));
        for e in [&self.raw, &self.gql_query, &self.gql_vars] {
            out.push(VarField::Editor(e.clone()));
        }
        out
    }

    /// Colors the variables of every field of the request. Cheap to call on
    /// every render: a field only redraws when its colors change.
    pub fn refresh_var_marks(&mut self, cx: &mut Context<Self>) {
        let scope = self.scope(self.tab().coll);
        for field in self.var_fields(cx) {
            let marks = self.var_decorations(&field, &scope, cx);
            match &field {
                VarField::Input(e) => {
                    if e.read(cx).decorations() != marks.as_slice() {
                        e.update(cx, |s, cx| s.set_decorations(marks, cx));
                    }
                }
                VarField::Editor(e) => {
                    let id = e.entity_id();
                    match self.editor_marks.iter_mut().find(|(i, _, _)| *i == id) {
                        Some((_, coll, last)) => {
                            if *last != marks {
                                coll.set(marks.clone(), cx);
                                *last = marks;
                            }
                        }
                        None => {
                            let coll = e.update(cx, |s, cx| s.create_decorations_collection(marks.clone(), cx));
                            self.editor_marks.push((id, coll, marks));
                        }
                    }
                }
            }
        }
    }

    /// Name of the variable the card reads and saves: the hovered one, or
    /// one inside its value that was picked in the card.
    fn url_pop_name(&self) -> Option<String> {
        let pop = self.url_pop.as_ref()?;
        Some(self.url_pop_edit.clone().unwrap_or_else(|| pop.name.clone()))
    }

    fn open_url_pop(&mut self, pop: UrlPop, window: &mut Window, cx: &mut Context<Self>) {
        self.url_pop_edit = None;
        self.url_pop_card_hover = false;
        self.url_pop = Some(pop);
        self.load_url_pop(window, cx);
    }

    /// Shows in the card a variable used inside the hovered one, or the
    /// hovered one again with `None`.
    fn follow_url_pop(&mut self, inner: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_url_pop(window, cx);
        self.url_pop_edit = inner;
        self.load_url_pop(window, cx);
    }

    fn load_url_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = self.url_pop.clone() else { return };
        let name = self.url_pop_name().unwrap_or_default();
        let places = self.var_places();
        let from = vars::used_place(&self.ws, &places, &name).filter(|p| p.entry(&self.ws, &name).is_some());
        self.url_pop_place = Some(from.unwrap_or_else(|| self.default_place()));
        let (value, secret) = match pop.kind {
            UrlTokenKind::Variable => match self.var_source(&name) {
                VarSource::Defined { value, secret, .. } => (value, secret),
                _ => (String::new(), false),
            },
            UrlTokenKind::PathVariable => (
                self.tab().req.path_vars.iter().find(|v| v.key == pop.name).map(|v| v.value.clone()).unwrap_or_default(),
                false,
            ),
        };
        self.url_pop_secret = secret;
        self.url_pop_menu = false;
        self.url_pop_orig = Some((from, value.clone(), secret));
        self.url_pop_input.update(cx, |s, cx| {
            s.set_masked(secret, window, cx);
            s.set_value(value, window, cx);
        });
        cx.notify();
    }

    /// Moves the card's variable to `place`. When that place already has
    /// it, its value and secret mark show up instead of the typed ones.
    fn pick_url_pop_place(&mut self, place: VarPlace, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.url_pop_name() else { return };
        self.url_pop_place = Some(place);
        self.url_pop_menu = false;
        if let Some(k) = place.entry(&self.ws, &name) {
            let (value, secret) = (k.value.clone(), k.secret);
            self.url_pop_secret = secret;
            self.url_pop_input.update(cx, |s, cx| {
                s.set_masked(secret, window, cx);
                s.set_value(value, window, cx);
            });
        }
        self.url_pop_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn toggle_url_pop_menu(&mut self, cx: &mut Context<Self>) {
        self.url_pop_menu = !self.url_pop_menu;
        cx.notify();
    }

    fn toggle_url_pop_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.url_pop_secret = !self.url_pop_secret;
        let secret = self.url_pop_secret;
        self.url_pop_input.update(cx, |s, cx| s.set_masked(secret, window, cx));
        cx.notify();
    }

    /// Saves what changed in the card: the value, the secret mark and the
    /// place (a new place takes the variable out of the old one).
    fn commit_url_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pop) = self.url_pop.clone() else { return };
        let Some((from, old_value, old_secret)) = self.url_pop_orig.take() else { return };
        let value = self.url_pop_input.read(cx).value().to_string();
        match pop.kind {
            UrlTokenKind::Variable => {
                let name = self.url_pop_name().unwrap_or_else(|| pop.name.clone());
                if matches!(self.var_source(&name), VarSource::Dynamic(_)) {
                    return;
                }
                if name.starts_with(reqster_core::vault::PREFIX) {
                    if value != old_value {
                        let place = self.default_place();
                        if let Some(e) = self.save_var_value(&name, &value, place) {
                            window.toast(e, cx);
                        }
                    }
                    return;
                }
                let target = self.url_pop_place.unwrap_or_else(|| self.default_place());
                let secret = self.url_pop_secret;
                let same = from == Some(target) && value == old_value && secret == old_secret;
                let nothing = from.is_none() && value.is_empty() && !secret;
                if same || nothing {
                    return;
                }
                if let Some(f) = from.filter(|f| *f != target) {
                    f.remove(&mut self.ws, &name);
                }
                if !target.put(&mut self.ws, &name, &value, secret) {
                    let e = t!("Could not save it: {place} no longer exists.", place = target.label(&self.ws));
                    window.toast(e, cx);
                    return;
                }
                self.persist();
                self.refresh_url_marks(cx);
            }
            UrlTokenKind::PathVariable => {
                if value == old_value {
                    return;
                }
                let tab = self.tab_mut();
                if let Some(v) = tab.req.path_vars.iter_mut().find(|v| v.key == pop.name) {
                    v.value = value;
                    v.enabled = true;
                    tab.dirty = true;
                }
                let pv = self.tab().req.path_vars.clone();
                self.path_vars.update(cx, |e, cx| e.set_rows(&pv, window, cx));
                self.refresh_url_marks(cx);
            }
        }
        cx.notify();
    }

    /// Closes the card and saves what changed in it.
    pub fn close_url_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_url_pop(window, cx);
        self.drop_url_pop(window, cx);
    }

    /// Closes the card without saving (Escape).
    fn drop_url_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.url_pop_orig = None;
        if self.url_pop.take().is_some() {
            if self.url_pop_input.read(cx).focus_handle(cx).is_focused(window) {
                self.url.update(cx, |s, cx| s.focus(window, cx));
            }
            cx.notify();
        }
    }

    /// Enter in the card's field: saves and closes.
    pub fn save_url_pop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_url_pop(window, cx);
    }

    /// When the variable's value is made of other variables: the value it
    /// ends up with, and each variable inside it, to open and fill here.
    fn url_pop_chain(&self, name: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let VarSource::Defined { value, secret, .. } = self.var_source(name) else { return None };
        let mut inner: Vec<String> = Vec::new();
        for tok in url_tokens(&value) {
            if tok.kind == UrlTokenKind::Variable && !inner.contains(&tok.name) {
                inner.push(tok.name);
            }
        }
        if inner.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (muted, fg, hover, mono) = (theme.muted_foreground, theme.foreground, theme.list_hover, theme.mono_font_family.clone());
        let resolved = self.scope(self.tab().coll).resolve(&value);
        let final_text = if secret { "\u{2022}".repeat(8) } else { resolved.clone() };
        let complete = !resolved.contains("{{");
        let mut col = v_flex()
            .gap(px(1.))
            .child(
                h_flex()
                    .gap_2()
                    .pb_1()
                    .child(div().flex_none().text_meta().text_color(muted).child(t!("Ends up as")))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_meta()
                            .font_family(mono.clone())
                            .text_color(if complete { fg } else { palette::red() })
                            .child(final_text),
                    ),
            );
        for (ix, n) in inner.into_iter().enumerate() {
            let (shown, color, has) = match self.var_source(&n) {
                VarSource::Defined { value, secret, .. } if !value.is_empty() => {
                    (if secret { "\u{2022}".repeat(8) } else { value }, palette::amber(), true)
                }
                VarSource::Defined { .. } => (t!("empty").to_string(), palette::red(), false),
                VarSource::Dynamic(_) => (t!("Dynamic variable").to_string(), palette::amber(), true),
                VarSource::Missing => (t!("Not defined").to_string(), palette::red(), false),
            };
            let target = n.clone();
            col = col.child(
                h_flex()
                    .id(("pop-inner", ix))
                    .h(px(24.))
                    .px_2()
                    .gap_2()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .child(div().flex_none().max_w(px(170.)).truncate().text_meta().font_family(mono.clone()).text_color(color).child(format!("{{{{{n}}}}}")))
                    .child(div().flex_1())
                    .child(div().min_w_0().max_w(px(150.)).truncate().text_meta().text_color(if has { fg } else { muted }).child(shown))
                    .child(gpui_kit::component::Icon::new(gpui_kit::assets::IconName::ChevronRight).xsmall().text_color(muted))
                    .on_click(cx.listener(move |this, _, w, cx| this.follow_url_pop(Some(target.clone()), w, cx))),
            );
        }
        Some(col.into_any_element())
    }

    /// The card under the hovered variable, if any.
    pub fn render_url_pop(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pop = self.url_pop.as_ref()?;
        let text = pop.field.text(cx);
        if !self.field_tokens(&pop.field, &text).iter().any(|t| t.range == pop.range && t.name == pop.name) {
            return None;
        }
        let bounds = pop.field.bounds(&pop.range, cx)?;
        let chain_name = self.url_pop_name().unwrap_or_else(|| pop.name.clone());
        let chain_el = if pop.kind == UrlTokenKind::Variable { self.url_pop_chain(&chain_name, cx) } else { None };
        let theme = cx.theme();
        let (muted, mono, border) = (theme.muted_foreground, theme.mono_font_family.clone(), theme.border);
        let name = self.url_pop_name().unwrap_or_else(|| pop.name.clone());
        let following = name != pop.name;
        let (title, origin, note, editable, color) = match pop.kind {
            UrlTokenKind::Variable => match self.var_source(&name) {
                VarSource::Defined { value, origin, .. } => {
                    let c = if value.is_empty() { palette::red() } else { palette::amber() };
                    (format!("{{{{{}}}}}", name), origin, String::new(), true, c)
                }
                VarSource::Dynamic(desc) => (
                    format!("{{{{{}}}}}", name),
                    t!("Dynamic variable").to_string(),
                    t!("{what}. It changes on each send.", what = desc),
                    false,
                    palette::amber(),
                ),
                VarSource::Missing if name.starts_with(reqster_core::vault::PREFIX) => (
                    format!("{{{{{}}}}}", name),
                    t!("Not in the vault").to_string(),
                    t!("Enter saves it in the vault.").to_string(),
                    true,
                    palette::red(),
                ),
                VarSource::Missing => (format!("{{{{{}}}}}", name), t!("Not defined").to_string(), String::new(), true, palette::red()),
            },
            UrlTokenKind::PathVariable => {
                let has = self.path_var_has_value(&pop.name);
                (
                    format!(":{}", pop.name),
                    t!("Path variable").to_string(),
                    t!("Saved in this request.").to_string(),
                    true,
                    if has { palette::teal() } else { palette::red() },
                )
            }
        };
        // Plain variables: the place chip, its list and the secret lock,
        // like in the Variables dialog.
        let is_plain = pop.kind == UrlTokenKind::Variable
            && !name.starts_with(reqster_core::vault::PREFIX)
            && !matches!(self.var_source(&name), VarSource::Dynamic(_));
        let target = self.url_pop_place.unwrap_or_else(|| self.default_place());
        let chip_el = is_plain.then(|| {
            let (icon, c, full) = crate::vars_ui::place_look(target, &self.ws);
            let variant = gpui_kit::component::button::ButtonCustomVariant::new(cx)
                .color(c.opacity(if self.url_pop_orig.as_ref().is_some_and(|o| o.0.is_none()) { 0.06 } else { 0.14 }))
                .foreground(c)
                .hover_foreground(c)
                .hover(c.opacity(0.22))
                .active(c.opacity(0.3))
                .shadow(false);
            crate::ui::btn("url-pop-place")
                .icon(gpui_kit::component::Icon::new(icon))
                .label(crate::reqvars_ui::chip_label(target, &self.ws))
                .custom(variant)
                .xsmall()
                .dropdown_caret(true)
                .max_w(px(200.))
                .tooltip(full)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_url_pop_menu(cx)))
        });
        let menu_el = (is_plain && self.url_pop_menu).then(|| {
            let (hover, fg) = (theme.list_hover, theme.foreground);
            let mut col = v_flex().p_1().gap(px(1.)).rounded(px(6.)).border_1().border_color(border).bg(theme.background);
            for (ix, p) in self.var_places().into_iter().enumerate() {
                let (icon, c, label) = crate::vars_ui::place_look(p, &self.ws);
                let entry = p.entry(&self.ws, &name);
                let shown = match entry {
                    Some(k) if k.secret && !k.value.is_empty() => "\u{2022}".repeat(8),
                    Some(k) if k.value.is_empty() => t!("empty").to_string(),
                    Some(k) => k.value.clone(),
                    None => String::new(),
                };
                col = col.child(
                    h_flex()
                        .id(("pop-place", ix))
                        .h(px(26.))
                        .px_2()
                        .gap_2()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .child(
                            div().w(px(14.)).flex_none().when(p == target, |d| {
                                d.child(gpui_kit::component::Icon::new(IconName::Check).xsmall().text_color(fg))
                            }),
                        )
                        .child(gpui_kit::component::Icon::new(icon).small().text_color(c))
                        .child(div().flex_none().max_w(px(180.)).truncate().text_meta().text_color(fg).child(label))
                        .child(div().flex_1())
                        .child(div().min_w_0().max_w(px(110.)).truncate().text_meta().font_family(mono.clone()).text_color(muted).child(shown))
                        .on_click(cx.listener(move |this, _, w, cx| this.pick_url_pop_place(p, w, cx))),
                );
            }
            col
        });
        let lock_el = is_plain.then(|| {
            let secret = self.url_pop_secret;
            let looks = !secret && reqster_core::credentials::is_sensitive_name(&name);
            crate::ui::btn("url-pop-secret")
                .icon(if secret { gpui_kit::assets::IconName::Lock } else { gpui_kit::assets::IconName::LockOpen })
                .ghost()
                .xsmall()
                .text_color(if secret { palette::amber() } else if looks { theme.warning } else { muted })
                .tooltip(if secret {
                    t!("Secret: kept encrypted on this computer, never goes to the repo. Click to make it public.")
                } else if looks {
                    t!("Public, but the name looks like a credential. Click to make it secret.")
                } else {
                    t!("Public: goes to the repo with the rest. Click to make it secret.")
                })
                .on_click(cx.listener(|this, _, w, cx| this.toggle_url_pop_secret(w, cx)))
        });
        let moving = self
            .url_pop_orig
            .as_ref()
            .and_then(|o| o.0)
            .filter(|f| is_plain && *f != target)
            .map(|f| t!("Saving takes it out of {place}", place = crate::vars_ui::place_look(f, &self.ws).2));
        // A place read before the chosen one that also has it keeps winning.
        let winner_el = is_plain
            .then(|| {
                let moving_from = self.url_pop_orig.as_ref().and_then(|o| o.0).filter(|f| *f != target);
                let all = self.var_places();
                let rank = all.iter().position(|q| *q == target).unwrap_or(usize::MAX);
                all.into_iter()
                    .take(rank)
                    .find(|p| Some(*p) != moving_from && p.entry(&self.ws, &name).is_some())
            })
            .flatten()
            .map(|p| {
                let (icon, c, label) = crate::vars_ui::place_look(p, &self.ws);
                h_flex()
                    .gap_1()
                    .text_meta()
                    .child(gpui_kit::component::Icon::new(icon).xsmall().text_color(c))
                    .child(div().flex_none().text_color(c).child(label))
                    .child(div().text_color(theme.warning).child(t!("wins over the chosen place")))
            });
        let back_el = following.then(|| {
            let back = format!("{{{{{}}}}}", pop.name);
            h_flex()
                .id("url-pop-back")
                .gap_1()
                .text_meta()
                .text_color(muted)
                .cursor_pointer()
                .hover(|d| d.text_color(cx.theme().foreground))
                .child(gpui_kit::component::Icon::new(gpui_kit::assets::IconName::ArrowLeft).xsmall())
                .child(t!("Back to {name}", name = back))
                .on_click(cx.listener(|this, _, w, cx| this.follow_url_pop(None, w, cx)))
        });
        let card = v_flex()
            .id("url-pop")
            .occlude()
            .w(px(380.))
            .p_3()
            .gap_2()
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(theme.popover)
            .shadow_lg()
            .on_hover(cx.listener(|this, hovered: &bool, w, cx| {
                this.url_pop_card_hover = *hovered;
                if !*hovered && !this.url_pop_input.read(cx).focus_handle(cx).is_focused(w) {
                    this.close_url_pop(w, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, w, cx| this.close_url_pop(w, cx)))
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Escape, w, cx| this.drop_url_pop(w, cx)))
            .when_some(back_el, |d, el| d.child(el))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_body().font_family(mono.clone()).text_color(color).truncate().child(title))
                    .child(div().flex_1())
                    .when_some(chip_el, |d, el| d.child(el))
                    .when(!is_plain, |d| d.child(div().flex_none().text_meta().text_color(muted).child(origin))),
            )
            .when_some(menu_el, |d, el| d.child(el))
            .when(editable, |d| {
                let input = Input::new(&self.url_pop_input).small();
                d.child(match lock_el {
                    Some(lock) => input.suffix(lock),
                    None => input,
                })
            })
            .when_some(moving, |d, m| d.child(div().text_meta().text_color(muted).child(m)))
            .when_some(winner_el, |d, el| d.child(el))
            .when_some(chain_el, |d, el| d.child(el))
            .when(!note.is_empty(), |d| d.child(div().text_meta().text_color(muted).child(note)));
        let _ = window;
        let at = point(bounds.origin.x - px(6.), bounds.origin.y + bounds.size.height + px(8.));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(card)).with_priority(2).into_any_element())
    }
}
