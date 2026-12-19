//! The local vault and the warning before credentials go to a Git repo.
//!
//! The vault dialog lists the secrets kept only on this computer; they are
//! used as `{{vault:name}}`. The credentials dialog shows what a synced space
//! would upload as it is, and moves it to the vault in one click.

use crate::toast::Toast as _;
use crate::palette::TextScale as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
    h_flex,
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::*;
use reqster_core::credentials::{self, Found};
use reqster_core::gitsync::{Content, Prefer};
use reqster_core::model::Item;
use reqster_core::vault;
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

/// Joins the secrets of the old local vault into the workspace as secret
/// global variables. Returns whether the workspace changed. Does nothing
/// while the vault cannot be opened, so nothing is lost.
pub fn fold_vault(ws: &mut reqster_core::model::Workspace) -> bool {
    let v = vault::global().read().unwrap_or_else(|e| e.into_inner());
    if v.error().is_some() {
        return false;
    }
    vault::fold_into(ws, v.secrets())
}

impl Reqster {
    /// Credentials the active space would upload to its repo as they are.
    pub fn credentials_in_space(&self) -> Vec<Found> {
        credentials::scan(&Content::from_workspace(&self.ws))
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
            window.toast(
                t!("Sync paused: this space has passwords or tokens written as they are. Click the shield to make them secret."),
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
            window.toast(t!("No credentials written as they are: everything can go to the repo."), cx);
            cx.notify();
            return;
        }
        let print = credentials::fingerprint(&found);
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let d = d.entrance(crate::ui::DIALOG_ENTRANCE);
            let theme = cx.theme();
            let (muted, border, mono, warning) = (theme.muted_foreground, theme.border, theme.mono_font_family.clone(), theme.warning);
            let count = if found.len() == 1 { t!("1 credential").to_string() } else { t!("{n} credentials", n = found.len()) };
            let mut list = v_flex();
            for f in &found {
                list = list.child(
                    h_flex()
                        .gap_3()
                        .py(px(6.))
                        .text_body()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(f.field.clone()))
                                .child(div().text_meta().text_color(muted).truncate().child(f.place.clone())),
                        )
                        .child(div().w(px(110.)).flex_none().font_family(mono.clone()).text_meta().text_color(muted).truncate().child(masked(&f.value)))
                        .child(
                            h_flex()
                                .w(px(230.))
                                .flex_none()
                                .gap_1()
                                .text_meta()
                                .child(gpui_kit::component::Icon::new(Lucide::Lock).xsmall().text_color(crate::palette::amber()))
                                .child(div().min_w_0().truncate().font_family(mono.clone()).child(if f.in_place {
                                    f.name.clone()
                                } else {
                                    format!("{{{{{}}}}}", f.name)
                                })),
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
                            div().text_body().child(t!(
                                "{count} would go to the Git repo as they are. Anyone who can read the repo could use them.",
                                count = count
                            )),
                        ),
                )
                .child(div().id("creds-list").max_h(px(320.)).overflow_y_scrollbar().pr_3().child(list))
                .child(field_label(t!("Each one becomes a secret variable: it stays on this computer and goes to the repo empty."), cx));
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
                        .icon(Lucide::Lock)
                        .label(t!("Make them secret and sync"))
                        .primary()
                        .on_click(act(&view, |this, w, cx| {
                            if this.make_credentials_secret(w, cx) {
                                w.close_dialog(cx);
                                this.sync_now(Prefer::Merge, true, w, cx);
                            }
                        })),
                );
            d.title(t!("Credentials in this space")).w(px(720.)).child(body).footer(footer)
        });
    }

    /// Turns the credentials of the space into secret variables. Open tabs
    /// without unsaved changes are updated too.
    pub fn make_credentials_secret(&mut self, window: &mut Window, cx: &mut Cx) -> bool {
        let mut content = Content::from_workspace(&self.ws);
        let moved = credentials::move_to_secrets(&mut content).len();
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
        let msg = if moved == 1 { t!("1 credential is now secret.").to_string() } else { t!("{n} credentials are now secret.", n = moved) };
        window.toast(msg, cx);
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
