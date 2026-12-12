//! Certificados de cliente (mTLS): por dominio, con archivos PEM o un PFX.
//! Valen para HTTP, WebSocket y gRPC, en la app y en reqster-cli.

use std::sync::Arc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqster_core::{tls, ClientCert, HttpClient};

use crate::app::Reqster;
use crate::ui::{act, field_label};

type Cx<'a> = Context<'a, Reqster>;

/// Campos del formulario para agregar un certificado.
pub struct CertForm {
    pub host: Entity<InputState>,
    pub cert: Entity<InputState>,
    pub key: Entity<InputState>,
    pub pfx: Entity<InputState>,
    pub pass: Entity<InputState>,
    /// Último error al validar, o vacío.
    pub error: String,
}

impl CertForm {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        let mk = |ph: &str, window: &mut Window, cx: &mut App| {
            let ph = ph.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        CertForm {
            host: mk("api.ejemplo.com, *.ejemplo.com o localhost:8443", window, cx),
            cert: mk("cliente.crt o cliente.pem", window, cx),
            key: mk("cliente.key (si no está dentro del certificado)", window, cx),
            pfx: mk("cliente.pfx o cliente.p12", window, cx),
            pass: cx.new(|cx| InputState::new(window, cx).placeholder("Contraseña del PFX").masked(true)),
            error: String::new(),
        }
    }
}

fn short(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

impl Reqster {
    fn cert_form(&mut self, window: &mut Window, cx: &mut Cx) -> &mut CertForm {
        if self.cert_form.is_none() {
            self.cert_form = Some(CertForm::new(window, cx));
        }
        self.cert_form.as_mut().expect("formulario")
    }

    pub fn open_certs_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let f = self.cert_form(window, cx);
        f.error.clear();
        let ids = [f.host.clone(), f.cert.clone(), f.key.clone(), f.pfx.clone(), f.pass.clone()];
        for e in ids {
            e.update(cx, |s, cx| s.set_value("", window, cx));
        }
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, cx| {
            let Some(this) = view.upgrade() else { return d };
            d.title("Certificados de cliente")
                .w(px(680.))
                .child(this.update(cx, |this, cx| this.render_certs(cx).into_any_element()))
        });
    }

    /// Guarda la lista y rehace el cliente HTTP para que la use.
    fn store_certs(&mut self, certs: Vec<ClientCert>, window: &mut Window, cx: &mut Cx) {
        let mut s = self.ws.settings.clone();
        s.client_certs = certs;
        let _g = self.rt.enter();
        match HttpClient::new(&s) {
            Ok(c) => {
                self.client = Arc::new(c);
                self.ws.settings = s;
                self.persist();
            }
            Err(e) => window.push_notification(format!("No se pudo aplicar: {e}"), cx),
        }
        cx.notify();
    }

    fn pick_file(&mut self, which: usize, window: &mut Window, cx: &mut Cx) {
        let (title, exts): (&str, &[&str]) = match which {
            1 => ("Certificado", &["crt", "pem", "cer", "der"]),
            2 => ("Clave privada", &["key", "pem", "der"]),
            _ => ("Archivo PFX", &["pfx", "p12"]),
        };
        let Some(path) = rfd::FileDialog::new().add_filter(title, exts).add_filter("Todos", &["*"]).pick_file() else {
            return;
        };
        let p = path.display().to_string();
        let f = self.cert_form(window, cx);
        let e = match which {
            1 => f.cert.clone(),
            2 => f.key.clone(),
            _ => f.pfx.clone(),
        };
        e.update(cx, |s, cx| s.set_value(p, window, cx));
        cx.notify();
    }

    fn add_cert(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(f) = &self.cert_form else { return };
        let val = |e: &Entity<InputState>, cx: &Cx| e.read(cx).value().trim().to_string();
        let c = ClientCert {
            enabled: true,
            host: val(&f.host, cx),
            cert_path: val(&f.cert, cx),
            key_path: val(&f.key, cx),
            pfx_path: val(&f.pfx, cx),
            passphrase: f.pass.read(cx).value().to_string(),
        };
        let error = if c.host.is_empty() {
            Some("Escribí el dominio donde se usa el certificado.".to_string())
        } else if c.pfx_path.is_empty() && c.cert_path.is_empty() {
            Some("Elegí un certificado (CRT o PEM) o un archivo PFX.".to_string())
        } else {
            // Se prueba ya, así el error aparece acá y no al enviar.
            tls::load_identity(&c).err()
        };
        if let Some(e) = error {
            if let Some(f) = &mut self.cert_form {
                f.error = e;
            }
            cx.notify();
            return;
        }
        let mut certs = self.ws.settings.client_certs.clone();
        certs.push(c);
        self.store_certs(certs, window, cx);
        let f = self.cert_form(window, cx);
        f.error.clear();
        let ids = [f.host.clone(), f.cert.clone(), f.key.clone(), f.pfx.clone(), f.pass.clone()];
        for e in ids {
            e.update(cx, |s, cx| s.set_value("", window, cx));
        }
        window.push_notification("Certificado agregado.", cx);
    }

    fn toggle_cert(&mut self, ix: usize, on: bool, window: &mut Window, cx: &mut Cx) {
        let mut certs = self.ws.settings.client_certs.clone();
        if let Some(c) = certs.get_mut(ix) {
            c.enabled = on;
        }
        self.store_certs(certs, window, cx);
    }

    fn remove_cert(&mut self, ix: usize, window: &mut Window, cx: &mut Cx) {
        let mut certs = self.ws.settings.client_certs.clone();
        if ix < certs.len() {
            certs.remove(ix);
        }
        self.store_certs(certs, window, cx);
    }

    fn render_certs(&mut self, cx: &mut Cx) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let certs = self.ws.settings.client_certs.clone();
        let mut list = v_flex().gap_1();
        if certs.is_empty() {
            list = list.child(div().text_sm().text_color(muted).child("Todavía no hay certificados."));
        }
        for (ix, c) in certs.iter().enumerate() {
            let files = if !c.pfx_path.is_empty() {
                format!("PFX {}", short(&c.pfx_path))
            } else if c.key_path.is_empty() {
                short(&c.cert_path)
            } else {
                format!("{} + {}", short(&c.cert_path), short(&c.key_path))
            };
            let v = view.clone();
            list = list.child(
                h_flex()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .child(
                        Checkbox::new(SharedString::from(format!("cert-on-{ix}")))
                            .checked(c.enabled)
                            .on_click(move |on: &bool, w, cx| {
                                let on = *on;
                                let _ = v.update(cx, |this, cx| this.toggle_cert(ix, on, w, cx));
                            }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(c.host.clone()))
                            .child(div().text_xs().text_color(muted).truncate().child(files)),
                    )
                    .child(
                        crate::ui::boton(SharedString::from(format!("cert-del-{ix}")))
                            .icon(Lucide::Trash)
                            .xsmall()
                            .ghost()
                            .tooltip("Quitar")
                            .on_click(act(&view, move |this, w, cx| this.remove_cert(ix, w, cx))),
                    ),
            );
        }
        let f = self.cert_form.as_ref().expect("formulario");
        let pick = |id: &'static str, which: usize| {
            crate::ui::boton(id)
                .label("Elegir…")
                .small()
                .outline()
                .on_click(act(&view, move |this, w, cx| this.pick_file(which, w, cx)))
        };
        let file_row = |label: &'static str, e: &Entity<InputState>, id: &'static str, which: usize, cx: &App| {
            v_flex()
                .gap_1()
                .child(field_label(label, cx))
                .child(h_flex().gap_2().child(div().flex_1().child(Input::new(e).small())).child(pick(id, which)))
        };
        let form = v_flex()
            .gap_3()
            .p_3()
            .rounded(px(8.))
            .bg(theme.muted.opacity(0.4))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Agregar certificado"))
            .child(v_flex().gap_1().child(field_label("Dominio", cx)).child(Input::new(&f.host).small()))
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(div().flex_1().child(file_row("Certificado (CRT o PEM)", &f.cert, "cert-pick-crt", 1, cx)))
                    .child(div().flex_1().child(file_row("Clave privada (KEY)", &f.key, "cert-pick-key", 2, cx))),
            )
            .child(div().text_xs().text_color(muted).child("O un solo archivo PFX/P12 con su contraseña:"))
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(div().flex_1().child(file_row("Archivo PFX", &f.pfx, "cert-pick-pfx", 3, cx)))
                    .child(
                        v_flex()
                            .gap_1()
                            .w(px(200.))
                            .child(field_label("Contraseña", cx))
                            .child(Input::new(&f.pass).small().mask_toggle()),
                    ),
            )
            .when(!f.error.is_empty(), |d| d.child(div().text_sm().text_color(theme.danger).child(f.error.clone())))
            .child(
                h_flex().justify_end().child(
                    crate::ui::boton("cert-add")
                        .icon(Lucide::Plus)
                        .label("Agregar")
                        .small()
                        .primary()
                        .on_click(act(&view, |this, w, cx| this.add_cert(w, cx))),
                ),
            );
        v_flex()
            .gap_3()
            .child(
                div().text_xs().text_color(muted).child(
                    "Se presentan al servidor cuando pide uno (TLS mutuo), en HTTPS, WebSocket seguro y gRPC con TLS. Sin puerto, el dominio vale para cualquier puerto. Las claves con contraseña tienen que venir en un PFX.",
                ),
            )
            .child(list)
            .child(form)
    }
}
