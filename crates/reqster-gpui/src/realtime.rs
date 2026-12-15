//! WebSocket, server-sent events (SSE) and gRPC in the app: connection,
//! messages, schema and calls.

use std::sync::Arc;

use reqster_core::{grpc, mqtt, socketio, sse, t, ws, HistoryEntry, RequestKind};
use gpui_kit::component::WindowExt as _;
use gpui_kit::*;
use uuid::Uuid;

use crate::app::*;

const WS_LOG_MAX: usize = 5000;

enum GrpcUi {
    Schema(Arc<grpc::GrpcSchema>),
    SchemaError(String),
    Event(grpc::GrpcEvent),
    Error(String),
}

impl Reqster {
    fn tab_by_uid(&mut self, uid: Uuid) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.uid == uid)
    }

    fn is_active(&self, uid: Uuid) -> bool {
        self.tab().uid == uid
    }

    pub fn set_kind(&mut self, kind: RequestKind, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        if t.req.kind == kind {
            return;
        }
        t.req.kind = kind;
        t.dirty = true;
        let ph = crate::ui::url_placeholder(kind);
        self.url.update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        let t = self.tab_mut();
        // an open WebSocket connection makes no sense in another kind
        t.ws_tx = None;
        self.req_section = 0;
        self.resp_section = 0;
        self.show_response(window, cx);
        cx.notify();
    }

    // ================= WebSocket =================

    /// Opens a WebSocket, Socket.IO or MQTT connection, by the tab's kind.
    pub fn ws_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().ws_open() {
            return;
        }
        let kind = self.tab().req.kind;
        if self.tab().req.url.trim().is_empty() {
            window.push_notification(
                match kind {
                    RequestKind::SocketIo => t!("Type the Socket.IO server URL (http:// or https://)."),
                    RequestKind::Mqtt => t!("Type the broker URL (mqtt:// or mqtts://)."),
                    _ => t!("Type the WebSocket URL (ws:// or wss://)."),
                },
                cx,
            );
            return;
        }
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        let auth = self.effective_auth_for(&req, coll);
        let scope = self.scope(coll);
        let settings = &self.ws.settings;
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut live = Vec::new();
        let started = match kind {
            RequestKind::SocketIo => socketio::prepare(&req, Some(&auth), &scope, settings)
                .map(|target| drop(self.rt.spawn(socketio::run(target, cmd_rx, ev_tx)))),
            RequestKind::Mqtt => mqtt::prepare(&req, Some(&auth), &scope, settings).map(|target| {
                live = target.topics.clone();
                drop(self.rt.spawn(mqtt::run(target, cmd_rx, ev_tx)))
            }),
            _ => ws::prepare(&req, Some(&auth), &scope, settings)
                .map(|target| drop(self.rt.spawn(ws::run(target, cmd_rx, ev_tx)))),
        };
        if let Err(e) = started {
            self.tab_mut().ws_info = WsInfo::Failed(e.to_string());
            cx.notify();
            return;
        }
        self.tab_mut().mqtt_live = live;
        self.follow_stream(uid, cmd_tx, ev_rx, window, cx);
    }

    /// MQTT: subscribes to the topics added since connecting and leaves the
    /// ones removed.
    pub fn mqtt_apply_topics(&mut self, cx: &mut Context<Self>) {
        let coll = self.tab().coll;
        let scope = self.scope(coll);
        let wanted = mqtt::topics(&self.tab().req.ws.topics, &scope);
        let t = self.tab_mut();
        let Some(tx) = t.ws_tx.clone() else { return };
        for (topic, qos) in &wanted {
            if !t.mqtt_live.iter().any(|(l, q)| l == topic && q == qos) {
                let _ = tx.send(ws::WsCommand::Subscribe { topic: topic.clone(), qos: *qos });
            }
        }
        for (topic, _) in &t.mqtt_live {
            if !wanted.iter().any(|(w, _)| w == topic) {
                let _ = tx.send(ws::WsCommand::Unsubscribe(topic.clone()));
            }
        }
        t.mqtt_live = wanted;
        cx.notify();
    }

    /// Whether the MQTT topics in the editor differ from the subscribed ones.
    pub fn mqtt_topics_changed(&self) -> bool {
        let t = self.tab();
        t.req.kind == RequestKind::Mqtt
            && matches!(t.ws_info, WsInfo::Open { .. })
            && mqtt::topics(&t.req.ws.topics, &self.scope(t.coll)) != t.mqtt_live
    }

    /// Listens to server-sent events (SSE). Uses the same view as WebSocket.
    pub fn sse_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().ws_open() {
            return;
        }
        if self.tab().req.url.trim().is_empty() {
            window.push_notification(t!("Type the URL that sends the events."), cx);
            return;
        }
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        let auth = self.effective_auth_for(&req, coll);
        let scope = self.scope(coll);
        let client = self.client_for(coll);
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = tokio::sync::mpsc::unbounded_channel();
        self.rt.spawn(sse::run(client, req, Some(auth), scope, cmd_rx, ev_tx));
        self.follow_stream(uid, cmd_tx, ev_rx, window, cx);
    }

    /// Carries the events of a connection (WebSocket or SSE) to its tab.
    fn follow_stream(
        &mut self,
        uid: Uuid,
        cmd_tx: tokio::sync::mpsc::UnboundedSender<ws::WsCommand>,
        mut ev_rx: tokio::sync::mpsc::UnboundedReceiver<ws::WsEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let t = self.tab_mut();
            t.ws_tx = Some(cmd_tx);
            t.ws_info = WsInfo::Connecting;
            t.ws_handshake.clear();
        }
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            while let Some(ev) = ev_rx.recv().await {
                let alive = this
                    .update(cx, |this, cx| {
                        let mut history = None;
                        if let Some(t) = this.tab_by_uid(uid) {
                            match ev {
                                ws::WsEvent::Connected { status, headers, ms } => {
                                    history = Some((t.req.clone(), status, ms));
                                    t.ws_handshake = headers;
                                    t.ws_info = WsInfo::Open { status, ms };
                                }
                                ws::WsEvent::Message(m) => {
                                    t.ws_log.push(m);
                                    if t.ws_log.len() > WS_LOG_MAX {
                                        let extra = t.ws_log.len() - WS_LOG_MAX;
                                        t.ws_log.drain(..extra);
                                    }
                                }
                                ws::WsEvent::Closed { code, reason, by_server } => {
                                    t.ws_tx = None;
                                    t.ws_info = WsInfo::Closed { code, reason, by_server };
                                }
                                ws::WsEvent::Error(e) => {
                                    t.ws_tx = None;
                                    t.ws_info = WsInfo::Failed(e);
                                }
                            }
                        }
                        if let Some((req, status, ms)) = history {
                            this.ws.push_history(HistoryEntry {
                                id: Uuid::new_v4(),
                                at: chrono::Utc::now(),
                                request: req,
                                status: Some(status),
                                duration_ms: ms as u64,
                            });
                            this.persist();
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
            // the channel closed without notice (for example, the tab closed)
            let _ = this.update(cx, |this, cx| {
                if let Some(t) = this.tab_by_uid(uid) {
                    if matches!(t.ws_info, WsInfo::Connecting | WsInfo::Open { .. }) {
                        t.ws_tx = None;
                        t.ws_info = WsInfo::Closed { code: None, reason: String::new(), by_server: false };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn ws_disconnect(&mut self, cx: &mut Context<Self>) {
        if let Some(tx) = &self.tab().ws_tx {
            let _ = tx.send(ws::WsCommand::Close);
        }
        cx.notify();
    }

    fn ws_send_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let coll = self.tab().coll;
        let text = self.scope(coll).resolve(&text);
        let Some(tx) = self.tab().ws_tx.clone() else {
            window.push_notification(t!("Connect to the server first."), cx);
            return;
        };
        if !matches!(self.tab().ws_info, WsInfo::Open { .. }) {
            window.push_notification(t!("The connection is still opening."), cx);
            return;
        }
        let w = &self.tab().req.ws;
        let cmd = match self.tab().req.kind {
            RequestKind::SocketIo | RequestKind::Mqtt => {
                let name = self.scope(coll).resolve(w.event.trim());
                if name.is_empty() {
                    window.push_notification(
                        if self.tab().req.kind == RequestKind::Mqtt { t!("Type the topic to publish to.") } else { t!("Type the event name.") },
                        cx,
                    );
                    return;
                }
                ws::WsCommand::Emit { name, text, ack: w.ack, qos: w.qos, retain: w.retain }
            }
            _ => ws::WsCommand::Text(text),
        };
        let _ = tx.send(cmd);
    }

    pub fn ws_send_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.tab().req.ws.message.clone();
        if text.is_empty() {
            window.push_notification(t!("The message is empty."), cx);
            return;
        }
        self.ws_send_text(text, window, cx);
    }

    pub fn ws_send_saved(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.tab().req.ws.saved.get(ix).cloned() {
            self.ws_send_text(text, window, cx);
        }
    }

    pub fn ws_use_saved(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.tab().req.ws.saved.get(ix).cloned() {
            self.tab_mut().req.ws.message = text.clone();
            self.ws_msg.update(cx, |s, cx| s.set_value(text, window, cx));
            cx.notify();
        }
    }

    pub fn ws_save_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        let m = t.req.ws.message.clone();
        if m.trim().is_empty() {
            window.push_notification(t!("The message is empty."), cx);
            return;
        }
        if !t.req.ws.saved.contains(&m) {
            t.req.ws.saved.push(m);
            t.dirty = true;
        }
        cx.notify();
    }

    pub fn ws_remove_saved(&mut self, ix: usize, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        if ix < t.req.ws.saved.len() {
            t.req.ws.saved.remove(ix);
            t.dirty = true;
        }
        cx.notify();
    }

    pub fn ws_clear(&mut self, cx: &mut Context<Self>) {
        self.tab_mut().ws_log.clear();
        cx.notify();
    }

    pub fn ws_copy_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text: String = self
            .tab()
            .ws_log
            .iter()
            .map(|m| {
                let dir = if m.dir == ws::WsDir::Sent { "→" } else { "←" };
                let label = m.label.as_deref().map(|l| format!("[{l}] ")).unwrap_or_default();
                format!("{} {dir} {label}{}\n", m.at.with_timezone(&chrono::Local).format("%H:%M:%S%.3f"), m.display())
            })
            .collect();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        window.push_notification(t!("Messages copied."), cx);
    }

    // ================= gRPC =================

    pub fn grpc_set_reflection(&mut self, on: bool, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        t.req.grpc.use_reflection = on;
        t.dirty = true;
        t.schema = SchemaState::Idle;
        cx.notify();
    }

    pub fn grpc_add_protos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new().add_filter("Protocol Buffers", &["proto"]);
        crate::file_dialog::open_many(dialog, window, cx, |this, paths, window, cx| {
            let t = this.tab_mut();
            for p in paths {
                let s = p.display().to_string();
                if !t.req.grpc.proto_files.contains(&s) {
                    t.req.grpc.proto_files.push(s);
                }
            }
            t.req.grpc.use_reflection = false;
            t.schema = SchemaState::Idle;
            t.dirty = true;
            let text = t.req.grpc.proto_files.join("\n");
            this.grpc_protos.update(cx, |s, cx| s.set_value(text, window, cx));
            cx.notify();
        });
    }

    /// Loads the methods (by reflection or from the .proto files).
    pub fn grpc_load_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        if req.grpc.use_reflection && req.url.trim().is_empty() {
            window.push_notification(t!("Type the server address (for example localhost:50051)."), cx);
            return;
        }
        let auth = self.effective_auth_for(&req, coll);
        let scope = self.scope(coll);
        let settings = self.ws.settings.clone();
        self.tab_mut().schema = SchemaState::Loading;
        cx.notify();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.rt.spawn(async move {
            let r = async {
                if req.grpc.use_reflection {
                    let target = grpc::prepare(&req, Some(&auth), &scope, &settings)?;
                    grpc::load_schema(&req.grpc, &target).await
                } else {
                    grpc::load_protos(&req.grpc.proto_files, &req.grpc.import_paths)
                }
            }
            .await;
            let _ = tx.send(r);
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match r {
                    Ok(Ok(schema)) => this.grpc_schema_loaded(uid, Arc::new(schema), window, cx),
                    Ok(Err(e)) => {
                        if let Some(t) = this.tab_by_uid(uid) {
                            t.schema = SchemaState::Failed(e.to_string());
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn grpc_schema_loaded(&mut self, uid: Uuid, schema: Arc<grpc::GrpcSchema>, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.is_active(uid);
        let Some(t) = self.tab_by_uid(uid) else { return };
        t.schema = SchemaState::Ready(schema.clone());
        // with no method chosen, take the first one and build the example
        let need_method = t.req.grpc.method.trim().is_empty() || schema.find(&t.req.grpc.method).is_none();
        if need_method {
            if let Some(m) = schema.methods().first() {
                let full = m.full.clone();
                if active {
                    self.grpc_pick_method(full, window, cx);
                } else if let Some(t) = self.tab_by_uid(uid) {
                    t.req.grpc.method = full;
                }
            }
        }
    }

    pub fn grpc_pick_method(&mut self, full: String, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        let old_template = match &t.schema {
            SchemaState::Ready(s) => s.template(&t.req.grpc.method),
            _ => None,
        };
        t.req.grpc.method = full;
        t.dirty = true;
        // replace the message if it was empty or the previous method's example
        let msg = t.req.grpc.message.trim().to_string();
        if msg.is_empty() || msg == "{}" || old_template.map(|o| o.trim() == msg).unwrap_or(false) {
            self.grpc_fill_template(window, cx);
        }
        cx.notify();
    }

    pub fn grpc_fill_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab_mut();
        let SchemaState::Ready(schema) = &t.schema else {
            window.push_notification(t!("Load the methods to build the example."), cx);
            return;
        };
        let Some(tpl) = schema.template(&t.req.grpc.method) else {
            window.push_notification(t!("Pick a method first."), cx);
            return;
        };
        t.req.grpc.message = tpl.clone();
        t.dirty = true;
        self.grpc_msg.update(cx, |s, cx| s.set_value(tpl, window, cx));
        cx.notify();
    }

    pub fn grpc_invoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().sending {
            return;
        }
        let (req, coll, uid) = {
            let t = self.tab();
            (t.req.clone(), t.coll, t.uid)
        };
        if req.url.trim().is_empty() {
            window.push_notification(t!("Type the server address (for example localhost:50051)."), cx);
            return;
        }
        if req.grpc.method.trim().is_empty() {
            if matches!(self.tab().schema, SchemaState::Ready(_)) {
                window.push_notification(t!("Pick a method."), cx);
            } else {
                // first we need to know which methods exist
                self.grpc_load_schema(window, cx);
            }
            return;
        }
        let schema = match &self.tab().schema {
            SchemaState::Ready(s) => Some(s.clone()),
            _ => None,
        };
        let auth = self.effective_auth_for(&req, coll);
        let scope = self.scope(coll);
        let settings = self.ws.settings.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<GrpcUi>();
        let req2 = req.clone();
        let handle = self.rt.spawn(async move {
            let fail = |e: String| {
                let _ = tx.send(GrpcUi::Error(e));
            };
            let target = match grpc::prepare(&req2, Some(&auth), &scope, &settings) {
                Ok(t) => t,
                Err(e) => return fail(e.0),
            };
            let channel = match grpc::connect(&target).await {
                Ok(c) => c,
                Err(e) => return fail(e.0),
            };
            let schema = match schema {
                Some(s) => s,
                None => {
                    let r = if req2.grpc.use_reflection {
                        grpc::load_reflection(channel.clone(), &target).await
                    } else {
                        grpc::load_protos(&req2.grpc.proto_files, &req2.grpc.import_paths)
                    };
                    match r {
                        Ok(s) => {
                            let s = Arc::new(s);
                            let _ = tx.send(GrpcUi::Schema(s.clone()));
                            s
                        }
                        Err(e) => {
                            let _ = tx.send(GrpcUi::SchemaError(e.0.clone()));
                            return fail(e.0);
                        }
                    }
                }
            };
            let name = scope.resolve(&req2.grpc.method);
            if name.trim().is_empty() {
                return fail(t!("Pick a method from the list.").into());
            }
            let Some(method) = schema.find(&name) else {
                return fail(t!("The method '{name}' does not exist in the schema.", name = name));
            };
            let messages = match grpc::parse_messages(&method, &scope.resolve(&req2.grpc.message)) {
                Ok(m) => m,
                Err(e) => return fail(e.0),
            };
            let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel();
            let call = tokio::spawn(async move { grpc::call(channel, method, messages, &target, etx).await });
            while let Some(ev) = erx.recv().await {
                if tx.send(GrpcUi::Event(ev)).is_err() {
                    call.abort();
                    return;
                }
            }
        });
        {
            let t = self.tab_mut();
            t.job = Some(handle.abort_handle());
            t.sending = true;
            t.grpc = Some(GrpcView::default());
        }
        self.show_response(window, cx);
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let mut last_status: Option<(Option<i32>, f64)> = None;
            while let Some(msg) = rx.recv().await {
                let alive = this
                    .update_in(cx, |this, window, cx| {
                        let active = this.is_active(uid);
                        match msg {
                            GrpcUi::Schema(s) => {
                                let need_method = this
                                    .tab_by_uid(uid)
                                    .map(|t| t.req.grpc.method.trim().is_empty())
                                    .unwrap_or(false);
                                if let Some(t) = this.tab_by_uid(uid) {
                                    t.schema = SchemaState::Ready(s.clone());
                                }
                                if need_method {
                                    this.grpc_schema_loaded(uid, s, window, cx);
                                }
                            }
                            GrpcUi::SchemaError(e) => {
                                if let Some(t) = this.tab_by_uid(uid) {
                                    t.schema = SchemaState::Failed(e);
                                }
                            }
                            GrpcUi::Error(e) => {
                                if let Some(t) = this.tab_by_uid(uid) {
                                    t.grpc.get_or_insert_with(Default::default).error = Some(e);
                                }
                            }
                            GrpcUi::Event(ev) => {
                                if let Some(t) = this.tab_by_uid(uid) {
                                    let v = t.grpc.get_or_insert_with(Default::default);
                                    match ev {
                                        grpc::GrpcEvent::Headers(h, _) => v.headers = h,
                                        grpc::GrpcEvent::Message(m) => v.messages.push(m),
                                        grpc::GrpcEvent::Done(s) => {
                                            last_status = Some((Some(s.code), s.ms));
                                            v.status = Some(s);
                                        }
                                    }
                                }
                                if active {
                                    this.show_response(window, cx);
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let mut req_done = None;
                if let Some(t) = this.tab_by_uid(uid) {
                    t.sending = false;
                    t.job = None;
                    let v = t.grpc.get_or_insert_with(Default::default);
                    if v.status.is_none() && v.error.is_none() {
                        v.cancelled = true;
                    } else {
                        req_done = Some(req.clone());
                    }
                }
                if let Some(r) = req_done {
                    let ms = last_status.map(|(_, ms)| ms).unwrap_or(0.0);
                    this.ws.push_history(HistoryEntry {
                        id: Uuid::new_v4(),
                        at: chrono::Utc::now(),
                        request: r,
                        status: None,
                        duration_ms: ms as u64,
                    });
                    this.persist();
                }
                if this.is_active(uid) {
                    this.show_response(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

