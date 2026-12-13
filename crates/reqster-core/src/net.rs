//! TCP connections for WebSocket and gRPC, going through an HTTP proxy
//! (CONNECT) when one is set in Settings or in the `HTTPS_PROXY` /
//! `HTTP_PROXY` environment variables (honoring `NO_PROXY`).

use std::io;
use std::net::IpAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Proxy for a target, or `None` to go direct.
/// `explicit` is the proxy from Settings (empty = use the system one).
pub fn proxy_for(host: &str, tls: bool, explicit: &str) -> Option<url::Url> {
    if is_local(host) {
        return None;
    }
    let raw = if !explicit.trim().is_empty() {
        explicit.trim().to_string()
    } else {
        if no_proxy_matches(host) {
            return None;
        }
        let names: &[&str] = if tls {
            &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        } else {
            &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        };
        names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.trim().is_empty()))?
    };
    let raw = if raw.contains("://") { raw } else { format!("http://{raw}") };
    url::Url::parse(&raw).ok().filter(|u| u.scheme() == "http")
}

fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

fn no_proxy_matches(host: &str) -> bool {
    let list = std::env::var("NO_PROXY").or_else(|_| std::env::var("no_proxy")).unwrap_or_default();
    let host = host.to_ascii_lowercase();
    let ip = host.parse::<IpAddr>().ok();
    list.split(',').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).any(|e| {
        if e == "*" {
            return true;
        }
        if let (Some(ip), Some((net, bits))) = (ip, e.split_once('/')) {
            if let (Ok(IpAddr::V4(n)), Ok(bits), IpAddr::V4(a)) = (net.parse::<IpAddr>(), bits.parse::<u32>(), ip) {
                let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits.min(32)) };
                return u32::from(n) & mask == u32::from(a) & mask;
            }
            return false;
        }
        let suffix = e.trim_start_matches('*').trim_start_matches('.');
        host == suffix || host.ends_with(&format!(".{suffix}"))
    })
}

/// Opens the TCP connection to the target, direct or through a CONNECT tunnel.
pub async fn open(host: &str, port: u16, tls: bool, proxy: &str, timeout: Duration) -> io::Result<TcpStream> {
    let fut = async {
        match proxy_for(host, tls, proxy) {
            None => {
                let s = TcpStream::connect((host, port)).await?;
                s.set_nodelay(true)?;
                Ok(s)
            }
            Some(p) => tunnel(&p, host, port).await,
        }
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, crate::t!("timed out")))?
}

async fn tunnel(proxy: &url::Url, host: &str, port: u16) -> io::Result<TcpStream> {
    use base64::Engine;
    let phost = proxy.host_str().unwrap_or("").trim_matches(|c| c == '[' || c == ']').to_string();
    let pport = proxy.port_or_known_default().unwrap_or(8080);
    let mut s = TcpStream::connect((phost.as_str(), pport))
        .await
        .map_err(|e| io::Error::new(e.kind(), crate::t!("could not connect to the proxy {host}:{port}: {e}", host = phost, port = pport, e = e)))?;
    s.set_nodelay(true)?;
    let authority = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if !proxy.username().is_empty() {
        let user = percent(proxy.username());
        let pass = percent(proxy.password().unwrap_or(""));
        let cred = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
        req.push_str(&format!("Proxy-Authorization: Basic {cred}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    // read the proxy response up to the end of the headers
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut byte).await? == 0 || buf.len() > 16 * 1024 {
            return Err(io::Error::other(crate::t!("the proxy closed the connection")));
        }
        buf.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&buf);
    let status = head.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(io::Error::other(crate::t!("the proxy refused the tunnel: {status}", status = status.trim())));
    }
    Ok(s)
}

fn percent(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={s}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_never_uses_proxy() {
        assert!(proxy_for("localhost", true, "http://proxy:3128").is_none());
        assert!(proxy_for("127.0.0.1", false, "http://proxy:3128").is_none());
        assert_eq!(
            proxy_for("example.com", true, "proxy:3128").map(|u| u.to_string()),
            Some("http://proxy:3128/".to_string())
        );
    }
}
