//! Confirmation, variables in use and keyboard shortcut dialogs.

use crate::palette::TextScale as _;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{ButtonVariant, ButtonVariants as _},
    h_flex,
    kbd::Kbd,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::i18n::tr;
use reqster_core::{Item, KeyValue, t, tk};
use uuid::Uuid;

use crate::app::*;

type Cx<'a> = Context<'a, Reqster>;

/// Shortcuts shown in the help: (keys, what they do). Texts are translation keys.
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        tk!("Requests"),
        &[
            ("Ctrl+Enter", tk!("Send the request (or connect)")),
            ("Enter", tk!("Send from the URL bar")),
            ("Ctrl+S", tk!("Save the request")),
            ("Ctrl+L", tk!("Go to the URL bar")),
            ("Ctrl+Shift+F", tk!("Format the body (JSON, XML or HTML)")),
            ("Ctrl+Shift+C", tk!("Generate code for the request")),
            (tk!("Ctrl+Space"), tk!("Suggestions in a GraphQL query")),
            ("Ctrl+F", tk!("Search in the response")),
        ],
    ),
    (
        tk!("Tabs"),
        &[
            ("Ctrl+T", tk!("New tab")),
            ("Ctrl+W", tk!("Close the tab")),
            ("Ctrl+Shift+T", tk!("Reopen the last closed tab")),
            ("Ctrl+Tab", tk!("Next tab")),
            ("Ctrl+Shift+Tab", tk!("Previous tab")),
            (tk!("Middle click"), tk!("Close a tab")),
        ],
    ),
    (
        tk!("Collections"),
        &[
            ("Ctrl+K", tk!("Search and open any request")),
            ("Ctrl+Shift+K", tk!("Filter the sidebar")),
            ("Enter", tk!("Open the first result")),
            (tk!("Double click"), tk!("Rename")),
            (tk!("Right click"), tk!("Move, duplicate or copy cURL")),
        ],
    ),
    (
        tk!("General"),
        &[("Ctrl+,", tk!("Settings")), ("Ctrl+/", tk!("This help"))],
    ),
];

/// Opens an alert with Cancel and a red button that runs `f`.
pub(crate) fn confirm_danger(
    view: WeakEntity<Reqster>,
    window: &mut Window,
    cx: &mut App,
    title: String,
    description: String,
    ok: &'static str,
    f: impl Fn(&mut Reqster, &mut Window, &mut Context<Reqster>) + 'static,
) {
    let f = Rc::new(f);
    let title = SharedString::from(title);
    let description = SharedString::from(description);
    window.open_alert_dialog(cx, move |a, _, _| {
        let a = a.entrance(crate::ui::DIALOG_ENTRANCE);
        let view = view.clone();
        let f = f.clone();
        a.confirm()
            .width(px(440.))
            .title(title.clone())
            .description(description.clone())
            .ok_text(ok)
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t!("Cancel"))
            .on_ok(move |_, w, cx| {
                let _ = view.update(cx, |this, cx| f(this, w, cx));
                true
            })
    });
}

impl Reqster {
    // ---------- close tabs ----------

    /// Closes the tab; if it has unsaved changes, asks first.
    pub fn ask_close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Cx) {
        let Some(t) = self.tabs.get(ix) else { return };
        if !Reqster::tab_needs_save(t) {
            self.close_tab(ix, window, cx);
            return;
        }
        let uid = t.uid;
        let name = t.title();
        let saved = t.coll.is_some();
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let muted = cx.theme().muted_foreground;
            let (v1, v2) = (view.clone(), view.clone());
            d.title(t!("Save the changes to '{name}'?", name = name))
                .w(px(460.))
                .child(div().text_body().text_color(muted).child(if saved {
                    t!("If you close it without saving, you lose what you changed since you last saved it.")
                } else {
                    t!("You can get it back with Ctrl+Shift+T while the app is open.")
                }))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        // Reversed in code so focus starts on Save.
                        .flex_row_reverse()
                        .child(
                            crate::ui::btn("close-save")
                                .label(if saved { t!("Save and close") } else { t!("Save…") })
                                .primary()
                                .on_click(move |_, w, cx| {
                                    w.close_dialog(cx);
                                    let _ = v2.update(cx, |this, cx| {
                                        let Some(ix) = this.tabs.iter().position(|t| t.uid == uid) else { return };
                                        this.select_tab(ix, w, cx);
                                        if this.save_in_place(w, cx) {
                                            let ix = this.active;
                                            this.close_tab(ix, w, cx);
                                        } else {
                                            this.open_save_dialog(w, cx);
                                        }
                                    });
                                }),
                        )
                        .child(crate::ui::btn("close-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(div().flex_1())
                        .child(
                            crate::ui::btn("close-discard")
                                .label(t!("Close without saving"))
                                .danger()
                                .ghost()
                                .on_click(move |_, w, cx| {
                                    let _ = v1.update(cx, |this, cx| {
                                        if let Some(ix) = this.tabs.iter().position(|t| t.uid == uid) {
                                            this.close_tab(ix, w, cx);
                                        }
                                    });
                                    w.close_dialog(cx);
                                }),
                        ),
                )
        });
    }

    /// Closes several tabs; if any has changes, asks once.
    /// Closes several tabs at once (Close others, to the right, all). Tabs
    /// with unsaved changes stay open and a notice says how many, so the
    /// clean ones close without a question.
    pub fn ask_close_tabs(&mut self, close: impl Fn(usize) -> bool, window: &mut Window, cx: &mut Cx) {
        let mut uids = Vec::new();
        let mut kept = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            if !close(i) {
                continue;
            }
            if Reqster::tab_needs_save(t) {
                kept += 1;
            } else {
                uids.push(t.uid);
            }
        }
        if !uids.is_empty() {
            self.close_tabs(&uids, window, cx);
        }
        if kept > 0 {
            let msg = if kept == 1 {
                t!("1 tab with unsaved changes stayed open.").to_string()
            } else {
                t!("{n} tabs with unsaved changes stayed open.", n = kept)
            };
            window.push_notification(msg, cx);
        }
        cx.notify();
    }

    // ---------- delete with confirmation ----------

    pub fn ask_delete_collection(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let n = reqster_core::count_requests(&c.items);
        let desc = if n == 0 {
            t!("The collection is empty.").to_string()
        } else if n == 1 {
            t!("It is deleted with 1 request and all its folders.").to_string()
        } else {
            t!("It is deleted with {n} requests and all its folders.", n = n)
        };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Delete the collection '{name}'?", name = c.name),
            desc.into(),
            t!("Delete"),
            move |this, w, cx| this.delete_collection(cid, w, cx),
        );
    }

    pub fn ask_delete_folder(&mut self, cid: Uuid, fid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(Item::Folder(f)) = self.ws.collection(cid).and_then(|c| c.find(fid)) else { return };
        let n = reqster_core::count_requests(&f.items);
        let desc = if n == 0 {
            t!("The folder is empty.").to_string()
        } else if n == 1 {
            t!("It is deleted with 1 request inside.").to_string()
        } else {
            t!("It is deleted with {n} requests inside.", n = n)
        };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Delete the folder '{name}'?", name = f.name),
            desc.into(),
            t!("Delete"),
            move |this, w, cx| this.delete_item(cid, fid, w, cx),
        );
    }

    pub fn ask_delete_item(&mut self, cid: Uuid, rid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(it) = self.ws.collection(cid).and_then(|c| c.find(rid)) else { return };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Delete the request '{name}'?", name = it.name()),
            t!("If it is open, the tab stays as a detached request.").into(),
            t!("Delete"),
            move |this, w, cx| this.delete_item(cid, rid, w, cx),
        );
    }

    pub fn confirm_delete_env(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(e) = self.ws.environments.iter().find(|e| e.id == id) else { return };
        let n = e.variables.iter().filter(|k| !k.is_blank()).count();
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Delete the environment '{name}'?", name = e.name),
            t!("Its {n} variables are deleted. If you want to keep them, export it first.", n = n),
            t!("Delete"),
            move |this, _, cx| this.delete_env(id, cx),
        );
    }

    // ---------- variables in use ----------

    /// Where a variable is defined, in the priority order used when sending.
    fn var_origin(&self, coll: Option<Uuid>, name: &str) -> Option<(String, String)> {
        let find = |kvs: &[KeyValue]| {
            kvs.iter()
                .rev()
                .find(|k| k.enabled && k.key == name)
                .map(|k| if k.secret { t!("•••••• (secret)").to_string() } else { k.value.clone() })
        };
        if let Some(secret) = name.strip_prefix(reqster_core::vault::PREFIX) {
            let v = reqster_core::vault::global().read().unwrap_or_else(|e| e.into_inner());
            return v.get(secret).map(|_| (t!("•••••• (secret)").to_string(), t!("Vault").to_string()));
        }
        if let Some(env) = self.ws.active_env() {
            if let Some(v) = find(&env.variables) {
                return Some((v, t!("Environment '{name}'", name = env.name)));
            }
        }
        if let Some(c) = coll.and_then(|id| self.ws.collection(id)) {
            if let Some(v) = find(&c.variables) {
                return Some((v, t!("Collection '{name}'", name = c.name)));
            }
        }
        find(&self.ws.globals).map(|v| (v, t!("Globals").to_string()))
    }

    pub fn open_vars_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let coll = self.tab().coll;
        let used: Vec<(String, Option<(String, String)>)> = self
            .tab()
            .req
            .variable_names()
            .into_iter()
            .map(|n| {
                let o = self.var_origin(coll, &n);
                (n, o)
            })
            .collect();
        let env = self.ws.active_env().map(|e| (e.id, e.name.clone(), e.variables.clone()));
        let globals = self.ws.globals.clone();
        let coll_name = coll.and_then(|c| self.ws.collection(c)).map(|c| c.name.clone());
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let theme = cx.theme();
            let (muted, danger, border, mono) = (theme.muted_foreground, theme.danger, theme.border, theme.mono_font_family.clone());
            let row = |name: String, value: Option<String>, origin: String| {
                h_flex()
                    .gap_3()
                    .py(px(5.))
                    .text_body()
                    .border_b_1()
                    .border_color(border)
                    .child(div().w(px(150.)).flex_none().font_family(mono.clone()).truncate().child(name))
                    .child(match value {
                        Some(v) if v.is_empty() => div().flex_1().min_w_0().text_color(muted).child(t!("(empty)")),
                        Some(v) => div().flex_1().min_w_0().font_family(mono.clone()).truncate().child(v),
                        None => div().flex_1().min_w_0().text_color(danger).child(t!("no value")),
                    })
                    .child(div().w(px(150.)).flex_none().text_meta().text_color(muted).truncate().child(origin))
            };
            let heading = |t: String| div().pt_3().pb_1().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(t);

            let mut body = v_flex().child(heading(t!("In this request").to_uppercase()));
            if used.is_empty() {
                body = body.child(
                    div().py_1().text_color(muted).child(t!("It uses no variables. Type {{name}} in the URL, the headers or the body.")),
                );
            }
            for (n, o) in &used {
                body = match o {
                    Some((v, origin)) => body.child(row(n.clone(), Some(v.clone()), origin.clone())),
                    None if n.starts_with(reqster_core::vault::PREFIX) => body.child(row(n.clone(), None, t!("Add it to the vault").into())),
                    None => body.child(row(n.clone(), None, t!("Define it in an environment").into())),
                };
            }
            match &env {
                Some((_, name, vars)) => {
                    body = body.child(heading(t!("Environment '{name}'", name = name).to_uppercase()));
                    if vars.iter().all(|k| k.key.is_empty()) {
                        body = body.child(div().py_1().text_color(muted).child(t!("It has no variables yet.")));
                    }
                    for k in vars.iter().filter(|k| !k.key.is_empty()) {
                        body = body.child(row(k.key.clone(), Some(k.value.clone()), if k.enabled { String::new() } else { t!("turned off").into() }));
                    }
                }
                None => {
                    body = body
                        .child(heading(t!("Environment").to_uppercase()))
                        .child(div().py_1().text_color(muted).child(t!("No environment is active. Pick one at the top right.")));
                }
            }
            let globals_set: Vec<&KeyValue> = globals.iter().filter(|k| !k.key.is_empty()).collect();
            if !globals_set.is_empty() {
                body = body.child(heading(t!("Globals").to_uppercase()));
                for k in globals_set {
                    body = body.child(row(k.key.clone(), Some(k.value.clone()), if k.enabled { String::new() } else { t!("turned off").into() }));
                }
            }

            let (v1, v2, v3, v4) = (view.clone(), view.clone(), view.clone(), view.clone());
            let uses_vault = used.iter().any(|(n, _)| n.starts_with(reqster_core::vault::PREFIX));
            let env_id = env.as_ref().map(|e| e.0);
            d.title(t!("Variables in use"))
                .w(px(640.))
                .child(
                    div()
                        .id("vars-scroll")
                        .max_h(px(420.))
                        .overflow_y_scrollbar()
                        .child(body),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when_some(env_id, |f, id| {
                            f.child(crate::ui::btn("vars-env").label(t!("Edit environment")).primary().on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v1.update(cx, |this, cx| this.open_env_dialog(EnvTarget::Env(id), w, cx));
                            }))
                        })
                        .when_some(coll.zip(coll_name.clone()), |f, (cid, _)| {
                            f.child(crate::ui::btn("vars-coll").label(t!("Collection variables")).on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v2.update(cx, |this, cx| this.open_collection_dialog(cid, crate::coll_ui::CollSection::Variables, w, cx));
                            }))
                        })
                        .child(crate::ui::btn("vars-globals").label(t!("Globals")).on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = v3.update(cx, |this, cx| this.open_env_dialog(EnvTarget::Globals, w, cx));
                        }))
                        .when(uses_vault, |f| {
                            f.child(crate::ui::btn("vars-vault").icon(Lucide::KeyRound).label(t!("Vault")).on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v4.update(cx, |this, cx| this.open_vault_dialog(w, cx));
                            }))
                        })
                        .child(div().flex_1())
                        .child(crate::ui::btn("vars-close").label(t!("Close")).on_click(|_, w, cx| w.close_dialog(cx))),
                )
        });
    }

    // ---------- shortcuts ----------

    pub fn open_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            d.title(t!("Keyboard shortcuts")).w(px(760.)).child(shortcuts_view(cx)).footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .child(crate::ui::btn("keys-close").label(t!("Close")).primary().small().on_click(|_, w, cx| w.close_dialog(cx))),
            )
        });
    }
}

/// Keyboard shortcuts in two columns, grouped. Used by the help and by
/// the settings.
pub(crate) fn shortcuts_view(cx: &App) -> Div {
    let mac = cfg!(target_os = "macos");
    let muted = cx.theme().muted_foreground;
    let mut cols = h_flex().gap_8().items_start();
    for chunk in SHORTCUTS.chunks(2) {
        let mut col = v_flex().flex_1().min_w_0().gap_4();
        for (group, items) in chunk {
            let mut g = v_flex().gap_1p5().child(
                div().text_meta().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(tr(*group).to_uppercase()),
            );
            for (keys, what) in items.iter() {
                let keys = tr(*keys);
                let keys = if mac { keys.replace("Ctrl+", "⌘") } else { keys.to_string() };
                g = g.child(
                    h_flex()
                        .gap_3()
                        .text_body()
                        .justify_between()
                        .child(div().min_w_0().truncate().child(tr(*what)))
                        .child(div().flex_none().child(Kbd::label(keys).outline())),
                );
            }
            col = col.child(g);
        }
        cols = cols.child(col);
    }
    cols
}
