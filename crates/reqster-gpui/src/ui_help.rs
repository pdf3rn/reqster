//! Diálogos de confirmación, de variables en uso y de atajos de teclado.

use std::rc::Rc;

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
use reqster_core::{Item, KeyValue};
use uuid::Uuid;

use crate::app::*;

type Cx<'a> = Context<'a, Reqster>;

/// Atajos que muestra la ayuda: (teclas, qué hacen).
const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Peticiones",
        &[
            ("Ctrl+Enter", "Enviar la petición (o conectar)"),
            ("Enter", "Enviar desde la dirección"),
            ("Ctrl+S", "Guardar la petición"),
            ("Ctrl+L", "Ir a la dirección"),
            ("Ctrl+Shift+F", "Dar formato al cuerpo (JSON, XML o HTML)"),
            ("Ctrl+Shift+C", "Generar código de la petición"),
            ("Ctrl+Espacio", "Sugerencias en una consulta GraphQL"),
            ("Ctrl+F", "Buscar en la respuesta"),
        ],
    ),
    (
        "Pestañas",
        &[
            ("Ctrl+T", "Nueva pestaña"),
            ("Ctrl+W", "Cerrar la pestaña"),
            ("Ctrl+Shift+T", "Volver a abrir la última cerrada"),
            ("Ctrl+Tab", "Pestaña siguiente"),
            ("Ctrl+Shift+Tab", "Pestaña anterior"),
            ("Clic del medio", "Cerrar una pestaña"),
        ],
    ),
    (
        "Colecciones",
        &[
            ("Ctrl+K", "Buscar y abrir cualquier petición"),
            ("Ctrl+Shift+K", "Filtrar la barra lateral"),
            ("Enter", "Abrir el primer resultado"),
            ("Doble clic", "Renombrar"),
            ("Clic derecho", "Mover, duplicar o copiar cURL"),
        ],
    ),
    (
        "General",
        &[("Ctrl+,", "Ajustes"), ("Ctrl+/", "Esta ayuda")],
    ),
];

/// Abre un aviso con Cancelar y un botón rojo que hace `f`.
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
        let view = view.clone();
        let f = f.clone();
        a.confirm()
            .width(px(440.))
            .title(title.clone())
            .description(description.clone())
            .ok_text(ok)
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("Cancelar")
            .on_ok(move |_, w, cx| {
                let _ = view.update(cx, |this, cx| f(this, w, cx));
                true
            })
    });
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

impl Reqster {
    // ---------- cerrar pestañas ----------

    /// Cierra la pestaña; si tiene cambios sin guardar, pregunta antes.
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
            let muted = cx.theme().muted_foreground;
            let (v1, v2) = (view.clone(), view.clone());
            d.title(format!("¿Guardar los cambios de «{name}»?"))
                .w(px(460.))
                .child(div().text_sm().text_color(muted).child(if saved {
                    "Si la cerrás sin guardar, se pierde lo que cambiaste desde la última vez que la guardaste."
                } else {
                    "Esta petición no está en ninguna colección. Si la cerrás sin guardar, la podés recuperar con Ctrl+Shift+T mientras la app siga abierta."
                }))
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        // Al revés en el código para que el foco empiece en Guardar.
                        .flex_row_reverse()
                        .child(
                            crate::ui::boton("close-save")
                                .label(if saved { "Guardar y cerrar" } else { "Guardar…" })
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
                        .child(crate::ui::boton("close-cancel").label("Cancelar").on_click(|_, w, cx| w.close_dialog(cx)))
                        .child(div().flex_1())
                        .child(
                            crate::ui::boton("close-discard")
                                .label("Cerrar sin guardar")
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

    /// Cierra varias pestañas; si alguna tiene cambios, pregunta una vez.
    pub fn ask_close_tabs(&mut self, close: impl Fn(usize) -> bool, window: &mut Window, cx: &mut Cx) {
        let uids: Vec<Uuid> = self.tabs.iter().enumerate().filter(|(i, _)| close(*i)).map(|(_, t)| t.uid).collect();
        if uids.is_empty() {
            return;
        }
        let dirty = self.tabs.iter().filter(|t| uids.contains(&t.uid) && Reqster::tab_needs_save(t)).count();
        if dirty == 0 {
            self.close_tabs(&uids, window, cx);
            return;
        }
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            format!("{} sin guardar", plural(dirty, "pestaña tiene cambios", "pestañas tienen cambios")),
            "Si las cerrás ahora, se pierden esos cambios. Con Ctrl+Shift+T podés volver a abrirlas mientras la app siga abierta.".into(),
            "Cerrar igual",
            move |this, w, cx| this.close_tabs(&uids, w, cx),
        );
    }

    // ---------- borrar con confirmación ----------

    pub fn ask_delete_collection(&mut self, cid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(c) = self.ws.collection(cid) else { return };
        let n = reqster_core::count_requests(&c.items);
        let desc = if n == 0 {
            "La colección está vacía.".to_string()
        } else {
            format!("Se borra con {} y todas sus carpetas.", plural(n, "petición", "peticiones"))
        };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            format!("¿Eliminar la colección «{}»?", c.name),
            format!("{desc} Después podés deshacerlo con el botón Deshacer del aviso."),
            "Eliminar",
            move |this, w, cx| this.delete_collection(cid, w, cx),
        );
    }

    pub fn ask_delete_folder(&mut self, cid: Uuid, fid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(Item::Folder(f)) = self.ws.collection(cid).and_then(|c| c.find(fid)) else { return };
        let n = reqster_core::count_requests(&f.items);
        let desc = if n == 0 {
            "La carpeta está vacía.".to_string()
        } else {
            format!("Se borra con {} adentro.", plural(n, "petición", "peticiones"))
        };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            format!("¿Eliminar la carpeta «{}»?", f.name),
            format!("{desc} Después podés deshacerlo con el botón Deshacer del aviso."),
            "Eliminar",
            move |this, w, cx| this.delete_item(cid, fid, w, cx),
        );
    }

    pub fn ask_delete_item(&mut self, cid: Uuid, rid: Uuid, window: &mut Window, cx: &mut Cx) {
        let Some(it) = self.ws.collection(cid).and_then(|c| c.find(rid)) else { return };
        confirm_danger(
            cx.entity().downgrade(),
            window,
            cx,
            format!("¿Eliminar la petición «{}»?", it.name()),
            "Si está abierta, la pestaña queda como petición suelta. Después podés deshacerlo con el botón Deshacer del aviso.".into(),
            "Eliminar",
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
            format!("¿Eliminar el entorno «{}»?", e.name),
            format!("Se borran sus {n} variables. Si querés guardarlas, exportalo antes."),
            "Eliminar",
            move |this, _, cx| this.delete_env(id, cx),
        );
    }

    // ---------- variables en uso ----------

    /// Dónde está definida una variable, con el orden de prioridad del envío.
    fn var_origin(&self, coll: Option<Uuid>, name: &str) -> Option<(String, String)> {
        let find = |kvs: &[KeyValue]| {
            kvs.iter()
                .rev()
                .find(|k| k.enabled && k.key == name)
                .map(|k| if k.secret { "•••••• (secreta)".to_string() } else { k.value.clone() })
        };
        if let Some(env) = self.ws.active_env() {
            if let Some(v) = find(&env.variables) {
                return Some((v, format!("Entorno «{}»", env.name)));
            }
        }
        if let Some(c) = coll.and_then(|id| self.ws.collection(id)) {
            if let Some(v) = find(&c.variables) {
                return Some((v, format!("Colección «{}»", c.name)));
            }
        }
        find(&self.ws.globals).map(|v| (v, "Globales".to_string()))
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
            let theme = cx.theme();
            let (muted, danger, border, mono) = (theme.muted_foreground, theme.danger, theme.border, theme.mono_font_family.clone());
            let row = |name: String, value: Option<String>, origin: String| {
                h_flex()
                    .gap_3()
                    .py(px(5.))
                    .text_sm()
                    .border_b_1()
                    .border_color(border)
                    .child(div().w(px(150.)).flex_none().font_family(mono.clone()).truncate().child(name))
                    .child(match value {
                        Some(v) if v.is_empty() => div().flex_1().min_w_0().text_color(muted).child("(vacía)"),
                        Some(v) => div().flex_1().min_w_0().font_family(mono.clone()).truncate().child(v),
                        None => div().flex_1().min_w_0().text_color(danger).child("sin valor"),
                    })
                    .child(div().w(px(150.)).flex_none().text_xs().text_color(muted).truncate().child(origin))
            };
            let heading = |t: String| div().pt_3().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(t);

            let mut body = v_flex().child(heading("EN ESTA PETICIÓN".into()));
            if used.is_empty() {
                body = body.child(
                    div().py_1().text_color(muted).child("No usa variables. Escribí {{nombre}} en la dirección, los encabezados o el cuerpo."),
                );
            }
            for (n, o) in &used {
                body = match o {
                    Some((v, origin)) => body.child(row(n.clone(), Some(v.clone()), origin.clone())),
                    None => body.child(row(n.clone(), None, "Definila en un entorno".into())),
                };
            }
            match &env {
                Some((_, name, vars)) => {
                    body = body.child(heading(format!("ENTORNO «{}»", name.to_uppercase())));
                    if vars.iter().all(|k| k.key.is_empty()) {
                        body = body.child(div().py_1().text_color(muted).child("Todavía no tiene variables."));
                    }
                    for k in vars.iter().filter(|k| !k.key.is_empty()) {
                        body = body.child(row(k.key.clone(), Some(k.value.clone()), if k.enabled { String::new() } else { "desactivada".into() }));
                    }
                }
                None => {
                    body = body
                        .child(heading("ENTORNO".into()))
                        .child(div().py_1().text_color(muted).child("No hay un entorno activo. Elegí uno arriba a la derecha."));
                }
            }
            let globals_set: Vec<&KeyValue> = globals.iter().filter(|k| !k.key.is_empty()).collect();
            if !globals_set.is_empty() {
                body = body.child(heading("GLOBALES".into()));
                for k in globals_set {
                    body = body.child(row(k.key.clone(), Some(k.value.clone()), if k.enabled { String::new() } else { "desactivada".into() }));
                }
            }

            let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
            let env_id = env.as_ref().map(|e| e.0);
            d.title("Variables en uso")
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
                            f.child(crate::ui::boton("vars-env").label("Editar entorno").primary().on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v1.update(cx, |this, cx| this.open_env_dialog(EnvTarget::Env(id), w, cx));
                            }))
                        })
                        .when_some(coll.zip(coll_name.clone()), |f, (cid, _)| {
                            f.child(crate::ui::boton("vars-coll").label("Variables de la colección").on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = v2.update(cx, |this, cx| this.open_env_dialog(EnvTarget::CollectionVars(cid), w, cx));
                            }))
                        })
                        .child(crate::ui::boton("vars-globals").label("Globales").ghost().on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = v3.update(cx, |this, cx| this.open_env_dialog(EnvTarget::Globals, w, cx));
                        }))
                        .child(div().flex_1())
                        .child(crate::ui::boton("vars-close").label("Cerrar").on_click(|_, w, cx| w.close_dialog(cx))),
                )
        });
    }

    // ---------- atajos ----------

    pub fn open_shortcuts_dialog(&mut self, window: &mut Window, cx: &mut Cx) {
        let mac = cfg!(target_os = "macos");
        window.open_dialog(cx, move |d, _, cx| {
            let muted = cx.theme().muted_foreground;
            let mut cols = h_flex().gap_8().items_start();
            for chunk in SHORTCUTS.chunks(2) {
                let mut col = v_flex().flex_1().min_w_0().gap_4();
                for (group, items) in chunk {
                    let mut g = v_flex().gap_1p5().child(
                        div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child(group.to_uppercase()),
                    );
                    for (keys, what) in items.iter() {
                        let keys = if mac { keys.replace("Ctrl+", "⌘") } else { keys.to_string() };
                        g = g.child(
                            h_flex()
                                .gap_3()
                                .text_sm()
                                .justify_between()
                                .child(div().min_w_0().truncate().child(*what))
                                .child(div().flex_none().child(Kbd::label(keys).outline())),
                        );
                    }
                    col = col.child(g);
                }
                cols = cols.child(col);
            }
            d.title("Atajos de teclado").w(px(760.)).child(cols).footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .child(crate::ui::boton("keys-close").label("Cerrar").primary().small().on_click(|_, w, cx| w.close_dialog(cx))),
            )
        });
    }
}
