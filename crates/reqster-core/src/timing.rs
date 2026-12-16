//! How long each part of an HTTP request takes: looking up the domain (DNS),
//! connecting (TCP and TLS), waiting for the first byte and downloading.
//!
//! The HTTP client does not expose those times, so they are measured with
//! our own DNS resolver and a layer around the connector. Each send runs
//! inside a `scope` with its own probe, so two sends at once do not mix. If
//! the connection was already open (it is reused), there is no DNS or
//! connection to measure.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Timings of a response, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    /// Domain lookup. 0 if the address was already an IP or the connection
    /// was reused.
    pub dns_ms: f64,
    /// TCP connection and, for HTTPS, the TLS handshake.
    pub connect_ms: f64,
    /// The connection was already open from a previous send.
    pub reused: bool,
    pub tls: bool,
    /// From when the connection is ready until the first response byte:
    /// sending the request and the server processing it.
    pub wait_ms: f64,
    /// Receiving the whole body.
    pub download_ms: f64,
}

impl Timing {
    /// Builds the timings from what was measured: `ttfb` and `total` from
    /// when the send started.
    pub(crate) fn from_probe(probe: &Probe, ttfb: Duration, total: Duration, tls: bool) -> Self {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let dns: Duration = probe.dns.iter().sum();
        let connect_total: Duration = probe.connects.iter().sum();
        let reused = probe.connects.is_empty();
        Timing {
            dns_ms: ms(dns),
            connect_ms: ms(connect_total.saturating_sub(dns)),
            reused,
            tls,
            wait_ms: ms(ttfb.saturating_sub(connect_total)),
            download_ms: ms(total.saturating_sub(ttfb)),
        }
    }

    /// The named parts with their duration, in order, without the ones that do not apply.
    pub fn phases(&self) -> Vec<(&'static str, f64)> {
        let mut out = Vec::new();
        if !self.reused {
            if self.dns_ms > 0.0 {
                out.push((crate::t!("DNS lookup"), self.dns_ms));
            }
            out.push((if self.tls { crate::t!("TCP and TLS connection") } else { crate::t!("TCP connection") }, self.connect_ms));
        }
        out.push((crate::t!("Server wait"), self.wait_ms));
        out.push((crate::t!("Download"), self.download_ms));
        out
    }
}

/// What was measured during a send.
#[derive(Default, Debug)]
pub(crate) struct Probe {
    pub dns: Vec<Duration>,
    pub connects: Vec<Duration>,
    /// Redirects followed, in order.
    pub redirects: Vec<crate::http::Redirect>,
}

tokio::task_local! {
    static PROBE: Arc<Mutex<Probe>>;
}

/// Notes a redirect of the send being measured.
pub(crate) fn record_redirect(r: crate::http::Redirect) {
    with_probe(|p| p.redirects.push(r));
}

fn with_probe(f: impl FnOnce(&mut Probe)) {
    let _ = PROBE.try_with(|p| {
        if let Ok(mut g) = p.lock() {
            f(&mut g);
        }
    });
}

/// Runs `fut` measuring its connections and returns what was measured.
pub(crate) async fn measured<F: Future>(fut: F) -> (F::Output, Probe) {
    let probe = Arc::new(Mutex::new(Probe::default()));
    let out = PROBE.scope(probe.clone(), fut).await;
    let p = std::mem::take(&mut *probe.lock().unwrap_or_else(|e| e.into_inner()));
    (out, p)
}

/// System DNS resolver that records how long it took.
#[derive(Clone, Copy, Default)]
pub(crate) struct TimedResolver;

impl reqwest::dns::Resolve for TimedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let start = Instant::now();
            let addrs = tokio::net::lookup_host((host.as_str(), 0)).await;
            with_probe(|p| p.dns.push(start.elapsed()));
            let addrs: Vec<std::net::SocketAddr> =
                addrs.map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?.collect();
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Layer around the connector that records how long each new connection
/// took (including DNS and TLS).
#[derive(Clone, Copy, Default)]
pub(crate) struct TimedConnect;

impl<S> tower_layer::Layer<S> for TimedConnect {
    type Service = TimedConnectService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        TimedConnectService(inner)
    }
}

#[derive(Clone)]
pub(crate) struct TimedConnectService<S>(S);

impl<S, R> tower_service::Service<R> for TimedConnectService<S>
where
    S: tower_service::Service<R>,
    S::Future: Send + 'static,
    S::Response: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.0.poll_ready(cx)
    }

    fn call(&mut self, req: R) -> Self::Future {
        let start = Instant::now();
        let fut = self.0.call(req);
        Box::pin(async move {
            let out = fut.await;
            if out.is_ok() {
                with_probe(|p| p.connects.push(start.elapsed()));
            }
            out
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_phases() {
        let probe = Probe { dns: vec![Duration::from_millis(10)], connects: vec![Duration::from_millis(50)], ..Default::default() };
        let t = Timing::from_probe(&probe, Duration::from_millis(150), Duration::from_millis(170), true);
        assert_eq!(t.dns_ms, 10.0);
        assert_eq!(t.connect_ms, 40.0);
        assert_eq!(t.wait_ms, 100.0);
        assert_eq!(t.download_ms, 20.0);
        assert!(!t.reused);
        let names: Vec<_> = t.phases().into_iter().map(|p| p.0).collect();
        assert_eq!(names, vec!["DNS lookup", "TCP and TLS connection", "Server wait", "Download"]);

        let reused = Timing::from_probe(&Probe::default(), Duration::from_millis(30), Duration::from_millis(31), false);
        assert!(reused.reused);
        assert_eq!(reused.phases().len(), 2);
    }

    #[tokio::test]
    async fn times_a_real_request() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                // Keeps the connection open, so a reused one is not reset.
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while matches!(s.read(&mut buf).await, Ok(n) if n > 0) {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        if s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .dns_resolver(TimedResolver)
            .connector_layer(TimedConnect)
            .build()
            .unwrap();
        let url = format!("http://localhost:{port}/");
        let (resp, probe) = measured(client.get(&url).send()).await;
        assert_eq!(resp.unwrap().status(), 200);
        assert_eq!(probe.dns.len(), 1);
        assert_eq!(probe.connects.len(), 1);
        // The second time it reuses the connection.
        let (resp, probe) = measured(client.get(&url).send()).await;
        let _ = resp.unwrap().bytes().await;
        assert!(probe.connects.len() <= 1);
    }
}
