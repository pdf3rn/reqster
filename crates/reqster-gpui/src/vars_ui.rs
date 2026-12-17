//! Tools above a list of variables being edited: copy the ones of another
//! environment, and add, empty, the ones the requests use that have no
//! value yet. Also the parts of an environment: the variables every
//! collection shares, and the ones for each collection.

use crate::toast::Toast as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _, checkbox::Checkbox, h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
    scroll::ScrollableElement as _,
    v_flex,
};
use crate::palette::TextScale as _;
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::component::Icon;
use reqster_core::model::KeyValue;
use reqster_core::{t, vars};
use uuid::Uuid;

use crate::app::Reqster;
use crate::ui::act;

/// What the list being edited belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VarsFor {
    /// An environment (none while it is being created) or the globals.
    Env(Option<Uuid>),
    /// A collection or one of its folders.
    Collection(Uuid),
}

/// Where variables can be copied from.
#[derive(Clone, Copy)]
enum CopyFrom {
    Env(Uuid),
    Globals,
}

impl Reqster {
    /// The row of buttons over the list.
    pub fn vars_tools(&self, view: &WeakEntity<Reqster>, target: VarsFor) -> AnyElement {
        let own = match target {
            VarsFor::Env(id) => id,
            VarsFor::Collection(_) => None,
        };
        let section = self.dlg_env_section;
        let mut sources: Vec<(CopyFrom, String)> = self
            .ws
            .environments
            .iter()
            .filter(|e| Some(e.id) != own && env_part(e, section).is_some_and(|l| !l.is_empty()))
            .map(|e| (CopyFrom::Env(e.id), e.name.clone()))
            .collect();
        let editing_globals = matches!(self.dlg_env, crate::app::EnvTarget::Globals) && matches!(target, VarsFor::Env(None));
        if !editing_globals && !self.ws.globals.is_empty() {
            sources.push((CopyFrom::Globals, t!("Global variables").to_string()));
        }
        let menu_view = view.clone();
        let copy = crate::ui::btn("vars-copy")
            .icon(Lucide::Copy)
            .label(t!("Copy from…"))
            .small()
            .outline()
            .dropdown_caret(true)
            .disabled(sources.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                for (src, name) in &sources {
                    let src = *src;
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(act(&menu_view, move |this, w, cx| this.copy_vars_from(src, w, cx))));
                }
                menu
            });
        let only = match target {
            VarsFor::Collection(cid) => Some(cid),
            VarsFor::Env(_) => section,
        };
        let v = view.clone();
        let add = Popover::new("vars-used-pop")
            .anchor(Anchor::TopRight)
            .trigger(
                crate::ui::btn("vars-used")
                    .icon(Lucide::ListPlus)
                    .label(t!("Add missing ones"))
                    .small()
                    .ghost()
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| missing_list(&v, only, target, cx));
        h_flex().gap_2().child(copy).child(add).into_any_element()
    }

    fn copy_vars_from(&mut self, src: CopyFrom, window: &mut Window, cx: &mut Context<Self>) {
        let from: Vec<KeyValue> = match src {
            CopyFrom::Env(id) => self
                .ws
                .environments
                .iter()
                .find(|e| e.id == id)
                .and_then(|e| env_part(e, self.dlg_env_section).cloned())
                .unwrap_or_default(),
            CopyFrom::Globals => self.ws.globals.clone(),
        };
        let mut rows = self.dlg_kv.read(cx).rows(cx);
        let (mut added, mut kept) = (0, 0);
        for kv in from.into_iter().filter(|k| !k.key.trim().is_empty()) {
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
    }

    /// Adds, empty, the ticked variables that are not in the list yet.
    fn add_picked_vars(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    }
}

/// The shared variables of an environment, or its ones for a collection.
fn env_part(e: &reqster_core::model::Environment, section: Option<Uuid>) -> Option<&Vec<KeyValue>> {
    match section {
        None => Some(&e.variables),
        Some(c) => e.section(c),
    }
}

impl Reqster {
    /// Rows of a part of the environment being edited: what was typed there
    /// before switching away, or what is saved.
    pub fn env_part_rows(&self, section: Option<Uuid>) -> Vec<KeyValue> {
        if let Some((_, rows)) = self.dlg_env_drafts.iter().find(|(s, _)| *s == section) {
            return rows.clone();
        }
        let id = match self.dlg_env {
            crate::app::EnvTarget::Env(id) => id,
            _ => return Vec::new(),
        };
        self.ws.environments.iter().find(|e| e.id == id).and_then(|e| env_part(e, section).cloned()).unwrap_or_default()
    }

    fn keep_env_draft(&mut self, cx: &App) {
        let rows = self.dlg_kv.read(cx).rows(cx);
        let section = self.dlg_env_section;
        self.dlg_env_drafts.retain(|(s, _)| *s != section);
        self.dlg_env_drafts.push((section, rows));
    }

    /// Shows another part of the environment in the table.
    pub fn switch_env_section(&mut self, section: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        if section == self.dlg_env_section {
            return;
        }
        self.keep_env_draft(cx);
        self.dlg_env_section = section;
        let rows = self.env_part_rows(section);
        self.dlg_kv.update(cx, |e, cx| e.reset(&rows, window, cx));
        cx.notify();
    }

    /// Starts editing an environment on one of its parts.
    pub fn start_env_parts(&mut self, section: Option<Uuid>) {
        self.dlg_env_drafts.clear();
        self.dlg_env_section = section;
    }

    /// Writes every part that was edited to the environment `id`.
    pub fn save_env_parts(&mut self, id: Uuid, cx: &App) {
        self.keep_env_draft(cx);
        let drafts = std::mem::take(&mut self.dlg_env_drafts);
        let colls: Vec<Uuid> = self.ws.collections.iter().map(|c| c.id).collect();
        let Some(e) = self.ws.environments.iter_mut().find(|e| e.id == id) else { return };
        for (section, rows) in drafts {
            match section {
                None => e.variables = rows,
                Some(c) => *e.section_mut(c) = rows,
            }
        }
        e.tidy_sections(&colls);
    }

    /// The list of parts at the left of the environment dialog.
    pub fn env_parts_nav(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (active, hover, fg, muted) = (theme.list_active, theme.list_hover, theme.foreground, theme.muted_foreground);
        let count = |section: Option<Uuid>| -> usize {
            if section == self.dlg_env_section {
                return self.dlg_kv.read(cx).rows(cx).len();
            }
            self.env_part_rows(section).iter().filter(|k| !k.is_blank()).count()
        };
        let item = |ix: usize, section: Option<Uuid>, icon: Lucide, name: String| {
            let on = section == self.dlg_env_section;
            let n = count(section);
            let v = view.clone();
            h_flex()
                .id(("env-part", ix))
                .h(px(30.))
                .px_2()
                .gap_2()
                .rounded(px(6.))
                .text_body()
                .text_color(fg)
                .when(on, |d| d.bg(active).font_weight(FontWeight::MEDIUM))
                .when(!on, |d| d.cursor_pointer().hover(move |d| d.bg(hover)))
                .child(Icon::new(icon).small().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .when(n > 0, |d| d.child(div().text_meta().text_color(muted).child(n.to_string())))
                .on_click(move |_, w, cx| {
                    let _ = v.update(cx, |this, cx| this.switch_env_section(section, w, cx));
                })
        };
        let mut nav = v_flex()
            .w(px(200.))
            .flex_none()
            .gap(px(2.))
            .child(item(0, None, Lucide::Layers, t!("Shared").to_string()))
            .child(div().px_2().pt_3().pb_1().text_meta().text_color(muted).child(t!("Only for")));
        for (ix, c) in self.ws.collections.iter().enumerate() {
            nav = nav.child(item(ix + 1, Some(c.id), Lucide::Library, c.name.clone()));
        }
        div().id("env-parts").w(px(200.)).flex_none().max_h(px(470.)).overflow_y_scrollbar().child(nav).into_any_element()
    }
}

/// The variables the requests use with no value, each with a box and
/// the requests that use it, so only the wanted ones get added.
fn missing_list(view: &WeakEntity<Reqster>, only: Option<Uuid>, _target: VarsFor, cx: &mut Context<PopoverState>) -> AnyElement {
    let pop = cx.entity();
    let Some(this) = view.upgrade() else {
        return div().into_any_element();
    };
    let (items, picked) = {
        let r = this.read(cx);
        let rows = r.dlg_kv.read(cx).rows(cx);
        let items: Vec<vars::MissingVar> = vars::missing_vars(&r.ws, only).into_iter().filter(|m| !rows.iter().any(|k| k.key == m.name)).collect();
        let picked: Vec<String> = r.vars_pick.iter().filter(|n| items.iter().any(|m| &m.name == *n)).cloned().collect();
        (items, picked)
    };
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    if items.is_empty() {
        return div()
            .w(px(320.))
            .text_body()
            .text_color(muted)
            .child(t!("Every variable the requests use already has a value or is in this list."))
            .into_any_element();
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
                .child(
                    Checkbox::new(SharedString::from(format!("miss-{}", m.name)))
                        .label(m.name.clone())
                        .checked(on)
                        .on_click(move |now: &bool, _, cx| {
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
                        }),
                )
                .child(div().pl(px(24.)).text_meta().text_color(muted).truncate().child(where_)),
        );
    }
    let all: Vec<String> = items.iter().map(|m| m.name.clone()).collect();
    let n = picked.len();
    let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
    let (p1, p2, p3) = (pop.clone(), pop.clone(), pop.clone());
    v_flex()
        .w(px(380.))
        .gap_2()
        .child(div().text_meta().text_color(muted).child(t!("Used by the requests with no value. Tick the ones to add.")))
        .child(div().id("miss-scroll").max_h(px(260.)).overflow_y_scrollbar().child(list))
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
                        .small()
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
