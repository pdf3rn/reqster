//! Cuánto tarda cada parte de una petición HTTP: buscar el dominio (DNS),
//! conectar (TCP y TLS), esperar la primera respuesta y descargarla.
//!
//! El cliente HTTP no expone esos tiempos, así que se miden con un
//! resolvedor de DNS propio y una capa alrededor del conector. Cada envío
//! corre dentro de un `scope` con su propia sonda, de modo que dos envíos a
//! la vez no se mezclan. Si la conexión ya estaba abierta (se reutiliza),
//! no hay DNS ni conexión que medir.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Tiempos de una respuesta, en milisegundos.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timing {
    /// Búsqueda del dominio. 0 si la dirección ya era una IP o se reutilizó
    /// la conexión.
    pub dns_ms: f64,
    /// Conexión TCP y, en HTTPS, el saludo TLS.
    pub connect_ms: f64,
    /// La conexión ya estaba abierta de un envío anterior.
    pub reused: bool,
    pub tls: bool,
    /// Desde que la conexión está lista hasta el primer byte de respuesta:
    /// mandar la petición y que el servidor la procese.
    pub wait_ms: f64,
    /// Recibir el cuerpo completo.
    pub download_ms: f64,
}

impl Timing {
    /// Arma los tiempos a partir de lo medido: `ttfb` y `total` desde que
    /// empezó el envío.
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

    /// Las partes con nombre y duración, en orden, sin las que no aplican.
    pub fn phases(&self) -> Vec<(&'static str, f64)> {
        let mut out = Vec::new();
        if !self.reused {
            if self.dns_ms > 0.0 {
                out.push(("Búsqueda DNS", self.dns_ms));
            }
            out.push((if self.tls { "Conexión TCP y TLS" } else { "Conexión TCP" }, self.connect_ms));
        }
        out.push(("Espera del servidor", self.wait_ms));
        out.push(("Descarga", self.download_ms));
        out
    }
}

/// Lo que se midió durante un envío.
#[derive(Default, Debug)]
pub(crate) struct Probe {
    pub dns: Vec<Duration>,
    pub connects: Vec<Duration>,
}

tokio::task_local! {
    static PROBE: Arc<Mutex<Probe>>;
}

fn with_probe(f: impl FnOnce(&mut Probe)) {
    let _ = PROBE.try_with(|p| {
        if let Ok(mut g) = p.lock() {
            f(&mut g);
        }
    });
}

/// Corre `fut` midiendo sus conexiones y devuelve lo medido.
pub(crate) async fn measured<F: Future>(fut: F) -> (F::Output, Probe) {
    let probe = Arc::new(Mutex::new(Probe::default()));
    let out = PROBE.scope(probe.clone(), fut).await;
    let p = std::mem::take(&mut *probe.lock().unwrap_or_else(|e| e.into_inner()));
    (out, p)
}

/// Resolvedor de DNS del sistema que anota cuánto tardó.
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

/// Capa alrededor del conector que anota cuánto tardó cada conexión nueva
/// (incluye el DNS y el TLS).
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
    fn arma_las_partes() {
        let probe = Probe { dns: vec![Duration::from_millis(10)], connects: vec![Duration::from_millis(50)] };
        let t = Timing::from_probe(&probe, Duration::from_millis(150), Duration::from_millis(170), true);
        assert_eq!(t.dns_ms, 10.0);
        assert_eq!(t.connect_ms, 40.0);
        assert_eq!(t.wait_ms, 100.0);
        assert_eq!(t.download_ms, 20.0);
        assert!(!t.reused);
        let names: Vec<_> = t.phases().into_iter().map(|p| p.0).collect();
        assert_eq!(names, vec!["Búsqueda DNS", "Conexión TCP y TLS", "Espera del servidor", "Descarga"]);

        let reused = Timing::from_probe(&Probe::default(), Duration::from_millis(30), Duration::from_millis(31), false);
        assert!(reused.reused);
        assert_eq!(reused.phases().len(), 2);
    }

    #[tokio::test]
    async fn mide_una_peticion_real() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await;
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
        // La segunda vez reutiliza la conexión.
        let (resp, probe) = measured(client.get(&url).send()).await;
        let _ = resp.unwrap().bytes().await;
        assert!(probe.connects.len() <= 1);
    }
}
