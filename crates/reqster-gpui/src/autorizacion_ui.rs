//! Pestaña Autorización: tipos, campos y el pedido de tokens de OAuth 2.0.

use reqster_core::{
    AUTH_FIELD_LABELS, ApiKeyLocation, Auth, OAuth2, OAuth2ClientAuth, OAuth2Grant, VarScope, oauth2,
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

/// Autorización de una colección o carpeta que se está editando en su
/// diálogo. Mientras existe, el panel y sus campos trabajan sobre ella.
pub struct AuthTarget {
    pub cid: uuid::Uuid,
    pub folder: Option<uuid::Uuid>,
    pub auth: Auth,
}

/// Nombres del menú de tipos, en el orden de `auth_index`.
const AUTH_LABELS: [&str; 8] = [
    "Heredar del padre",
    "Sin autenticación",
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
        "username" => "Usuario",
        "password" => "Contraseña",
        "key" => "Nombre (ej. X-API-Key)",
        "value" => "Valor",
        "auth_url" => "https://proveedor.com/oauth/authorize",
        "token_url" => "https://proveedor.com/oauth/token",
        "client_id" => "Id del cliente",
        "client_secret" => "Secreto del cliente",
        "scope" => "Ej. read write (opcional)",
        "redirect_uri" => OAuth2::DEFAULT_REDIRECT,
        "header_prefix" => "Bearer",
        "access_token" => "Se completa al obtener el token",
        "refresh_token" => "Opcional",
        "access_key" => "AKIA…",
        "secret_key" => "Secret access key",
        "region" => "us-east-1",
        "service" => "Ej. execute-api, s3, lambda",
        "session_token" => "Opcional (credenciales temporales)",
        _ => "",
    }
}

fn masked(id: &str) -> bool {
    matches!(id, "password" | "client_secret" | "secret_key" | "session_token" | "access_token" | "refresh_token")
}

/// Crea un campo de texto por cada dato de autorización.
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
    AUTH_FIELD_LABELS.iter().find(|(i, _)| *i == id).map(|(_, l)| *l).unwrap_or("")
}

fn ahora() -> i64 {
    chrono::Utc::now().timestamp()
}

/// "vence en 58 min", "venció hace 3 h"...
fn vencimiento(exp: Option<i64>) -> String {
    let Some(t) = exp else {
        return "sin vencimiento informado".into();
    };
    let d = t - ahora();
    let txt = |s: i64| {
        if s < 90 {
            format!("{s} s")
        } else if s < 90 * 60 {
            format!("{} min", s / 60)
        } else if s < 48 * 3600 {
            format!("{} h", s / 3600)
        } else {
            format!("{} días", s / 86400)
        }
    };
    if d >= 0 {
        format!("vence en {}", txt(d))
    } else {
        format!("venció hace {}", txt(-d))
    }
}

impl Reqster {
    /// Autorización que muestran los campos: la del diálogo abierto o la de la pestaña.
    pub(crate) fn cur_auth(&self) -> &Auth {
        match &self.auth_target {
            Some(t) => &t.auth,
            None => &self.tab().req.auth,
        }
    }

    /// Cambia la autorización que muestran los campos. `f` devuelve si
    /// hubo un cambio, para marcar la pestaña como modificada.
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
        self.auth_inputs.iter().find(|(i, _)| *i == id).map(|(_, e)| e.clone()).expect("campo de autorización")
    }

    /// Copia los datos de la autorización de la pestaña a los campos.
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

    /// Cambia el tipo; los datos que coinciden (usuario, contraseña...) pasan
    /// al tipo nuevo.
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

    /// Configuración de OAuth 2.0 que vale para esta pestaña: la propia o la
    /// heredada, con su alcance de variables.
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

    /// Pide un token nuevo (abre el navegador si hace falta). Si la
    /// autorización es de la petición, el token queda guardado en ella.
    pub fn get_oauth_token(&mut self, refresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.oauth_busy {
            return;
        }
        let Some((cfg, own, scope)) = self.oauth_config() else {
            return;
        };
        let uid = self.tab().uid;
        // Diálogo de colección o carpeta: el token va a su autorización.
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
            window.push_notification("Se abrió el navegador para iniciar sesión.", cx);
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
                                    window.push_notification("Token obtenido. Tocá Guardar para conservarlo.", cx);
                                }
                                _ => window.push_notification("Token obtenido (vale mientras la app está abierta).", cx),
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
                            "Token obtenido. Guardá la petición para conservarlo."
                        } else {
                            "Token obtenido para la autorización heredada (vale mientras la app está abierta)."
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

    /// Autorización que hereda la carpeta del diálogo (None para la colección).
    fn parent_auth_of_target(&self, t: &AuthTarget) -> Option<Auth> {
        let fid = t.folder?;
        self.ws.collection(t.cid).map(|c| c.parent_auth(fid))
    }

    /// Pestaña Autorización de la petición. Mientras el diálogo de una
    /// colección o carpeta está abierto, los campos son de ese diálogo.
    pub(crate) fn render_request_auth(&mut self, cx: &mut Cx) -> AnyElement {
        if self.auth_target.is_some() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child("Editando la autorización de una colección o carpeta.")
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
        // La colección no tiene de quién heredar.
        let is_collection = matches!(editing, Some((_, None)));
        let current = auth_index(&auth);
        let muted = cx.theme().muted_foreground;
        let picker = crate::ui::boton("auth-kind")
            .label(AUTH_LABELS[current])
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
                        PopupMenuItem::new(*l)
                            .checked(i == current)
                            .on_click(act(&view, move |this, w, cx| this.set_auth_kind(i, w, cx))),
                    );
                }
                menu
            });
        let note = |t: String| div().text_sm().text_color(muted).child(t);
        let body = match &auth {
            Auth::Inherit => {
                let text = match &parent_from {
                    Some((name, _)) => format!("Se usa la de «{name}»: {}.", parent.label()),
                    None => format!("Se usa la del padre: {}.", parent.label()),
                };
                let mut row = h_flex().gap_3().child(note(text));
                if let Some((_, (cid, fid))) = parent_from.clone() {
                    row = row.child(
                        crate::ui::boton("auth-edit-parent")
                            .label("Editar")
                            .icon(Lucide::Pencil)
                            .xsmall()
                            .outline()
                            .on_click(act(&view2, move |this, w, cx| this.open_auth_dialog(cid, fid, w, cx))),
                    );
                }
                let mut col = v_flex().gap_3().child(row);
                if let Auth::OAuth2(o) = &parent {
                    if !o.grant.is_automatic() {
                        col = col.child(
                            h_flex().gap_2().child(self.token_button(cx)).child(note(
                                "El token queda en memoria mientras la app está abierta.".into(),
                            )),
                        );
                    }
                }
                col.into_any_element()
            }
            Auth::None => note(
                match editing {
                    Some((_, None)) => "Las peticiones de la colección no envían autenticación, salvo las que definan la suya.",
                    Some(_) => "Las peticiones de esta carpeta no envían autenticación, salvo las que definan la suya.",
                    None => "Esta petición no envía autenticación.",
                }
                .into(),
            )
            .into_any_element(),
            Auth::Bearer { .. } => v_flex()
                .gap_3()
                .child(self.field("token", cx))
                .child(note("Se envía como Authorization: Bearer <token>.".into()))
                .into_any_element(),
            Auth::Basic { .. } => self.pair("username", "password", cx).into_any_element(),
            Auth::Digest { .. } => v_flex()
                .gap_3()
                .child(self.pair("username", "password", cx))
                .child(note(
                    "El primer envío recibe el desafío del servidor y la petición se repite firmada (MD5 o SHA-256).".into(),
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
                            .child(field_label("Enviar en", cx))
                            .child(crate::ui::seg_text(
                                "ak-loc",
                                &["Encabezado", "Query params"],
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
                .child(note("Firma con AWS Signature Version 4 al enviar, con el cuerpo incluido.".into()))
                .into_any_element(),
            Auth::OAuth2(o) => self.render_oauth(o.clone(), cx).into_any_element(),
        };
        v_flex()
            .gap_4()
            .max_w(px(640.))
            .child(h_flex().gap_2().child(field_label("Tipo", cx)).child(picker))
            .child(body)
    }

    fn token_button(&self, cx: &mut Cx) -> impl IntoElement {
        let busy = self.oauth_busy;
        crate::ui::boton("oauth-get")
            .label(if busy { "Esperando…" } else { "Obtener token" })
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
                    .child(field_label("Tipo de concesión", cx))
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
                            .label("Usar PKCE")
                            .checked(pkce)
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                let v = *v;
                                this.edit_oauth(|o| o.pkce = v, cx)
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Registrá esta URL de retorno en el proveedor; Reqster la escucha en tu equipo."),
                    ),
            );
        }
        col = col.child(
            h_flex()
                .gap_2()
                .child(field_label("Enviar id y secreto", cx))
                .child(crate::ui::seg_text(
                    "oauth-client-auth",
                    &["En el encabezado", "En el cuerpo"],
                    if o.client_auth == OAuth2ClientAuth::Body { 1 } else { 0 },
                    Self::set_oauth_client_auth,
                    cx,
                )),
        );

        // Estado del token
        let has_token = !o.access_token.trim().is_empty();
        let valid = o.token_valid(ahora());
        let (dot, status) = if !has_token {
            (
                muted,
                if o.grant.is_automatic() {
                    "Sin token: se pide solo al enviar.".to_string()
                } else {
                    "Sin token todavía.".to_string()
                },
            )
        } else if valid {
            (crate::palette::green(), format!("Token listo, {}.", vencimiento(o.expires_at)))
        } else {
            (crate::palette::amber(), format!("El token {}; se renueva al enviar si se puede.", vencimiento(o.expires_at)))
        };
        let has_refresh = !o.refresh_token.trim().is_empty();
        let busy = self.oauth_busy;
        let token_box = v_flex()
            .gap_3()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(dot))
                    .child(div().text_sm().child(status)),
            )
            .child(self.field("access_token", cx))
            .when(has_refresh, |d| d.child(self.field("refresh_token", cx)))
            .child(
                h_flex()
                    .gap_2()
                    .child(self.token_button(cx))
                    .when(has_refresh, |d| {
                        d.child(
                            crate::ui::boton("oauth-refresh")
                                .label("Renovar")
                                .icon(Lucide::RefreshCw)
                                .outline()
                                .small()
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, w, cx| this.get_oauth_token(true, w, cx))),
                        )
                    })
                    .when(has_token, |d| {
                        d.child(
                            crate::ui::boton("oauth-clear")
                                .label("Borrar token")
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
    /// Colección o carpeta de donde sale la autorización heredada de una
    /// petición: su nombre y (colección, carpeta).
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

    /// Diálogo para la autorización de una colección (`folder` None) o de
    /// una de sus carpetas. Las peticiones con «Heredar del padre» la usan.
    pub fn open_auth_dialog(&mut self, cid: uuid::Uuid, folder: Option<uuid::Uuid>, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let (name, auth) = match folder {
            None => (c.name.clone(), c.auth.clone()),
            Some(fid) => match c.find(fid) {
                Some(reqster_core::Item::Folder(f)) => (f.name.clone(), f.auth.clone()),
                _ => return,
            },
        };
        // Una colección no hereda: si quedó así de antes, se trata como sin autenticación.
        let auth = if folder.is_none() && matches!(auth, Auth::Inherit) { Auth::None } else { auth };
        self.auth_target = Some(AuthTarget { cid, folder, auth });
        self.load_auth_editors(window, cx);
        let view = cx.entity().downgrade();
        let hint = if folder.is_none() {
            "Vale para todas las peticiones de la colección que tengan «Heredar del padre», salvo las que estén en una carpeta con su propia autorización."
        } else {
            "Vale para las peticiones de esta carpeta (y sus subcarpetas) que tengan «Heredar del padre»."
        };
        let title = if folder.is_none() { format!("Autorización de la colección «{name}»") } else { format!("Autorización de la carpeta «{name}»") };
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
                        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
                        .child(this.update(cx, |this, cx| this.render_auth_panel(cx).into_any_element())),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .w_full()
                        .child(crate::ui::boton("dlg-cancel").label("Cancelar").on_click(move |_, w, cx| {
                            let _ = cancel.update(cx, |this, cx| this.end_auth_edit(w, cx));
                            w.close_dialog(cx);
                        }))
                        .child(crate::ui::boton("dlg-ok").label("Guardar").primary().on_click(move |_, w, cx| {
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
        let Some(t) = &self.auth_target else { return };
        let (cid, folder, auth) = (t.cid, t.folder, t.auth.clone());
        let Some(c) = self.ws.collection_mut(cid) else { return };
        let label = auth.label();
        match folder {
            None => c.auth = auth,
            Some(fid) => match c.find_mut(fid) {
                Some(reqster_core::Item::Folder(f)) => f.auth = auth,
                _ => return,
            },
        }
        self.persist();
        window.push_notification(format!("Autorización guardada: {label}."), cx);
    }

    /// Cierra la edición de la colección o carpeta y los campos vuelven a
    /// mostrar la petición.
    pub fn end_auth_edit(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.auth_target.take().is_some() {
            self.load_auth_editors(window, cx);
            cx.notify();
        }
    }
}
