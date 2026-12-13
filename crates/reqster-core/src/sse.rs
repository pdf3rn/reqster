//! Server-sent events (SSE, `text/event-stream`).
//!
//! The request is built like an HTTP one (method, headers, body and
//! authorization), so it also works for APIs that answer a POST with a
//! stream of events. Events are reported with the same types as WebSocket,
//! so they are shown with the same view.

use std::time::Instant;

use futures_util::StreamExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::http::{describe_error, HttpClient};
use crate::model::{Auth, Request};
use crate::vars::VarScope;
use crate::ws::{WsCommand, WsDir, WsEvent, WsMessage, WsPayload};

/// A complete event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseEvent {
    /// Event name (`message` if the server did not set one).
    pub event: String,
    pub data: String,
    pub id: Option<String>,
    /// Reconnection milliseconds requested by the server.
    pub retry: Option<u64>,
}

impl SseEvent {
    /// Text for the log: the data, with the name in front if it is not the usual one.
    pub fn display(&self) -> String {
        let mut s = String::new();
        if self.event != "message" {
            s.push_str(&format!("[{}] ", self.event));
        }
        s.push_str(&self.data);
        if let Some(id) = &self.id {
            s.push_str(&format!("  (id {id})"));
        }
        s
    }
}

/// Incremental reader for the `text/event-stream` format.
#[derive(Debug, Default)]
pub struct SseParser {
    pending: String,
    event: String,
    data: Vec<String>,
    id: Option<String>,
    retry: Option<u64>,
    /// Comments (lines starting with `:`), in case they should be shown.
    pub comments: usize,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds received text and returns the events that are now complete.
    pub fn feed(&mut self, chunk: &str) -> Vec<SseEvent> {
        self.pending.push_str(chunk);
        let mut out = Vec::new();
        loop {
            // A line ends in \n, \r\n or \r.
            let Some(pos) = self.pending.find(['\n', '\r']) else { break };
            let line: String = self.pending[..pos].to_string();
            let mut skip = 1;
            if self.pending[pos..].starts_with("\r\n") {
                skip = 2;
            } else if self.pending[pos..].starts_with('\r') && pos + 1 == self.pending.len() {
                // A \r at the end may be half of a \r\n: wait for more text.
                break;
            }
            self.pending.drain(..pos + skip);
            if let Some(ev) = self.line(&line) {
                out.push(ev);
            }
        }
        out
    }

    /// Whatever is left when the connection ends (an event without a final blank line is dropped, as the spec says).
    pub fn finish(&mut self) -> Option<SseEvent> {
        None
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            self.comments += 1;
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => self.data.push(value.to_string()),
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            "retry" => self.retry = value.parse().ok(),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let event = std::mem::take(&mut self.event);
        let retry = self.retry.take();
        if self.data.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        Some(SseEvent {
            event: if event.is_empty() { "message".into() } else { event },
            data,
            id: self.id.clone(),
            retry,
        })
    }
}

/// Sends the request and reports events until the server closes, there is
/// an error or `WsCommand::Close` arrives (or `cmds` is closed).
pub async fn run(
    client: HttpClient,
    req: Request,
    auth: Option<Auth>,
    scope: VarScope,
    mut cmds: UnboundedReceiver<WsCommand>,
    events: UnboundedSender<WsEvent>,
) {
    let start = Instant::now();
    let send = client.send_streaming(&req, auth.as_ref(), &scope, &[("Accept", "text/event-stream")]);
    let resp = tokio::select! {
        r = send => r,
        _ = wait_close(&mut cmds) => {
            let _ = events.send(WsEvent::Closed { code: None, reason: String::new(), by_server: false });
            return;
        }
    };
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            let _ = events.send(WsEvent::Error(e.to_string()));
            return;
        }
    };
    let status = resp.status();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect();
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    if !status.is_success() {
        // Read a bit of the body to explain the error.
        let body = resp.text().await.unwrap_or_default();
        let mut body: String = body.chars().take(500).collect();
        if !body.is_empty() {
            body = format!(": {body}");
        }
        let _ = events.send(WsEvent::Error(crate::t!(
            "The server answered {code} {reason}{body}",
            code = status.as_u16(),
            reason = status.canonical_reason().unwrap_or(""),
            body = body
        )));
        return;
    }
    let ct = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    let _ = events.send(WsEvent::Connected { status: status.as_u16(), headers, ms });
    if !ct.contains("text/event-stream") {
        let _ = events.send(WsEvent::Message(WsMessage::new(
            WsDir::Received,
            WsPayload::Text(crate::t!(
                "[warning] The response is not text/event-stream ({ct}); reading it anyway.",
                ct = if ct.is_empty() { crate::t!("no type") } else { ct.as_str() }
            )),
        )));
    }

    let mut parser = SseParser::new();
    let mut stream = resp.bytes_stream();
    // Bytes of a UTF-8 character split between two chunks.
    let mut carry: Vec<u8> = Vec::new();
    loop {
        tokio::select! {
            chunk = stream.next() => match chunk {
                Some(Ok(bytes)) => {
                    carry.extend_from_slice(&bytes);
                    let valid = match std::str::from_utf8(&carry) {
                        Ok(_) => carry.len(),
                        Err(e) if e.error_len().is_none() => e.valid_up_to(),
                        Err(_) => carry.len(),
                    };
                    let text = String::from_utf8_lossy(&carry[..valid]).into_owned();
                    carry.drain(..valid);
                    for ev in parser.feed(&text) {
                        let msg = WsMessage::new(WsDir::Received, WsPayload::Text(ev.display()));
                        if events.send(WsEvent::Message(msg)).is_err() {
                            return;
                        }
                    }
                }
                Some(Err(e)) => {
                    let _ = events.send(WsEvent::Error(crate::t!("The stream was cut: {e}", e = describe_error(&e))));
                    return;
                }
                None => {
                    let _ = events.send(WsEvent::Closed { code: None, reason: String::new(), by_server: true });
                    return;
                }
            },
            _ = wait_close(&mut cmds) => {
                let _ = events.send(WsEvent::Closed { code: None, reason: String::new(), by_server: false });
                return;
            }
        }
    }
}

/// Ends when `Close` arrives or the command channel is closed.
async fn wait_close(cmds: &mut UnboundedReceiver<WsCommand>) {
    loop {
        match cmds.recv().await {
            None | Some(WsCommand::Close) => return,
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_events_split_across_chunks() {
        let mut p = SseParser::new();
        let mut evs = p.feed(": hello\nevent: tick\ndata: 1\n");
        assert!(evs.is_empty());
        evs.extend(p.feed("\ndata: lin"));
        evs.extend(p.feed("e a\r\ndata: line b\r\nid: 7\r\n\r\n"));
        evs.extend(p.feed("data: no name\n\n"));
        assert_eq!(evs.len(), 3);
        assert_eq!(evs[0], SseEvent { event: "tick".into(), data: "1".into(), id: None, retry: None });
        assert_eq!(evs[1].data, "line a\nline b");
        assert_eq!(evs[1].id.as_deref(), Some("7"));
        assert_eq!(evs[2].event, "message");
        // the id is kept until the server sends another one
        assert_eq!(evs[2].id.as_deref(), Some("7"));
        assert_eq!(p.comments, 1);
    }

    #[test]
    fn cr_at_end_waits_for_lf() {
        let mut p = SseParser::new();
        assert!(p.feed("data: x\r").is_empty());
        assert!(p.feed("\n").is_empty());
        let e = p.feed("\r\n");
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].data, "x");
    }

    #[test]
    fn empty_data_is_not_dispatched() {
        let mut p = SseParser::new();
        assert!(p.feed("event: alone\n\n").is_empty());
        assert_eq!(p.feed("data:\n\n")[0].data, "");
    }
}
