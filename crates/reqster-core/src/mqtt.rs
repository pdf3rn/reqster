//! MQTT 3.1.1 client over TCP or TLS. Speaks to the UI with the same
//! channels as WebSocket: `WsCommand::Emit` publishes, `Subscribe` and
//! `Unsubscribe` change the topics, and every message that arrives is a
//! `WsMessage` labeled with its topic.

use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::http::HttpError;
use crate::model::{Auth, ClientCert, KeyValue, Request, Settings};
use crate::vars::VarScope;
use crate::ws::{WsCommand, WsDir, WsEvent, WsMessage};

const KEEP_ALIVE: u16 = 60;
const MAX_PACKET: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct MqttTarget {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub topics: Vec<(String, u8)>,
    pub verify_tls: bool,
    pub proxy: String,
    pub connect_timeout: Duration,
    pub client_cert: Option<ClientCert>,
}

/// Reads `mqtt://`, `mqtts://`, `ssl://`, `tcp://` or a bare `host:port`.
pub fn prepare(req: &Request, auth: Option<&Auth>, scope: &VarScope, settings: &Settings) -> Result<MqttTarget, HttpError> {
    let raw = scope.resolve(req.url.trim());
    if raw.is_empty() {
        return Err(HttpError::InvalidUrl(crate::t!("the URL is empty").into()));
    }
    let with_scheme = if raw.contains("://") { raw.clone() } else { format!("mqtt://{raw}") };
    let url = url::Url::parse(&with_scheme).map_err(|e| HttpError::InvalidUrl(format!("{with_scheme} ({e})")))?;
    let tls = match url.scheme() {
        "mqtt" | "tcp" => false,
        "mqtts" | "ssl" | "tls" => true,
        "ws" | "wss" => {
            return Err(HttpError::InvalidUrl(
                crate::t!("MQTT over WebSocket is not supported yet; use mqtt:// or mqtts://").into(),
            ))
        }
        other => {
            return Err(HttpError::InvalidUrl(crate::t!(
                "scheme '{scheme}' is not valid for MQTT (use mqtt:// or mqtts://)",
                scheme = other
            )))
        }
    };
    let host = url
        .host_str()
        .ok_or_else(|| HttpError::InvalidUrl(crate::t!("the URL has no host").into()))?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    let port = url.port().unwrap_or(if tls { 8883 } else { 1883 });
    let mut username = (!url.username().is_empty()).then(|| url.username().to_string());
    let mut password = url.password().map(String::from);
    if let Some(Auth::Basic { username: u, password: p }) = auth {
        if !u.is_empty() {
            username = Some(scope.resolve(u));
            password = Some(scope.resolve(p));
        }
    }
    let client_id = {
        let c = scope.resolve(req.ws.client_id.trim());
        if c.is_empty() {
            format!("reqster-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
        } else {
            c
        }
    };
    let topics = topics(&req.ws.topics, scope);
    let client_cert = ClientCert::find(&settings.client_certs, &host, port).cloned();
    Ok(MqttTarget {
        host,
        port,
        tls,
        client_id,
        username,
        password,
        topics,
        verify_tls: settings.verify_tls,
        proxy: settings.proxy.clone(),
        connect_timeout: Duration::from_secs(settings.timeout_secs.clamp(1, 60)),
        client_cert,
    })
}

/// Enabled topic rows with their QoS (the value, 0 to 2).
pub fn topics(rows: &[KeyValue], scope: &VarScope) -> Vec<(String, u8)> {
    rows.iter()
        .filter(|t| t.enabled && !t.key.trim().is_empty())
        .map(|t| (scope.resolve(t.key.trim()), t.value.trim().parse::<u8>().unwrap_or(0).min(2)))
        .collect()
}

// ---------- encoding ----------

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn packet(first: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![first];
    let mut n = body.len();
    loop {
        let mut b = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

pub fn connect_packet(t: &MqttTarget) -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, "MQTT");
    body.push(4);
    let mut flags = 0x02; // clean session
    if t.username.is_some() {
        flags |= 0x80;
        if t.password.is_some() {
            flags |= 0x40;
        }
    }
    body.push(flags);
    body.extend_from_slice(&KEEP_ALIVE.to_be_bytes());
    put_str(&mut body, &t.client_id);
    if let Some(u) = &t.username {
        put_str(&mut body, u);
        if let Some(p) = &t.password {
            put_str(&mut body, p);
        }
    }
    packet(0x10, &body)
}

pub fn publish_packet(topic: &str, payload: &[u8], qos: u8, retain: bool, id: u16) -> Vec<u8> {
    let mut body = Vec::new();
    put_str(&mut body, topic);
    if qos > 0 {
        body.extend_from_slice(&id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    packet(0x30 | (qos.min(2) << 1) | retain as u8, &body)
}

fn subscribe_packet(topics: &[(String, u8)], id: u16) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    for (t, q) in topics {
        put_str(&mut body, t);
        body.push(*q);
    }
    packet(0x82, &body)
}

fn unsubscribe_packet(topic: &str, id: u16) -> Vec<u8> {
    let mut body = id.to_be_bytes().to_vec();
    put_str(&mut body, topic);
    packet(0xA2, &body)
}

fn id_packet(first: u8, id: u16) -> Vec<u8> {
    packet(first, &id.to_be_bytes())
}

// ---------- decoding ----------

#[derive(Debug, PartialEq, Eq)]
pub struct Raw {
    pub first: u8,
    pub body: Vec<u8>,
}

async fn read_packet<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<Raw> {
    let first = r.read_u8().await?;
    let mut len: usize = 0;
    let mut mult = 1;
    for _ in 0..4 {
        let b = r.read_u8().await?;
        len += (b & 0x7f) as usize * mult;
        if b & 0x80 == 0 {
            break;
        }
        mult *= 128;
    }
    if len > MAX_PACKET {
        return Err(std::io::Error::other(crate::t!("packet too large")));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    Ok(Raw { first, body })
}

/// A decoded PUBLISH.
#[derive(Debug, PartialEq, Eq)]
pub struct Publish {
    pub topic: String,
    pub qos: u8,
    pub retain: bool,
    pub id: Option<u16>,
    pub payload: Vec<u8>,
}

pub fn parse_publish(raw: &Raw) -> Option<Publish> {
    let qos = (raw.first >> 1) & 3;
    let b = &raw.body;
    let tl = u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize;
    let topic = String::from_utf8_lossy(b.get(2..2 + tl)?).into_owned();
    let mut at = 2 + tl;
    let id = if qos > 0 {
        let id = u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]);
        at += 2;
        Some(id)
    } else {
        None
    };
    Some(Publish { topic, qos, retain: raw.first & 1 == 1, id, payload: b.get(at..)?.to_vec() })
}

fn payload_text(p: &[u8]) -> String {
    match std::str::from_utf8(p) {
        Ok(s) => {
            let t = s.trim_start();
            if t.starts_with('{') || t.starts_with('[') {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(s) {
                    return serde_json::to_string_pretty(&v).unwrap_or_else(|_| s.to_string());
                }
            }
            s.to_string()
        }
        Err(_) => {
            let hex: String = p.iter().take(256).map(|x| format!("{x:02x} ")).collect();
            crate::t!("[binary, {n} bytes] {hex}", n = p.len(), hex = hex.trim_end())
        }
    }
}

fn connack_error(code: u8) -> String {
    match code {
        1 => crate::t!("The broker does not accept MQTT 3.1.1").into(),
        2 => crate::t!("The broker rejected the client ID").into(),
        3 => crate::t!("The MQTT service is unavailable").into(),
        4 => crate::t!("Wrong username or password").into(),
        5 => crate::t!("Not authorized").into(),
        n => crate::t!("The broker refused the connection (code {n})", n = n),
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

async fn open(t: &MqttTarget) -> Result<Box<dyn Stream>, String> {
    let tcp = crate::net::open(&t.host, t.port, t.tls, &t.proxy, t.connect_timeout)
        .await
        .map_err(|e| crate::t!("Could not connect: {e}", e = e))?;
    if !t.tls {
        return Ok(Box::new(tcp));
    }
    let cfg = crate::tls::config_for(t.verify_tls, &[], t.client_cert.as_ref())?;
    let name = rustls_pki_types::ServerName::try_from(t.host.clone()).map_err(|e| e.to_string())?;
    let tls = tokio_rustls::TlsConnector::from(cfg)
        .connect(name, tcp)
        .await
        .map_err(|e| crate::t!("TLS error: {e}", e = e))?;
    Ok(Box::new(tls))
}

/// Connects, subscribes to the target's topics and serves the connection
/// until it closes.
pub async fn run(target: MqttTarget, mut cmds: UnboundedReceiver<WsCommand>, events: UnboundedSender<WsEvent>) {
    let start = Instant::now();
    let fail = |e: String| {
        let _ = events.send(WsEvent::Error(e));
    };
    let mut stream = match tokio::time::timeout(target.connect_timeout, open(&target)).await {
        Err(_) => return fail(crate::t!("Could not connect: timed out").into()),
        Ok(Err(e)) => return fail(e),
        Ok(Ok(s)) => s,
    };
    if let Err(e) = stream.write_all(&connect_packet(&target)).await {
        return fail(crate::t!("Could not connect: {e}", e = e));
    }
    let ack = match tokio::time::timeout(target.connect_timeout, read_packet(&mut stream)).await {
        Err(_) => return fail(crate::t!("The broker did not answer the connection").into()),
        Ok(Err(e)) => return fail(crate::t!("Could not connect: {e}", e = e)),
        Ok(Ok(p)) => p,
    };
    if ack.first >> 4 != 2 || ack.body.len() < 2 {
        return fail(crate::t!("The server did not answer as an MQTT broker").into());
    }
    if ack.body[1] != 0 {
        return fail(connack_error(ack.body[1]));
    }
    let _ = events.send(WsEvent::Connected {
        status: 0,
        headers: vec![
            ("Client ID".into(), target.client_id.clone()),
            ("Broker".into(), format!("{}:{}", target.host, target.port)),
            ("TLS".into(), if target.tls { "yes".into() } else { "no".into() }),
            ("Session present".into(), if ack.body[0] & 1 == 1 { "yes".into() } else { "no".into() }),
        ],
        ms: start.elapsed().as_secs_f64() * 1000.0,
    });

    let (mut rd, mut wr) = tokio::io::split(stream);
    let mut next_id: u16 = 1;
    let mut take_id = || {
        let id = next_id;
        next_id = next_id.wrapping_add(1).max(1);
        id
    };
    // Topics waiting for their SUBACK, by packet id.
    let mut asked: std::collections::HashMap<u16, Vec<(String, u8)>> = Default::default();
    if !target.topics.is_empty() {
        let id = take_id();
        asked.insert(id, target.topics.clone());
        if wr.write_all(&subscribe_packet(&target.topics, id)).await.is_err() {
            return fail(crate::t!("The connection ended").into());
        }
    }
    let (pk_tx, mut pk_rx) = tokio::sync::mpsc::unbounded_channel();
    let reader = tokio::spawn(async move {
        loop {
            let r = read_packet(&mut rd).await;
            let end = r.is_err();
            if pk_tx.send(r).is_err() || end {
                return;
            }
        }
    });
    let mut ping = tokio::time::interval(Duration::from_secs(KEEP_ALIVE as u64 / 2));
    ping.tick().await;
    let say = |label: &str, text: String| {
        let _ = events.send(WsEvent::Message(WsMessage::labeled(WsDir::Received, label, text)));
    };

    loop {
        tokio::select! {
            _ = ping.tick() => {
                if wr.write_all(&[0xC0, 0x00]).await.is_err() {
                    let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the connection ended").into(), by_server: true });
                    break;
                }
            }
            p = pk_rx.recv() => {
                let raw = match p {
                    Some(Ok(raw)) => raw,
                    _ => {
                        let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the connection ended").into(), by_server: true });
                        break;
                    }
                };
                match raw.first >> 4 {
                    3 => {
                        let Some(p) = parse_publish(&raw) else { continue };
                        let mut label = p.topic.clone();
                        if p.retain {
                            label.push_str(" · retained");
                        }
                        let _ = events.send(WsEvent::Message(WsMessage::labeled(WsDir::Received, label, payload_text(&p.payload))));
                        match (p.qos, p.id) {
                            (1, Some(id)) => { let _ = wr.write_all(&id_packet(0x40, id)).await; }
                            (2, Some(id)) => { let _ = wr.write_all(&id_packet(0x50, id)).await; }
                            _ => {}
                        }
                    }
                    // PUBREC for our QoS 2 publish: release it.
                    5 if raw.body.len() >= 2 => {
                        let id = u16::from_be_bytes([raw.body[0], raw.body[1]]);
                        let _ = wr.write_all(&id_packet(0x62, id)).await;
                    }
                    // PUBREL from the broker: complete it.
                    6 if raw.body.len() >= 2 => {
                        let id = u16::from_be_bytes([raw.body[0], raw.body[1]]);
                        let _ = wr.write_all(&id_packet(0x70, id)).await;
                    }
                    9 if raw.body.len() >= 2 => {
                        let id = u16::from_be_bytes([raw.body[0], raw.body[1]]);
                        let topics = asked.remove(&id).unwrap_or_default();
                        for (i, (topic, _)) in topics.iter().enumerate() {
                            match raw.body.get(2 + i).copied() {
                                Some(q) if q <= 2 => say("subscribed", crate::t!("{topic} (QoS {q})", topic = topic, q = q)),
                                _ => say("refused", crate::t!("The broker refused {topic}", topic = topic)),
                            }
                        }
                    }
                    _ => {}
                }
            }
            cmd = cmds.recv() => {
                match cmd {
                    Some(WsCommand::Emit { name, text, qos, retain, .. }) => {
                        let topic = name.trim().to_string();
                        if topic.is_empty() {
                            say("error", crate::t!("Type the topic to publish to.").into());
                            continue;
                        }
                        let qos = qos.min(2);
                        let id = if qos > 0 { take_id() } else { 0 };
                        if wr.write_all(&publish_packet(&topic, text.as_bytes(), qos, retain, id)).await.is_err() {
                            let _ = events.send(WsEvent::Closed { code: None, reason: crate::t!("the connection ended").into(), by_server: true });
                            break;
                        }
                        let _ = events.send(WsEvent::Message(WsMessage::labeled(WsDir::Sent, topic, payload_text(text.as_bytes()))));
                    }
                    Some(WsCommand::Subscribe { topic, qos }) => {
                        let id = take_id();
                        let list = vec![(topic, qos.min(2))];
                        let _ = wr.write_all(&subscribe_packet(&list, id)).await;
                        asked.insert(id, list);
                    }
                    Some(WsCommand::Unsubscribe(topic)) => {
                        let id = take_id();
                        let _ = wr.write_all(&unsubscribe_packet(&topic, id)).await;
                        say("unsubscribed", topic);
                    }
                    Some(WsCommand::Text(_) | WsCommand::Binary(_) | WsCommand::Ping) => {
                        let _ = wr.write_all(&[0xC0, 0x00]).await;
                    }
                    Some(WsCommand::Close) | None => {
                        let _ = wr.write_all(&[0xE0, 0x00]).await;
                        let _ = wr.shutdown().await;
                        let _ = events.send(WsEvent::Closed { code: None, reason: String::new(), by_server: false });
                        break;
                    }
                }
            }
        }
    }
    reader.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Method, RequestKind};

    #[test]
    fn prepare_reads_url_and_auth() {
        let mut r = Request::new(Method::Get, "mqtts://user:pw@broker.example.com");
        r.kind = RequestKind::Mqtt;
        r.ws.topics.push(KeyValue::new("sensors/#", "1"));
        r.ws.topics.push(KeyValue::new("x", "9"));
        let t = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
        assert!(t.tls);
        assert_eq!(t.port, 8883);
        assert_eq!(t.username.as_deref(), Some("user"));
        assert_eq!(t.topics, vec![("sensors/#".to_string(), 1), ("x".to_string(), 2)]);
        assert!(t.client_id.starts_with("reqster-"));
        let r = Request::new(Method::Get, "localhost");
        let t = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
        assert_eq!((t.tls, t.port), (false, 1883));
        assert!(prepare(&Request::new(Method::Get, "ws://x/mqtt"), None, &VarScope::new(), &Settings::default()).is_err());
    }

    #[test]
    fn encodes_and_decodes() {
        let p = publish_packet("a/b", b"hi", 1, true, 7);
        assert_eq!(p[0], 0x33);
        let raw = Raw { first: p[0], body: p[2..].to_vec() };
        let d = parse_publish(&raw).unwrap();
        assert_eq!(d, Publish { topic: "a/b".into(), qos: 1, retain: true, id: Some(7), payload: b"hi".to_vec() });
        let big = packet(0x30, &vec![0u8; 200]);
        assert_eq!(&big[..3], &[0x30, 0xC8, 0x01]);
    }

    /// Talks to a tiny broker written here: it accepts, acknowledges the
    /// subscription and echoes what is published back on the same topic.
    #[test]
    fn talks_to_a_broker() {
        use tokio::sync::mpsc::unbounded_channel;
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let (mut s, _) = listener.accept().await.unwrap();
                let c = read_packet(&mut s).await.unwrap();
                assert_eq!(c.first, 0x10);
                s.write_all(&[0x20, 0x02, 0x00, 0x00]).await.unwrap();
                loop {
                    let Ok(p) = read_packet(&mut s).await else { break };
                    match p.first >> 4 {
                        8 => {
                            let id = [p.body[0], p.body[1]];
                            s.write_all(&[0x90, 0x03, id[0], id[1], 0x01]).await.unwrap();
                        }
                        3 => {
                            let mut d = parse_publish(&p).unwrap();
                            if let Some(id) = d.id {
                                s.write_all(&id_packet(0x40, id)).await.unwrap();
                            }
                            d.payload.extend_from_slice(b"!");
                            s.write_all(&publish_packet(&d.topic, &d.payload, 0, false, 0)).await.unwrap();
                        }
                        14 => break,
                        _ => {}
                    }
                }
            });
            let mut r = Request::new(Method::Get, format!("mqtt://{addr}"));
            r.ws.topics.push(KeyValue::new("t/1", "1"));
            let target = prepare(&r, None, &VarScope::new(), &Settings::default()).unwrap();
            let (tx, rx) = unbounded_channel();
            let (etx, mut erx) = unbounded_channel();
            tokio::spawn(run(target, rx, etx));
            let mut got = Vec::new();
            while let Some(ev) = tokio::time::timeout(Duration::from_secs(5), erx.recv()).await.unwrap() {
                match ev {
                    WsEvent::Connected { .. } => {}
                    WsEvent::Message(m) => {
                        let label = m.label.clone().unwrap_or_default();
                        got.push((label.clone(), m.display()));
                        if label == "subscribed" {
                            tx.send(WsCommand::Emit { name: "t/1".into(), text: "hey".into(), ack: false, qos: 1, retain: false }).unwrap();
                        }
                        if m.dir == WsDir::Received && label == "t/1" {
                            tx.send(WsCommand::Close).unwrap();
                        }
                    }
                    WsEvent::Closed { .. } => break,
                    WsEvent::Error(e) => panic!("{e}"),
                }
            }
            assert_eq!(got, vec![
                ("subscribed".to_string(), "t/1 (QoS 1)".to_string()),
                ("t/1".to_string(), "hey".to_string()),
                ("t/1".to_string(), "hey!".to_string()),
            ]);
        });
    }
}
