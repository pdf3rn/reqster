//! Cliente WebSocket (tokio-tungstenite). La conexión corre en una tarea de
//! tokio y se comunica con la interfaz por canales: comandos de entrada y
//! eventos de salida.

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

/// Destino ya resuelto (variables, auth y headers aplicados).
#[derive(Clone, Debug)]
pub struct WsTarget {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub verify_tls: bool,
    pub connect_timeout: Duration,
    /// Proxy de Ajustes (vacío = el del sistema).
    pub proxy: String,
    /// Certificado de cliente que corresponde al servidor.
    pub client_cert: Option<crate::model::ClientCert>,
}

/// Arma el destino de una petición WebSocket. Acepta `ws://`, `wss://`,
/// `http://` y `https://` (se convierten) o una URL sin esquema (`ws://`).
pub fn prepare(
    req: &Request,
    auth: Option<&Auth>,
    scope: &VarScope,
    settings: &Settings,
) -> Result<WsTarget, HttpError> {
    let raw = scope.resolve(req.url_with_path_vars().trim());
    if raw.is_empty() {
        return Err(HttpError::InvalidUrl("la URL está vacía".into()));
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
        return Err(HttpError::InvalidUrl(format!(
            "esquema «{}» no válido para WebSocket (usá ws:// o wss://)",
            url.scheme()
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
}

impl WsMessage {
    pub fn new(dir: WsDir, payload: WsPayload) -> Self {
        Self { at: Utc::now(), dir, payload }
    }

    /// Texto para mostrar. Lo binario se muestra en hexadecimal (recortado).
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
            WsPayload::Binary(b) => format!("[binario, {} bytes] {}", b.len(), hex(b)),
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
}

/// Conecta y atiende la conexión hasta que se cierre. Los comandos llegan por
/// `cmds`; si ese canal se cierra, la conexión se cierra también.
pub async fn run(target: WsTarget, mut cmds: UnboundedReceiver<WsCommand>, events: UnboundedSender<WsEvent>) {
    let mut request = match target.url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => {
            let _ = events.send(WsEvent::Error(format!("URL inválida: {e}")));
            return;
        }
    };
    for (k, v) in &target.headers {
        let (Ok(name), Ok(val)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) else {
            let _ = events.send(WsEvent::Error(format!("Header inválido «{k}»")));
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
            let _ = events.send(WsEvent::Error(format!("URL inválida: {e}")));
            return;
        }
    };

    let start = Instant::now();
    let tcp = match crate::net::open(&host, port, secure, &target.proxy, target.connect_timeout).await {
        Ok(s) => s,
        Err(e) => {
            let _ = events.send(WsEvent::Error(format!("No se pudo conectar: {e}")));
            return;
        }
    };
    let connect = tokio_tungstenite::client_async_tls_with_config(request, tcp, None, Some(connector));
    let (stream, resp) = match tokio::time::timeout(target.connect_timeout, connect).await {
        Err(_) => {
            let _ = events.send(WsEvent::Error("No se pudo conectar: se agotó el tiempo de espera".into()));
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
    // tras pedir el cierre se espera la respuesta del servidor unos segundos
    let close_deadline = tokio::time::sleep(Duration::from_secs(3600 * 24 * 365));
    tokio::pin!(close_deadline);
    loop {
        tokio::select! {
            cmd = cmds.recv(), if !closing => {
                let msg = match cmd {
                    Some(WsCommand::Text(t)) => Message::text(t),
                    Some(WsCommand::Binary(b)) => Message::binary(b),
                    Some(WsCommand::Ping) => Message::Ping(Vec::new().into()),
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
                        let _ = events.send(WsEvent::Closed { code: None, reason: "la conexión terminó".into(), by_server: true });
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
        format!("{s}. El certificado no es de confianza; si es un servidor de prueba, desactivá la verificación TLS en Ajustes (o usá -k en la terminal)")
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
            let mut s = format!(
                "El servidor rechazó la conexión: HTTP {} {}",
                resp.status().as_u16(),
                resp.status().canonical_reason().unwrap_or("")
            );
            if !body.trim().is_empty() {
                s.push_str(&format!(" ({})", body.trim().chars().take(300).collect::<String>()));
            }
            s
        }
        E::Io(io) => format!("No se pudo conectar: {io}"),
        E::Tls(t) => format!("Error de TLS: {t}"),
        E::ConnectionClosed | E::AlreadyClosed => "La conexión ya estaba cerrada".into(),
        other => other.to_string(),
    }
}
