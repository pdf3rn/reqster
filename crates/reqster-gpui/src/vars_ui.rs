//! Tools above a list of variables being edited: copy the ones of another
//! environment, and add, empty, the ones the requests use that have no
//! value yet.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, button::ButtonVariants as _, h_flex, menu::{DropdownMenu as _, PopupMenuItem}};
use gpui_kit::*;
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
        let mut sources: Vec<(CopyFrom, String)> = self
            .ws
            .environments
            .iter()
            .filter(|e| Some(e.id) != own && !e.variables.is_empty())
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
            .tooltip(t!("Adds the variables of another environment that this list does not have."))
            .dropdown_menu(move |mut menu, _, _| {
                for (src, name) in &sources {
                    let src = *src;
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(act(&menu_view, move |this, w, cx| this.copy_vars_from(src, w, cx))));
                }
                menu
            });
        let add = crate::ui::btn("vars-used")
            .icon(Lucide::ListPlus)
            .label(t!("Add missing ones"))
            .small()
            .ghost()
            .tooltip(t!("Adds, empty, the variables the requests use that have no value."))
            .on_click(act(view, move |this, w, cx| this.add_used_vars(target, w, cx)));
        h_flex().gap_2().child(copy).child(add).into_any_element()
    }

    fn copy_vars_from(&mut self, src: CopyFrom, window: &mut Window, cx: &mut Context<Self>) {
        let from: Vec<KeyValue> = match src {
            CopyFrom::Env(id) => self.ws.environments.iter().find(|e| e.id == id).map(|e| e.variables.clone()).unwrap_or_default(),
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
        window.push_notification(msg, cx);
    }

    fn add_used_vars(&mut self, target: VarsFor, window: &mut Window, cx: &mut Context<Self>) {
        let only = match target {
            VarsFor::Collection(cid) => Some(cid),
            VarsFor::Env(_) => None,
        };
        let mut rows = self.dlg_kv.read(cx).rows(cx);
        let names: Vec<String> = vars::used_without_value(&self.ws, only)
            .into_iter()
            .filter(|n| !rows.iter().any(|r| &r.key == n))
            .collect();
        if names.is_empty() {
            window.push_notification(t!("Every variable the requests use already has a value or is in this list."), cx);
            return;
        }
        let n = names.len();
        rows.extend(names.into_iter().map(|name| KeyValue::new(name, "")));
        self.dlg_kv.update(cx, |e, cx| e.reset(&rows, window, cx));
        let msg = if n == 1 { t!("1 variable added. Fill in its value.").to_string() } else { t!("{n} variables added. Fill in their values.", n = n) };
        window.push_notification(msg, cx);
    }
}
