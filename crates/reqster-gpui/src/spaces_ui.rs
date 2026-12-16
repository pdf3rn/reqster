//! Workspaces and their Git sync: switching, creating, renaming and deleting
//! spaces, and the dialog to connect a repo.

use crate::palette::TextScale as _;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::spaces::{self, GitSync};
use reqster_core::gitsync::{self, Content, Prefer, SyncError};
use reqster_core::{Request, store, t};
use uuid::Uuid;

use crate::app::*;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// How often to check whether a sync is needed.
const TICK: Duration = Duration::from_secs(2);
/// Wait after the last change before uploading it.
const QUIET: Duration = Duration::from_secs(3);
/// How often to pull the repo's changes even with nothing local.
const PERIODIC: Duration = Duration::from_secs(120);
/// After an error, how long to wait before retrying on its own.
const RETRY: Duration = Duration::from_secs(60);

/// Sync state of the active space.
#[derive(Default)]
pub struct SyncUi {
    pub running: bool,
    /// Ask for another round when the current one ends.
    pub again: bool,
    /// What was left in the repo last time (to know whether there is something new).
    pub synced: Option<Content>,
    pub last_try: Option<Instant>,
    /// Local changes conflict with the repo's: no automatic retry.
    pub conflict: bool,
    /// Credentials the user chose to upload as they are (their fingerprint).
    pub allowed: Option<u64>,
    /// How many credentials are holding the sync back.
    pub held: usize,
    /// The repo panel is open.
    pub panel: bool,
    /// What the panel last read from the repo.
    pub status: Option<gitsync::RepoStatus>,
    /// The panel is reading the repo (a sync waits for it).
    pub peeking: bool,
    pub peek_error: Option<String>,
    /// Changes opened in the panel: (from the repo, id).
    pub rows: std::collections::HashSet<(bool, Uuid)>,
    /// The panel shows the history instead of the changes.
    pub history: bool,
    /// Message written for the next upload.
    pub next_message: Option<String>,
}

#[derive(Clone, Copy)]
pub enum SpaceDialog {
    New,
    Rename(Uuid),
}

impl Reqster {
    /// Starts the timer that syncs on its own. Called once on start.
    pub fn start_sync_ticker(&mut self, window: &mut Window, cx: &mut Cx) {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update_in(cx, |this, window, cx| this.sync_tick(window, cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    fn sync_tick(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(git) = self.spaces.active().git.clone() else { return };
        if !git.auto || git.remote.trim().is_empty() || self.sync.running || self.sync.peeking || self.sync.conflict {
            return;
        }
        let since_try = self.sync.last_try.map(|t| t.elapsed());
        if git.last_error.is_some() && since_try.is_some_and(|d| d < RETRY) {
            return;
        }
        let dirty = match &self.sync.synced {
            Some(s) => s.collections != self.ws.collections || s.environments != self.ws.environments || s.globals != self.ws.globals,
            None => true,
        };
        let due = (dirty && self.changed_at.get().elapsed() >= QUIET) || since_try.is_none_or(|d| d >= PERIODIC);
        if due {
            self.sync_now(Prefer::Merge, false, window, cx);
        }
    }

    /// Syncs the active space. `loud` shows a notice when done.
    pub fn sync_now(&mut self, prefer: Prefer, loud: bool, window: &mut Window, cx: &mut Cx) {
        let space = self.spaces.active().clone();
        let Some(cfg) = space.git.clone().filter(|g| !g.remote.trim().is_empty()) else {
            if loud {
                window.push_notification(t!("This space is not connected to a repo."), cx);
            }
            return;
        };
        if self.sync.running || self.sync.peeking {
            self.sync.again = true;
            return;
        }
        if !self.sync_allowed(loud, window, cx) {
            return;
        }
        self.sync.running = true;
        self.sync.last_try = Some(Instant::now());
        let base = Content::from_workspace(&self.ws);
        let snapshot = base.clone();
        let dir = space.repo_dir();
        let name = space.name.clone();
        let message = self.sync.next_message.take().unwrap_or_default();
        if !message.is_empty() {
            self.repo_msg.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(gitsync::sync(&dir, &cfg, &snapshot, prefer, &name, &message));
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err(SyncError::Other(t!("The sync was interrupted.").into())));
            let _ = this.update_in(cx, |this, window, cx| this.finish_sync(space.id, base, res, loud, window, cx));
        })
        .detach();
    }

    fn finish_sync(
        &mut self,
        space: Uuid,
        base: Content,
        res: Result<gitsync::Outcome, SyncError>,
        loud: bool,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        self.sync.running = false;
        // Switching spaces waits for it to finish, so this should not happen.
        if self.spaces.active == space {
            match res {
                Ok(r) => {
                    let actual = Content::from_workspace(&self.ws);
                    let merged = gitsync::apply_changes(&actual, &base, &r.content);
                    if merged != actual {
                        self.ws.collections = merged.collections;
                        self.forget_palette_index();
                        self.ws.environments = merged.environments;
                        self.ws.globals = merged.globals;
                        if self.ws.active_environment.is_some_and(|id| !self.ws.environments.iter().any(|e| e.id == id)) {
                            self.ws.active_environment = None;
                        }
                        // Save without marking it as a local change.
                        if self.ws_writable {
                            let _ = store::save(&self.ws_path, &self.ws);
                        }
                    }
                    // The panel shows the new state right away; reading the
                    // repo again fills in the history.
                    if let Some(st) = self.sync.status.as_mut() {
                        st.base = Some(r.content.clone());
                        st.upstream = Some(r.content.clone());
                        st.incoming = 0;
                    }
                    self.sync.synced = Some(r.content);
                    self.sync.conflict = false;
                    if let Some(g) = self.spaces.get_mut(space).and_then(|e| e.git.as_mut()) {
                        g.base = Some(r.head);
                        g.last_sync = Some(chrono::Local::now());
                        g.last_error = None;
                    }
                    if loud {
                        let msg = match (r.uploaded, r.pulled) {
                            (true, true) => t!("Done: I uploaded your changes and pulled the repo's."),
                            (true, false) => t!("Done: your changes are in the repo."),
                            (false, true) => t!("Done: I pulled the repo's changes."),
                            (false, false) => t!("All up to date: there was nothing new."),
                        };
                        window.push_notification(msg, cx);
                    }
                }
                Err(e) => {
                    self.sync.conflict = matches!(e, SyncError::Conflict(_));
                    let text = e.to_string();
                    if let Some(g) = self.spaces.get_mut(space).and_then(|e| e.git.as_mut()) {
                        g.last_error = Some(text.clone());
                    }
                    if loud || self.sync.conflict {
                        window.push_notification(t!("Could not sync. {text}", text = text), cx);
                    }
                }
            }
            let _ = spaces::save_index(&self.spaces);
        }
        if std::mem::take(&mut self.sync.again) && !self.sync.conflict {
            self.sync_now(Prefer::Merge, false, window, cx);
        } else if (self.sync.panel || self.sync.status.is_none()) && self.spaces.active == space && !self.sync.conflict {
            self.peek_repo(window, cx);
        }
        cx.notify();
    }

    // -------------------------------------------------------------- spaces

    pub fn switch_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        if self.spaces.active == id || self.spaces.get(id).is_none() {
            return;
        }
        if self.sync.running {
            window.push_notification(t!("Wait for the sync to finish before switching spaces."), cx);
            return;
        }
        self.persist();
        self.save_open_tabs();
        let settings = self.ws.settings.clone();
        self.spaces.active = id;
        let _ = spaces::save_index(&self.spaces);
        self.ws_path = self.spaces.active().workspace_file();
        let loaded = store::load_or_recover(&self.ws_path);
        self.ws = loaded.workspace;
        self.forget_palette_index();
        self.ws_writable = loaded.writable;
        // Settings apply to every space.
        self.ws.settings = settings;
        self.tabs = vec![Tab::new(Request::default(), None)];
        self.active = 0;
        self.expanded.clear();
        self.restore_open_tabs();
        self.closed_tabs.clear();
        self.trash = None;
        if self.sync.panel {
            window.close_sheet(cx);
        }
        self.sync = SyncUi::default();
        self.persist();
        self.load_editors(window, cx);
        // Know the branches and what came in before the menu is opened.
        self.peek_repo(window, cx);
        if let Some(n) = loaded.notice {
            window.push_notification(n, cx);
        }
        cx.notify();
    }

    pub fn open_space_dialog(&mut self, kind: SpaceDialog, window: &mut Window, cx: &mut Cx) {
        let (title, current) = match kind {
            SpaceDialog::New => (t!("New space"), String::new()),
            SpaceDialog::Rename(id) => (
                t!("Rename space"),
                self.spaces.get(id).map(|e| e.name.clone()).unwrap_or_default(),
            ),
        };
        self.dlg_name.update(cx, |s, cx| {
            s.set_value(current, window, cx);
            s.focus(window, cx);
        });
        let name = self.dlg_name.clone();
        let accept: EnterAction = Rc::new(move |this: &mut Reqster, window: &mut Window, cx: &mut Context<Reqster>| {
            let n = this.dlg_name.read(cx).value().trim().to_string();
            if n.is_empty() {
                window.push_notification(t!("Type a name."), cx);
                return false;
            }
            match kind {
                SpaceDialog::New => {
                    let id = this.spaces.add(&n);
                    let _ = spaces::save_index(&this.spaces);
                    this.switch_space(id, window, cx);
                }
                SpaceDialog::Rename(id) => {
                    if let Some(e) = this.spaces.get_mut(id) {
                        e.name = n;
                    }
                    let _ = spaces::save_index(&this.spaces);
                    cx.notify();
                }
            }
            true
        });
        self.dlg_enter = Some(accept.clone());
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let f = accept.clone();
            d.title(title)
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_1()
                        .child(field_label(t!("Name"), cx))
                        .child(Input::new(&name))
                        .when(matches!(kind, SpaceDialog::New), |el| {
                            el.child(
                                div()
                                    .pt_1()
                                    .text_meta()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t!("It starts empty, with its own collections, environments and history.")),
                            )
                        }),
                )
                .footer(crate::ui::footer(&view, t!("OK"), move |this, w, cx| f(this, w, cx)))
        });
    }

    pub fn ask_delete_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(e) = self.spaces.get(id).cloned() else { return };
        if e.is_personal() {
            return;
        }
        crate::ui_help::confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Delete the space '{name}'?", name = e.name),
            t!("Its collections, environments and history are deleted from this computer. If it is connected to a repo, what was already uploaded stays there.").into(),
            t!("Delete"),
            move |this, w, cx| this.delete_space(id, w, cx),
        );
    }

    fn delete_space(&mut self, id: Uuid, window: &mut Window, cx: &mut Cx) {
        if self.spaces.active == id {
            if self.sync.running {
                window.push_notification(t!("Wait for the sync to finish."), cx);
                return;
            }
            let personal = self.spaces.spaces.iter().find(|e| e.is_personal()).map(|e| e.id);
            if let Some(p) = personal {
                self.switch_space(p, window, cx);
            }
        }
        match self.spaces.remove(id) {
            Ok(_) => {
                let _ = spaces::save_index(&self.spaces);
                window.push_notification(t!("Space deleted."), cx);
            }
            Err(e) => window.push_notification(t!("Could not delete the space's folder: {e}", e = e), cx),
        }
        cx.notify();
    }

    // ----------------------------------------------------------------- git

    pub fn open_git_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let g = self.spaces.active().git.clone().unwrap_or_default();
        self.dlg_name.update(cx, |s, cx| {
            s.set_value(g.remote.clone(), window, cx);
            s.focus(window, cx);
        });
        self.dlg_name2.update(cx, |s, cx| s.set_value(g.branch.clone(), window, cx));
        self.repo_template.update(cx, |s, cx| s.set_value(g.message.clone(), window, cx));
        self.dlg_flag_a = g.auto;
        self.dlg_enter = None;
        let view = cx.entity().downgrade();
        let (remote, branch, template) = (self.dlg_name.clone(), self.dlg_name2.clone(), self.repo_template.clone());
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let Some(this) = view.upgrade() else { return d };
            let (space, connected, auto, running, conflict) = {
                let t = this.read(cx);
                let e = t.spaces.active();
                (e.clone(), e.git.as_ref().is_some_and(|g| !g.remote.is_empty()), t.dlg_flag_a, t.sync.running, t.sync.conflict)
            };
            let muted = cx.theme().muted_foreground;
            let status: Option<(Hsla, String)> = space.git.as_ref().and_then(|g| {
                if running {
                    Some((muted, t!("Syncing…").into()))
                } else if let Some(err) = &g.last_error {
                    Some((cx.theme().danger, err.clone()))
                } else {
                    g.last_sync.map(|t| (muted, t!("Last sync: {when}", when = t.format("%d/%m %H:%M"))))
                }
            });
            let mut body = v_flex()
                .gap_2()
                .child(field_label(t!("Repo address (https, ssh or a folder)"), cx))
                .child(Input::new(&remote))
                .child(field_label(t!("Branch"), cx))
                .child(Input::new(&branch))
                .child(field_label(t!("Commit message"), cx))
                .child(Input::new(&template))
                .child(
                    div()
                        .text_meta()
                        .text_color(muted)
                        .child(t!("Used when you leave the message empty. {changes} is the list of changes; you can also use {count}, {space} and {date}.")),
                )
                .child(
                    Checkbox::new("git-auto")
                        .cursor_pointer()
                        .label(t!("Sync on its own, when saving changes and every two minutes"))
                        .checked(auto)
                        .on_click({
                            let v = view.clone();
                            move |on: &bool, _, cx| {
                                let on = *on;
                                let _ = v.update(cx, |this, cx| {
                                    this.dlg_flag_a = on;
                                    cx.notify();
                                });
                            }
                        }),
                )
                .child(
                    div()
                        .text_meta()
                        .text_color(muted)
                        .child(t!("Secret values are not uploaded.")),
                );
            if let Some((color, text)) = status {
                body = body.child(div().pt_1().text_meta().text_color(color).child(text));
            }
            if conflict {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .pt_1()
                        .child(
                            crate::ui::btn("git-mine")
                                .label(t!("Keep mine"))
                                .small()
                                .outline()
                                .disabled(running)
                                .on_click(act(&view, |this, w, cx| {
                                    w.close_dialog(cx);
                                    this.sync_now(Prefer::Local, true, w, cx);
                                })),
                        )
                        .child(
                            crate::ui::btn("git-theirs")
                                .label(t!("Take the repo's"))
                                .small()
                                .outline()
                                .disabled(running)
                                .on_click(act(&view, |this, w, cx| {
                                    w.close_dialog(cx);
                                    let id = this.spaces.active;
                                    crate::ui_help::confirm_danger(
                                        cx.entity().downgrade(),
                                        w,
                                        cx,
                                        t!("Take the repo's version?").into(),
                                        t!("This space's changes that were not uploaded yet are discarded.").into(),
                                        t!("Take"),
                                        move |this, w, cx| {
                                            if this.spaces.active == id {
                                                this.sync_now(Prefer::Remote, true, w, cx);
                                            }
                                        },
                                    );
                                })),
                        ),
                );
            }
            let footer = h_flex()
                .gap_2()
                .w_full()
                .when(connected, |el| {
                    el.child(
                        crate::ui::btn("git-off")
                            .icon(Lucide::Unlink)
                            .label(t!("Disconnect"))
                            .ghost()
                            .disabled(running)
                            .on_click(act(&view, |this, w, cx| {
                                this.disconnect_git(w, cx);
                                w.close_dialog(cx);
                            })),
                    )
                })
                .child(div().flex_1())
                .child(crate::ui::btn("dlg-cancel").label(t!("Close")).on_click(|_, w, cx| w.close_dialog(cx)))
                .child(
                    crate::ui::btn("git-save")
                        .icon(Lucide::RefreshCw)
                        .label(t!("Save and sync"))
                        .primary()
                        .disabled(running)
                        .on_click(act(&view, |this, w, cx| {
                            if this.save_git_config(w, cx) {
                                w.close_dialog(cx);
                            }
                        })),
                );
            d.title(t!("Sync with Git")).w(px(520.)).child(body).footer(footer)
        });
    }

    fn save_git_config(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        let remote = self.dlg_name.read(cx).value().trim().to_string();
        let mut branch = self.dlg_name2.read(cx).value().trim().to_string();
        if remote.is_empty() {
            window.push_notification(t!("Type the repo address."), cx);
            return false;
        }
        if branch.is_empty() {
            branch = "main".into();
        }
        if branch.contains(char::is_whitespace) || branch.starts_with('-') || branch.contains("..") {
            window.push_notification(t!("That branch name is not valid."), cx);
            return false;
        }
        let auto = self.dlg_flag_a;
        let template = self.repo_template.read(cx).value().trim().to_string();
        let id = self.spaces.active;
        if let Some(e) = self.spaces.get_mut(id) {
            let mut g = e.git.clone().unwrap_or_default();
            if g.remote != remote || g.branch != branch {
                // Another repo or branch: start over with what is there.
                g = GitSync { remote, branch, ..Default::default() };
                self.sync = SyncUi::default();
            }
            g.auto = auto;
            g.message = if template == "{changes}" { String::new() } else { template };
            e.git = Some(g);
        }
        let _ = spaces::save_index(&self.spaces);
        self.sync_now(Prefer::Merge, true, window, cx);
        true
    }

    fn disconnect_git(&mut self, window: &mut Window, cx: &mut Cx) {
        let id = self.spaces.active;
        if let Some(e) = self.spaces.get_mut(id) {
            e.git = None;
            let repo = e.repo_dir();
            if repo.ends_with("repo-git") && repo.exists() {
                let _ = std::fs::remove_dir_all(&repo);
            }
        }
        self.sync = SyncUi::default();
        let _ = spaces::save_index(&self.spaces);
        window.push_notification(t!("The space no longer syncs. What is in the repo was not touched."), cx);
        cx.notify();
    }

    // ----------------------------------------------------------------- bar

    /// Space picker and sync status, next to the logo.
    pub fn render_space_switcher(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let active = self.spaces.active().clone();
        let spaces: Vec<(Uuid, String, bool)> =
            self.spaces.spaces.iter().map(|e| (e.id, e.name.clone(), e.git.is_some())).collect();
        let active_id = active.id;
        let personal = active.is_personal();
        let git = active.git.clone();
        let synced_active = git.as_ref().is_some_and(|g| !g.remote.trim().is_empty());

        let mut row = h_flex().gap_1().child(
            crate::ui::btn("top-space")
                .icon(Lucide::Layers)
                .label(active.name.clone())
                .small()
                .ghost()
                .dropdown_caret(true)
                .tooltip(t!("Space"))
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu.label(t!("Spaces"));
                    for (id, name, _) in &spaces {
                        let id = *id;
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(id == active_id)
                                .on_click(act(&view, move |this, w, cx| this.switch_space(id, w, cx))),
                        );
                    }
                    let mut menu = menu
                        .separator()
                        .item(
                            PopupMenuItem::new(t!("New space…"))
                                .icon(IconName::Plus)
                                .on_click(act(&view, |this, w, cx| this.open_space_dialog(SpaceDialog::New, w, cx))),
                        )
                        .item(
                            PopupMenuItem::new(t!("Rename…"))
                                .icon(Lucide::Pencil)
                                .on_click(act(&view, move |this, w, cx| this.open_space_dialog(SpaceDialog::Rename(active_id), w, cx))),
                        );
                    // A synced space has its own branch button for the repo.
                    if !synced_active {
                        menu = menu.item(
                            PopupMenuItem::new(t!("Sync with Git…"))
                                .icon(Lucide::FolderGit2)
                                .on_click(act(&view, |this, w, cx| this.open_git_dialog(w, cx))),
                        );
                    }
                    menu.separator().item(
                        PopupMenuItem::new(t!("Delete space…"))
                            .icon(Lucide::Trash)
                            .danger()
                            .disabled(personal)
                            .on_click(act(&view, move |this, w, cx| this.ask_delete_space(active_id, w, cx))),
                    )
                }),
        );

        if let Some(g) = git.filter(|g| !g.remote.trim().is_empty()) {
            row = row.child(self.render_branch_button(&g, cx));
        }
        row
    }

    /// The branch the space syncs with, and a menu to look after the repo.
    fn render_branch_button(&self, g: &GitSync, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let held = if self.sync.running { 0 } else { self.sync.held };
        let failed = !self.sync.running && (self.sync.conflict || g.last_error.is_some());
        let (state, tip): (String, String) = if self.sync.running {
            (t!("Syncing…").into(), t!("Syncing…").into())
        } else if held > 0 {
            let what = if held == 1 { t!("1 credential").to_string() } else { t!("{n} credentials", n = held) };
            (t!("Sync paused").into(), t!("Sync paused: {what} would go to the repo as they are.", what = what))
        } else if self.sync.conflict {
            (t!("Your changes conflict with the repo's").into(), t!("Your changes conflict with the repo's").into())
        } else if let Some(err) = &g.last_error {
            (t!("Could not sync").into(), t!("Could not sync: {err}", err = err))
        } else if let Some(at) = g.last_sync {
            let s: String = t!("Synced at {time}", time = at.format("%H:%M"));
            let tip = if g.auto { s.clone() } else { format!("{s}. {}", t!("Automatic sync is off.")) };
            (s, tip)
        } else {
            (t!("Not synced yet").into(), t!("Not synced yet").into())
        };
        let color = if held > 0 {
            Some(cx.theme().warning)
        } else if failed {
            Some(cx.theme().danger)
        } else {
            None
        };
        let current = g.branch.clone();
        let branches: Vec<String> = match &self.sync.status {
            Some(st) if !st.branches.is_empty() => st.branches.clone(),
            _ => vec![current.clone()],
        };
        let busy = self.sync.running;
        crate::ui::btn("top-branch")
            .icon(gpui_kit::component::Icon::new(Lucide::GitBranch).when_some(color, |i, c| i.text_color(c)))
            .label(current.clone())
            .small()
            .ghost()
            .loading(self.sync.running)
            .dropdown_caret(true)
            .tooltip(tip)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.label(state.clone());
                if held > 0 {
                    menu = menu.item(
                        PopupMenuItem::new(t!("Review credentials…"))
                            .icon(Lucide::ShieldAlert)
                            .on_click(act(&view, |this, w, cx| this.open_credentials_dialog(w, cx))),
                    );
                }
                let mut menu = menu
                    .item(
                        PopupMenuItem::new(t!("Sync now"))
                            .icon(Lucide::RefreshCw)
                            .disabled(busy)
                            .on_click(act(&view, |this, w, cx| this.sync_now(Prefer::Merge, true, w, cx))),
                    )
                    .item(
                        PopupMenuItem::new(t!("Changes and history…"))
                            .icon(Lucide::FolderGit2)
                            .on_click(act(&view, |this, w, cx| this.open_repo_panel(w, cx))),
                    )
                    .separator()
                    .label(t!("Branches"));
                for b in &branches {
                    let name = b.clone();
                    menu = menu.item(
                        PopupMenuItem::new(b.clone())
                            .checked(*b == current)
                            .on_click(act(&view, move |this, w, cx| {
                                if this.spaces.active().git.as_ref().is_some_and(|g| g.branch != name) {
                                    this.switch_branch(name.clone(), w, cx);
                                }
                            })),
                    );
                }
                menu.item(
                    PopupMenuItem::new(t!("New branch…"))
                        .icon(Lucide::GitBranchPlus)
                        .on_click(act(&view, |this, w, cx| this.open_new_branch_dialog(w, cx))),
                )
                .separator()
                .item(
                    PopupMenuItem::new(t!("Repo settings…"))
                        .icon(Lucide::Settings2)
                        .on_click(act(&view, |this, w, cx| this.open_git_dialog(w, cx))),
                )
            })
    }
}
