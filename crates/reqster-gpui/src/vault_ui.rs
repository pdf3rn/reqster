//! The local vault and the warning before credentials go to a Git repo.
//!
//! The vault dialog lists the secrets kept only on this computer; they are
//! used as `{{vault:name}}`. The credentials dialog shows what a synced space
//! would upload as it is, and moves it to the vault in one click.

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::credentials::{self, Found};
use reqster_core::gitsync::{Content, Prefer};
use reqster_core::model::{Item, KeyValue};
use reqster_core::vault::{self, KeyPlace, Secret};
use reqster_core::t;

use crate::app::*;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// Shows a value with only its first and last characters.
pub fn masked(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= 8 {
        return "•".repeat(chars.len().max(4));
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}••••••{tail}")
}

impl Reqster {
    pub fn open_vault_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let rows: Vec<KeyValue> = {
            let mut v = vault::global().write().unwrap_or_else(|e| e.into_inner());
            v.reload();
            v.secrets()
                .iter()
                .map(|s| KeyValue { enabled: true, key: s.name.clone(), value: s.value.clone(), description: String::new(), secret: true })
                .collect()
        };
        self.vault_kv.update(cx, |e, cx| e.reset(&rows, window, cx));
        let view = cx.entity().downgrade();
        let kv = self.vault_kv.clone();
        window.open_dialog(cx, move |d, _, cx| {
            let (error, place) = {
                let v = vault::global().read().unwrap_or_else(|e| e.into_inner());
                (v.error().map(str::to_string), v.key_place())
            };
            let theme = cx.theme();
            let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
            let mut body = v_flex().gap_2().child(field_label(
                t!("Passwords, tokens and keys kept encrypted on this computer only. They never go to a Git repo. Use them as {{vault:name}} in the URL, headers, body or authorization."),
                cx,
            ));
            if let Some(err) = &error {
                body = body.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(danger.opacity(0.4))
                        .bg(danger.opacity(0.08))
                        .child(div().text_sm().text_color(danger).child(err.clone()))
                        .child(
                            h_flex().child(
                                crate::ui::btn("vault-new")
                                    .label(t!("Start a new vault"))
                                    .small()
                                    .outline()
                                    .on_click(act(&view, |_this, w, cx| {
                                        let v = cx.entity().downgrade();
                                        crate::ui_help::confirm_danger(
                                            v,
                                            w,
                                            cx,
                                            t!("Start a new vault?").into(),
                                            t!("The current vault is kept as a backup file, but this app cannot open it without its key.").into(),
                                            t!("Start"),
                                            |this, w, cx| this.start_new_vault(w, cx),
                                        );
                                    })),
                            ),
                        ),
                );
            }
            body = body.child(
                div()
                    .id("vault-kv")
                    .max_h(px(400.))
                    .overflow_y_scrollbar()
                    .pr_3()
                    .when(error.is_some(), |d| d.opacity(0.5))
                    .child(kv.clone()),
            );
            let place_text = match place {
                Some(KeyPlace::Keychain) => Some(t!("The key that opens it is in your system's keychain.")),
                Some(KeyPlace::File) => Some(t!("The key that opens it is in a file only your user can read, next to the vault.")),
                None => None,
            };
            if let Some(text) = place_text {
                body = body.child(
                    h_flex()
                        .gap_2()
                        .pt_2()
                        .border_t_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(muted)
                        .child(gpui_kit::component::Icon::new(Lucide::KeyRound).xsmall())
                        .child(text),
                );
            }
            let blocked = error.is_some();
            let view2 = view.clone();
            d.title(t!("Vault"))
                .w(px(760.))
                .child(body)
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .w_full()
                        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(crate::ui::btn("dlg-ok").label(t!("Save")).primary().disabled(blocked).on_click(move |_, w, cx| {
                            let close = view2.update(cx, |this, cx| this.save_vault(w, cx)).unwrap_or(true);
                            if close {
                                w.close_dialog(cx);
                            }
                        })),
                )
        });
    }

    fn save_vault(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        let rows = self.vault_kv.read(cx).rows(cx);
        let secrets: Vec<Secret> = rows
            .into_iter()
            .filter(|r| !r.key.trim().is_empty())
            .map(|r| Secret { name: r.key.trim().to_string(), value: r.value })
            .collect();
        let res = vault::global().write().unwrap_or_else(|e| e.into_inner()).save(secrets);
        match res {
            Ok(_) => {
                self.forget_palette_index();
                cx.notify();
                true
            }
            Err(e) => {
                window.push_notification(t!("Could not save the vault: {e}", e = e), cx);
                false
            }
        }
    }

    fn start_new_vault(&mut self, window: &mut Window, cx: &mut Cx) {
        let res = vault::global().write().unwrap_or_else(|e| e.into_inner()).start_over();
        window.close_dialog(cx);
        match res {
            Ok(()) => self.open_vault_dialog(window, cx),
            Err(e) => window.push_notification(t!("Could not start a new vault: {e}", e = e), cx),
        }
    }

    /// Credentials the active space would upload to its repo as they are.
    pub fn credentials_in_space(&self) -> Vec<Found> {
        let mut found = credentials::scan(&Content::from_workspace(&self.ws));
        let v = vault::global().read().unwrap_or_else(|e| e.into_inner());
        credentials::plan_names(&mut found, v.secrets());
        found
    }

    /// Checks the space before a sync. Returns false (and holds the sync)
    /// when it has credentials written as they are that were not allowed.
    pub fn sync_allowed(&mut self, loud: bool, window: &mut Window, cx: &mut Cx) -> bool {
        let found = self.credentials_in_space();
        if found.is_empty() {
            self.sync.held = 0;
            self.sync.allowed = None;
            return true;
        }
        if self.sync.allowed == Some(credentials::fingerprint(&found)) {
            self.sync.held = 0;
            return true;
        }
        let first = self.sync.held == 0;
        self.sync.held = found.len();
        if loud {
            self.open_credentials_dialog(window, cx);
        } else if first {
            window.push_notification(
                t!("Sync paused: this space has passwords or tokens written as they are. Click the shield to move them to the vault."),
                cx,
            );
        }
        cx.notify();
        false
    }

    pub fn open_credentials_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let found = self.credentials_in_space();
        if found.is_empty() {
            self.sync.held = 0;
            window.push_notification(t!("No credentials written as they are: everything can go to the repo."), cx);
            cx.notify();
            return;
        }
        let print = credentials::fingerprint(&found);
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let theme = cx.theme();
            let (muted, border, mono, warning) = (theme.muted_foreground, theme.border, theme.mono_font_family.clone(), theme.warning);
            let count = if found.len() == 1 { t!("1 credential").to_string() } else { t!("{n} credentials", n = found.len()) };
            let mut list = v_flex();
            for f in &found {
                list = list.child(
                    h_flex()
                        .gap_3()
                        .py(px(6.))
                        .text_sm()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(f.field.clone()))
                                .child(div().text_xs().text_color(muted).truncate().child(f.place.clone())),
                        )
                        .child(div().w(px(110.)).flex_none().font_family(mono.clone()).text_xs().text_color(muted).truncate().child(masked(&f.value)))
                        .child(
                            div()
                                .w(px(230.))
                                .flex_none()
                                .font_family(mono.clone())
                                .text_xs()
                                .truncate()
                                .child(format!("{{{{{}{}}}}}", vault::PREFIX, f.name)),
                        ),
                );
            }
            let body = v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(gpui_kit::component::Icon::new(Lucide::ShieldAlert).text_color(warning))
                        .child(
                            div().text_sm().child(t!(
                                "{count} would go to the Git repo as they are. Anyone who can read the repo could use them.",
                                count = count
                            )),
                        ),
                )
                .child(div().id("creds-list").max_h(px(320.)).overflow_y_scrollbar().pr_3().child(list))
                .child(field_label(
                    t!("Moving them keeps the values in this computer's vault and leaves {{vault:name}} in their place. On another computer, add the same names to its vault."),
                    cx,
                ));
            let footer = h_flex()
                .gap_2()
                .w_full()
                .child(
                    crate::ui::btn("creds-anyway")
                        .label(t!("Upload them anyway"))
                        .ghost()
                        .on_click(act(&view, move |this, w, cx| {
                            w.close_dialog(cx);
                            this.sync.allowed = Some(print);
                            this.sync.held = 0;
                            this.sync_now(Prefer::Merge, true, w, cx);
                        })),
                )
                .child(div().flex_1())
                .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(|_, w, cx| w.close_dialog(cx)))
                .child(
                    crate::ui::btn("creds-move")
                        .icon(Lucide::LockKeyhole)
                        .label(t!("Move to the vault and sync"))
                        .primary()
                        .on_click(act(&view, |this, w, cx| {
                            if this.move_credentials_to_vault(w, cx) {
                                w.close_dialog(cx);
                                this.sync_now(Prefer::Merge, true, w, cx);
                            }
                        })),
                );
            d.title(t!("Credentials in this space")).w(px(720.)).child(body).footer(footer)
        });
    }

    /// Moves the credentials of the space to the vault. Open tabs without
    /// unsaved changes are updated too.
    pub fn move_credentials_to_vault(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        let mut content = Content::from_workspace(&self.ws);
        let res = {
            let mut v = vault::global().write().unwrap_or_else(|e| e.into_inner());
            credentials::move_to_vault(&mut content, &mut v)
        };
        let moved = match res {
            Ok(n) => n,
            Err(e) => {
                window.push_notification(t!("Could not save them in the vault: {e}", e = e), cx);
                return false;
            }
        };
        self.ws.collections = content.collections;
        self.ws.environments = content.environments;
        self.ws.globals = content.globals;
        for tab in &mut self.tabs {
            if tab.dirty {
                continue;
            }
            let Some(cid) = tab.coll else { continue };
            if let Some(Item::Request(r)) = self.ws.collections.iter().find(|c| c.id == cid).and_then(|c| c.find(tab.req.id)) {
                tab.req = r.clone();
            }
        }
        self.persist();
        self.load_editors(window, cx);
        self.sync.held = 0;
        self.sync.allowed = None;
        let msg = if moved == 1 { t!("1 credential moved to the vault.").to_string() } else { t!("{n} credentials moved to the vault.", n = moved) };
        window.push_notification(msg, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::masked;

    #[test]
    fn masks_values() {
        assert_eq!(masked("abc"), "••••");
        assert_eq!(masked("sk_live_123456789"), "sk_••••••89");
    }
}
