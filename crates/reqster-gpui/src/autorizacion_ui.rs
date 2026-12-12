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
    fn auth_input(&self, id: &str) -> Entity<InputState> {
        self.auth_inputs.iter().find(|(i, _)| *i == id).map(|(_, e)| e.clone()).expect("campo de autorización")
    }

    /// Copia los datos de la autorización de la pestaña a los campos.
    pub fn load_auth_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auth = self.tab().req.auth.clone();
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
        if std::mem::discriminant(&auth) == std::mem::discriminant(&self.tab().req.auth) {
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
        let t = self.tab_mut();
        t.req.auth = auth;
        t.dirty = true;
        self.load_auth_editors(window, cx);
        cx.notify();
    }

    pub fn set_apikey_location(&mut self, loc: ApiKeyLocation, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        if let Auth::ApiKey { location, .. } = &mut t.req.auth {
            *location = loc;
            t.dirty = true;
        }
        cx.notify();
    }

    fn edit_oauth(&mut self, f: impl FnOnce(&mut OAuth2), cx: &mut Context<Self>) {
        let t = self.tab_mut();
        if let Auth::OAuth2(o) = &mut t.req.auth {
            f(o);
            t.dirty = true;
        }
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
        let scope = self.scope(self.tab().coll);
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

    pub(crate) fn render_auth_panel(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let (auth, coll, rid) = {
            let t = self.tab();
            (t.req.auth.clone(), t.coll, t.req.id)
        };
        let current = auth_index(&auth);
        let muted = cx.theme().muted_foreground;
        let parent = coll.and_then(|c| self.ws.collection(c)).map(|c| c.parent_auth(rid)).unwrap_or(Auth::None);
        let picker = crate::ui::boton("auth-kind")
            .label(AUTH_LABELS[current])
            .outline()
            .small()
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (i, l) in AUTH_LABELS.iter().enumerate() {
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
                let mut col = v_flex().gap_3().child(note(format!("Se usa la del padre: {}.", parent.label())));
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
            Auth::None => note("Esta petición no envía autenticación.".into()).into_any_element(),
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
