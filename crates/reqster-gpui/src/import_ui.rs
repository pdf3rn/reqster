//! Import: one dialog for files, folders, .zip files, links and pasted
//! text, then a preview of what was found before anything changes.
//! Files dropped anywhere on the window go straight to the preview.

use std::path::PathBuf;

use crate::palette::TextScale as _;
use crate::toast::Toast as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::Textarea,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex, ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::import_plan::{self, Action, EnvTarget, Found, Plan, Source};
use reqster_core::{curl, t};
use uuid::Uuid;

use crate::app::Reqster;
use crate::ui::act;

type Cx<'a> = Context<'a, Reqster>;

/// The preview being shown.
pub struct ImportDlg {
    pub plan: Plan,
    /// Where it came from: a file name, a folder, "3 files", a link.
    pub origin: String,
    /// Opened over the Import dialog, which "Back" goes back to.
    pub stacked: bool,
}

fn origin_of(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        many => t!("{n} files", n = many.len()),
    }
}

impl Reqster {
    pub fn open_import_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        self.dlg_text.update(cx, |s, cx| s.set_value("", window, cx));
        let view = cx.entity().downgrade();
        let text = self.dlg_text.clone();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let theme = cx.theme();
            let (border, muted, accent) = (theme.border, theme.muted_foreground, theme.primary);
            let v1 = view.clone();
            let zone = v_flex()
                .id("imp-drop")
                .items_center()
                .gap_1()
                .py_6()
                .px_4()
                .rounded(px(8.))
                .border_1()
                .border_dashed()
                .border_color(muted.opacity(0.45))
                .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(accent).bg(accent.opacity(0.08)))
                .on_drop(move |p: &ExternalPaths, w, cx| {
                    let paths = p.paths().to_vec();
                    let _ = v1.update(cx, |this, cx| this.import_paths(paths, true, w, cx));
                })
                .child(Icon::new(Lucide::Import).size(px(22.)).text_color(muted))
                .child(div().text_title().font_weight(FontWeight::MEDIUM).child(t!("Drop files, a folder or a .zip here")))
                .child(
                    div()
                        .text_meta()
                        .text_color(muted)
                        .child(t!("Collections, environments, global variables and OpenAPI, in JSON or YAML")),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pt_2()
                        .child(
                            crate::ui::btn("imp-files")
                                .icon(Lucide::FileUp)
                                .label(t!("Choose files…"))
                                .small()
                                .on_click(act(&view, |this, w, cx| this.pick_import_files(w, cx))),
                        )
                        .child(
                            crate::ui::btn("imp-folder")
                                .icon(Lucide::FolderOpen)
                                .label(t!("Choose folder…"))
                                .small()
                                .on_click(act(&view, |this, w, cx| this.pick_import_folder(w, cx))),
                        ),
                );
            let or = h_flex()
                .gap_3()
                .items_center()
                .text_meta()
                .text_color(muted)
                .child(div().flex_1().h(px(1.)).bg(border))
                .child(t!("or paste"))
                .child(div().flex_1().h(px(1.)).bg(border));
            let v2 = view.clone();
            d.title(t!("Import"))
                .w(px(680.))
                .child(v_flex().gap_3().child(zone).child(or).child(Textarea::new(&text).h(px(84.))))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(div().flex_1())
                        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(crate::ui::btn("imp-continue").label(t!("Continue")).primary().on_click(move |_, w, cx| {
                            let _ = v2.update(cx, |this, cx| this.import_continue(w, cx));
                        })),
                )
        });
    }

    /// "Continue" with the pasted text: a cURL command opens in a tab, a
    /// link is downloaded, anything else is read as a file.
    fn import_continue(&mut self, window: &mut Window, cx: &mut Cx) {
        let text = self.dlg_text.read(cx).value().to_string();
        let t = text.trim();
        if t.is_empty() {
            window.toast(t!("Choose files or paste something to import."), cx);
            return;
        }
        if t.starts_with("curl") {
            match curl::from_curl(t) {
                Ok(req) => {
                    window.close_dialog(cx);
                    self.open_request(req, None, window, cx);
                    window.toast(t!("cURL imported into a new tab."), cx);
                }
                Err(e) => window.toast(t!("Could not import: {e}", e = e), cx),
            }
            return;
        }
        if import_plan::is_link(t) {
            self.import_link(t.to_string(), window, cx);
            return;
        }
        let sources = vec![Source { name: t!("pasted text").to_string(), text: t.to_string() }];
        self.show_import_preview(import_plan::read(sources), t!("pasted text").to_string(), true, window, cx);
    }

    fn pick_import_files(&mut self, window: &mut Window, cx: &mut Cx) {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(t!("Collections, environments or OpenAPI"), &["json", "yaml", "yml", "zip"])
            .add_filter(t!("All files"), &["*"]);
        crate::file_dialog::open_many(dialog, window, cx, |this, paths, w, cx| this.import_paths(paths, true, w, cx));
    }

    fn pick_import_folder(&mut self, window: &mut Window, cx: &mut Cx) {
        crate::file_dialog::open_folder(rfd::AsyncFileDialog::new(), window, cx, |this, path, w, cx| {
            this.import_paths(vec![path], true, w, cx)
        });
    }

    /// Reads files, folders and .zip files away from the window, then
    /// shows what they hold. `stacked`: called from the Import dialog.
    pub fn import_paths(&mut self, paths: Vec<PathBuf>, stacked: bool, window: &mut Window, cx: &mut Cx) {
        if paths.is_empty() {
            return;
        }
        let origin = origin_of(&paths);
        let task = cx.background_executor().spawn(async move {
            let mut sources = Vec::new();
            let mut failed = Vec::new();
            for p in &paths {
                match import_plan::sources_from_path(p) {
                    Ok(s) => sources.extend(s),
                    Err(e) => failed.push((p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), e)),
                }
            }
            let mut plan = import_plan::read(sources);
            plan.failed.extend(failed);
            plan
        });
        cx.spawn_in(window, async move |this, cx| {
            let plan = task.await;
            let _ = this.update_in(cx, |this, w, cx| this.show_import_preview(plan, origin, stacked, w, cx));
        })
        .detach();
    }

    fn import_link(&mut self, url: String, window: &mut Window, cx: &mut Cx) {
        let client = self.client.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let link = url.clone();
        self.rt.spawn(async move {
            let _ = tx.send(client.fetch_import(&link).await);
        });
        window.toast(
            gpui_kit::component::notification::Notification::new()
                .message(t!("Downloading…"))
                .icon(Icon::new(Lucide::Download))
                .closable(false),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(res) = rx.await else { return };
            let res = match res {
                Ok((name, bytes)) => {
                    let task = cx.background_executor().spawn(async move { import_plan::sources_from_bytes(&name, bytes).map(import_plan::read) });
                    task.await
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, w, cx| match res {
                Ok(plan) => this.show_import_preview(plan, url, true, w, cx),
                Err(e) => w.toast(t!("Could not import: {e}", e = e), cx),
            });
        })
        .detach();
    }

    fn show_import_preview(&mut self, mut plan: Plan, origin: String, stacked: bool, window: &mut Window, cx: &mut Cx) {
        if plan.is_empty() {
            let why = match (plan.failed.first(), plan.unknown.first()) {
                (Some((name, e)), _) if plan.failed.len() == 1 && plan.unknown.is_empty() => t!("Could not read {name}: {e}", name = name, e = e),
                _ => t!("No collection, environment, global variables or OpenAPI spec found in {origin}.", origin = origin),
            };
            window.toast(why, cx);
            return;
        }
        plan.match_workspace(&self.ws);
        self.imp = Some(ImportDlg { plan, origin, stacked });
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(v) = view.upgrade() else { return d };
            let this = v.read(cx);
            let Some(imp) = this.imp.as_ref() else { return d };
            let muted = cx.theme().muted_foreground;
            let n = imp.plan.entries.len();
            let active = imp.plan.active_count();
            let stacked = imp.stacked;
            let title = v_flex()
                .child(if n == 1 { t!("Import 1 item").to_string() } else { t!("Import {n} items", n = n) })
                .child(div().text_meta().font_weight(FontWeight::NORMAL).text_color(muted).truncate().child(t!("From {origin}", origin = imp.origin)));
            let body = this.import_preview_body(&view, cx);
            let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
            d.title(title)
                .w(px(680.))
                .on_cancel(move |_, _, cx| {
                    let _ = v3.update(cx, |this, _| this.imp = None);
                    true
                })
                .child(body)
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when(stacked, |f| {
                            f.child(crate::ui::btn("imp-back").label(t!("Back")).ghost().on_click(move |_, w, cx| {
                                let _ = v1.update(cx, |this, _| this.imp = None);
                                w.close_dialog(cx);
                            }))
                        })
                        .child(div().flex_1())
                        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            if stacked {
                                w.close_dialog(cx);
                            }
                        }))
                        .child(
                            crate::ui::btn("imp-apply")
                                .label(if active == 1 { t!("Import 1").to_string() } else { t!("Import {n}", n = active) })
                                .primary()
                                .disabled(active == 0)
                                .on_click(move |_, w, cx| {
                                    let _ = v2.update(cx, |this, cx| this.apply_import(w, cx));
                                }),
                        ),
                )
        });
        cx.notify();
    }

    fn import_preview_body(&self, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let Some(imp) = self.imp.as_ref() else { return div().into_any_element() };
        let theme = cx.theme();
        let (muted, warn) = (theme.muted_foreground, theme.warning);
        let plan = &imp.plan;
        let mut list = v_flex().gap_1p5();
        let mut last_kind = 99;
        for (ix, e) in plan.entries.iter().enumerate() {
            let kind = match e.found {
                Found::Collection(_) => 0,
                Found::Environment(_) => 1,
                Found::Globals(_) => 2,
            };
            // Global variables need no heading: the row says it.
            if kind != last_kind && kind != 2 {
                last_kind = kind;
                let head = match kind {
                    0 => t!("Collections"),
                    1 => t!("Environments"),
                    _ => t!("Global variables"),
                };
                list = list.child(
                    div()
                        .text_meta()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .when(ix > 0, |d| d.pt_2())
                        .child(head),
                );
            }
            list = list.child(self.import_row(ix, view, cx));
        }
        let warnings = plan.warnings();
        let mut notes: Vec<String> = Vec::new();
        if !plan.unknown.is_empty() {
            let shown: Vec<&str> = plan.unknown.iter().take(3).map(|s| s.as_str()).collect();
            let more = plan.unknown.len().saturating_sub(3);
            let names = if more > 0 { t!("{names} and {n} more", names = shown.join(", "), n = more) } else { shown.join(", ") };
            notes.push(t!("Not recognized, left out: {names}", names = names));
        }
        for (name, e) in plan.failed.iter().take(3) {
            notes.push(t!("Could not read {name}: {e}", name = name, e = e));
        }
        v_flex()
            .id("imp-preview")
            .max_h(px(480.))
            .overflow_y_scroll()
            .gap_2()
            .child(list)
            .when(!warnings.is_empty(), |d| {
                let mut b = v_flex()
                    .gap_1()
                    .mt_1()
                    .px_3()
                    .py_2()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(warn.opacity(0.4))
                    .bg(warn.opacity(0.07))
                    .text_meta()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(warn)
                            .child(t!("Everything comes in, but this will not work the same:")),
                    );
                for w in warnings {
                    b = b.child(h_flex().gap_2().items_start().child("·").child(div().flex_1().child(w)));
                }
                d.child(b)
            })
            .children(notes.into_iter().map(|n| div().text_meta().text_color(muted).child(n)))
            .into_any_element()
    }

    fn import_row(&self, ix: usize, view: &WeakEntity<Reqster>, cx: &App) -> AnyElement {
        let imp = self.imp.as_ref().expect("import preview");
        let e = &imp.plan.entries[ix];
        let theme = cx.theme();
        let (muted, border, accent, warn) = (theme.muted_foreground, theme.border, theme.primary, theme.warning);
        let icon = match e.found {
            Found::Collection(_) => Lucide::Library,
            Found::Environment(_) => Lucide::Earth,
            Found::Globals(_) => Lucide::Variable,
        };
        let is_globals = matches!(e.found, Found::Globals(_));
        let tag = (!is_globals).then(|| {
            let (text, color) = if e.existing.is_some() { (t!("Already exists"), warn) } else { (t!("New"), accent) };
            div().px(px(7.)).rounded(px(9.)).text_meta().bg(color.opacity(0.14)).text_color(color).child(text)
        });
        let summary = import_plan::summary(e, &self.ws);
        let v = view.clone();
        let mut row = h_flex()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(7.))
            .border_1()
            .border_color(border)
            .bg(theme.secondary.opacity(0.4))
            .text_body()
            .child(Checkbox::new(("imp-on", ix)).checked(e.include).on_click(move |on: &bool, _, cx| {
                let on = *on;
                let _ = v.update(cx, |this, cx| {
                    if let Some(imp) = this.imp.as_mut() {
                        imp.plan.entries[ix].include = on;
                        imp.plan.refresh_existing(&this.ws);
                    }
                    cx.notify();
                });
            }))
            .child(Icon::new(icon).small().text_color(muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(e.name()))
                            .children(tag),
                    )
                    .child(div().text_meta().text_color(muted).truncate().child(summary)),
            );
        if !e.include {
            return row.opacity(0.6).into_any_element();
        }
        if let Found::Environment(_) = e.found {
            row = row.child(div().text_meta().text_color(muted).child(t!("For"))).child(self.env_target_button(ix, view, cx));
        }
        if e.existing.is_some() && !is_globals {
            let selected = match e.action {
                Action::Update => 0,
                Action::Copy => 1,
                Action::Skip => 2,
            };
            row = row.child(action_seg(ix, selected, view, cx));
        }
        row.into_any_element()
    }

    fn env_target_button(&self, ix: usize, view: &WeakEntity<Reqster>, _cx: &App) -> impl IntoElement {
        let imp = self.imp.as_ref().expect("import preview");
        let e = &imp.plan.entries[ix];
        let planned = imp.plan.collections();
        // Collections being updated show once, as the one being imported.
        let updated: Vec<Uuid> = imp
            .plan
            .entries
            .iter()
            .filter(|x| x.active() && x.action == Action::Update && matches!(x.found, Found::Collection(_)))
            .filter_map(|x| x.existing)
            .collect();
        let mut options: Vec<(EnvTarget, String)> = vec![(EnvTarget::All, t!("All collections").to_string())];
        options.extend(planned.iter().map(|(id, name)| (EnvTarget::Collection(*id), name.clone())));
        options.extend(
            self.ws
                .collections
                .iter()
                .filter(|c| !updated.contains(&c.id))
                .map(|c| (EnvTarget::Collection(c.id), c.name.clone())),
        );
        let label = options.iter().find(|(t, _)| *t == e.target).map(|(_, n)| n.clone()).unwrap_or_else(|| t!("All collections").to_string());
        let current = e.target;
        let view = view.clone();
        crate::ui::btn(("imp-for", ix))
            .label(label)
            .small()
            .outline()
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (target, name) in options.clone() {
                    let v = view.clone();
                    menu = menu.item(PopupMenuItem::new(name).checked(target == current).on_click(move |_, _, cx| {
                        let _ = v.update(cx, |this, cx| {
                            if let Some(imp) = this.imp.as_mut() {
                                imp.plan.entries[ix].target = target;
                                imp.plan.refresh_existing(&this.ws);
                            }
                            cx.notify();
                        });
                    }));
                }
                menu
            })
    }

    fn apply_import(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(imp) = self.imp.take() else { return };
        let stacked = imp.stacked;
        let done = import_plan::apply(imp.plan, &mut self.ws);
        if let Some(cid) = done.first_collection {
            self.expanded.insert(cid);
        }
        self.side_section = 0;
        self.persist();
        window.close_dialog(cx);
        if stacked {
            window.close_dialog(cx);
        }
        let n = done.added + done.updated;
        let msg = if n == 1 { t!("Imported 1 item.").to_string() } else { t!("Imported {n} items.", n = n) };
        window.toast(gpui_kit::component::notification::Notification::success(msg), cx);
        cx.notify();
    }
}

/// Update, Copy or Skip for something that already exists.
fn action_seg(ix: usize, selected: usize, view: &WeakEntity<Reqster>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (bar, active_bg, active_fg, idle_fg, fg) =
        (theme.tab_bar_segmented, theme.background, theme.tab_active_foreground, theme.muted_foreground, theme.foreground);
    let labels = [t!("Update"), t!("Copy"), t!("Skip")];
    let mut row = h_flex().flex_none().p(px(2.)).gap(px(2.)).rounded(px(5.)).bg(bar);
    for (i, label) in labels.into_iter().enumerate() {
        let on = i == selected;
        let v = view.clone();
        row = row.child(
            h_flex()
                .id(("imp-act", ix * 4 + i))
                .h(px(22.))
                .px(px(8.))
                .justify_center()
                .rounded(px(5.))
                .text_meta()
                .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(if on { active_fg } else { idle_fg })
                .when(on, |d| d.bg(active_bg).shadow_xs())
                .when(!on, |d| d.cursor_pointer().hover(move |d| d.text_color(fg)))
                .child(label)
                .on_click(move |_, _, cx| {
                    let _ = v.update(cx, |this, cx| {
                        if let Some(imp) = this.imp.as_mut() {
                            imp.plan.entries[ix].action = [Action::Update, Action::Copy, Action::Skip][i];
                            imp.plan.refresh_existing(&this.ws);
                        }
                        cx.notify();
                    });
                }),
        );
    }
    row
}
