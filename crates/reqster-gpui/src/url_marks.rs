//! Colors the variables of the URL bar and lets you fill in the ones that
//! have no value from one dialog.
//!
//! `{{name}}` and `:name` are tinted with one color when they have a value
//! and with red when they don't. The strip under the URL lists the missing
//! ones, and its button opens a dialog with one field per variable.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState, TextDecoration};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use reqster_core::model::KeyValue;
use reqster_core::t;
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
            }
        }
        for name in self.tab().req.variable_names() {
            if !scope.has_value(&name) {
                push(MissingVar { kind: UrlTokenKind::Variable, name });
            }
        }
        out
    }

    /// Where a `{{variable}}` filled in from the dialog is saved: the scope
    /// where it already exists empty, otherwise the active environment, the
    /// request's collection or the globals, in that order.
    fn fill_target_label(&self) -> String {
        if let Some(env) = self.ws.active_env() {
            return t!("the environment '{name}'", name = env.name);
        }
        if let Some(c) = self.tab().coll.and_then(|id| self.ws.collection(id)) {
            return t!("the collection '{name}'", name = c.name);
        }
        t!("the globals").to_string()
    }

    fn save_var_value(&mut self, name: &str, value: &str) {
        let coll = self.tab().coll;
        let set_existing = |kvs: &mut Vec<KeyValue>| -> bool {
            match kvs.iter_mut().rev().find(|k| k.enabled && k.key == name) {
                Some(k) => {
                    k.value = value.to_string();
                    true
                }
                None => false,
            }
        };
        let env_id = self.ws.active_environment;
        if let Some(env) = env_id.and_then(|id| self.ws.environments.iter_mut().find(|e| e.id == id)) {
            if set_existing(&mut env.variables) {
                return;
            }
        }
        if let Some(c) = coll.and_then(|id| self.ws.collection_mut(id)) {
            if set_existing(&mut c.variables) {
                return;
            }
        }
        if set_existing(&mut self.ws.globals) {
            return;
        }
        let new = KeyValue::new(name, value);
        if let Some(env) = env_id.and_then(|id| self.ws.environments.iter_mut().find(|e| e.id == id)) {
            env.variables.retain(|k| !k.key.is_empty());
            env.variables.push(new);
        } else if let Some(c) = coll.and_then(|id| self.ws.collection_mut(id)) {
            c.variables.retain(|k| !k.key.is_empty());
            c.variables.push(new);
        } else {
            self.ws.globals.retain(|k| !k.key.is_empty());
            self.ws.globals.push(new);
        }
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
        for (m, value) in filled {
            match m.kind {
                UrlTokenKind::Variable => {
                    self.save_var_value(&m.name, &value);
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
    pub fn open_fill_vars_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let missing = self.missing_vars(cx);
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
                (m.clone(), cx.new(|cx| InputState::new(window, cx).placeholder(ph)))
            })
            .collect();
        if let Some((_, first)) = self.fill_inputs.first() {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        let has_vars = missing.iter().any(|m| m.kind == UrlTokenKind::Variable);
        let has_paths = missing.iter().any(|m| m.kind == UrlTokenKind::PathVariable);
        let mut notes: Vec<String> = Vec::new();
        if has_vars {
            notes.push(t!("Variables are saved in {target}.", target = self.fill_target_label()));
        }
        if has_paths {
            notes.push(t!("Path variables are saved in this request.").to_string());
        }
        let note = notes.join(" ");
        let rows: Vec<(String, Entity<InputState>)> =
            self.fill_inputs.iter().map(|(m, i)| (m.written(), i.clone())).collect();
        let accept: EnterAction = Rc::new(|this: &mut Reqster, w: &mut Window, cx: &mut Context<Reqster>| {
            this.apply_filled_vars(w, cx);
            true
        });
        self.dlg_enter = Some(accept.clone());
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let mut list = v_flex().gap_2();
            for (label, input) in &rows {
                list = list.child(
                    h_flex()
                        .gap_3()
                        .child(
                            div()
                                .w(px(160.))
                                .flex_none()
                                .truncate()
                                .text_sm()
                                .font_family(mono.clone())
                                .text_color(palette::red())
                                .child(label.clone()),
                        )
                        .child(div().flex_1().min_w_0().child(Input::new(input).small())),
                );
            }
            d.title(t!("Fill in missing values"))
                .w(px(520.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(div().text_sm().text_color(muted).child(note.clone()))
                        .child(div().id("fill-vars").max_h(px(360.)).overflow_y_scroll().child(list)),
                )
                .footer(footer(&view, t!("Save"), {
                    let f = accept.clone();
                    move |this, w, cx| f(this, w, cx)
                }))
        });
    }

    /// The line under the URL bar that lists the variables without a value.
    pub fn render_missing_vars(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let missing = self.missing_vars(cx);
        if missing.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let names: Vec<String> = missing.iter().map(|m| m.written()).collect();
        let n = missing.len();
        let text = if n == 1 {
            t!("{name} has no value", name = names[0])
        } else {
            t!("{n} variables have no value: {list}", n = n, list = names.join(", "))
        };
        Some(
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(theme.warning)
                .child(gpui_kit::component::Icon::new(IconName::TriangleAlert).xsmall())
                .child(div().min_w_0().truncate().child(text))
                .child(
                    crate::ui::btn("fill-vars")
                        .label(if n == 1 { t!("Add value") } else { t!("Add values") })
                        .xsmall()
                        .outline()
                        .on_click(cx.listener(|this, _, w, cx| this.open_fill_vars_dialog(w, cx))),
                )
                .into_any_element(),
        )
    }
}
