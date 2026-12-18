//! The repo panel of a synced space: what changed here and in the repo,
//! request by request, the commit message, the branch and the history.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Placement, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    input::{Input, Textarea},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::gitsync::{self, Content, Prefer, SyncError};
use reqster_core::repo_changes::{self, Change, ChangeKind, What};
use reqster_core::{spaces, t};

use crate::app::*;
use crate::ui::act;

type Cx<'a> = Context<'a, Reqster>;

/// Longest value shown in a change before it is cut.
const VALUE_MAX: usize = 160;

impl Reqster {
    /// Opens the panel of the active space's repo, or the dialog to connect
    /// one when the space has none.
    pub fn open_repo_panel(&mut self, window: &mut Window, cx: &mut Cx) {
        let connected = self.spaces.active().git.as_ref().is_some_and(|g| !g.remote.trim().is_empty());
        if !connected {
            self.open_git_dialog(window, cx);
            return;
        }
        self.sync.panel = true;
        let view = cx.entity().downgrade();
        let on_close = view.clone();
        window.open_sheet_at(Placement::Right, cx, move |sheet, window, cx| {
            let Some(this) = view.upgrade() else { return sheet };
            let (title, body, footer) = this.update(cx, |this, cx| {
                (
                    this.render_repo_title(cx).into_any_element(),
                    this.render_repo_body(window, cx).into_any_element(),
                    this.render_repo_footer(cx).map(|f| f.into_any_element()),
                )
            });
            let on_close = on_close.clone();
            sheet
                .size(px(470.))
                .title(title)
                .child(body)
                .when_some(footer, |s, f| s.footer(f))
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |this, cx| {
                        this.sync.panel = false;
                        cx.notify();
                    });
                })
        });
        self.peek_repo(window, cx);
    }

    /// Reads the repo's state (fetching first) without changing anything.
    pub fn peek_repo(&mut self, window: &mut Window, cx: &mut Cx) {
        let space = self.spaces.active().clone();
        let Some(cfg) = space.git.clone().filter(|g| !g.remote.trim().is_empty()) else { return };
        if self.sync.peeking || self.sync.running {
            return;
        }
        self.sync.peeking = true;
        let local = Content::from_workspace(&self.ws);
        let dir = space.repo_dir();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn_blocking(move || {
            let _ = tx.send(gitsync::status(&dir, &cfg, &local));
        });
        cx.notify();
        let id = space.id;
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await.unwrap_or_else(|_| Err(SyncError::Other(t!("The sync was interrupted.").into())));
            let _ = this.update_in(cx, |this, window, cx| {
                this.sync.peeking = false;
                if this.spaces.active == id {
                    match res {
                        Ok(st) => {
                            this.sync.status = Some(st);
                            this.sync.stamp += 1;
                            this.sync.peek_error = None;
                        }
                        Err(e) => this.sync.peek_error = Some(e.to_string()),
                    }
                }
                if std::mem::take(&mut this.sync.again) && !this.sync.conflict {
                    this.sync_now(Prefer::Merge, false, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What was last synced: the base to tell local changes from.
    fn repo_base(&self) -> Content {
        if let Some(st) = &self.sync.status {
            return st.base.clone().unwrap_or_default();
        }
        self.sync.synced.clone().unwrap_or_default()
    }

    /// Changes made here that are not in the repo yet.
    pub fn local_changes(&self) -> Vec<Change> {
        repo_changes::diff(&self.repo_base(), &Content::from_workspace(&self.ws))
    }

    fn incoming_changes(&self) -> Vec<Change> {
        match &self.sync.status {
            Some(st) if st.incoming > 0 => {
                repo_changes::diff(&st.base.clone().unwrap_or_default(), &st.upstream.clone().unwrap_or_default())
            }
            _ => vec![],
        }
    }

    /// Uploads with the written message, or the suggested one.
    fn repo_commit(&mut self, window: &mut Window, cx: &mut Cx) {
        let msg = self.repo_msg.read(cx).value().trim().to_string();
        self.sync.next_message = (!msg.is_empty()).then_some(msg);
        self.sync_now(Prefer::Merge, true, window, cx);
    }

    fn ask_discard(&mut self, ch: Change, window: &mut Window, cx: &mut Cx) {
        let what = match (ch.kind, ch.what) {
            (ChangeKind::Added, What::Folder) => t!("The folder and the new requests in it are deleted.").to_string(),
            (ChangeKind::Added, _) => t!("It is deleted, since it is not in the repo.").to_string(),
            (ChangeKind::Removed, _) => t!("It comes back as it is in the repo.").to_string(),
            (ChangeKind::Modified, _) => t!("It goes back to how it is in the repo.").to_string(),
        };
        let space = self.spaces.active;
        crate::ui_help::confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            t!("Discard the changes to '{name}'?", name = ch.name),
            what.into(),
            t!("Discard"),
            move |this, w, cx| {
                if this.spaces.active == space {
                    this.discard_change(&ch, w, cx);
                }
            },
        );
    }

    fn discard_change(&mut self, ch: &Change, window: &mut Window, cx: &mut Cx) {
        let now = Content::from_workspace(&self.ws);
        let back = repo_changes::discard(&now, &self.repo_base(), ch);
        self.ws.collections = back.collections;
        self.ws.environments = back.environments;
        self.ws.globals = back.globals;
        if self.ws.active_environment.is_some_and(|id| !self.ws.environments.iter().any(|e| e.id == id)) {
            self.ws.active_environment = None;
        }
        // Open tabs of a request that went back show the repo's version.
        if let (What::Request, Some(cid)) = (ch.what, ch.coll) {
            let saved = self.ws.collection(cid).and_then(|c| c.find(ch.id)).cloned();
            for tab in self.tabs.iter_mut() {
                if tab.coll == Some(cid) && tab.req.id == ch.id && !tab.dirty {
                    if let Some(reqster_core::model::Item::Request(r)) = &saved {
                        tab.req = r.clone();
                    }
                }
            }
            self.load_editors(window, cx);
        }
        self.persist();
        window.toast(t!("Change discarded."), cx);
        cx.notify();
    }

    pub(crate) fn switch_branch(&mut self, branch: String, window: &mut Window, cx: &mut Cx) {
        if !self.local_changes().is_empty() {
            window.toast(t!("Upload or discard your changes before switching branches."), cx);
            return;
        }
        if self.sync.running || self.sync.peeking {
            window.toast(t!("Wait for the sync to finish."), cx);
            return;
        }
        let id = self.spaces.active;
        if let Some(g) = self.spaces.get_mut(id).and_then(|e| e.git.as_mut()) {
            g.branch = branch;
            g.base = None;
            g.last_error = None;
        }
        let _ = spaces::save_index(&self.spaces);
        self.sync.status = None;
        self.sync.synced = None;
        self.sync.stamp += 1;
        self.sync.conflict = false;
        self.sync_now(Prefer::Remote, true, window, cx);
    }

    pub(crate) fn open_new_branch_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        self.dlg_name.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        let accept: EnterAction = Rc::new(|this: &mut Reqster, window: &mut Window, cx: &mut Context<Reqster>| {
            let name = this.dlg_name.read(cx).value().trim().to_string();
            if name.is_empty() || name.contains(char::is_whitespace) || name.starts_with('-') || name.contains("..") {
                window.toast(t!("That branch name is not valid."), cx);
                return false;
            }
            if this.sync.running || this.sync.peeking {
                window.toast(t!("Wait for the sync to finish."), cx);
                return false;
            }
            let id = this.spaces.active;
            if let Some(g) = this.spaces.get_mut(id).and_then(|e| e.git.as_mut()) {
                g.branch = name;
                g.last_error = None;
            }
            let _ = spaces::save_index(&this.spaces);
            this.sync.conflict = false;
            this.sync_now(Prefer::Merge, true, window, cx);
            true
        });
        self.dlg_enter = Some(accept.clone());
        let view = cx.entity().downgrade();
        let name = self.dlg_name.clone();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let f = accept.clone();
            d.title(t!("New branch"))
                .w(px(400.))
                .child(
                    v_flex()
                        .gap_1()
                        .child(crate::ui::field_label(t!("Name"), cx))
                        .child(Input::new(&name))
                        .child(
                            div()
                                .pt_1()
                                .text_meta()
                                .text_color(cx.theme().muted_foreground)
                                .child(t!("It starts from what you have now.")),
                        ),
                )
                .footer(crate::ui::footer(&view, t!("Create"), move |this, w, cx| f(this, w, cx)))
        });
    }

    // ------------------------------------------------------------- render

    fn render_repo_title(&self, cx: &mut Cx) -> impl IntoElement {
        let space = self.spaces.active();
        let remote = space.git.as_ref().map(|g| short_remote(&g.remote)).unwrap_or_default();
        h_flex()
            .gap_2()
            .min_w_0()
            .child(Icon::new(Lucide::FolderGit2).small().text_color(cx.theme().muted_foreground))
            .child(
                v_flex()
                    .min_w_0()
                    .child(div().text_title().child(space.name.clone()))
                    .child(div().text_meta().font_weight(FontWeight::NORMAL).text_color(cx.theme().muted_foreground).truncate().child(remote)),
            )
    }

    fn render_repo_body(&mut self, _window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme().clone();
        let git = self.spaces.active().git.clone().unwrap_or_default();
        let busy = self.sync.running || self.sync.peeking;
        let branches: Vec<String> = match &self.sync.status {
            Some(st) => st.branches.clone(),
            None => vec![git.branch.clone()],
        };
        let current = git.branch.clone();

        // Branch, refresh and settings.
        let bar = h_flex()
            .gap_1()
            .pt_1()
            .child(
                crate::ui::btn("repo-branch")
                    .icon(Lucide::GitBranch)
                    .label(current.clone())
                    .small()
                    .outline()
                    .dropdown_caret(true)
                    .tooltip(t!("Branch"))
                    .dropdown_menu({
                        let view = view.clone();
                        move |menu, _, _| {
                            let mut menu = menu.label(t!("Branches in the repo"));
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
                            menu.separator().item(
                                PopupMenuItem::new(t!("New branch…"))
                                    .icon(Lucide::GitBranchPlus)
                                    .on_click(act(&view, |this, w, cx| this.open_new_branch_dialog(w, cx))),
                            )
                        }
                    }),
            )
            .child(div().flex_1())
            .child(
                crate::ui::btn("repo-refresh")
                    .icon(Lucide::RefreshCw)
                    .small()
                    .ghost()
                    .loading(self.sync.peeking)
                    .disabled(busy)
                    .tooltip(t!("Check the repo"))
                    .on_click(act(&view, |this, w, cx| this.peek_repo(w, cx))),
            )
            .child(
                crate::ui::btn("repo-settings")
                    .icon(Lucide::Settings2)
                    .small()
                    .ghost()
                    .tooltip(t!("Repo settings"))
                    .on_click(act(&view, |this, w, cx| this.open_git_dialog(w, cx))),
            );

        let local = self.local_changes();
        let incoming = self.incoming_changes();
        let commits = self.sync.status.as_ref().map(|s| s.incoming).unwrap_or(0);

        // One line on where things stand.
        let (status_color, status_text): (Hsla, String) = if self.sync.running {
            (theme.muted_foreground, t!("Syncing…").into())
        } else if let Some(err) = &self.sync.peek_error {
            (theme.danger, err.clone())
        } else if let Some(err) = &git.last_error {
            (theme.danger, err.clone())
        } else if let Some(off) = self.sync.status.as_ref().and_then(|s| s.offline.clone()) {
            (theme.warning, t!("Could not reach the repo, so this is what it had last time. {err}", err = off))
        } else if self.sync.status.is_none() {
            (theme.muted_foreground, t!("Checking the repo…").into())
        } else if local.is_empty() && commits == 0 {
            let when = git.last_sync.map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
            (theme.muted_foreground, if when.is_empty() { t!("Up to date.").into() } else { t!("Up to date. Last sync at {time}.", time = when) })
        } else {
            let mut parts = vec![];
            if !local.is_empty() {
                parts.push(if local.len() == 1 { t!("1 change to upload").to_string() } else { t!("{n} changes to upload", n = local.len()) });
            }
            if commits > 0 {
                parts.push(if commits == 1 { t!("1 commit to pull").to_string() } else { t!("{n} commits to pull", n = commits) });
            }
            (theme.foreground, parts.join(" · "))
        };
        let status = div().text_meta().text_color(status_color).child(status_text);

        let conflict = self.sync.conflict.then(|| {
            h_flex()
                .gap_2()
                .child(
                    crate::ui::btn("repo-mine")
                        .label(t!("Keep mine"))
                        .small()
                        .outline()
                        .disabled(busy)
                        .on_click(act(&view, |this, w, cx| this.sync_now(Prefer::Local, true, w, cx))),
                )
                .child(
                    crate::ui::btn("repo-theirs")
                        .label(t!("Take the repo's"))
                        .small()
                        .outline()
                        .disabled(busy)
                        .on_click(act(&view, |this, w, cx| {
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
                )
        });

        // Changes or history.
        let history = self.sync.history;
        let n_hist = self.sync.status.as_ref().map(|s| s.log.len()).unwrap_or(0);
        let switch = {
            let labels = [
                if local.is_empty() { t!("Changes").to_string() } else { format!("{} ({})", t!("Changes"), local.len()) },
                t!("History").to_string(),
            ];
            let mut row = h_flex().p(px(2.)).gap(px(2.)).rounded(px(5.)).bg(theme.tab_bar_segmented);
            for (ix, label) in labels.into_iter().enumerate() {
                let on = (ix == 1) == history;
                row = row.child(
                    h_flex()
                        .id(("repo-view", ix))
                        .flex_1()
                        .h(px(22.))
                        .justify_center()
                        .rounded(px(5.))
                        .text_meta()
                        .font_weight(if on { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if on { theme.tab_active_foreground } else { theme.muted_foreground })
                        .when(on, |d| d.bg(theme.background).shadow_xs())
                        .when(!on, |d| d.cursor_pointer())
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.sync.history = ix == 1;
                            cx.notify();
                        })),
                );
            }
            row
        };

        let mut body = v_flex().gap_3().pb_3().child(bar).child(v_flex().gap_2().child(status).children(conflict)).child(switch);
        if history {
            body = body.child(self.render_repo_history(n_hist, cx));
        } else {
            if local.is_empty() {
                body = body.child(
                    div()
                        .py_4()
                        .text_body()
                        .text_color(theme.muted_foreground)
                        .child(t!("Nothing to upload. What you change in this space shows up here.")),
                );
            } else {
                body = body.child(self.render_changes("local", &local, true, cx));
            }
            if !incoming.is_empty() {
                let title = if commits == 1 { t!("From the repo: 1 commit").to_string() } else { t!("From the repo: {n} commits", n = commits) };
                body = body.child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_1p5()
                                .text_meta()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_foreground)
                                .child(Icon::new(Lucide::CloudDownload).xsmall())
                                .child(title),
                        )
                        .child(self.render_changes("incoming", &incoming, false, cx)),
                );
            }
        }
        body
    }

    /// Changes grouped by collection, each one opening to show what changed.
    fn render_changes(&self, id: &'static str, changes: &[Change], local: bool, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        // Groups in the order they first show up.
        let mut groups: Vec<(String, Vec<&Change>)> = vec![];
        for ch in changes {
            let group = match ch.what {
                What::Environment | What::Globals => t!("Environments").to_string(),
                What::Collection => ch.name.clone(),
                _ => ch.place.split(" / ").next().unwrap_or("").to_string(),
            };
            match groups.iter_mut().find(|(g, _)| *g == group) {
                Some((_, v)) => v.push(ch),
                None => groups.push((group, vec![ch])),
            }
        }
        let mut list = v_flex().gap_2();
        for (gix, (group, items)) in groups.into_iter().enumerate() {
            let env = items.iter().all(|c| matches!(c.what, What::Environment | What::Globals));
            let mut block = v_flex().child(
                h_flex()
                    .gap_1p5()
                    .px_1()
                    .pb_0p5()
                    .text_meta()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(Icon::new(if env { Lucide::Layers } else { Lucide::FolderOpen }).xsmall())
                    .child(group),
            );
            for (ix, ch) in items.into_iter().enumerate() {
                block = block.child(self.render_change(id, gix * 1000 + ix, ch, local, cx));
            }
            list = list.child(block);
        }
        list
    }

    fn render_change(&self, id: &'static str, ix: usize, ch: &Change, local: bool, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let key = (!local, ch.id);
        let open = self.sync.rows.contains(&key);
        let can_open = !ch.lines.is_empty();
        let (pill, pill_color) = match ch.kind {
            ChangeKind::Added => (t!("New"), crate::palette::green()),
            ChangeKind::Modified => (t!("Edited"), crate::palette::blue()),
            ChangeKind::Removed => (t!("Deleted"), crate::palette::red()),
        };
        let group = SharedString::from(format!("repo-{id}-{ix}"));
        let badge: Option<AnyElement> = match (ch.what, ch.method, ch.req_kind) {
            (What::Request, Some(m), Some(k)) => {
                let (label, color) = crate::ui::kind_badge(k, m);
                Some(
                    div()
                        .w(crate::palette::badge_w(36.))
                        .flex_none()
                        .text_meta()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(label)
                        .into_any_element(),
                )
            }
            (What::Folder, ..) => Some(Icon::new(Lucide::Folder).xsmall().text_color(theme.muted_foreground).into_any_element()),
            (What::Collection, ..) => Some(Icon::new(Lucide::Library).xsmall().text_color(theme.muted_foreground).into_any_element()),
            (What::Environment, ..) | (What::Globals, ..) => {
                Some(Icon::new(Lucide::Globe).xsmall().text_color(theme.muted_foreground).into_any_element())
            }
            _ => None,
        };
        // Folders inside the collection, after the name.
        let sub = ch.place.split_once(" / ").map(|(_, rest)| rest.to_string()).filter(|_| ch.what != What::Collection);
        let removed = ch.kind == ChangeKind::Removed;
        let discard = local.then(|| {
            let c = ch.clone();
            div().flex_none().invisible().group_hover(group.clone(), |d| d.visible()).child(
                crate::ui::btn(SharedString::from(format!("{group}-undo")))
                    .icon(Lucide::Undo2)
                    .xsmall()
                    .custom(crate::ui::danger_ghost(cx))
                    .tooltip(t!("Discard this change"))
                    .on_click(cx.listener(move |this, _, w, cx| this.ask_discard(c.clone(), w, cx))),
            )
        });
        let row = h_flex()
            .id(group.clone())
            .group(group.clone())
            .h(px(26.))
            .px_1()
            .gap_2()
            .rounded_sm()
            .hover(|d| d.bg(theme.list_hover))
            .when(can_open, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if !this.sync.rows.remove(&key) {
                        this.sync.rows.insert(key);
                    }
                    cx.notify();
                }))
            })
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .when(can_open, |d| {
                        d.child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).xsmall().text_color(theme.muted_foreground))
                    }),
            )
            .children(badge)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        div()
                            .text_body()
                            .truncate()
                            .when(removed, |d| d.line_through().text_color(theme.muted_foreground))
                            .child(ch.name.clone()),
                    )
                    .when_some(sub, |d, s| d.child(div().text_meta().text_color(theme.muted_foreground).truncate().child(s))),
            )
            .children(discard)
            .child(
                div()
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(4.))
                    .bg(pill_color.opacity(0.14))
                    .text_meta()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(pill_color)
                    .child(pill),
            );
        let details = open.then(|| {
            let mono = theme.mono_font_family.clone();
            let mut d = v_flex().ml(px(24.)).mb_1().pl_2().gap_1().border_l_1().border_color(theme.border);
            for l in &ch.lines {
                let mut entry = v_flex().gap_0p5().child(div().text_meta().text_color(theme.muted_foreground).child(l.field.clone()));
                if let Some(b) = &l.before {
                    entry = entry.child(value_line("−", b, crate::palette::red(), mono.clone()));
                }
                if let Some(a) = &l.after {
                    entry = entry.child(value_line("+", a, crate::palette::green(), mono.clone()));
                }
                d = d.child(entry);
            }
            d
        });
        v_flex().child(row).children(details)
    }

    fn render_repo_history(&self, n: usize, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(st) = &self.sync.status else {
            return v_flex().child(div().py_4().text_body().text_color(theme.muted_foreground).child(t!("Checking the repo…")));
        };
        if n == 0 {
            return v_flex().child(div().py_4().text_body().text_color(theme.muted_foreground).child(t!("The branch has no commits yet.")));
        }
        let base = self.spaces.active().git.as_ref().and_then(|g| g.base.clone());
        let mut list = v_flex();
        for (ix, c) in st.log.iter().enumerate() {
            let pending = ix < st.incoming;
            let here = base.as_deref() == Some(c.hash.as_str());
            let short: String = c.hash.chars().take(7).collect();
            let full = c.hash.clone();
            let dot = if pending { theme.warning } else if here { theme.primary } else { theme.muted_foreground.opacity(0.6) };
            let (first, last) = (ix == 0, ix + 1 == st.log.len());
            // The dots sit on one line, like a timeline of the branch.
            let rail = (!(first && last)).then(|| {
                let l = div().absolute().left(px(4.)).w(px(1.)).bg(theme.muted_foreground.opacity(0.3));
                if first {
                    l.top(px(14.)).bottom_0()
                } else if last {
                    l.top_0().h(px(14.))
                } else {
                    l.top_0().bottom_0()
                }
            });
            list = list.child(
                h_flex()
                    .items_stretch()
                    .gap_2p5()
                    .px_1()
                    .child(
                        div().relative().flex_none().w(px(9.)).children(rail).child(
                            // Filled where this space is.
                            div()
                                .absolute()
                                .top(px(10.))
                                .size(px(9.))
                                .rounded_full()
                                .border_2()
                                .border_color(dot)
                                .bg(if here { dot } else { theme.background }),
                        ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .py_1p5()
                            .gap_0p5()
                            .child(div().text_body().truncate().child(c.subject.clone()))
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .text_meta()
                                    .text_color(theme.muted_foreground)
                                    .child(c.author.clone())
                                    .child("·")
                                    .child(ago(c.time))
                                    .when(pending, |d| d.child("·").child(div().text_color(theme.warning).child(t!("not pulled yet"))))
                                    .when(here, |d| d.child("·").child(div().text_color(theme.primary).child(t!("you are here")))),
                            ),
                    )
                    .child(
                        div()
                            .id(("repo-hash", ix))
                            .flex_none()
                            .mt(px(6.))
                            .self_start()
                            .px_1()
                            .rounded_sm()
                            .font_family(theme.mono_font_family.clone())
                            .text_meta()
                            .text_color(theme.muted_foreground)
                            .cursor_pointer()
                            .hover(|d| d.bg(theme.list_hover).text_color(theme.foreground))
                            .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Copy the full hash")).build(w, cx))
                            .on_click(move |_, w, cx| crate::ui::copy_text(full.clone(), t!("Hash copied.").into(), w, cx))
                            .child(short),
                    ),
            );
        }
        list
    }

    /// Message and the button that uploads and pulls, pinned at the bottom.
    fn render_repo_footer(&self, cx: &mut Cx) -> Option<impl IntoElement> {
        if self.sync.history {
            return None;
        }
        let theme = cx.theme().clone();
        let local = self.local_changes();
        let commits = self.sync.status.as_ref().map(|s| s.incoming).unwrap_or(0);
        let busy = self.sync.running || self.sync.peeking;
        let git = self.spaces.active().git.clone().unwrap_or_default();
        let suggested = repo_changes::message(&git.message, &local, &self.spaces.active().name, chrono::Local::now());
        let (icon, label) = match (local.is_empty(), commits > 0) {
            (false, true) => (Lucide::RefreshCw, t!("Upload and pull").to_string()),
            (false, false) => (Lucide::CloudUpload, if local.len() == 1 { t!("Upload 1 change").to_string() } else { t!("Upload {n} changes", n = local.len()) }),
            (true, true) => (Lucide::CloudDownload, if commits == 1 { t!("Pull 1 commit").to_string() } else { t!("Pull {n} commits", n = commits) }),
            (true, false) => (Lucide::RefreshCw, t!("Sync now").to_string()),
        };
        let view = cx.entity().downgrade();
        Some(
            v_flex()
                .w_full()
                .gap_1p5()
                .when(!local.is_empty(), |d| {
                    d.child(Textarea::new(&self.repo_msg).h(px(64.)))
                        .child(
                            div()
                                .text_meta()
                                .text_color(theme.muted_foreground)
                                .truncate()
                                .child(t!("Empty: {message}", message = suggested)),
                        )
                })
                .child(
                    h_flex().justify_end().child(
                        crate::ui::btn("repo-go")
                            .icon(icon)
                            .label(label)
                            .primary()
                            .loading(self.sync.running)
                            .disabled(busy)
                            .on_click(act(&view, |this, w, cx| this.repo_commit(w, cx))),
                    ),
                ),
        )
    }
}

fn value_line(sign: &'static str, value: &str, color: Hsla, mono: SharedString) -> impl IntoElement {
    let mut v: String = value.replace(['\n', '\r'], " ");
    if v.chars().count() > VALUE_MAX {
        v = v.chars().take(VALUE_MAX).collect::<String>() + "…";
    }
    h_flex()
        .items_start()
        .gap_1p5()
        .px_1()
        .rounded(px(3.))
        .bg(color.opacity(0.08))
        .text_meta()
        .font_family(mono)
        .child(div().flex_none().text_color(color).child(sign))
        .child(div().flex_1().min_w_0().child(v))
}

/// The repo address without the scheme and `.git`, for the title.
fn short_remote(remote: &str) -> String {
    let r = remote.trim();
    let r = r.split_once("://").map(|(_, rest)| rest).unwrap_or(r);
    let r = r.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(r);
    r.trim_end_matches('/').trim_end_matches(".git").to_string()
}

/// How long ago a commit was made.
fn ago(time: i64) -> String {
    let s = (chrono::Utc::now().timestamp() - time).max(0);
    match s {
        0..60 => t!("just now").to_string(),
        60..3600 => t!("{n} min ago", n = s / 60),
        3600..86400 => t!("{n} h ago", n = s / 3600),
        86400..604800 => t!("{n} d ago", n = s / 86400),
        _ => chrono::DateTime::from_timestamp(time, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y").to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::short_remote;

    #[test]
    fn shortens_repo_addresses() {
        assert_eq!(short_remote("https://github.com/acme/apis.git"), "github.com/acme/apis");
        assert_eq!(short_remote("git@github.com:acme/apis.git"), "github.com:acme/apis");
        assert_eq!(short_remote("/srv/repos/apis/"), "/srv/repos/apis");
    }
}
