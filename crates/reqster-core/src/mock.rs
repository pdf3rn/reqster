//! Local mock server: answers with the response examples saved in a
//! collection. Each request that has examples becomes a route made of its
//! method and path, where `:name` and `{{name}}` segments match anything.
//!
//! Which example is sent: the one named in the `x-reqster-example` header,
//! else the first with the status in `x-reqster-status`, else the first one.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, RwLock};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::model::{reason_phrase, Collection, Example, RequestKind};

/// Header that picks an example by name.
pub const EXAMPLE_HEADER: &str = "x-reqster-example";
/// Header that picks an example by status code.
pub const STATUS_HEADER: &str = "x-reqster-status";
/// First port tried when none is given.
pub const DEFAULT_PORT: u16 = 4010;

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Seg {
    Lit(String),
    Any,
}

#[derive(Clone, Debug)]
struct Route {
    method: String,
    segs: Vec<Seg>,
    name: String,
    examples: Vec<Example>,
}

/// Routes built from a collection.
#[derive(Clone, Debug, Default)]
pub struct MockTable {
    routes: Vec<Route>,
}

/// What the table answers for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MockAnswer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Request and example that answered, as "Request / Example".
    pub source: Option<String>,
}

/// One call the server answered, for the log.
#[derive(Clone, Debug)]
pub struct MockHit {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub source: Option<String>,
}

/// Path part of a saved URL: without scheme, host, base variable or query.
pub fn route_path(url: &str) -> String {
    let url = url.trim();
    let url = url.split(['?', '#']).next().unwrap_or("");
    let rest = if let Some(i) = url.find("://") {
        let after = &url[i + 3..];
        after.find('/').map(|j| &after[j..]).unwrap_or("")
    } else if url.starts_with("{{") {
        let after = url.find("}}").map(|j| &url[j + 2..]).unwrap_or("");
        after.find('/').map(|j| &after[j..]).unwrap_or("")
    } else if url.starts_with('/') {
        url
    } else {
        url.find('/').map(|j| &url[j..]).unwrap_or("")
    };
    let trimmed = rest.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn segments(path: &str) -> Vec<Seg> {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s.starts_with(':') || s == "*" || (s.starts_with("{{") && s.ends_with("}}")) {
                Seg::Any
            } else {
                Seg::Lit(s.to_string())
            }
        })
        .collect()
}

impl MockTable {
    pub fn from_collection(c: &Collection) -> Self {
        let routes = c
            .requests()
            .into_iter()
            .filter(|(_, r)| r.kind == RequestKind::Http && !r.examples.is_empty())
            .map(|(name, r)| Route {
                method: r.method.as_str().to_string(),
                segs: segments(&route_path(&r.url)),
                name,
                examples: r.examples.clone(),
            })
            .collect();
        MockTable { routes }
    }

    pub fn len(&self) -> usize {
        self.routes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// Routes as "METHOD /path" lines, for the CLI.
    pub fn describe(&self) -> Vec<String> {
        self.routes
            .iter()
            .map(|r| {
                let path: Vec<String> = r
                    .segs
                    .iter()
                    .map(|s| match s {
                        Seg::Lit(l) => l.clone(),
                        Seg::Any => "*".to_string(),
                    })
                    .collect();
                format!("{} /{}", r.method, path.join("/"))
            })
            .collect()
    }

    fn find_route(&self, method: &str, path: &str) -> Option<&Route> {
        let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let mut best: Option<(&Route, usize)> = None;
        for r in &self.routes {
            if !r.method.eq_ignore_ascii_case(method) || r.segs.len() != parts.len() {
                continue;
            }
            let mut literal = 0;
            let ok = r.segs.iter().zip(&parts).all(|(s, p)| match s {
                Seg::Any => true,
                Seg::Lit(l) => {
                    literal += 1;
                    l == p
                }
            });
            if ok && best.is_none_or(|(_, n)| literal > n) {
                best = Some((r, literal));
            }
        }
        best.map(|(r, _)| r)
    }

    /// Answer for a call. `headers` are the call's headers.
    pub fn answer(&self, method: &str, path: &str, headers: &[(String, String)]) -> MockAnswer {
        let path = path.split(['?', '#']).next().unwrap_or("/");
        let header = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_string())
        };
        let Some(route) = self.find_route(method, path) else {
            let msg = crate::t!("No saved example matches {m} {p}", m = method, p = path);
            return MockAnswer {
                status: 404,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: serde_json::json!({ "error": msg }).to_string(),
                source: None,
            };
        };
        let by_name = header(EXAMPLE_HEADER)
            .and_then(|n| route.examples.iter().find(|e| e.name.eq_ignore_ascii_case(&n)));
        let by_status = header(STATUS_HEADER)
            .and_then(|s| s.parse::<u16>().ok())
            .and_then(|s| route.examples.iter().find(|e| e.status == s));
        let ex = by_name.or(by_status).unwrap_or(&route.examples[0]);
        let status = if ex.status == 0 { 200 } else { ex.status };
        let headers = ex
            .headers
            .iter()
            .filter(|h| h.enabled && !h.key.is_empty())
            .filter(|h| {
                let k = h.key.to_ascii_lowercase();
                k != "content-length" && k != "transfer-encoding" && k != "connection" && k != "content-encoding"
            })
            .map(|h| (h.key.clone(), h.value.clone()))
            .collect();
        MockAnswer {
            status,
            headers,
            body: ex.body.clone(),
            source: Some(format!("{} / {}", route.name, ex.name)),
        }
    }
}

/// Table the server reads; it can be replaced while the server runs.
pub type SharedTable = Arc<RwLock<MockTable>>;
pub type HitLog = Arc<Mutex<Vec<MockHit>>>;

/// A running server. Dropping it does not stop it; call `stop`.
pub struct MockServer {
    pub addr: SocketAddr,
    pub table: SharedTable,
    pub hits: HitLog,
    task: tokio::task::JoinHandle<()>,
}

impl MockServer {
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn stop(&self) {
        self.task.abort();
    }

    pub fn is_running(&self) -> bool {
        !self.task.is_finished()
    }
}

/// Binds on 127.0.0.1 and starts answering. With `port` 0 it tries
/// [`DEFAULT_PORT`] and the next ones until one is free. Must be called
/// inside a Tokio runtime.
pub async fn start(table: MockTable, port: u16) -> std::io::Result<MockServer> {
    let listener = if port == 0 {
        let mut last = None;
        let mut found = None;
        for p in DEFAULT_PORT..DEFAULT_PORT + 50 {
            match TcpListener::bind(("127.0.0.1", p)).await {
                Ok(l) => {
                    found = Some(l);
                    break;
                }
                Err(e) => last = Some(e),
            }
        }
        match found {
            Some(l) => l,
            None => return Err(last.unwrap_or_else(|| std::io::Error::other("no free port"))),
        }
    } else {
        TcpListener::bind(("127.0.0.1", port)).await?
    };
    let addr = listener.local_addr()?;
    let table: SharedTable = Arc::new(RwLock::new(table));
    let hits: HitLog = Arc::default();
    let (t, h) = (table.clone(), hits.clone());
    let task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let (t, h) = (t.clone(), h.clone());
            tokio::spawn(async move {
                let _ = serve(stream, t, h).await;
            });
        }
    });
    Ok(MockServer { addr, table, hits, task })
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

async fn serve(mut stream: TcpStream, table: SharedTable, hits: HitLog) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = find_head_end(&buf) {
            break end;
        }
        if buf.len() > MAX_HEAD {
            return write_plain(&mut stream, 431, "").await;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let target = first.next().unwrap_or("/").to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    // Read and drop the body so the client sees a clean answer.
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(MAX_BODY);
    let mut have = buf.len() - head_end;
    while have < len {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        have += n;
    }
    // Paths may come in absolute form (http://host/path).
    let path = if target.contains("://") { route_path(&target) } else { target.clone() };

    if method.eq_ignore_ascii_case("OPTIONS") {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: *\r\nAccess-Control-Allow-Headers: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes()).await?;
        return stream.shutdown().await;
    }

    let answer = table.read().map(|t| t.answer(&method, &path, &headers)).unwrap_or_else(|_| MockAnswer {
        status: 500,
        headers: vec![],
        body: String::new(),
        source: None,
    });
    if let Ok(mut h) = hits.lock() {
        h.push(MockHit { method: method.clone(), path: path.clone(), status: answer.status, source: answer.source.clone() });
        if h.len() > 500 {
            let extra = h.len() - 500;
            h.drain(..extra);
        }
    }
    let mut out = format!("HTTP/1.1 {} {}\r\n", answer.status, reason_phrase(answer.status));
    let has = |n: &str| answer.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
    for (k, v) in &answer.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !has("access-control-allow-origin") {
        out.push_str("Access-Control-Allow-Origin: *\r\n");
    }
    if !has("content-type") && !answer.body.is_empty() {
        let t = answer.body.trim_start();
        let ct = if t.starts_with('{') || t.starts_with('[') { "application/json" } else { "text/plain; charset=utf-8" };
        out.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    out.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", answer.body.len()));
    stream.write_all(out.as_bytes()).await?;
    if !method.eq_ignore_ascii_case("HEAD") {
        stream.write_all(answer.body.as_bytes()).await?;
    }
    stream.shutdown().await
}

async fn write_plain(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let out = format!(
        "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        reason_phrase(status),
        body.len()
    );
    stream.write_all(out.as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Item, KeyValue, Method, Request};

    fn coll() -> Collection {
        let mut c = Collection::new("Shop");
        let mut list = Request::new(Method::Get, "{{baseUrl}}/users");
        list.name = "List".into();
        let mut ok = Example::new("All", 200);
        ok.body = "[1,2]".into();
        list.examples.push(ok);
        let mut one = Request::new(Method::Get, "https://api.example.com/users/:id?x=1");
        one.name = "One".into();
        let mut found = Example::new("Found", 200);
        found.body = r#"{"id":1}"#.into();
        found.headers.push(KeyValue::new("X-Test", "yes"));
        let mut missing = Example::new("Missing", 404);
        missing.body = r#"{"error":"nope"}"#.into();
        one.examples.push(found);
        one.examples.push(missing);
        let mut me = Request::new(Method::Get, "{{baseUrl}}/users/me");
        me.name = "Me".into();
        me.examples.push(Example::new("Me", 200));
        c.items.push(Item::Request(list));
        c.items.push(Item::Request(one));
        c.items.push(Item::Request(me));
        c
    }

    #[test]
    fn paths() {
        assert_eq!(route_path("{{baseUrl}}/users/:id?x=1"), "/users/:id");
        assert_eq!(route_path("https://h.com:8080/a/b/"), "/a/b");
        assert_eq!(route_path("localhost:3000/a"), "/a");
        assert_eq!(route_path("https://h.com"), "/");
        assert_eq!(route_path("{{host}}:8080/v1/{{version}}/x"), "/v1/{{version}}/x");
    }

    #[test]
    fn matching_and_example_choice() {
        let t = MockTable::from_collection(&coll());
        assert_eq!(t.len(), 3);
        let a = t.answer("GET", "/users/7", &[]);
        assert_eq!(a.status, 200);
        assert_eq!(a.body, r#"{"id":1}"#);
        assert!(a.headers.iter().any(|(k, v)| k == "X-Test" && v == "yes"));
        let a = t.answer("get", "/users/7?q=1", &[(STATUS_HEADER.into(), "404".into())]);
        assert_eq!(a.status, 404);
        let a = t.answer("GET", "/users/7", &[(EXAMPLE_HEADER.into(), "missing".into())]);
        assert_eq!(a.status, 404);
        // A literal segment wins over a variable one.
        let a = t.answer("GET", "/users/me", &[]);
        assert_eq!(a.source.as_deref(), Some("Me / Me"));
        assert_eq!(t.answer("POST", "/users", &[]).status, 404);
        assert_eq!(t.answer("GET", "/users", &[]).body, "[1,2]");
    }

    #[test]
    fn serves_over_tcp() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let srv = start(MockTable::from_collection(&coll()), 0).await.unwrap();
            let mut s = TcpStream::connect(srv.addr).await.unwrap();
            s.write_all(b"POST /users/3 HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\n\r\nabcd").await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            assert!(out.starts_with("HTTP/1.1 404"), "{out}");
            let mut s = TcpStream::connect(srv.addr).await.unwrap();
            s.write_all(b"GET /users/3 HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            assert!(out.starts_with("HTTP/1.1 200 OK\r\n"), "{out}");
            assert!(out.ends_with(r#"{"id":1}"#), "{out}");
            assert_eq!(srv.hits.lock().unwrap().len(), 2);
            srv.stop();
        });
    }
}
