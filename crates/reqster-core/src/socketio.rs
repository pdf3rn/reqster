//! Socket.IO client (protocol 5, Engine.IO 4) over the WebSocket transport.
//! It sits between the UI channels and [`crate::ws::run`]: it joins the
//! namespace, answers the server's pings and turns packets into named
//! events.

use std::collections::HashMap;

use serde_json::Value;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::http::HttpError;
use crate::model::{Auth, Request, Settings};
use crate::vars::VarScope;
use crate::ws::{self, WsCommand, WsDir, WsEvent, WsMessage, WsPayload, WsTarget};

pub const DEFAULT_PATH: &str = "/socket.io/";

#[derive(Clone, Debug)]
pub struct SioTarget {
    pub ws: WsTarget,
    /// Namespace, `/` by default.
    pub namespace: String,
    /// Object sent as `auth` with the namespace CONNECT packet.
    pub auth: Option<Value>,
}

/// Builds the target: the URL's path is the namespace, and the connection
/// goes to the Socket.IO path with `EIO=4&transport=websocket`.
pub fn prepare(req: &Request, auth: Option<&Auth>, scope: &VarScope, settings: &Settings) -> Result<SioTarget, HttpError> {
    let mut ws = ws::prepare(req, auth, scope, settings)?;
    let mut url = url::Url::parse(&ws.url).map_err(|e| HttpError::InvalidUrl(e.to_string()))?;
    let engine_path = {
        let p = scope.resolve(req.ws.path.trim());
        let p = if p.is_empty() { DEFAULT_PATH.to_string() } else { p };
        let p = if p.starts_with('/') { p } else { format!("/{p}") };
        if p.ends_with('/') { p } else { format!("{p}/") }
    };
    let path = url.path().trim_end_matches('/').to_string();
    let namespace = if path.is_empty() || format!("{path}/") == engine_path {
        "/".to_string()
    } else {
        path
    };
    url.set_path(&engine_path);
    {
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| k != "EIO" && k != "transport")
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        let mut q = url.query_pairs_mut();
        q.clear();
        for (k, v) in &pairs {
            q.append_pair(k, v);
        }
        q.append_pair("EIO", "4");
        q.append_pair("transport", "websocket");
    }
    ws.url = url.to_string();
    let raw = scope.resolve(req.ws.auth_payload.trim());
    let auth = if raw.is_empty() {
        None
    } else {
        match serde_json::from_str::<Value>(&raw) {
            Ok(v @ Value::Object(_)) => Some(v),
            _ => return Err(HttpError::InvalidUrl(crate::t!("the auth payload must be a JSON object").into())),
        }
    };
    Ok(SioTarget { ws, namespace, auth })
}

/// Arguments of an emit: nothing, one JSON value, or the text as a string.
pub fn emit_args(text: &str) -> Vec<Value> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    vec![serde_json::from_str::<Value>(t).unwrap_or_else(|_| Value::String(text.to_string()))]
}

fn ns_prefix(ns: &str) -> String {
    if ns == "/" {
        String::new()
    } else {
        format!("{ns},")
    }
}

/// A decoded Socket.IO packet.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub kind: u8,
    pub namespace: String,
    pub id: Option<u64>,
    pub data: Option<Value>,
}

/// Decodes the Socket.IO part of an Engine.IO message (after the leading `4`).
pub fn decode(s: &str) -> Option<Packet> {
    let mut chars = s.char_indices();
    let (_, k) = chars.next()?;
    let kind = k.to_digit(10)? as u8;
    let mut rest = &s[1..];
    // Binary packets carry a count of attachments first: `51-...`.
    if kind == 5 || kind == 6 {
        if let Some(i) = rest.find('-') {
            rest = &rest[i + 1..];
        }
    }
    let mut namespace = "/".to_string();
    if rest.starts_with('/') {
        let end = rest.find(',').unwrap_or(rest.len());
        namespace = rest[..end].to_string();
        rest = rest.get(end + 1..).unwrap_or("");
    }
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    let id = if digits > 0 { rest[..digits].parse().ok() } else { None };
    rest = &rest[digits..];
    let data = if rest.is_empty() { None } else { serde_json::from_str(rest).ok() };
    Some(Packet { kind, namespace, id, data })
}

fn pretty_args(args: &[Value]) -> String {
    match args {
        [] => String::new(),
        [one] => match one {
            Value::String(s) => s.clone(),
            v => json_text(v),
        },
        many => json_text(&Value::Array(many.to_vec())),
    }
}

/// Short JSON stays on one line; longer JSON is indented.
pub(crate) fn json_text(v: &Value) -> String {
    let flat = serde_json::to_string(v).unwrap_or_default();
    if flat.chars().count() <= 100 {
        flat
    } else {
        serde_json::to_string_pretty(v).unwrap_or(flat)
    }
}

/// Connects and serves the connection with the same channels as WebSocket.
/// `WsCommand::Emit` emits an event; `WsCommand::Text` emits `message`.
pub async fn run(target: SioTarget, mut cmds: UnboundedReceiver<WsCommand>, events: UnboundedSender<WsEvent>) {
    let (inner_tx, inner_rx) = unbounded_channel();
    let (inner_ev_tx, mut inner_ev) = unbounded_channel();
    tokio::spawn(ws::run(target.ws.clone(), inner_rx, inner_ev_tx));
    let ns = target.namespace.clone();
    let prefix = ns_prefix(&ns);
    let mut handshake: Option<(u16, Vec<(String, String)>, f64)> = None;
    let mut joined = false;
    let mut next_ack: u64 = 0;
    let mut pending: HashMap<u64, String> = HashMap::new();
    let mut closing = false;
    // Some servers emit from their connect handler before confirming the
    // join; those events are shown right after the join.
    let mut early: Vec<WsMessage> = Vec::new();
    let deliver = |early: &mut Vec<WsMessage>, joined: bool, m: WsMessage| {
        if joined {
            let _ = events.send(WsEvent::Message(m));
        } else {
            early.push(m);
        }
    };

    loop {
        tokio::select! {
            ev = inner_ev.recv() => {
                let Some(ev) = ev else { return };
                match ev {
                    WsEvent::Connected { status, headers, ms } => handshake = Some((status, headers, ms)),
                    WsEvent::Closed { code, reason, by_server } => {
                        let _ = events.send(WsEvent::Closed { code, reason, by_server: by_server && !closing });
                        return;
                    }
                    WsEvent::Error(e) => {
                        let _ = events.send(WsEvent::Error(e));
                        return;
                    }
                    WsEvent::Message(m) => {
                        if m.dir == WsDir::Sent {
                            continue;
                        }
                        let WsPayload::Text(text) = &m.payload else { continue };
                        let Some(first) = text.chars().next() else { continue };
                        match first {
                            // Engine.IO open: join the namespace.
                            '0' => {
                                let auth = target.auth.as_ref().map(|a| a.to_string()).unwrap_or_default();
                                let _ = inner_tx.send(WsCommand::Text(format!("40{prefix}{auth}")));
                            }
                            // Ping from the server.
                            '2' => {
                                let _ = inner_tx.send(WsCommand::Text(format!("3{}", &text[1..])));
                            }
                            '1' => {
                                let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the server closed the session").into(), by_server: true });
                                let _ = inner_tx.send(WsCommand::Close);
                                return;
                            }
                            '4' => {
                                let Some(p) = decode(&text[1..]) else { continue };
                                if p.namespace != ns {
                                    continue;
                                }
                                match p.kind {
                                    0 => {
                                        joined = true;
                                        let (status, headers, ms) = handshake.clone().unwrap_or((101, Vec::new(), 0.0));
                                        let _ = events.send(WsEvent::Connected { status, headers, ms });
                                        let sid = p.data.as_ref().and_then(|d| d.get("sid")).and_then(|s| s.as_str()).unwrap_or("");
                                        let _ = events.send(WsEvent::Message(WsMessage::labeled(
                                            WsDir::Received,
                                            "connect",
                                            crate::t!("Joined {ns} (session {sid})", ns = ns, sid = sid),
                                        )));
                                        for m in early.drain(..) {
                                            let _ = events.send(WsEvent::Message(m));
                                        }
                                    }
                                    1 => {
                                        let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the server closed the namespace").into(), by_server: true });
                                        let _ = inner_tx.send(WsCommand::Close);
                                        return;
                                    }
                                    2 | 5 => {
                                        let args = match p.data {
                                            Some(Value::Array(a)) => a,
                                            _ => Vec::new(),
                                        };
                                        let name = args.first().and_then(|v| v.as_str()).unwrap_or("message").to_string();
                                        let body = if p.kind == 5 {
                                            crate::t!("[event with binary data, not shown]").to_string()
                                        } else {
                                            pretty_args(args.get(1..).unwrap_or(&[]))
                                        };
                                        deliver(&mut early, joined, WsMessage::labeled(WsDir::Received, name, body));
                                    }
                                    3 | 6 => {
                                        let args = match p.data {
                                            Some(Value::Array(a)) => a,
                                            _ => Vec::new(),
                                        };
                                        let label = p
                                            .id
                                            .and_then(|id| pending.remove(&id))
                                            .map(|n| crate::t!("ack {name}", name = n))
                                            .unwrap_or_else(|| "ack".to_string());
                                        deliver(&mut early, joined, WsMessage::labeled(WsDir::Received, label, pretty_args(&args)));
                                    }
                                    4 => {
                                        let msg = p
                                            .data
                                            .as_ref()
                                            .and_then(|d| d.get("message").and_then(|m| m.as_str()).map(String::from).or_else(|| d.as_str().map(String::from)))
                                            .unwrap_or_default();
                                        let _ = events.send(WsEvent::Error(crate::t!("The server refused to join {ns}: {msg}", ns = ns, msg = msg)));
                                        let _ = inner_tx.send(WsCommand::Close);
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            cmd = cmds.recv(), if !closing => {
                let (name, text, ack) = match cmd {
                    Some(WsCommand::Emit { name, text, ack, .. }) => (name, text, ack),
                    Some(WsCommand::Text(text)) => ("message".to_string(), text, false),
                    Some(WsCommand::Close) | None => {
                        closing = true;
                        if joined {
                            let _ = inner_tx.send(WsCommand::Text(format!("41{prefix}")));
                        }
                        let _ = inner_tx.send(WsCommand::Close);
                        continue;
                    }
                    Some(_) => continue,
                };
                if !joined {
                    let _ = events.send(WsEvent::Message(WsMessage::labeled(WsDir::Sent, name, crate::t!("Not sent: still joining the namespace"))));
                    continue;
                }
                let name = if name.trim().is_empty() { "message".to_string() } else { name.trim().to_string() };
                let mut arr = vec![Value::String(name.clone())];
                let args = emit_args(&text);
                arr.extend(args.iter().cloned());
                let id = if ack {
                    let id = next_ack;
                    next_ack += 1;
                    pending.insert(id, name.clone());
                    id.to_string()
                } else {
                    String::new()
                };
                let packet = format!("42{prefix}{id}{}", Value::Array(arr));
                let _ = inner_tx.send(WsCommand::Text(packet));
                let _ = events.send(WsEvent::Message(WsMessage::labeled(WsDir::Sent, name, pretty_args(&args))));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Method, RequestKind};

    #[test]
    fn decode_packets() {
        let p = decode(r#"2["chat",{"a":1}]"#).unwrap();
        assert_eq!((p.kind, p.namespace.as_str(), p.id), (2, "/", None));
        let p = decode(r#"3/admin,12["ok"]"#).unwrap();
        assert_eq!((p.kind, p.namespace.as_str(), p.id), (3, "/admin", Some(12)));
        assert_eq!(p.data, Some(serde_json::json!(["ok"])));
        let p = decode(r#"0{"sid":"x"}"#).unwrap();
        assert_eq!(p.kind, 0);
        let p = decode("1/admin,").unwrap();
        assert_eq!((p.kind, p.namespace.as_str()), (1, "/admin"));
    }

    #[test]
    fn prepare_url_and_namespace() {
        let mut r = Request::new(Method::Get, "http://localhost:3000/admin?token=1");
        r.kind = RequestKind::SocketIo;
        let t = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
        assert_eq!(t.namespace, "/admin");
        assert_eq!(t.ws.url, "ws://localhost:3000/socket.io/?token=1&EIO=4&transport=websocket");
        let mut r = Request::new(Method::Get, "https://h.io/socket.io/");
        r.ws.auth_payload = r#"{"token":"abc"}"#.into();
        let t = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
        assert_eq!(t.namespace, "/");
        assert!(t.ws.url.starts_with("wss://h.io/socket.io/?EIO=4"));
        assert_eq!(t.auth, Some(serde_json::json!({"token":"abc"})));
        assert_eq!(emit_args("hello"), vec![Value::String("hello".into())]);
        assert_eq!(emit_args(r#"{"a":1}"#), vec![serde_json::json!({"a":1})]);
    }

    /// Talks to a tiny Socket.IO server written here.
    #[test]
    fn talks_to_a_server() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut s = tokio_tungstenite::accept_async(tcp).await.unwrap();
                s.send(Message::text(r#"0{"sid":"e1","upgrades":[],"pingInterval":25000,"pingTimeout":20000}"#)).await.unwrap();
                while let Some(Ok(m)) = s.next().await {
                    let Message::Text(t) = m else { continue };
                    let t = t.to_string();
                    if t.starts_with("40") {
                        s.send(Message::text(r#"40{"sid":"s1"}"#)).await.unwrap();
                        s.send(Message::text("2")).await.unwrap();
                    } else if let Some(rest) = t.strip_prefix("420") {
                        // Acknowledge with the same arguments.
                        let args: Vec<Value> = serde_json::from_str(rest).unwrap();
                        s.send(Message::text(format!("430{}", Value::Array(args[1..].to_vec())))).await.unwrap();
                        s.send(Message::text(r#"42["news",{"n":1}]"#)).await.unwrap();
                    } else if t == "3" {
                        // pong
                    } else if t.starts_with("41") {
                        let _ = s.close(None).await;
                        break;
                    }
                }
            });
            let mut r = Request::new(Method::Get, format!("http://{addr}"));
            r.ws.auth_payload = r#"{"token":"x"}"#.into();
            let target = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
            let (tx, rx) = unbounded_channel();
            let (etx, mut erx) = unbounded_channel();
            tokio::spawn(run(target, rx, etx));
            let mut got = Vec::new();
            while let Some(ev) = tokio::time::timeout(std::time::Duration::from_secs(5), erx.recv()).await.unwrap() {
                match ev {
                    WsEvent::Connected { .. } => {
                        tx.send(WsCommand::Emit { name: "hello".into(), text: r#"{"x":2}"#.into(), ack: true, qos: 0, retain: false }).unwrap();
                    }
                    WsEvent::Message(m) => {
                        let label = m.label.clone().unwrap_or_default();
                        got.push((m.dir, label.clone(), m.display()));
                        if label == "news" {
                            tx.send(WsCommand::Close).unwrap();
                        }
                    }
                    WsEvent::Closed { .. } => break,
                    WsEvent::Error(e) => panic!("{e}"),
                }
            }
            let labels: Vec<&str> = got.iter().map(|g| g.1.as_str()).collect();
            assert_eq!(labels, vec!["connect", "hello", "ack hello", "news"], "{got:?}");
            assert!(got[2].2.contains("\"x\":2"));
        });
    }
}
