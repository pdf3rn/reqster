//! WebSocket client (tokio-tungstenite). The connection runs in a tokio
//! task and talks to the UI through channels: incoming commands and
//! outgoing events.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::Connector;

use crate::http::{header_pairs, HttpError};
use crate::model::{Auth, Request, Settings};
use crate::vars::VarScope;

/// Resolved target (variables, auth and headers applied).
#[derive(Clone, Debug)]
pub struct WsTarget {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub verify_tls: bool,
    pub connect_timeout: Duration,
    /// Proxy from Settings (empty = the system one).
    pub proxy: String,
    /// Client certificate that applies to the server.
    pub client_cert: Option<crate::model::ClientCert>,
}

/// Builds the target of a WebSocket request. Accepts `ws://`, `wss://`,
/// `http://` and `https://` (converted) or a URL without a scheme (`ws://`).
pub fn prepare(
    req: &Request,
    auth: Option<&Auth>,
    scope: &VarScope,
    settings: &Settings,
) -> Result<WsTarget, HttpError> {
    let raw = scope.resolve(req.url_with_path_vars().trim());
    if raw.is_empty() {
        return Err(HttpError::InvalidUrl(crate::t!("the URL is empty").into()));
    }
    let with_scheme = if let Some(rest) = raw.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = raw.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if raw.contains("://") {
        raw.clone()
    } else {
        format!("ws://{raw}")
    };
    let mut url = url::Url::parse(&with_scheme)
        .map_err(|e| HttpError::InvalidUrl(format!("{with_scheme} ({e})")))?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(HttpError::InvalidUrl(crate::t!(
            "scheme '{scheme}' is not valid for WebSocket (use ws:// or wss://)",
            scheme = url.scheme()
        )));
    }
    let (headers, query) = header_pairs(req, auth, scope)?;
    if !query.is_empty() {
        let mut qp = url.query_pairs_mut();
        for (k, v) in &query {
            qp.append_pair(k, v);
        }
    }
    let client_cert = url
        .host_str()
        .and_then(|h| crate::model::ClientCert::find(&settings.client_certs, h, url.port_or_known_default().unwrap_or(443)))
        .cloned();
    Ok(WsTarget {
        url: url.to_string(),
        headers,
        verify_tls: settings.verify_tls,
        connect_timeout: Duration::from_secs(settings.timeout_secs.clamp(1, 60)),
        proxy: settings.proxy.clone(),
        client_cert,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsDir {
    Sent,
    Received,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WsPayload {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
}

#[derive(Clone, Debug)]
pub struct WsMessage {
    pub at: DateTime<Utc>,
    pub dir: WsDir,
    pub payload: WsPayload,
    /// Socket.IO event name or MQTT topic.
    pub label: Option<String>,
}

impl WsMessage {
    pub fn new(dir: WsDir, payload: WsPayload) -> Self {
        Self { at: Utc::now(), dir, payload, label: None }
    }

    pub fn labeled(dir: WsDir, label: impl Into<String>, text: impl Into<String>) -> Self {
        Self { at: Utc::now(), dir, payload: WsPayload::Text(text.into()), label: Some(label.into()) }
    }

    /// Text to show. Binary data is shown in hexadecimal (trimmed).
    pub fn display(&self) -> String {
        fn hex(b: &[u8]) -> String {
            let mut s: String = b.iter().take(256).map(|x| format!("{x:02x} ")).collect();
            if b.len() > 256 {
                s.push_str("…");
            }
            s.trim_end().to_string()
        }
        match &self.payload {
            WsPayload::Text(t) => t.clone(),
            WsPayload::Binary(b) => crate::t!("[binary, {n} bytes] {hex}", n = b.len(), hex = hex(b)),
            WsPayload::Ping(b) => format!("[ping] {}", hex(b)),
            WsPayload::Pong(b) => format!("[pong] {}", hex(b)),
        }
    }

    pub fn len(&self) -> usize {
        match &self.payload {
            WsPayload::Text(t) => t.len(),
            WsPayload::Binary(b) | WsPayload::Ping(b) | WsPayload::Pong(b) => b.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug)]
pub enum WsEvent {
    Connected {
        status: u16,
        headers: Vec<(String, String)>,
        ms: f64,
    },
    Message(WsMessage),
    Closed {
        code: Option<u16>,
        reason: String,
        by_server: bool,
    },
    Error(String),
}

#[derive(Clone, Debug)]
pub enum WsCommand {
    Text(String),
    Binary(Vec<u8>),
    Ping,
    Close,
    /// Socket.IO emit or MQTT publish.
    Emit {
        /// Event name or topic.
        name: String,
        text: String,
        /// Socket.IO: ask for an acknowledgement.
        ack: bool,
        /// MQTT: quality of service.
        qos: u8,
        /// MQTT: retained message.
        retain: bool,
    },
    /// MQTT: subscribe while connected.
    Subscribe { topic: String, qos: u8 },
    /// MQTT: stop receiving a topic.
    Unsubscribe(String),
}

/// Connects and serves the connection until it closes. Commands arrive
/// through `cmds`; if that channel closes, the connection closes too.
pub async fn run(target: WsTarget, mut cmds: UnboundedReceiver<WsCommand>, events: UnboundedSender<WsEvent>) {
    let mut request = match target.url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => {
            let _ = events.send(WsEvent::Error(crate::t!("Invalid URL: {e}", e = e)));
            return;
        }
    };
    for (k, v) in &target.headers {
        let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) else {
            let _ = events.send(WsEvent::Error(crate::t!("Invalid header '{e}'", e = k)));
            return;
        };
        request.headers_mut().insert(name, val);
    }
    let secure = target.url.starts_with("wss://");
    let connector = if secure {
        match crate::tls::config_for(target.verify_tls, &[b"http/1.1"], target.client_cert.as_ref()) {
            Ok(c) => Connector::Rustls(c),
            Err(e) => {
                let _ = events.send(WsEvent::Error(e));
                return;
            }
        }
    } else {
        Connector::Plain
    };
    let (host, port) = match url::Url::parse(&target.url) {
        Ok(u) => (
            u.host_str().unwrap_or("").trim_matches(|c| c == '[' || c == ']').to_string(),
            u.port_or_known_default().unwrap_or(if secure { 443 } else { 80 }),
        ),
        Err(e) => {
            let _ = events.send(WsEvent::Error(crate::t!("Invalid URL: {e}", e = e)));
            return;
        }
    };

    let start = Instant::now();
    let tcp = match crate::net::open(&host, port, secure, &target.proxy, target.connect_timeout).await {
        Ok(s) => s,
        Err(e) => {
            let _ = events.send(WsEvent::Error(crate::t!("Could not connect: {e}", e = e)));
            return;
        }
    };
    let connect = tokio_tungstenite::client_async_tls_with_config(request, tcp, None, Some(connector));
    let (stream, resp) = match tokio::time::timeout(target.connect_timeout, connect).await {
        Err(_) => {
            let _ = events.send(WsEvent::Error(crate::t!("Could not connect: timed out").into()));
            return;
        }
        Ok(Err(e)) => {
            let _ = events.send(WsEvent::Error(describe(&e)));
            return;
        }
        Ok(Ok(x)) => x,
    };
    let _ = events.send(WsEvent::Connected {
        status: resp.status().as_u16(),
        headers: resp
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect(),
        ms: start.elapsed().as_secs_f64() * 1000.0,
    });

    let (mut sink, mut source) = stream.split();
    let mut closing = false;
    // after asking to close, wait a few seconds for the server reply
    let close_deadline = tokio::time::sleep(Duration::from_secs(3600 * 24 * 365));
    tokio::pin!(close_deadline);
    loop {
        tokio::select! {
            cmd = cmds.recv(), if !closing => {
                let msg = match cmd {
                    Some(WsCommand::Text(t)) => Message::text(t),
                    Some(WsCommand::Binary(b)) => Message::binary(b),
                    Some(WsCommand::Ping) => Message::Ping(Vec::new().into()),
                    // Only meaningful for Socket.IO and MQTT.
                    Some(WsCommand::Emit { .. } | WsCommand::Subscribe { .. } | WsCommand::Unsubscribe(_)) => continue,
                    Some(WsCommand::Close) | None => {
                        closing = true;
                        close_deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(5));
                        let _ = sink
                            .send(Message::Close(Some(CloseFrame { code: CloseCode::Normal, reason: "".into() })))
                            .await;
                        continue;
                    }
                };
                let shown = to_payload(&msg);
                match sink.send(msg).await {
                    Ok(()) => {
                        if let Some(p) = shown {
                            let _ = events.send(WsEvent::Message(WsMessage::new(WsDir::Sent, p)));
                        }
                    }
                    Err(e) => {
                        let _ = events.send(WsEvent::Error(describe(&e)));
                        return;
                    }
                }
            }
            _ = &mut close_deadline, if closing => {
                let _ = events.send(WsEvent::Closed { code: Some(1000), reason: String::new(), by_server: false });
                return;
            }
            next = source.next() => {
                match next {
                    None => {
                        let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the connection ended").into(), by_server: true });
                        return;
                    }
                    Some(Err(e)) => {
                        let _ = events.send(WsEvent::Error(describe(&e)));
                        return;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let (code, reason) = frame
                            .map(|f| (Some(u16::from(f.code)), f.reason.to_string()))
                            .unwrap_or((None, String::new()));
                        let _ = events.send(WsEvent::Closed { code, reason, by_server: !closing });
                        return;
                    }
                    Some(Ok(msg)) => {
                        if let Some(p) = to_payload(&msg) {
                            let _ = events.send(WsEvent::Message(WsMessage::new(WsDir::Received, p)));
                        }
                    }
                }
            }
        }
    }
}

fn to_payload(msg: &Message) -> Option<WsPayload> {
    Some(match msg {
        Message::Text(t) => WsPayload::Text(t.to_string()),
        Message::Binary(b) => WsPayload::Binary(b.to_vec()),
        Message::Ping(b) => WsPayload::Ping(b.to_vec()),
        Message::Pong(b) => WsPayload::Pong(b.to_vec()),
        Message::Close(_) | Message::Frame(_) => return None,
    })
}

fn describe(e: &tokio_tungstenite::tungstenite::Error) -> String {
    let s = describe_inner(e);
    if s.contains("certificate") {
        crate::t!("{s}. The certificate is not trusted; if it is a test server, turn off TLS verification in Settings (or use -k in the terminal)", s = s)
    } else {
        s
    }
}

fn describe_inner(e: &tokio_tungstenite::tungstenite::Error) -> String {
    use tokio_tungstenite::tungstenite::Error as E;
    match e {
        E::Http(resp) => {
            let body = resp
                .body()
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let mut s = crate::t!(
                "The server refused the connection: HTTP {code} {reason}",
                code = resp.status().as_u16(),
                reason = resp.status().canonical_reason().unwrap_or("")
            );
            if !body.trim().is_empty() {
                s.push_str(&format!(" ({})", body.trim().chars().take(300).collect::<String>()));
            }
            s
        }
        E::Io(io) => crate::t!("Could not connect: {e}", e = io),
        E::Tls(t) => crate::t!("TLS error: {e}", e = t),
        E::ConnectionClosed | E::AlreadyClosed => crate::t!("The connection was already closed").into(),
        other => other.to_string(),
    }
}
