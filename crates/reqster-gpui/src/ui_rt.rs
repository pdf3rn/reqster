//! Dibujo de los paneles de WebSocket, eventos del servidor (SSE) y gRPC.

use reqster_core::ws::{WsDir, WsPayload};
use reqster_core::RequestKind;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Textarea},
    scroll::ScrollableElement as _,
    tab::TabBar,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::*;
use crate::palette;
use gpui_kit::assets::IconName as Lucide;
use crate::ui::{itab, empty_state, error_state, field_label, grpc_code_color, human_size, kv_list, loading_state, meta_line, stats_row, status_pill};

type Cx<'a> = Context<'a, Reqster>;

fn tabs_shell(id: &'static str, selected: usize, labels: Vec<(Lucide, String)>, cx: &mut Cx, resp: bool) -> TabBar {
    let mut bar = TabBar::new(id).underline().small().selected_index(selected).on_click(cx.listener(
        move |this, ix: &usize, _, cx| {
            if resp {
                this.resp_section = *ix;
            } else {
                this.req_section = *ix;
            }
            cx.notify();
        },
    ));
    for (icon, l) in labels {
        bar = bar.child(itab(icon, l));
    }
    bar
}

impl Reqster {
    // ================= WebSocket: petición =================

    pub fn render_ws_editor(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let t = self.tab();
        let open = matches!(t.ws_info, WsInfo::Open { .. });
        let saved = t.req.ws.saved.clone();
        let n_headers = t.req.headers.len();
        let n_params = t.req.params.len();
        let section = self.req_section.min(3);
        let count = |label: &str, n: usize| if n > 0 { format!("{label} ({n})") } else { label.to_string() };
        let muted = cx.theme().muted_foreground;
        let content: AnyElement = match section {
            0 => {
                // Margen a la derecha para que la X de quitar no quede debajo de
                // la barra de desplazamiento (ahí el cursor vuelve a la flecha).
                let mut list = v_flex().gap_1().pr_3();
                for (ix, m) in saved.iter().enumerate() {
                    let preview: String = m.chars().take(80).collect::<String>().replace('\n', " ");
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::ui::boton(SharedString::from(format!("ws-saved-send-{ix}")))
                                    .icon(Lucide::SendHorizontal)
                                    .label("Enviar")
                                    .xsmall()
                                    .outline()
                                    .disabled(!open)
                                    .when(!open, |b| b.cursor_default())
                                    .on_click(cx.listener(move |this, _, w, cx| this.ws_send_saved(ix, w, cx))),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("ws-saved-{ix}")))
                                    .flex_1()
                                    .truncate()
                                    .cursor_pointer()
                                    .text_color(muted)
                                    .on_click(cx.listener(move |this, _, w, cx| this.ws_use_saved(ix, w, cx)))
                                    .child(preview),
                            )
                            .child(
                                crate::ui::boton(SharedString::from(format!("ws-saved-del-{ix}")))
                                    .icon(IconName::Close)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| this.ws_remove_saved(ix, cx))),
                            ),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(Editor::new(&self.ws_msg).h(px(140.)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::ui::boton("ws-send")
                                    .icon(Lucide::SendHorizontal)
                                    .label("Enviar mensaje")
                                    .primary()
                                    .small()
                                    .disabled(!open)
                                    .when(!open, |b| b.cursor_default())
                                    .tooltip("Enviar (Ctrl+Enter)")
                                    .on_click(cx.listener(|this, _, w, cx| this.ws_send_current(w, cx))),
                            )
                            .child(
                                crate::ui::boton("ws-save-msg")
                                    .icon(Lucide::BookmarkPlus)
                                    .label("Guardar mensaje")
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, w, cx| this.ws_save_message(w, cx))),
                            )
                            .when(!open, |d| {
                                d.child(div().text_xs().text_color(muted).child("Conectate para poder enviar."))
                            }),
                    )
                    .when(!saved.is_empty(), |d| {
                        d.child(field_label("Mensajes guardados (tocá uno para editarlo)", cx)).child(list)
                    })
                    .into_any_element()
            }
            1 => self.headers.clone().into_any_element(),
            2 => self.render_auth_panel(cx).into_any_element(),
            _ => self.params.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .px_4()
            .child(tabs_shell(
                "ws-req-tabs",
                section,
                vec![(Lucide::MessageSquare, "Mensaje".into()), (Lucide::List, count("Encabezados", n_headers)), (Lucide::KeyRound, "Autorización".into()), (Lucide::SlidersHorizontal, count("Params", n_params))],
                cx,
                false,
            ))
            .child(div().id("ws-req-content").flex_1().min_h_0().py_2().overflow_y_scrollbar().child(content))
    }

    // ================= WebSocket: mensajes =================

    pub fn render_ws_response(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let t = self.tab();
        let sse = t.req.kind == RequestKind::Sse;
        let section = self.resp_section.min(1);
        let handshake = t.ws_handshake.clone();
        let n_hs = handshake.len();
        let idle = matches!(t.ws_info, WsInfo::Idle);
        let connecting = matches!(t.ws_info, WsInfo::Connecting);
        let (pill, pill_color, mut meta, failure): (&str, Hsla, Vec<String>, Option<String>) = match &t.ws_info {
            WsInfo::Idle => ("Sin conectar", muted, vec![], None),
            WsInfo::Connecting => ("Conectando", palette::amber(), vec![], None),
            WsInfo::Open { status, ms, .. } => (if sse { "Escuchando" } else { "Conectado" }, palette::green(), vec![status.to_string(), format!("{ms:.0} ms")], None),
            WsInfo::Closed { code, reason, by_server } => {
                let mut meta = vec![];
                if let Some(c) = code {
                    meta.push(format!("código {c}"));
                }
                if !reason.is_empty() {
                    meta.push(reason.clone());
                }
                let label = match (sse, *by_server) {
                    (true, true) => "Terminado por el servidor",
                    (true, false) => "Detenido",
                    (false, true) => "Cerrada por el servidor",
                    (false, false) => "Desconectado",
                };
                (label, muted, meta, None)
            }
            WsInfo::Failed(e) => ("Sin conexión", palette::red(), vec![], Some(e.clone())),
        };
        let n = t.ws_log.len();
        let sent = t.ws_log.iter().filter(|m| m.dir == WsDir::Sent).count();
        let bytes: usize = t.ws_log.iter().map(|m| m.len()).sum();
        if n > 0 {
            if sse {
                meta.push(format!("{n} eventos"));
            } else {
                meta.push(format!("{sent} enviados"));
                meta.push(format!("{} recibidos", n - sent));
            }
            meta.push(human_size(bytes));
        }
        let stats = stats_row()
            .child(status_pill(pill, pill_color))
            .child(meta_line(meta, cx))
            .child(div().flex_1())
            .child(crate::ui::boton("ws-copy").icon(IconName::Copy).label("Copiar").xsmall().ghost().on_click(cx.listener(|this, _, w, cx| this.ws_copy_log(w, cx))))
            .child(crate::ui::boton("ws-clear").icon(Lucide::Eraser).label("Limpiar").xsmall().ghost().on_click(cx.listener(|this, _, _, cx| this.ws_clear(cx))));

        let content: AnyElement = if section == 0 {
            if n == 0 && connecting {
                loading_state("Conectando…", cx).into_any_element()
            } else if n == 0 && idle && sse {
                empty_state(
                    IconName::Network,
                    "Todavía no estás escuchando",
                    "Tocá Escuchar. Los eventos que mande el servidor aparecen acá, en orden.",
                    Some("Ctrl+Enter"),
                    cx,
                )
                .into_any_element()
            } else if n == 0 && idle {
                empty_state(
                    IconName::Network,
                    "Sin conexión abierta",
                    "Tocá Conectar. Los mensajes que mandes y recibas aparecen acá.",
                    Some("Ctrl+Enter"),
                    cx,
                )
                .into_any_element()
            } else if n == 0 && sse {
                empty_state(IconName::Inbox, "Todavía no llegaron eventos", "Cada evento que mande el servidor aparece acá.", None, cx)
                    .into_any_element()
            } else if n == 0 {
                empty_state(IconName::Inbox, "Todavía no hay mensajes", "Los mensajes que mandes y recibas aparecen acá.", None, cx)
                    .into_any_element()
            } else {
                let rows = t.ws_log.iter().enumerate().map(|(ix, m)| {
                    let outgoing = m.dir == WsDir::Sent;
                    let control = matches!(m.payload, WsPayload::Ping(_) | WsPayload::Pong(_));
                    h_flex()
                        .id(SharedString::from(format!("ws-msg-{ix}")))
                        .items_start()
                        .gap_3()
                        .py_1p5()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .pt(px(2.))
                                .flex_shrink_0()
                                .text_color(if outgoing { palette::blue() } else { palette::green() })
                                .child(Icon::new(if outgoing { IconName::ArrowUp } else { IconName::ArrowDown }).small()),
                        )
                        .child(
                            div()
                                .w(px(92.))
                                .flex_shrink_0()
                                .pt(px(2.))
                                .text_xs()
                                .text_color(muted)
                                .child(m.at.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .when(control, |d| d.text_color(muted))
                                .font_family("monospace")
                                .child(m.display()),
                        )
                });
                v_flex().children(rows).into_any_element()
            }
        } else if handshake.is_empty() {
            empty_state(IconName::FileText, "Sin encabezados todavía", "Se muestran cuando el servidor acepta la conexión.", None, cx).into_any_element()
        } else {
            kv_list("ws-hs", handshake, cx).into_any_element()
        };
        crate::ui::response_shell(self.ws.settings.response_beside, cx)
            .gap_1()
            .child(stats)
            .when_some(failure, |d, e| {
                let ex = reqster_core::errores::explain(&e, "");
                if ex.hint.is_empty() {
                    d.child(div().text_color(theme.danger).child(e))
                } else {
                    d.child(
                        v_flex()
                            .gap_0p5()
                            .child(div().text_color(theme.danger).font_weight(FontWeight::MEDIUM).child(ex.title))
                            .child(div().text_xs().text_color(theme.foreground).child(ex.hint))
                            .child(div().text_xs().text_color(muted).child(ex.detail)),
                    )
                }
            })
            .child(tabs_shell(
                "ws-resp-tabs",
                section,
                if sse {
                    vec![(Lucide::Radio, format!("Eventos ({n})")), (Lucide::List, format!("Encabezados ({n_hs})"))]
                } else {
                    vec![(Lucide::MessagesSquare, format!("Mensajes ({n})")), (Lucide::List, format!("Encabezados de conexión ({n_hs})"))]
                },
                cx,
                true,
            ))
            .child(div().id("ws-resp-content").flex_1().min_h_0().pb_2().overflow_y_scrollbar().child(content))
    }

    // ================= gRPC: petición =================

    pub fn render_grpc_editor(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let t = self.tab();
        let section = self.req_section.min(3);
        let reflection = t.req.grpc.use_reflection;
        let n_headers = t.req.headers.len();
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let streaming_hint = match &t.schema {
            SchemaState::Ready(s) => s
                .methods()
                .into_iter()
                .find(|m| m.full == t.req.grpc.method)
                .map(|m| (m.client_streaming, format!("{} · entrada {} · salida {}", m.kind_label(), m.input, m.output))),
            _ => None,
        };
        let schema_line: (String, Hsla) = match &t.schema {
            SchemaState::Idle => ("Los métodos todavía no se cargaron.".into(), muted),
            SchemaState::Loading => ("Cargando métodos…".into(), muted),
            SchemaState::Ready(s) => (format!("{} métodos, según {}.", s.methods().len(), s.source), palette::green()),
            SchemaState::Failed(e) => (e.clone(), danger),
        };
        let content: AnyElement = match section {
            0 => {
                let (client_stream, info) = streaming_hint.clone().unwrap_or((false, String::new()));
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().text_xs().text_color(muted).child(info))
                            .child(
                                crate::ui::boton("grpc-template")
                                    .icon(Lucide::WandSparkles)
                                    .label("Armar ejemplo")
                                    .xsmall()
                                    .outline()
                                    .tooltip("Completa el mensaje con todos los campos del método")
                                    .on_click(cx.listener(|this, _, w, cx| this.grpc_fill_template(w, cx))),
                            ),
                    )
                    .when(client_stream, |d| {
                        d.child(field_label_owned(
                            "Este método recibe varios mensajes: escribí un arreglo JSON, cada elemento se manda por separado.".into(),
                            muted,
                        ))
                    })
                    .child(Editor::new(&self.grpc_msg).h(px(200.)))
                    .into_any_element()
            }
            1 => v_flex()
                .gap_1()
                .child(field_label("Metadatos que se envían con la llamada (las claves terminadas en -bin van en base64)", cx))
                .child(self.headers.clone())
                .into_any_element(),
            2 => self.render_auth_panel(cx).into_any_element(),
            _ => v_flex()
                .gap_2()
                .max_w(px(720.))
                .child(
                    Checkbox::new("grpc-reflection")
                        .cursor_pointer()
                        .label("Pedir el esquema al servidor (reflexión)")
                        .checked(reflection)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.grpc_set_reflection(*on, cx))),
                )
                .when(!reflection, |d| {
                    d.child(field_label("Archivos .proto", cx))
                        .child(Textarea::new(&self.grpc_protos))
                        .child(
                            h_flex().gap_2().child(
                                crate::ui::boton("grpc-add-proto")
                                    .icon(IconName::Plus)
                                    .label("Agregar .proto…")
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, w, cx| this.grpc_add_protos(w, cx))),
                            ),
                        )
                        .child(field_label("Carpetas de importación", cx))
                        .child(Textarea::new(&self.grpc_imports))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            crate::ui::boton("grpc-load")
                                .icon(IconName::RefreshCw)
                                .label("Cargar métodos")
                                .small()
                                .primary()
                                .on_click(cx.listener(|this, _, w, cx| this.grpc_load_schema(w, cx))),
                        )
                        .child(div().flex_1().text_xs().text_color(schema_line.1).child(schema_line.0)),
                )
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .px_4()
            .child(tabs_shell(
                "grpc-req-tabs",
                section,
                vec![
                    (Lucide::Braces, "Mensaje".into()),
                    (Lucide::List, if n_headers > 0 { format!("Metadatos ({n_headers})") } else { "Metadatos".into() }),
                    (Lucide::KeyRound, "Autorización".into()),
                    (Lucide::FileCode, "Definición".into()),
                ],
                cx,
                false,
            ))
            .child(div().id("grpc-req-content").flex_1().min_h_0().py_2().overflow_y_scrollbar().child(content))
    }

    // ================= gRPC: respuesta =================

    pub fn render_grpc_response(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let shell = crate::ui::response_shell(self.ws.settings.response_beside, cx);
        let t = self.tab();
        let sending = t.sending;
        let Some(v) = &t.grpc else {
            return shell.child(empty_state(
                IconName::Network,
                "Todavía no hay respuesta",
                "Escribí la dirección, elegí un método y tocá Invocar.",
                Some("Ctrl+Enter"),
                cx,
            ));
        };
        if let Some(e) = &v.error {
            return shell.child(error_state("No se pudo hacer la llamada", e.clone(), cx));
        }
        if v.cancelled {
            return shell.child(empty_state(IconName::CircleX, "Llamada cancelada", "Tocá Invocar para probar de nuevo.", None, cx));
        }
        let section = self.resp_section.min(2);
        let n_msgs = v.messages.len();
        let headers = v.headers.clone();
        let trailers = v.status.as_ref().map(|s| s.trailers.clone()).unwrap_or_default();
        let status_el = match &v.status {
            Some(s) => status_pill(format!("{} {}", s.code, s.name()), grpc_code_color(s.code)),
            None if sending => status_pill("Llamando", palette::amber()),
            None => status_pill("Sin estado", muted),
        };
        let mut meta = vec![];
        if let Some(ms) = v.status.as_ref().map(|s| s.ms) {
            meta.push(format!("{ms:.0} ms"));
        }
        meta.push(if n_msgs == 1 { "1 mensaje".to_string() } else { format!("{n_msgs} mensajes") });
        let stats = stats_row()
            .child(status_el)
            .child(meta_line(meta, cx))
            .when(sending, |d| {
                d.child(crate::ui::boton("grpc-cancel").label("Cancelar").xsmall().on_click(cx.listener(|this, _, _, cx| this.cancel(cx))))
            })
            .child(div().flex_1())
            .child(crate::ui::boton("copy-resp").icon(IconName::Copy).label("Copiar").xsmall().ghost().on_click(cx.listener(|this, _, w, cx| {
                if let Some(v) = &this.tab().grpc {
                    cx.write_to_clipboard(ClipboardItem::new_string(grpc_text(v)));
                    gpui_kit::component::WindowExt::push_notification(w, "Respuesta copiada.", cx);
                }
            })));
        let status_msg = v
            .status
            .as_ref()
            .filter(|s| !s.ok() && !s.message.is_empty())
            .map(|s| s.message.clone());
        let content: AnyElement = match section {
            0 if n_msgs == 0 && sending => loading_state("Esperando la respuesta…", cx).into_any_element(),
            0 if n_msgs == 0 => {
                empty_state(IconName::Inbox, "Sin mensajes", "La llamada terminó sin devolver mensajes.", None, cx).into_any_element()
            }
            0 => div().size_full().child(Editor::new(&self.resp_body).readonly(true).h(relative(1.))).into_any_element(),
            1 if headers.is_empty() => div().p_2().text_color(muted).child("Sin metadatos.").into_any_element(),
            1 => kv_list("grpc-h", headers, cx).into_any_element(),
            _ if trailers.is_empty() => div().p_2().text_color(muted).child("Sin trailers.").into_any_element(),
            _ => kv_list("grpc-t", trailers, cx).into_any_element(),
        };
        let n_h = v.headers.len();
        let n_t = v.status.as_ref().map(|s| s.trailers.len()).unwrap_or(0);
        shell
            .gap_1()
            .child(stats)
            .when_some(status_msg, |d, m| d.child(div().text_color(theme.danger).child(m)))
            .child(tabs_shell(
                "grpc-resp-tabs",
                section,
                vec![(Lucide::Braces, format!("Respuesta ({n_msgs})")), (Lucide::List, format!("Metadatos ({n_h})")), (Lucide::ListEnd, format!("Trailers ({n_t})"))],
                cx,
                true,
            ))
            .child(div().id("grpc-resp-content").flex_1().min_h_0().pb_2().overflow_y_scrollbar().child(content))
    }
}

fn field_label_owned(text: String, color: Hsla) -> Div {
    div().text_xs().text_color(color).child(text)
}
