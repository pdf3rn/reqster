//! Drawing of the WebSocket, server-sent events (SSE) and gRPC panels.

use reqster_core::ws::{WsDir, WsPayload};
use reqster_core::{t, RequestKind};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    checkbox::Checkbox,
    h_flex,
    input::{Editor, Input, Textarea},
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

/// Request sections of a realtime connection.
#[derive(Clone, Copy, PartialEq)]
enum RtSection {
    Message,
    Options,
    Topics,
    Headers,
    Auth,
    Params,
}

impl Reqster {
    // ================= WebSocket, Socket.IO and MQTT: request =================

    pub fn render_ws_editor(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let topics_changed = self.mqtt_topics_changed();
        let t = self.tab();
        let kind = t.req.kind;
        let open = matches!(t.ws_info, WsInfo::Open { .. });
        let saved = t.req.ws.saved.clone();
        let n_headers = t.req.headers.len();
        let n_params = t.req.params.len();
        let n_topics = t.req.ws.topics.iter().filter(|r| r.enabled && !r.key.trim().is_empty()).count();
        let (ack, qos, retain) = (t.req.ws.ack, t.req.ws.qos, t.req.ws.retain);
        let count = |label: &str, n: usize| if n > 0 { format!("{label} ({n})") } else { label.to_string() };
        use RtSection::*;
        let sections: Vec<(RtSection, Lucide, String)> = match kind {
            RequestKind::SocketIo => vec![
                (Message, Lucide::MessageSquare, t!("Message").into()),
                (Options, Lucide::Layers, t!("Options").into()),
                (Headers, Lucide::List, count(t!("Headers"), n_headers)),
                (Auth, Lucide::KeyRound, t!("Authorization").into()),
                (Params, Lucide::SlidersHorizontal, count(t!("Params"), n_params)),
            ],
            RequestKind::Mqtt => vec![
                (Message, Lucide::MessageSquare, t!("Publish").into()),
                (Topics, Lucide::Radio, count(t!("Topics"), n_topics)),
                (Auth, Lucide::KeyRound, t!("Authorization").into()),
                (Options, Lucide::Layers, t!("Options").into()),
            ],
            _ => vec![
                (Message, Lucide::MessageSquare, t!("Message").into()),
                (Headers, Lucide::List, count(t!("Headers"), n_headers)),
                (Auth, Lucide::KeyRound, t!("Authorization").into()),
                (Params, Lucide::SlidersHorizontal, count(t!("Params"), n_params)),
            ],
        };
        let section = self.req_section.min(sections.len() - 1);
        let muted = cx.theme().muted_foreground;
        let content: AnyElement = match sections[section].0 {
            Message => {
                // Right margin so the remove X is not under the scrollbar
                // (the cursor turns back into an arrow there).
                let mut list = v_flex().gap_1().pr_3();
                for (ix, m) in saved.iter().enumerate() {
                    let preview: String = m.chars().take(80).collect::<String>().replace('\n', " ");
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::ui::btn(SharedString::from(format!("ws-saved-send-{ix}")))
                                    .icon(Lucide::SendHorizontal)
                                    .label(t!("Send"))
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
                                crate::ui::btn(SharedString::from(format!("ws-saved-del-{ix}")))
                                    .icon(IconName::Close)
                                    .xsmall()
                                    .ghost()
                                    .on_click(cx.listener(move |this, _, _, cx| this.ws_remove_saved(ix, cx))),
                            ),
                    );
                }
                let target_row = match kind {
                    RequestKind::SocketIo => Some(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(56.)).text_sm().text_color(muted).child(t!("Event")))
                            .child(div().flex_1().child(Input::new(&self.rt_event).small()))
                            .child(
                                Checkbox::new("sio-ack")
                                    .cursor_pointer()
                                    .label(t!("Ask for an ack"))
                                    .checked(ack)
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        let t = this.tab_mut();
                                        t.req.ws.ack = *on;
                                        t.dirty = true;
                                        cx.notify();
                                    })),
                            ),
                    ),
                    RequestKind::Mqtt => Some(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(56.)).text_sm().text_color(muted).child(t!("Topic")))
                            .child(div().flex_1().child(Input::new(&self.rt_event).small()))
                            .child(div().text_sm().text_color(muted).child("QoS"))
                            .child(
                                h_flex().gap_0p5().p_0p5().rounded_md().bg(cx.theme().muted).children((0u8..3).map(|q| {
                                    crate::ui::btn(SharedString::from(format!("mqtt-qos-{q}")))
                                        .label(q.to_string())
                                        .xsmall()
                                        .ghost()
                                        .selected(qos == q)
                                        .tooltip(match q {
                                            0 => t!("At most once"),
                                            1 => t!("At least once"),
                                            _ => t!("Exactly once"),
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let t = this.tab_mut();
                                            t.req.ws.qos = q;
                                            t.dirty = true;
                                            cx.notify();
                                        }))
                                })),
                            )
                            .child(
                                Checkbox::new("mqtt-retain")
                                    .cursor_pointer()
                                    .label(t!("Retain"))
                                    .checked(retain)
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        let t = this.tab_mut();
                                        t.req.ws.retain = *on;
                                        t.dirty = true;
                                        cx.notify();
                                    })),
                            ),
                    ),
                    _ => None,
                };
                v_flex()
                    .gap_2()
                    .children(target_row)
                    .child(Editor::new(&self.ws_msg).h(px(140.)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                crate::ui::btn("ws-send")
                                    .icon(Lucide::SendHorizontal)
                                    .label(if kind == RequestKind::Mqtt { t!("Publish") } else { t!("Send message") })
                                    .primary()
                                    .small()
                                    .disabled(!open)
                                    .when(!open, |b| b.cursor_default())
                                    .tooltip(t!("Send (Ctrl+Enter)"))
                                    .on_click(cx.listener(|this, _, w, cx| this.ws_send_current(w, cx))),
                            )
                            .child(
                                crate::ui::btn("ws-save-msg")
                                    .icon(Lucide::BookmarkPlus)
                                    .label(t!("Save message"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, w, cx| this.ws_save_message(w, cx))),
                            )
                            .when(!open, |d| {
                                d.child(div().text_xs().text_color(muted).child(t!("Connect to be able to send.")))
                            }),
                    )
                    .when(!saved.is_empty(), |d| {
                        d.child(field_label(t!("Saved messages (click one to edit it)"), cx)).child(list)
                    })
                    .into_any_element()
            }
            Options if kind == RequestKind::Mqtt => v_flex()
                .gap_2()
                .child(crate::ui::field_label(t!("Client ID"), cx))
                .child(Input::new(&self.rt_client).small())
                .child(div().text_xs().text_color(muted).child(t!(
                    "The session starts clean and the client checks that the broker is alive every 30 seconds."
                )))
                .into_any_element(),
            Options => v_flex()
                .gap_2()
                .child(crate::ui::field_label(t!("Path of the Socket.IO server"), cx))
                .child(Input::new(&self.rt_path).small())
                .child(crate::ui::field_label(t!("Auth payload (JSON sent when joining the namespace)"), cx))
                .child(Input::new(&self.rt_auth).small())
                .child(div().text_xs().text_color(muted).child(t!(
                    "The URL path is the namespace. Headers and params go with the connection, and the message is sent as the event's argument (JSON or text)."
                )))
                .into_any_element(),
            Topics => v_flex()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(t!(
                    "The topics are subscribed when you connect. Use + for one level and # for the rest. The value is the QoS."
                )))
                .child(self.rt_topics.clone())
                .when(topics_changed, |d| {
                    d.child(
                        h_flex().child(
                            crate::ui::btn("mqtt-apply")
                                .icon(Lucide::RefreshCw)
                                .label(t!("Update subscriptions"))
                                .small()
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| this.mqtt_apply_topics(cx))),
                        ),
                    )
                })
                .into_any_element(),
            Headers => self.headers.clone().into_any_element(),
            Auth => {
                let note = (kind == RequestKind::Mqtt).then(|| {
                    div().text_xs().text_color(muted).child(t!("MQTT uses the username and password of Basic auth, or the ones in the URL."))
                });
                v_flex().gap_2().children(note).child(self.render_auth_panel(cx)).into_any_element()
            }
            Params => self.params.clone().into_any_element(),
        };
        v_flex()
            .size_full()
            .px_4()
            .child(tabs_shell(
                "ws-req-tabs",
                section,
                sections.into_iter().map(|(_, icon, label)| (icon, label)).collect(),
                cx,
                false,
            ))
            .child(div().id("ws-req-content").flex_1().min_h_0().py_2().overflow_y_scrollbar().child(content))
    }

    // ================= WebSocket: messages =================

    pub fn render_ws_response(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let t = self.tab();
        let kind = t.req.kind;
        let sse = kind == RequestKind::Sse;
        let section = self.resp_section.min(1);
        let handshake = t.ws_handshake.clone();
        let n_hs = handshake.len();
        let idle = matches!(t.ws_info, WsInfo::Idle);
        let connecting = matches!(t.ws_info, WsInfo::Connecting);
        let (pill, pill_color, mut meta, failure): (&str, Hsla, Vec<String>, Option<String>) = match &t.ws_info {
            WsInfo::Idle => (t!("Not connected"), muted, vec![], None),
            WsInfo::Connecting => (t!("Connecting"), palette::amber(), vec![], None),
            WsInfo::Open { status, ms, .. } => (
                if sse { t!("Listening") } else { t!("Connected") },
                palette::green(),
                // MQTT has no HTTP status.
                if *status == 0 { vec![format!("{ms:.0} ms")] } else { vec![status.to_string(), format!("{ms:.0} ms")] },
                None,
            ),
            WsInfo::Closed { code, reason, by_server } => {
                let mut meta = vec![];
                if let Some(c) = code {
                    meta.push(t!("code {c}", c = c));
                }
                if !reason.is_empty() {
                    meta.push(reason.clone());
                }
                let label = match (sse, *by_server) {
                    (true, true) => t!("Ended by the server"),
                    (true, false) => t!("Stopped"),
                    (false, true) => t!("Closed by the server"),
                    (false, false) => t!("Disconnected"),
                };
                (label, muted, meta, None)
            }
            WsInfo::Failed(e) => (t!("No connection"), palette::red(), vec![], Some(e.clone())),
        };
        let n = t.ws_log.len();
        let sent = t.ws_log.iter().filter(|m| m.dir == WsDir::Sent).count();
        let bytes: usize = t.ws_log.iter().map(|m| m.len()).sum();
        if n > 0 {
            if sse {
                meta.push(t!("{n} events", n = n));
            } else {
                meta.push(t!("{n} sent", n = sent));
                meta.push(t!("{n} received", n = n - sent));
            }
            meta.push(human_size(bytes));
        }
        let stats = stats_row()
            .child(status_pill(pill, pill_color))
            .child(meta_line(meta, cx))
            .child(div().flex_1())
            .child(crate::ui::btn("ws-copy").icon(IconName::Copy).label(t!("Copy")).xsmall().ghost().on_click(cx.listener(|this, _, w, cx| this.ws_copy_log(w, cx))))
            .child(crate::ui::btn("ws-clear").icon(Lucide::Eraser).label(t!("Clear")).xsmall().ghost().on_click(cx.listener(|this, _, _, cx| this.ws_clear(cx))));

        let content: AnyElement = if section == 0 {
            if n == 0 && connecting {
                loading_state(t!("Connecting…"), cx).into_any_element()
            } else if n == 0 && idle && sse {
                empty_state(
                    IconName::Network,
                    t!("You are not listening yet"),
                    t!("Click Listen. The events the server sends show up here, in order."),
                    Some("Ctrl+Enter"),
                    cx,
                )
                .into_any_element()
            } else if n == 0 && idle {
                empty_state(
                    IconName::Network,
                    t!("No open connection"),
                    t!("Click Connect. The messages you send and receive show up here."),
                    Some("Ctrl+Enter"),
                    cx,
                )
                .into_any_element()
            } else if n == 0 && sse {
                empty_state(IconName::Inbox, t!("No events yet"), t!("Every event the server sends shows up here."), None, cx)
                    .into_any_element()
            } else if n == 0 {
                empty_state(IconName::Inbox, t!("No messages yet"), t!("The messages you send and receive show up here."), None, cx)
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
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .when_some(m.label.clone(), |d, label| {
                                    d.child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if outgoing { palette::blue() } else { palette::green() })
                                            .child(label),
                                    )
                                })
                                .child(div().when(control, |d| d.text_color(muted)).font_family("monospace").child(m.display())),
                        )
                });
                v_flex().children(rows).into_any_element()
            }
        } else if handshake.is_empty() {
            empty_state(IconName::FileText, t!("No headers yet"), t!("They show up when the server accepts the connection."), None, cx).into_any_element()
        } else {
            kv_list("ws-hs", handshake, cx).into_any_element()
        };
        crate::ui::response_shell(self.ws.settings.response_beside, cx)
            .gap_1()
            .child(stats)
            .when_some(failure, |d, e| {
                let ex = reqster_core::errors::explain(&e, "");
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
                    vec![(Lucide::Radio, t!("Events ({n})", n = n)), (Lucide::List, t!("Headers ({n})", n = n_hs))]
                } else {
                    let hs = if kind == RequestKind::Mqtt { t!("Connection ({n})", n = n_hs) } else { t!("Handshake headers ({n})", n = n_hs) };
                    vec![(Lucide::MessagesSquare, t!("Messages ({n})", n = n)), (Lucide::List, hs)]
                },
                cx,
                true,
            ))
            .child(div().id("ws-resp-content").flex_1().min_h_0().pb_2().overflow_y_scrollbar().child(content))
    }

    // ================= gRPC: request =================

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
                .map(|m| (m.client_streaming, t!("{kind} · input {input} · output {output}", kind = m.kind_label(), input = m.input, output = m.output))),
            _ => None,
        };
        let schema_line: (String, Hsla) = match &t.schema {
            SchemaState::Idle => (t!("The methods are not loaded yet.").into(), muted),
            SchemaState::Loading => (t!("Loading methods…").into(), muted),
            SchemaState::Ready(s) => (t!("{n} methods, from {source}.", n = s.methods().len(), source = s.source), palette::green()),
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
                                crate::ui::btn("grpc-template")
                                    .icon(Lucide::WandSparkles)
                                    .label(t!("Build example"))
                                    .xsmall()
                                    .outline()
                                    .tooltip(t!("Fills the message with every field of the method"))
                                    .on_click(cx.listener(|this, _, w, cx| this.grpc_fill_template(w, cx))),
                            ),
                    )
                    .when(client_stream, |d| {
                        d.child(field_label_owned(
                            t!("This method takes several messages: write a JSON array, each element is sent separately.").into(),
                            muted,
                        ))
                    })
                    .child(Editor::new(&self.grpc_msg).h(px(200.)))
                    .into_any_element()
            }
            1 => v_flex()
                .gap_1()
                .child(field_label(t!("Metadata sent with the call (keys ending in -bin go in base64)"), cx))
                .child(self.headers.clone())
                .into_any_element(),
            2 => self.render_auth_panel(cx).into_any_element(),
            _ => v_flex()
                .gap_2()
                .max_w(px(720.))
                .child(
                    Checkbox::new("grpc-reflection")
                        .cursor_pointer()
                        .label(t!("Ask the server for the schema (reflection)"))
                        .checked(reflection)
                        .on_click(cx.listener(|this, on: &bool, _, cx| this.grpc_set_reflection(*on, cx))),
                )
                .when(!reflection, |d| {
                    d.child(field_label(t!(".proto files"), cx))
                        .child(Textarea::new(&self.grpc_protos))
                        .child(
                            h_flex().gap_2().child(
                                crate::ui::btn("grpc-add-proto")
                                    .icon(IconName::Plus)
                                    .label(t!("Add .proto…"))
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, w, cx| this.grpc_add_protos(w, cx))),
                            ),
                        )
                        .child(field_label(t!("Import folders"), cx))
                        .child(Textarea::new(&self.grpc_imports))
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            crate::ui::btn("grpc-load")
                                .icon(IconName::RefreshCw)
                                .label(t!("Load methods"))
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
                    (Lucide::Braces, t!("Message").into()),
                    (Lucide::List, if n_headers > 0 { t!("Metadata ({n})", n = n_headers) } else { t!("Metadata").into() }),
                    (Lucide::KeyRound, t!("Authorization").into()),
                    (Lucide::FileCode, t!("Definition").into()),
                ],
                cx,
                false,
            ))
            .child(div().id("grpc-req-content").flex_1().min_h_0().py_2().overflow_y_scrollbar().child(content))
    }

    // ================= gRPC: response =================

    pub fn render_grpc_response(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let shell = crate::ui::response_shell(self.ws.settings.response_beside, cx);
        let t = self.tab();
        let sending = t.sending;
        let Some(v) = &t.grpc else {
            return shell.child(empty_state(
                IconName::Network,
                t!("No response yet"),
                t!("Type the URL, pick a method and click Invoke."),
                Some("Ctrl+Enter"),
                cx,
            ));
        };
        if let Some(e) = &v.error {
            return shell.child(error_state(t!("The call could not be made"), e.clone(), cx));
        }
        if v.cancelled {
            return shell.child(empty_state(IconName::CircleX, t!("Call cancelled"), t!("Click Invoke to try again."), None, cx));
        }
        let section = self.resp_section.min(2);
        let n_msgs = v.messages.len();
        let headers = v.headers.clone();
        let trailers = v.status.as_ref().map(|s| s.trailers.clone()).unwrap_or_default();
        let status_el = match &v.status {
            Some(s) => status_pill(format!("{} {}", s.code, s.name()), grpc_code_color(s.code)),
            None if sending => status_pill(t!("Calling"), palette::amber()),
            None => status_pill(t!("No status"), muted),
        };
        let mut meta = vec![];
        if let Some(ms) = v.status.as_ref().map(|s| s.ms) {
            meta.push(format!("{ms:.0} ms"));
        }
        meta.push(if n_msgs == 1 { t!("1 message").to_string() } else { t!("{n} messages", n = n_msgs) });
        let stats = stats_row()
            .child(status_el)
            .child(meta_line(meta, cx))
            .when(sending, |d| {
                d.child(crate::ui::btn("grpc-cancel").label(t!("Cancel")).xsmall().on_click(cx.listener(|this, _, _, cx| this.cancel(cx))))
            })
            .child(div().flex_1())
            .child(crate::ui::btn("copy-resp").icon(IconName::Copy).label(t!("Copy")).xsmall().ghost().on_click(cx.listener(|this, _, w, cx| {
                if let Some(v) = &this.tab().grpc {
                    cx.write_to_clipboard(ClipboardItem::new_string(grpc_text(v)));
                    gpui_kit::component::WindowExt::push_notification(w, t!("Response copied."), cx);
                }
            })));
        let status_msg = v
            .status
            .as_ref()
            .filter(|s| !s.ok() && !s.message.is_empty())
            .map(|s| s.message.clone());
        let content: AnyElement = match section {
            0 if n_msgs == 0 && sending => loading_state(t!("Waiting for the response…"), cx).into_any_element(),
            0 if n_msgs == 0 => {
                empty_state(IconName::Inbox, t!("No messages"), t!("The call ended without returning messages."), None, cx).into_any_element()
            }
            0 => div().size_full().child(Editor::new(&self.resp_body).readonly(true).h(relative(1.))).into_any_element(),
            1 if headers.is_empty() => div().p_2().text_color(muted).child(t!("No metadata.")).into_any_element(),
            1 => kv_list("grpc-h", headers, cx).into_any_element(),
            _ if trailers.is_empty() => div().p_2().text_color(muted).child(t!("No trailers.")).into_any_element(),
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
                vec![(Lucide::Braces, t!("Response ({n})", n = n_msgs)), (Lucide::List, t!("Metadata ({n})", n = n_h)), (Lucide::ListEnd, t!("Trailers ({n})", n = n_t))],
                cx,
                true,
            ))
            .child(div().id("grpc-resp-content").flex_1().min_h_0().pb_2().overflow_y_scrollbar().child(content))
    }
}

fn field_label_owned(text: String, color: Hsla) -> Div {
    div().text_xs().text_color(color).child(text)
}
