//! Authorization tab: kinds, fields and requesting OAuth 2.0 tokens.

use crate::palette::TextScale as _;
use reqster_core::i18n::tr;
use reqster_core::{
    AUTH_FIELD_LABELS, ApiKeyLocation, Auth, OAuth2, OAuth2ClientAuth, OAuth2Grant, VarScope, oauth2, t, tk,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit::assets::IconName as Lucide;

use crate::app::Reqster;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// Authorization of a collection or folder being edited in its dialog.
/// While it exists, the panel and its fields work on it.
pub struct AuthTarget {
    pub cid: uuid::Uuid,
    pub folder: Option<uuid::Uuid>,
    pub auth: Auth,
}

/// Names in the kinds menu, in `auth_index` order. They are translation keys.
const AUTH_LABELS: [&str; 8] = [
    tk!("Inherit from parent"),
    tk!("No auth"),
    "Bearer Token",
    "Basic Auth",
    "API Key",
    "OAuth 2.0",
    "Digest Auth",
    "AWS Signature",
];

fn auth_index(a: &Auth) -> usize {
    match a {
        Auth::Inherit => 0,
        Auth::None => 1,
        Auth::Bearer { .. } => 2,
        Auth::Basic { .. } => 3,
        Auth::ApiKey { .. } => 4,
        Auth::OAuth2(_) => 5,
        Auth::Digest { .. } => 6,
        Auth::AwsSigV4 { .. } => 7,
    }
}

fn placeholder(id: &str) -> &'static str {
    match id {
        "token" => "Token",
        "username" => t!("Username"),
        "password" => t!("Password"),
        "key" => t!("Name (e.g. X-API-Key)"),
        "value" => t!("Value"),
        "auth_url" => "https://provider.com/oauth/authorize",
        "token_url" => "https://provider.com/oauth/token",
        "client_id" => t!("Client id"),
        "client_secret" => t!("Client secret"),
        "scope" => t!("E.g. read write (optional)"),
        "redirect_uri" => OAuth2::DEFAULT_REDIRECT,
        "header_prefix" => "Bearer",
        "access_token" => t!("Filled in when the token is obtained"),
        "refresh_token" => t!("Optional"),
        "access_key" => "AKIA…",
        "secret_key" => "Secret access key",
        "region" => "us-east-1",
        "service" => t!("E.g. execute-api, s3, lambda"),
        "session_token" => t!("Optional (temporary credentials)"),
        _ => "",
    }
}

fn masked(id: &str) -> bool {
    matches!(id, "password" | "client_secret" | "secret_key" | "session_token" | "access_token" | "refresh_token")
}

/// Creates a text field for each authorization value.
pub fn auth_inputs(window: &mut Window, cx: &mut App) -> Vec<(&'static str, Entity<InputState>)> {
    AUTH_FIELD_LABELS
        .iter()
        .map(|(id, _)| {
            let ph = placeholder(id);
            let mask = masked(id);
            (*id, cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(mask)))
        })
        .collect()
}

fn label_of(id: &str) -> &'static str {
    AUTH_FIELD_LABELS.iter().find(|(i, _)| *i == id).map(|(_, l)| tr(*l)).unwrap_or("")
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// "expires in 58 min", "expired 3 h ago"...
fn expiry_text(exp: Option<i64>) -> String {
    let Some(at) = exp else {
        return t!("no expiry given").into();
    };
    let d = at - now_secs();
    let txt = |s: i64| {
        if s < 90 {
            format!("{s} s")
        } else if s < 90 * 60 {
            format!("{} min", s / 60)
        } else if s < 48 * 3600 {
            format!("{} h", s / 3600)
        } else {
            t!("{n} days", n = s / 86400)
        }
    };
    if d >= 0 {
        t!("expires in {time}", time = txt(d))
    } else {
        t!("expired {time} ago", time = txt(-d))
    }
}

impl Reqster {
    /// Authorization shown by the fields: the open dialog's or the tab's.
    pub(crate) fn cur_auth(&self) -> &Auth {
        match &self.auth_target {
            Some(t) => &t.auth,
            None => &self.tab().req.auth,
        }
    }

    /// Changes the authorization shown by the fields. `f` returns whether
    /// something changed, to mark the tab as modified.
    pub(crate) fn with_auth(&mut self, f: impl FnOnce(&mut Auth) -> bool) {
        match &mut self.auth_target {
            Some(t) => {
                f(&mut t.auth);
            }
            None => {
                let t = self.tab_mut();
                if f(&mut t.req.auth) {
                    t.dirty = true;
                }
            }
        }
    }

    fn auth_input(&self, id: &str) -> Entity<InputState> {
        self.auth_inputs.iter().find(|(i, _)| *i == id).map(|(_, e)| e.clone()).expect("authorization field")
    }

    /// Copies the tab's authorization values into the fields.
    pub fn load_auth_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auth = self.cur_auth().clone();
        let fields = auth.text_fields();
        for (id, e) in self.auth_inputs.clone() {
            let v = fields.iter().find(|(i, _)| *i == id).map(|(_, v)| v.to_string()).unwrap_or_default();
            if e.read(cx).value() != v.as_str() {
                e.update(cx, |s, cx| s.set_value(v, window, cx));
            }
        }
    }

    /// Changes the kind; matching values (username, password...) carry over
    /// to the new kind.
    pub fn set_auth_kind(&mut self, kind: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut auth = match kind {
            0 => Auth::Inherit,
            1 => Auth::None,
            2 => Auth::Bearer { token: String::new() },
            3 => Auth::Basic { username: String::new(), password: String::new() },
            4 => Auth::ApiKey { key: String::new(), value: String::new(), location: ApiKeyLocation::Header },
            5 => Auth::OAuth2(OAuth2::default()),
            6 => Auth::Digest { username: String::new(), password: String::new() },
            _ => Auth::AwsSigV4 {
                access_key: String::new(),
                secret_key: String::new(),
                region: String::new(),
                service: String::new(),
                session_token: String::new(),
            },
        };
        if std::mem::discriminant(&auth) == std::mem::discriminant(self.cur_auth()) {
            return;
        }
        for (id, e) in &self.auth_inputs {
            let v = e.read(cx).value().to_string();
            if !v.is_empty() {
                if let Some(f) = auth.field_mut(id) {
                    *f = v;
                }
            }
        }
        self.with_auth(|a| {
            *a = auth;
            true
        });
        self.load_auth_editors(window, cx);
        cx.notify();
    }

    pub fn set_apikey_location(&mut self, loc: ApiKeyLocation, cx: &mut Context<Self>) {
        self.with_auth(|a| match a {
            Auth::ApiKey { location, .. } => {
                *location = loc;
                true
            }
            _ => false,
        });
        cx.notify();
    }

    fn edit_oauth(&mut self, f: impl FnOnce(&mut OAuth2), cx: &mut Context<Self>) {
        self.with_auth(|a| match a {
            Auth::OAuth2(o) => {
                f(o);
                true
            }
            _ => false,
        });
        cx.notify();
    }

    fn set_oauth_grant(&mut self, ix: usize, _w: &mut Window, cx: &mut Context<Self>) {
        self.edit_oauth(|o| o.grant = OAuth2Grant::ALL[ix], cx);
    }

    fn set_oauth_client_auth(&mut self, ix: usize, _w: &mut Window, cx: &mut Context<Self>) {
        self.edit_oauth(|o| o.client_auth = if ix == 0 { OAuth2ClientAuth::Header } else { OAuth2ClientAuth::Body }, cx);
    }

    /// OAuth 2.0 settings that apply to this tab: its own or the inherited
    /// ones, with their variable scope.
    fn oauth_config(&self) -> Option<(OAuth2, bool, VarScope)> {
        if let Some(t) = &self.auth_target {
            let auth = match &t.auth {
                Auth::Inherit => self.parent_auth_of_target(t)?,
                a => a.clone(),
            };
            let own = matches!(t.auth, Auth::OAuth2(_));
            return match auth {
                Auth::OAuth2(o) => Some((o, own, self.scope(Some(t.cid)))),
                _ => None,
            };
        }
        let t = self.tab();
        let own = matches!(t.req.auth, Auth::OAuth2(_));
        match self.effective_auth_for(&t.req, t.coll) {
            Auth::OAuth2(o) => Some((o, own, self.scope(t.coll))),
            _ => None,
        }
    }

    /// Requests a new token (opens the browser if needed). If the
    /// authorization belongs to the request, the token is stored in it.
    pub fn get_oauth_token(&mut self, refresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.oauth_busy {
            return;
        }
        let Some((cfg, own, scope)) = self.oauth_config() else {
            return;
        };
        let uid = self.tab().uid;
        // Collection or folder dialog: the token goes to its authorization.
        let target = self.auth_target.as_ref().map(|t| (t.cid, t.folder));
        let client = self.client.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let interactive = !refresh && !cfg.grant.is_automatic();
        self.rt.spawn(async move {
            let r = if refresh {
                client.oauth2_refresh(&cfg, &scope).await
            } else {
                client.oauth2_get_token(&cfg, &scope).await
            };
            let _ = tx.send(r);
        });
        self.oauth_busy = true;
        if interactive {
            window.push_notification(t!("The browser opened to sign in."), cx);
        }
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.oauth_busy = false;
                match res {
                    Ok(Ok(tok)) => {
                        if own && target.is_some() {
                            match &mut this.auth_target {
                                Some(t) if Some((t.cid, t.folder)) == target => {
                                    if let Auth::OAuth2(o) = &mut t.auth {
                                        oauth2::store(o, &tok);
                                    }
                                    this.load_auth_editors(window, cx);
                                    window.push_notification(t!("Token obtained. Click Save to keep it."), cx);
                                }
                                _ => window.push_notification(t!("Token obtained (valid while the app is open)."), cx),
                            }
                            cx.notify();
                            return;
                        }
                        if own {
                            if let Some(t) = this.tabs.iter_mut().find(|t| t.uid == uid) {
                                if let Auth::OAuth2(o) = &mut t.req.auth {
                                    oauth2::store(o, &tok);
                                    t.dirty = true;
                                }
                            }
                            if this.tab().uid == uid {
                                this.load_auth_editors(window, cx);
                            }
                        }
                        let msg = if own {
                            t!("Token obtained. Save the request to keep it.")
                        } else {
                            t!("Token obtained for the inherited authorization (valid while the app is open).")
                        };
                        window.push_notification(msg, cx);
                    }
                    Ok(Err(e)) => window.push_notification(e.to_string(), cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_oauth_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let coll = match &self.auth_target {
            Some(t) => Some(t.cid),
            None => self.tab().coll,
        };
        let scope = self.scope(coll);
        self.edit_oauth(
            |o| {
                oauth2::forget(o, &scope);
                o.access_token.clear();
                o.refresh_token.clear();
                o.expires_at = None;
            },
            cx,
        );
        self.load_auth_editors(window, cx);
    }

    fn field(&self, id: &'static str, cx: &mut Cx) -> Div {
        let input = Input::new(&self.auth_input(id)).small();
        v_flex()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(field_label(label_of(id), cx))
            .child(if masked(id) { input.mask_toggle() } else { input })
    }

    fn pair(&self, a: &'static str, b: &'static str, cx: &mut Cx) -> Div {
        h_flex().gap_3().items_start().child(self.field(a, cx)).child(self.field(b, cx))
    }

    /// Authorization the dialog's folder inherits (None for the collection).
    fn parent_auth_of_target(&self, t: &AuthTarget) -> Option<Auth> {
        let fid = t.folder?;
        self.ws.collection(t.cid).map(|c| c.parent_auth(fid))
    }

    /// The request's Authorization tab. While a collection or folder dialog
    /// is open, the fields belong to that dialog.
    pub(crate) fn render_request_auth(&mut self, cx: &mut Cx) -> AnyElement {
        if self.auth_target.is_some() {
            return div()
                .text_body()
                .text_color(cx.theme().muted_foreground)
                .child(t!("Editing the authorization of a collection or folder."))
                .into_any_element();
        }
        self.render_auth_panel(cx).into_any_element()
    }

    pub(crate) fn render_auth_panel(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let view2 = view.clone();
        let editing = self.auth_target.as_ref().map(|t| (t.cid, t.folder));
        let auth = self.cur_auth().clone();
        let (parent, parent_from) = match &self.auth_target {
            Some(t) => (self.parent_auth_of_target(t).unwrap_or(Auth::None), None),
            None => {
                let (coll, rid) = (self.tab().coll, self.tab().req.id);
                let parent = coll.and_then(|c| self.ws.collection(c)).map(|c| c.parent_auth(rid)).unwrap_or(Auth::None);
                (parent, coll.and_then(|c| self.auth_source(c, rid)))
            }
        };
        // The collection has nothing to inherit from.
        let is_collection = matches!(editing, Some((_, None)));
        let current = auth_index(&auth);
        let muted = cx.theme().muted_foreground;
        let picker = crate::ui::btn("auth-kind")
            .label(tr(AUTH_LABELS[current]))
            .outline()
            .small()
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (i, l) in AUTH_LABELS.iter().enumerate() {
                    if i == 0 && is_collection {
                        continue;
                    }
                    if i == 5 {
                        menu = menu.separator();
                    }
                    menu = menu.item(
                        PopupMenuItem::new(tr(*l))
                            .checked(i == current)
                            .on_click(act(&view, move |this, w, cx| this.set_auth_kind(i, w, cx))),
                    );
                }
                menu
            });
        let note = |t: String| div().text_body().text_color(muted).child(t);
        let body = match &auth {
            Auth::Inherit => {
                let text = match &parent_from {
                    Some((name, _)) => t!("Uses the one from '{name}': {kind}.", name = name, kind = parent.label()),
                    None => t!("Uses the parent's: {kind}.", kind = parent.label()),
                };
                let mut row = h_flex().gap_3().child(note(text));
                if let Some((_, (cid, fid))) = parent_from.clone() {
                    row = row.child(
                        crate::ui::btn("auth-edit-parent")
                            .label(t!("Edit"))
                            .icon(Lucide::Pencil)
                            .xsmall()
                            .outline()
                            .on_click(act(&view2, move |this, w, cx| match fid {
                                None => this.open_collection_dialog(cid, crate::coll_ui::CollSection::Auth, w, cx),
                                Some(_) => this.open_auth_dialog(cid, fid, w, cx),
                            })),
                    );
                }
                let mut col = v_flex().gap_3().child(row);
                if let Auth::OAuth2(o) = &parent {
                    if !o.grant.is_automatic() {
                        col = col.child(
                            h_flex().gap_2().child(self.token_button(cx)).child(note(
                                t!("The token stays in memory while the app is open.").into(),
                            )),
                        );
                    }
                }
                col.into_any_element()
            }
            Auth::None => note(
                match editing {
                    Some((_, None)) => t!("The collection's requests send no authentication, except those that define their own."),
                    Some(_) => t!("This folder's requests send no authentication, except those that define their own."),
                    None => t!("This request sends no authentication."),
                }
                .into(),
            )
            .into_any_element(),
            Auth::Bearer { .. } => v_flex()
                .gap_3()
                .child(self.field("token", cx))
                .child(note(t!("Sent as Authorization: Bearer <token>.").into()))
                .into_any_element(),
            Auth::Basic { .. } => self.pair("username", "password", cx).into_any_element(),
            Auth::Digest { .. } => v_flex()
                .gap_3()
                .child(self.pair("username", "password", cx))
                .child(note(
                    t!("The first send gets the server's challenge and the request is repeated signed (MD5 or SHA-256).").into(),
                ))
                .into_any_element(),
            Auth::ApiKey { location, .. } => {
                let location = *location;
                v_flex()
                    .gap_3()
                    .child(self.pair("key", "value", cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(field_label(t!("Send in"), cx))
                            .child(crate::ui::seg_text(
                                "ak-loc",
                                &[t!("Header"), t!("Query params")],
                                if location == ApiKeyLocation::Query { 1 } else { 0 },
                                |this, ix, _, cx| {
                                    this.set_apikey_location(if ix == 1 { ApiKeyLocation::Query } else { ApiKeyLocation::Header }, cx)
                                },
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            Auth::AwsSigV4 { .. } => v_flex()
                .gap_3()
                .child(self.pair("access_key", "secret_key", cx))
                .child(self.pair("region", "service", cx))
                .child(self.field("session_token", cx))
                .child(note(t!("Signs with AWS Signature Version 4 when sending, including the body.").into()))
                .into_any_element(),
            Auth::OAuth2(o) => self.render_oauth(o.clone(), cx).into_any_element(),
        };
        v_flex()
            .gap_4()
            .max_w(px(640.))
            .child(h_flex().gap_2().child(field_label(t!("Type"), cx)).child(picker))
            .child(body)
    }

    fn token_button(&self, cx: &mut Cx) -> impl IntoElement {
        let busy = self.oauth_busy;
        crate::ui::btn("oauth-get")
            .label(if busy { t!("Waiting…") } else { t!("Get token") })
            .icon(Lucide::KeyRound)
            .primary()
            .small()
            .loading(busy)
            .disabled(busy)
            .on_click(cx.listener(|this, _, w, cx| this.get_oauth_token(false, w, cx)))
    }

    fn render_oauth(&self, o: OAuth2, cx: &mut Cx) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let grant_ix = OAuth2Grant::ALL.iter().position(|g| *g == o.grant).unwrap_or(0);
        let grant_labels: Vec<&'static str> = OAuth2Grant::ALL.iter().map(|g| g.label()).collect();
        let mut col = v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(field_label(t!("Grant type"), cx))
                    .child(crate::ui::seg_text("oauth-grant", &grant_labels, grant_ix, Self::set_oauth_grant, cx)),
            );
        col = if o.grant == OAuth2Grant::AuthorizationCode {
            col.child(self.pair("auth_url", "token_url", cx))
        } else {
            col.child(self.field("token_url", cx))
        };
        col = col.child(self.pair("client_id", "client_secret", cx));
        if o.grant == OAuth2Grant::Password {
            col = col.child(self.pair("username", "password", cx));
        }
        col = col.child(self.pair("scope", "header_prefix", cx));
        if o.grant == OAuth2Grant::AuthorizationCode {
            let pkce = o.pkce;
            col = col.child(self.field("redirect_uri", cx)).child(
                h_flex()
                    .gap_3()
                    .child(
                        Checkbox::new("oauth-pkce")
                            .label(t!("Use PKCE"))
                            .checked(pkce)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let v = *v;
                                this.edit_oauth(|o| o.pkce = v, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_meta()
                            .text_color(muted)
                            .child(t!("Register this callback URL with the provider; Reqster listens on it on your computer.")),
                    ),
            );
        }
        col = col.child(
            h_flex()
                .gap_2()
                .child(field_label(t!("Send id and secret"), cx))
                .child(crate::ui::seg_text(
                    "oauth-client-auth",
                    &[t!("In the header"), t!("In the body")],
                    if o.client_auth == OAuth2ClientAuth::Body { 1 } else { 0 },
                    Self::set_oauth_client_auth,
                    cx,
                )),
        );

        // Token status
        let has_token = !o.access_token.trim().is_empty();
        let valid = o.token_valid(now_secs());
        let (dot, status) = if !has_token {
            (
                muted,
                if o.grant.is_automatic() {
                    t!("No token: it is requested automatically when sending.").to_string()
                } else {
                    t!("No token yet.").to_string()
                },
            )
        } else if valid {
            (crate::palette::green(), t!("Token ready, {expiry}.", expiry = expiry_text(o.expires_at)))
        } else {
            (crate::palette::amber(), t!("The token {expiry}; it is renewed when sending if possible.", expiry = expiry_text(o.expires_at)))
        };
        let has_refresh = !o.refresh_token.trim().is_empty();
        let busy = self.oauth_busy;
        let token_box = v_flex()
            .gap_3()
            .p_3()
            .rounded(px(6.))
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(dot))
                    .child(div().text_body().child(status)),
            )
            .child(self.field("access_token", cx))
            .when(has_refresh, |d| d.child(self.field("refresh_token", cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(self.token_button(cx))
                    .when(has_refresh, |d| {
                        d.child(
                            crate::ui::btn("oauth-refresh")
                                .label(t!("Renew"))
                                .icon(Lucide::RefreshCw)
                                .outline()
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, w, cx| this.get_oauth_token(true, w, cx))),
                        )
                    })
                    .when(has_token, |d| {
                        d.child(
                            crate::ui::btn("oauth-clear")
                                .label(t!("Clear token"))
                                .ghost()
                                .small()
                                .on_click(cx.listener(|this, _, w, cx| this.clear_oauth_token(w, cx))),
                        )
                    }),
            );
        col.child(token_box)
    }
}

impl Reqster {
    /// Collection or folder a request's inherited authorization comes from:
    /// its name and (collection, folder).
    fn auth_source(&self, cid: uuid::Uuid, rid: uuid::Uuid) -> Option<(String, (uuid::Uuid, Option<uuid::Uuid>))> {
        let c = self.ws.collection(cid)?;
        fn walk<'a>(items: &'a [reqster_core::Item], id: uuid::Uuid, chain: &mut Vec<&'a reqster_core::Folder>) -> bool {
            for it in items {
                if it.id() == id {
                    return true;
                }
                if let reqster_core::Item::Folder(f) = it {
                    chain.push(f);
                    if walk(&f.items, id, chain) {
                        return true;
                    }
                    chain.pop();
                }
            }
            false
        }
        let mut chain = Vec::new();
        if !walk(&c.items, rid, &mut chain) {
            return None;
        }
        for f in chain.iter().rev() {
            if !matches!(f.auth, Auth::Inherit) {
                return Some((f.name.clone(), (cid, Some(f.id))));
            }
        }
        Some((c.name.clone(), (cid, None)))
    }

    /// Dialog for the authorization of a collection (`folder` None) or one
    /// of its folders. Requests set to "Inherit from parent" use it.
    pub fn open_auth_dialog(&mut self, cid: uuid::Uuid, folder: Option<uuid::Uuid>, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let (name, auth) = match folder {
            None => (c.name.clone(), c.auth.clone()),
            Some(fid) => match c.find(fid) {
                Some(reqster_core::Item::Folder(f)) => (f.name.clone(), f.auth.clone()),
                _ => return,
            },
        };
        // A collection does not inherit: if it was left that way, treat it as no auth.
        let auth = if folder.is_none() && matches!(auth, Auth::Inherit) { Auth::None } else { auth };
        self.auth_target = Some(AuthTarget { cid, folder, auth });
        self.load_auth_editors(window, cx);
        let view = cx.entity().downgrade();
        let hint = if folder.is_none() {
            t!("For requests set to 'Inherit from parent'.")
        } else {
            t!("For requests set to 'Inherit from parent'.")
        };
        let title = if folder.is_none() {
            t!("Authorization of the collection '{name}'", name = name)
        } else {
            t!("Authorization of the folder '{name}'", name = name)
        };
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            let back = view.clone();
            let done = view.clone();
            let cancel = view.clone();
            d.title(title.clone())
                .w(px(700.))
                .on_close(move |_, w, cx| {
                    let _ = back.update(cx, |this, cx| this.end_auth_edit(w, cx));
                })
                .child(
                    v_flex()
                        .id("auth-dlg")
                        .gap_3()
                        .max_h(px(560.))
                        .overflow_y_scroll()
                        .child(div().text_meta().text_color(cx.theme().muted_foreground).child(hint))
                        .child(this.update(cx, |this, cx| this.render_auth_panel(cx).into_any_element())),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .w_full()
                        .child(crate::ui::btn("dlg-cancel").label(t!("Cancel")).on_click(move |_, w, cx| {
                            let _ = cancel.update(cx, |this, cx| this.end_auth_edit(w, cx));
                            w.close_dialog(cx);
                        }))
                        .child(crate::ui::btn("dlg-ok").label(t!("Save")).primary().on_click(move |_, w, cx| {
                            let _ = done.update(cx, |this, cx| {
                                this.save_auth_target(w, cx);
                                this.end_auth_edit(w, cx);
                            });
                            w.close_dialog(cx);
                        })),
                )
        });
    }

    fn save_auth_target(&mut self, window: &mut Window, cx: &mut Cx) {
        if let Some(label) = self.apply_auth_target() {
            window.push_notification(t!("Authorization saved: {label}.", label = label), cx);
        }
    }

    /// Writes the authorization being edited to its collection or folder.
    /// Returns its label when it was saved.
    pub(crate) fn apply_auth_target(&mut self) -> Option<&'static str> {
        let t = self.auth_target.as_ref()?;
        let (cid, folder, auth) = (t.cid, t.folder, t.auth.clone());
        let c = self.ws.collection_mut(cid)?;
        let label = auth.label();
        match folder {
            None => c.auth = auth,
            Some(fid) => match c.find_mut(fid) {
                Some(reqster_core::Item::Folder(f)) => f.auth = auth,
                _ => return None,
            },
        }
        self.persist();
        Some(label)
    }

    /// Starts editing the authorization of a collection or folder in the
    /// shared fields.
    pub(crate) fn begin_auth_edit(&mut self, cid: uuid::Uuid, folder: Option<uuid::Uuid>, window: &mut Window, cx: &mut Cx) -> bool {
        let Some(c) = self.ws.collection(cid) else { return false };
        let auth = match folder {
            None => c.auth.clone(),
            Some(fid) => match c.find(fid) {
                Some(reqster_core::Item::Folder(f)) => f.auth.clone(),
                _ => return false,
            },
        };
        let auth = if folder.is_none() && matches!(auth, Auth::Inherit) { Auth::None } else { auth };
        self.auth_target = Some(AuthTarget { cid, folder, auth });
        self.load_auth_editors(window, cx);
        true
    }

    /// Ends editing the collection or folder; the fields show the request
    /// again.
    pub fn end_auth_edit(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.auth_target.take().is_some() {
            self.load_auth_editors(window, cx);
            cx.notify();
        }
    }
}
