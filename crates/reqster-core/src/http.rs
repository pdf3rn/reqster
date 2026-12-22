//! Runs HTTP requests with reqwest (rustls, HTTP/2, cookies). Compressed
//! responses are undone here, so the size on the wire is known.

use std::time::{Duration, Instant};

use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, CONTENT_LENGTH,
    CONTENT_TYPE, COOKIE, RANGE, USER_AGENT, WWW_AUTHENTICATE,
};
use serde::{Deserialize, Serialize};

use crate::model::{ApiKeyLocation, Auth, BodyMode, FormFieldKind, OAuth2, Request, Settings};
use crate::t;
use crate::vars::VarScope;

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("{}", crate::t!("Invalid URL: {e}", e = .0))]
    InvalidUrl(String),
    #[error("{}", crate::t!("Invalid header '{e}'", e = .0))]
    InvalidHeader(String),
    #[error("{}", crate::t!("Could not read the file {path}: {e}", path = .0, e = .1))]
    File(String, std::io::Error),
    #[error("{}", crate::t!("Invalid GraphQL variables JSON: {e}", e = .0))]
    GraphQlVariables(serde_json::Error),
    #[error("{0}")]
    Request(String),
    #[error("{}", crate::t!("Could not create the HTTP client: {e}", e = .0))]
    Client(String),
    #[error("{0}")]
    Auth(String),
}

fn describe(e: &reqwest::Error) -> String {
    use std::error::Error;
    let mut msg = if e.is_timeout() {
        t!("Timed out").to_string()
    } else if e.is_connect() {
        t!("Could not connect").to_string()
    } else if e.is_redirect() {
        t!("Too many redirects").to_string()
    } else {
        t!("Request error").to_string()
    };
    let mut src = e.source();
    while let Some(s) = src {
        msg.push_str(": ");
        msg.push_str(&s.to_string());
        src = s.source();
    }
    msg
}

/// Reusable client (keeps the connection pool and cookies).
#[derive(Clone)]
pub struct HttpClient {
    client: reqwest::Client,
    /// Same as `client` but with no total time limit, for responses that
    /// arrive bit by bit (server events). Shares the cookies.
    stream_client: reqwest::Client,
    /// The same two clients without the cookie jar, for collections that
    /// do not keep cookies.
    plain: (reqwest::Client, reqwest::Client),
    /// Whether requests use the cookie jar (see `without_cookies`).
    use_cookies: bool,
    settings: Settings,
    jar: std::sync::Arc<crate::cookies::Jar>,
    /// Clients with a client certificate, by position in `client_certs`
    /// and whether they use the jar.
    with_cert: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(usize, bool), (reqwest::Client, reqwest::Client)>>>,
}

fn make_client(
    settings: &Settings,
    jar: Option<&std::sync::Arc<crate::cookies::Jar>>,
    total_timeout: bool,
    identity: Option<reqwest::Identity>,
) -> Result<reqwest::Client, HttpError> {
    let redirect = if settings.follow_redirects {
        let max = settings.max_redirects;
        reqwest::redirect::Policy::custom(move |attempt| {
            // The first of the previous URLs is the one asked for, not a redirect.
            if attempt.previous().len() > max {
                return attempt.error(t!("Too many redirects").to_string());
            }
            crate::timing::record_redirect(Redirect {
                status: attempt.status().as_u16(),
                from: attempt.previous().last().map(|u| u.to_string()).unwrap_or_default(),
                to: attempt.url().to_string(),
            });
            attempt.follow()
        })
    } else {
        reqwest::redirect::Policy::none()
    };
    let mut b = reqwest::Client::builder()
        .redirect(redirect)
        .connect_timeout(Duration::from_secs(settings.timeout_secs.clamp(1, 30)))
        .tls_danger_accept_invalid_certs(!settings.verify_tls)
        .dns_resolver(crate::timing::TimedResolver)
        .connector_layer(crate::timing::TimedConnect)
        .user_agent(concat!("Reqster/", env!("CARGO_PKG_VERSION")));
    if let Some(jar) = jar {
        b = b.cookie_provider(jar.clone());
    }
    if total_timeout && settings.timeout_secs > 0 {
        b = b.timeout(Duration::from_secs(settings.timeout_secs));
    }
    if settings.no_proxy {
        b = b.no_proxy();
    } else if !settings.proxy.trim().is_empty() {
        let p = reqwest::Proxy::all(settings.proxy.trim()).map_err(|e| HttpError::Client(e.to_string()))?;
        b = b.proxy(p);
    }
    match settings.http_version {
        crate::model::HttpVersion::Auto => {}
        crate::model::HttpVersion::Http1 => b = b.http1_only(),
        crate::model::HttpVersion::Http2 => b = b.http2_prior_knowledge(),
    }
    if let Some(id) = identity {
        b = b.identity(id);
    }
    b.build().map_err(|e| {
        use std::error::Error;
        let mut msg = e.to_string();
        let mut src = e.source();
        while let Some(s) = src {
            msg.push_str(": ");
            msg.push_str(&s.to_string());
            src = s.source();
        }
        HttpError::Client(msg)
    })
}

impl HttpClient {
    /// A client that keeps cookies in the app's cookie jar.
    pub fn new(settings: &Settings) -> Result<Self, HttpError> {
        Self::with_jar(settings, crate::cookies::global())
    }

    /// A client that keeps cookies in `jar`.
    pub fn with_jar(settings: &Settings, jar: std::sync::Arc<crate::cookies::Jar>) -> Result<Self, HttpError> {
        let client = make_client(settings, Some(&jar), true, None)?;
        let stream_client = make_client(settings, Some(&jar), false, None)?;
        let plain = (make_client(settings, None, true, None)?, make_client(settings, None, false, None)?);
        Ok(Self {
            client,
            stream_client,
            plain,
            use_cookies: true,
            settings: settings.clone(),
            jar,
            with_cert: Default::default(),
        })
    }

    /// The same client, but its requests neither send saved cookies nor
    /// save the ones they get. Cheap: the connections are shared.
    pub fn without_cookies(&self) -> Self {
        Self { use_cookies: false, ..self.clone() }
    }

    /// The same client with cookies on or off.
    pub fn cookies_if(&self, keep: bool) -> Self {
        Self { use_cookies: keep, ..self.clone() }
    }

    /// The client for a request with its own settings: this one when they
    /// change nothing, otherwise a new one that shares the cookie jar.
    pub fn for_request(&self, rs: &crate::model::RequestSettings) -> Result<Self, HttpError> {
        let keep = rs.cookies.unwrap_or(self.use_cookies);
        if !rs.needs_client() {
            return Ok(self.cookies_if(keep));
        }
        let merged = self.settings.with_request(rs);
        let c = Self::with_jar(&merged, self.jar.clone())?;
        Ok(c.cookies_if(keep))
    }

    pub fn uses_cookies(&self) -> bool {
        self.use_cookies
    }

    pub fn jar(&self) -> &std::sync::Arc<crate::cookies::Jar> {
        &self.jar
    }

    /// Clients (normal and without a time limit) for a URL: with the
    /// client certificate for its domain if one is configured.
    fn clients_for(&self, url: &reqwest::Url) -> Result<(reqwest::Client, reqwest::Client), HttpError> {
        let host = url.host_str().unwrap_or("");
        let port = url.port_or_known_default().unwrap_or(443);
        let Some(ix) = self.settings.client_certs.iter().position(|c| url.scheme() == "https" && c.matches(host, port)) else {
            return Ok(if self.use_cookies {
                (self.client.clone(), self.stream_client.clone())
            } else {
                self.plain.clone()
            });
        };
        let key = (ix, self.use_cookies);
        let mut cache = self.with_cert.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cache.get(&key) {
            return Ok(c.clone());
        }
        let cert = &self.settings.client_certs[ix];
        let fail = |e: String| HttpError::Client(t!("Client certificate for {host}: {e}", host = cert.host.trim(), e = e));
        let id = crate::tls::load_identity(cert).map_err(fail)?;
        let pem = crate::tls::identity_pem(&id);
        let identity = || reqwest::Identity::from_pem(&pem).map_err(|e| fail(e.to_string()));
        let jar = self.use_cookies.then_some(&self.jar);
        let pair = (
            make_client(&self.settings, jar, true, Some(identity()?))?,
            make_client(&self.settings, jar, false, Some(identity()?))?,
        );
        cache.insert(key, pair.clone());
        Ok(pair)
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// For OAuth 2.0, gets a valid token (saved, in memory, refreshed or
    /// new) and puts it in `access_token`. Everything else passes through.
    pub async fn resolve_auth(&self, auth: &Auth, scope: &VarScope) -> Result<Auth, HttpError> {
        match auth {
            Auth::OAuth2(o) => {
                let mut r = crate::oauth2::resolved(o, scope);
                r.access_token = crate::oauth2::ensure_token(&self.client, &r).await.map_err(HttpError::Auth)?;
                Ok(Auth::OAuth2(r))
            }
            other => Ok(other.clone()),
        }
    }

    /// Requests a new token (in the browser for the authorization code flow)
    /// and returns it so it can be saved in the request.
    pub async fn oauth2_get_token(&self, o: &OAuth2, scope: &VarScope) -> Result<crate::oauth2::Token, HttpError> {
        let r = crate::oauth2::resolved(o, scope);
        let res = if r.grant.is_automatic() {
            crate::oauth2::obtain(&self.client, &r).await
        } else {
            crate::oauth2::authorize_interactive(&self.client, &r, |u| {
                crate::oauth2::open_in_browser(u).map_err(|e| t!("Could not open the browser: {e}. Open it by hand: {u}", e = e, u = u))
            })
            .await
        };
        res.map_err(HttpError::Auth)
    }

    /// Latest published release, if it could be checked. `Ok(None)` when
    /// nothing has been published yet.
    pub async fn latest_release(&self, current: &str) -> Result<Option<crate::update_check::Release>, HttpError> {
        // The plain client: the update check neither sends nor keeps cookies.
        let res = self
            .plain
            .0
            .get(crate::update_check::LATEST_RELEASE_API)
            .header(reqwest::header::USER_AGENT, format!("Reqster/{current}"))
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| HttpError::Client(e.to_string()))?;
        if res.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !res.status().is_success() {
            return Err(HttpError::Client(t!("GitHub answered {status}", status = res.status())));
        }
        let text = res.text().await.map_err(|e| HttpError::Client(e.to_string()))?;
        Ok(crate::update_check::parse_release(&text))
    }

    /// Downloads a file to import: its name (from the link) and its bytes.
    /// A web page is refused, since it usually means the link needs a
    /// sign-in or points to a page about the file.
    pub async fn fetch_import(&self, url: &str) -> Result<(String, Vec<u8>), HttpError> {
        let url = crate::import_plan::raw_link(url);
        let res = self
            .plain
            .0
            .get(&url)
            .header(reqwest::header::USER_AGENT, concat!("Reqster/", env!("CARGO_PKG_VERSION")))
            .header(reqwest::header::ACCEPT, "application/json, application/yaml, text/yaml, application/zip, */*")
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| HttpError::Client(e.to_string()))?;
        if !res.status().is_success() {
            return Err(HttpError::Client(t!("The link answered {status}.", status = res.status())));
        }
        let html = res
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.starts_with("text/html"))
            .unwrap_or(false);
        if html {
            return Err(HttpError::Client(t!("The link opens a web page, not a file. It may need a sign-in.").to_string()));
        }
        let name = res
            .url()
            .path_segments()
            .and_then(|mut s| s.next_back().map(|x| x.to_string()))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| res.url().host_str().unwrap_or("link").to_string());
        let bytes = res.bytes().await.map_err(|e| HttpError::Client(e.to_string()))?;
        Ok((name, bytes.to_vec()))
    }

    /// Refreshes the token with the saved refresh token.
    pub async fn oauth2_refresh(&self, o: &OAuth2, scope: &VarScope) -> Result<crate::oauth2::Token, HttpError> {
        let r = crate::oauth2::resolved(o, scope);
        if r.refresh_token.is_empty() {
            return Err(HttpError::Auth(t!("There is no saved refresh token.").into()));
        }
        crate::oauth2::refresh_token(&self.client, &r, &r.refresh_token).await.map_err(HttpError::Auth)
    }

    /// Runs a request. `auth` is the already resolved authentication (see
    /// `Collection::effective_auth`); when `None` the request's own is used.
    pub async fn send(
        &self,
        req: &Request,
        auth: Option<&Auth>,
        scope: &VarScope,
    ) -> Result<ResponseData, HttpError> {
        let auth = self.resolve_auth(auth.unwrap_or(&req.auth), scope).await?;
        let written = written_header_names(req, scope);
        let mut prepared = prepare(req, Some(&auth), scope)?;
        ask_compressed(&mut prepared.headers);
        let (client, _) = self.clients_for(&prepared.url)?;
        let (rb, mut sent_body) = build_request(&client, &mut prepared)?;
        let built = rb.build().map_err(|e| HttpError::Request(describe(&e)))?;
        let mut sent_headers = self.final_headers(&built, &sent_body);

        let mut start = Instant::now();
        let (sent, mut probe) = crate::timing::measured(client.execute(built)).await;
        let mut resp = sent.map_err(|e| HttpError::Request(describe(&e)))?;
        // Digest: the first send brings the challenge and is repeated with the signature.
        if let Auth::Digest { username, password } = &auth {
            let challenge = (resp.status() == reqwest::StatusCode::UNAUTHORIZED)
                .then(|| {
                    resp.headers()
                        .get_all(WWW_AUTHENTICATE)
                        .iter()
                        .filter_map(|v| v.to_str().ok())
                        .find_map(crate::signing::parse_digest_challenge)
                })
                .flatten();
            if let Some(ch) = challenge {
                let mut again = prepare(req, Some(&auth), scope)?;
                let uri = match again.url.query() {
                    Some(q) => format!("{}?{q}", again.url.path()),
                    None => again.url.path().to_string(),
                };
                let cnonce = uuid::Uuid::new_v4().simple().to_string()[..16].to_string();
                let h = crate::signing::digest_authorization(
                    &ch,
                    &scope.resolve(username),
                    &scope.resolve(password),
                    &again.method,
                    &uri,
                    &cnonce,
                    1,
                );
                again.headers.insert(
                    AUTHORIZATION,
                    HeaderValue::from_str(&h).map_err(|_| HttpError::InvalidHeader("Authorization".into()))?,
                );
                ask_compressed(&mut again.headers);
                let (rb, body) = build_request(&client, &mut again)?;
                let built = rb.build().map_err(|e| HttpError::Request(describe(&e)))?;
                sent_headers = self.final_headers(&built, &body);
                sent_body = body;
                start = Instant::now();
                let (sent, p) = crate::timing::measured(client.execute(built)).await;
                probe = p;
                resp = sent.map_err(|e| HttpError::Request(describe(&e)))?;
                prepared = again;
            }
        }
        let ttfb = start.elapsed();
        let status = resp.status();
        let version = format!("{:?}", resp.version());
        let final_url = resp.url().to_string();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        let cookies: Vec<CookieData> = resp
            .cookies()
            .map(|c| CookieData {
                name: c.name().to_string(),
                value: c.value().to_string(),
                domain: c.domain().unwrap_or_default().to_string(),
                path: c.path().unwrap_or_default().to_string(),
                http_only: c.http_only(),
                secure: c.secure(),
            })
            .collect();
        let received = resp
            .bytes()
            .await
            .map_err(|e| HttpError::Request(describe(&e)))?
            .to_vec();
        let total = start.elapsed();
        let encoding = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(CONTENT_ENCODING.as_str()))
            .map(|(_, v)| v.clone());
        let (body, wire_size) = match encoding.as_deref().and_then(|e| decode_body(&received, e)) {
            Some(decoded) => (decoded, Some(received.len())),
            None => (received, None),
        };
        let auto = sent_headers
            .iter()
            .map(|(k, _)| k.to_ascii_lowercase())
            .filter(|k| !written.contains(k))
            .fold(Vec::new(), |mut v, k| {
                if !v.contains(&k) {
                    v.push(k);
                }
                v
            });

        Ok(ResponseData {
            status: status.as_u16(),
            status_text: status.canonical_reason().unwrap_or("").to_string(),
            http_version: version,
            final_url,
            headers,
            cookies,
            body,
            ttfb_ms: ttfb.as_secs_f64() * 1000.0,
            total_ms: total.as_secs_f64() * 1000.0,
            timing: Some(crate::timing::Timing::from_probe(&probe, ttfb, total, prepared.url.scheme() == "https")),
            redirects: std::mem::take(&mut probe.redirects),
            wire_size,
            sent: SentRequest {
                method: prepared.method,
                url: prepared.url.to_string(),
                headers: sent_headers,
                auto,
                body: sent_body.shown,
                body_len: sent_body.len,
            },
        })
    }

    /// Headers as they leave: the request's own plus the ones the client
    /// adds when sending (host, client name, accept, cookies, length).
    fn final_headers(&self, r: &reqwest::Request, body: &SentBody) -> Vec<(String, String)> {
        let url = r.url();
        let has = |n: &HeaderName| r.headers().contains_key(n);
        let mut out = Vec::new();
        if let Some(host) = url.host_str() {
            let host = match url.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.to_string(),
            };
            out.push(("host".to_string(), host));
        }
        for (k, v) in r.headers() {
            out.push((k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()));
        }
        if !has(&USER_AGENT) {
            out.push((USER_AGENT.to_string(), concat!("Reqster/", env!("CARGO_PKG_VERSION")).to_string()));
        }
        if !has(&ACCEPT) {
            out.push((ACCEPT.to_string(), "*/*".to_string()));
        }
        if self.use_cookies && !has(&COOKIE) {
            if let Some(c) = reqwest::cookie::CookieStore::cookies(&*self.jar, url) {
                out.push((COOKIE.to_string(), String::from_utf8_lossy(c.as_bytes()).into_owned()));
            }
        }
        if body.present && !has(&CONTENT_LENGTH) {
            out.push((CONTENT_LENGTH.to_string(), body.len.to_string()));
        }
        out
    }
}

/// Most of a sent body that is kept to show it.
pub const SENT_BODY_LIMIT: usize = 1024 * 1024;

/// The body of a request as it is shown after sending.
#[derive(Default)]
struct SentBody {
    /// The request has a body (it can be empty).
    present: bool,
    /// What is shown: the bytes, cut at [`SENT_BODY_LIMIT`]; in a form,
    /// binary files are replaced by a note.
    shown: Vec<u8>,
    /// Real length in bytes.
    len: usize,
}

impl SentBody {
    fn bytes(b: &[u8]) -> Self {
        SentBody { present: true, shown: b[..b.len().min(SENT_BODY_LIMIT)].to_vec(), len: b.len() }
    }
}

/// Names (in lowercase) of the headers the user wrote.
fn written_header_names(req: &Request, scope: &VarScope) -> Vec<String> {
    req.headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| scope.resolve(h.key.trim()).to_ascii_lowercase())
        .collect()
}

/// Asks for a compressed response unless the user chose otherwise or asks
/// for a range (a compressed range cannot be undone on its own).
fn ask_compressed(h: &mut HeaderMap) {
    if !h.contains_key(ACCEPT_ENCODING) && !h.contains_key(RANGE) {
        h.insert(ACCEPT_ENCODING, HeaderValue::from_static(crate::auto_headers::ACCEPT_ENCODING));
    }
}

/// Undoes `Content-Encoding` (applied left to right, so undone from the
/// right). `None` if there is nothing to undo or an encoding is unknown or
/// broken; then the body is kept as it came.
pub fn decode_body(data: &[u8], encoding: &str) -> Option<Vec<u8>> {
    use std::io::Read;
    let steps: Vec<String> = encoding
        .split(',')
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e != "identity")
        .collect();
    if steps.is_empty() || data.is_empty() {
        return None;
    }
    let mut cur = data.to_vec();
    for e in steps.iter().rev() {
        let mut out = Vec::new();
        let ok = match e.as_str() {
            "gzip" | "x-gzip" => flate2::read::MultiGzDecoder::new(&cur[..]).read_to_end(&mut out).is_ok(),
            "deflate" => {
                // Servers send zlib as the standard says, or bare deflate.
                flate2::read::ZlibDecoder::new(&cur[..]).read_to_end(&mut out).is_ok() || {
                    out.clear();
                    flate2::read::DeflateDecoder::new(&cur[..]).read_to_end(&mut out).is_ok()
                }
            }
            "br" => brotli::Decompressor::new(&cur[..], 8192).read_to_end(&mut out).is_ok(),
            _ => false,
        };
        if !ok {
            return None;
        }
        cur = out;
    }
    Some(cur)
}

/// The request ready to send, and its body as it is shown afterwards.
fn build_request(client: &reqwest::Client, prepared: &mut Prepared) -> Result<(reqwest::RequestBuilder, SentBody), HttpError> {
    let method = reqwest::Method::from_bytes(prepared.method.as_bytes())
        .map_err(|_| HttpError::Request(t!("invalid method").into()))?;
    let mut rb = client.request(method, prepared.url.clone()).headers(prepared.headers.clone());
    if let Some((u, p)) = &prepared.basic {
        rb = rb.basic_auth(u, Some(p));
    }
    Ok(match std::mem::replace(&mut prepared.body, PreparedBody::None) {
        PreparedBody::None => (rb, SentBody::default()),
        PreparedBody::Bytes(b) => {
            let shown = SentBody::bytes(&b);
            (rb.body(b), shown)
        }
        PreparedBody::Multipart(parts) => {
            let mut form = reqwest::multipart::Form::new();
            let shown = multipart_shown(form.boundary(), &parts);
            for p in parts {
                form = match p {
                    MultipartPart::Text(k, v) => form.text(k, v),
                    MultipartPart::File(k, name, bytes) => {
                        form.part(k, reqwest::multipart::Part::bytes(bytes).file_name(name))
                    }
                };
            }
            (rb.multipart(form), shown)
        }
    })
}

impl HttpClient {
    /// Sends the request and returns the response without reading the body,
    /// using the client with no total time limit. Used by server events.
    pub async fn send_streaming(
        &self,
        req: &Request,
        auth: Option<&Auth>,
        scope: &VarScope,
        extra_headers: &[(&str, &str)],
    ) -> Result<reqwest::Response, HttpError> {
        let auth = self.resolve_auth(auth.unwrap_or(&req.auth), scope).await?;
        let mut prepared = prepare(req, Some(&auth), scope)?;
        for (k, v) in extra_headers {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| HttpError::InvalidHeader(k.to_string()))?;
            if !prepared.headers.contains_key(&name) {
                let val = HeaderValue::from_str(v).map_err(|_| HttpError::InvalidHeader(k.to_string()))?;
                prepared.headers.insert(name, val);
            }
        }
        let (_, stream_client) = self.clients_for(&prepared.url)?;
        let (rb, _) = build_request(&stream_client, &mut prepared)?;
        rb.send().await.map_err(|e| HttpError::Request(describe(&e)))
    }
}

/// Readable description of a reqwest error.
pub fn describe_error(e: &reqwest::Error) -> String {
    describe(e)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CookieData {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub http_only: bool,
    pub secure: bool,
}

/// The request as it left.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SentRequest {
    pub method: String,
    pub url: String,
    /// All the headers that went out, in order, the automatic ones included.
    pub headers: Vec<(String, String)>,
    /// Names (in lowercase) of the headers the user did not write: added by
    /// Reqster (auth, body type) or by the client (host, length, cookies).
    pub auto: Vec<String>,
    /// The body as it went, cut at [`SENT_BODY_LIMIT`]; in a form, binary
    /// files are replaced by a note.
    pub body: Vec<u8>,
    /// Real length of the body in bytes.
    pub body_len: usize,
}

impl SentRequest {
    /// The header was not written by the user.
    pub fn is_auto(&self, name: &str) -> bool {
        self.auto.iter().any(|a| a.eq_ignore_ascii_case(name))
    }

    /// Bytes of the request line and the headers, as HTTP/1.1 writes them.
    pub fn head_size(&self) -> usize {
        let line = self.method.len() + 1 + request_target(&self.url).len() + " HTTP/1.1\r\n".len();
        line + headers_size(&self.headers) + 2
    }

    /// The body as text (a note if it is binary or was cut).
    pub fn body_text(&self) -> String {
        shown_body(&self.body, self.body_len)
    }

    /// The request written out as HTTP text: request line, headers, a
    /// blank line and the body. HTTP/2 sends the same in binary frames.
    /// `version` is the response's: HTTP/2 is kept, and anything else is
    /// written as HTTP/1.1, which is what the client sends.
    pub fn raw(&self, version: &str) -> String {
        let version = if version.starts_with("HTTP/2") { version } else { "HTTP/1.1" };
        let mut out = format!("{} {} {version}\n", self.method, request_target(&self.url));
        for (k, v) in &self.headers {
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push('\n');
        out.push_str(&shown_body(&self.body, self.body_len));
        out
    }
}

/// Path and query of a URL, as it goes in the request line.
fn request_target(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(u) => match u.query() {
            Some(q) => format!("{}?{q}", u.path()),
            None => u.path().to_string(),
        },
        Err(_) => url.to_string(),
    }
}

/// Bytes of the header lines, each with its line end.
fn headers_size(h: &[(String, String)]) -> usize {
    h.iter().map(|(k, v)| k.len() + 2 + v.len() + 2).sum()
}

/// A body as text: as it is if it reads as text, or a note if not; with a
/// note of what was left out.
fn shown_body(body: &[u8], len: usize) -> String {
    let mut out = match std::str::from_utf8(body) {
        Ok(t) => t.to_string(),
        // Cut in the middle of a character: keep what reads.
        Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&body[..e.valid_up_to()]).into_owned(),
        Err(_) => return t!("[{size} of binary data]", size = crate::binary::human_bytes(len)).to_string(),
    };
    if len > body.len() {
        out.push_str("\n\n");
        out.push_str(&t!("… ({size} more not shown)", size = crate::binary::human_bytes(len - body.len())));
    }
    out
}

/// A redirect that was followed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Redirect {
    pub status: u16,
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResponseData {
    pub status: u16,
    pub status_text: String,
    pub http_version: String,
    pub final_url: String,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<CookieData>,
    pub body: Vec<u8>,
    pub ttfb_ms: f64,
    pub total_ms: f64,
    /// How long each part took. `None` for examples and old responses.
    #[serde(default)]
    pub timing: Option<crate::timing::Timing>,
    /// Redirects followed before this response, in order.
    #[serde(default)]
    pub redirects: Vec<Redirect>,
    /// Size of the body as it came, when it came compressed (`body` holds
    /// it already undone).
    #[serde(default)]
    pub wire_size: Option<usize>,
    pub sent: SentRequest,
}

impl ResponseData {
    /// Copy of the response as an example for the request.
    pub fn to_example(&self, name: &str) -> crate::model::Example {
        let mut ex = crate::model::Example::new(name, self.status);
        if !self.status_text.is_empty() {
            ex.status_text = self.status_text.clone();
        }
        ex.headers = self
            .headers
            .iter()
            .map(|(k, v)| crate::model::KeyValue::new(k.clone(), v.clone()))
            .collect();
        ex.body = self.body_text();
        ex
    }

    /// Response built from a saved example, to view it as if it had
    /// come from the server.
    pub fn from_example(ex: &crate::model::Example, req: &crate::model::Request) -> Self {
        let headers: Vec<(String, String)> =
            ex.headers.iter().filter(|h| h.enabled).map(|h| (h.key.clone(), h.value.clone())).collect();
        ResponseData {
            status: ex.status,
            status_text: if ex.status_text.is_empty() {
                crate::model::reason_phrase(ex.status).to_string()
            } else {
                ex.status_text.clone()
            },
            http_version: String::new(),
            final_url: req.url.clone(),
            headers,
            cookies: Vec::new(),
            body: ex.body.clone().into_bytes(),
            ttfb_ms: 0.0,
            total_ms: 0.0,
            timing: None,
            sent: SentRequest {
                method: req.method.as_str().to_string(),
                url: req.url.clone(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Bytes of the status line and the headers, as HTTP/1.1 writes them.
    pub fn head_size(&self) -> usize {
        format!("HTTP/1.1 {} {}\r\n", self.status, self.status_text).len() + headers_size(&self.headers) + 2
    }

    /// The compression the body came in, if it came compressed.
    pub fn encoding(&self) -> Option<&str> {
        self.wire_size.and(self.header("content-encoding"))
    }

    /// The response written out as HTTP text: status line, headers as they
    /// came, a blank line and the body (already uncompressed).
    pub fn raw(&self) -> String {
        let version = if self.http_version.is_empty() { "HTTP/1.1" } else { &self.http_version };
        let mut out = format!("{version} {} {}\n", self.status, self.status_text);
        for (k, v) in &self.headers {
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push('\n');
        let cut = self.body.len().min(SENT_BODY_LIMIT);
        out.push_str(&shown_body(&self.body[..cut], self.body.len()));
        out
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn content_type(&self) -> &str {
        self.header("content-type").unwrap_or("")
    }

    pub fn is_json(&self) -> bool {
        let ct = self.content_type().to_ascii_lowercase();
        ct.contains("json")
            || (ct.is_empty()
                && matches!(self.body.iter().find(|b| !b.is_ascii_whitespace()), Some(b'{') | Some(b'[')))
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Formatted body: indented JSON (keeping the order and the numbers
    /// as they came), and XML or HTML with one tag per line. If it cannot
    /// be read, it is shown as is.
    pub fn pretty_body(&self) -> String {
        let text = self.body_text();
        match self.syntax() {
            "json" => crate::formatting::pretty_json(&text).unwrap_or(text),
            "html" => {
                let xml = !self.content_type().to_ascii_lowercase().contains("html");
                crate::formatting::pretty_markup(&text, xml).unwrap_or(text)
            }
            _ => text,
        }
    }

    /// Language for the response syntax highlighting.
    /// Is the body a web page that can be previewed?
    pub fn is_html(&self) -> bool {
        let ct = self.content_type().to_ascii_lowercase();
        if ct.contains("html") {
            return !self.is_binary();
        }
        !ct.contains("xml") && !self.is_binary() && self.syntax() == "html"
    }

    pub fn syntax(&self) -> &'static str {
        let head = &self.body[..self.body.len().min(64 * 1024)];
        let head = String::from_utf8_lossy(head);
        if self.is_json() {
            return "json";
        }
        crate::formatting::syntax_for(self.content_type(), &head)
    }

    pub fn is_binary(&self) -> bool {
        let ct = self.content_type().to_ascii_lowercase();
        if ct.starts_with("image/") || ct.starts_with("audio/") || ct.starts_with("video/")
            || ct.contains("pdf") || ct.contains("zip")
        {
            return true;
        }
        // a UTF-8 cut at the end of the chunk does not count as binary
        matches!(std::str::from_utf8(&self.body[..self.body.len().min(4096)]), Err(e) if e.error_len().is_some())
    }
}

enum MultipartPart {
    Text(String, String),
    File(String, String, Vec<u8>),
}

/// A form body written out as it goes on the wire, with files that are
/// not text replaced by a note so it can be read.
fn multipart_shown(boundary: &str, parts: &[MultipartPart]) -> SentBody {
    let mut shown: Vec<u8> = Vec::new();
    let mut len = 0usize;
    let mut put = |shown: &mut Vec<u8>, real: usize, text: &[u8]| {
        len += real;
        if shown.len() < SENT_BODY_LIMIT {
            shown.extend_from_slice(text);
        }
    };
    for p in parts {
        let (head, data): (String, &[u8]) = match p {
            MultipartPart::Text(k, v) => (format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n"), v.as_bytes()),
            MultipartPart::File(k, name, bytes) => (
                format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{name}\"\r\n\r\n"),
                &bytes[..],
            ),
        };
        put(&mut shown, head.len(), head.as_bytes());
        if std::str::from_utf8(data).is_ok() {
            put(&mut shown, data.len(), data);
        } else {
            let note = t!("[{size} of binary data]", size = crate::binary::human_bytes(data.len()));
            put(&mut shown, data.len(), note.as_bytes());
        }
        put(&mut shown, 2, b"\r\n");
    }
    let end = format!("--{boundary}--\r\n");
    put(&mut shown, end.len(), end.as_bytes());
    shown.truncate(SENT_BODY_LIMIT);
    SentBody { present: true, shown, len }
}

enum PreparedBody {
    None,
    Bytes(Vec<u8>),
    Multipart(Vec<MultipartPart>),
}

struct Prepared {
    method: String,
    url: reqwest::Url,
    headers: HeaderMap,
    basic: Option<(String, String)>,
    body: PreparedBody,
}

/// Applies variables and builds the URL, headers, auth and body.
fn prepare(req: &Request, auth: Option<&Auth>, scope: &VarScope) -> Result<Prepared, HttpError> {
    let mut url_str = scope.resolve(req.url_with_path_vars().trim());
    if url_str.is_empty() {
        return Err(HttpError::InvalidUrl(t!("the URL is empty").into()));
    }
    if !url_str.contains("://") {
        url_str = format!("http://{url_str}");
    }
    let mut url =
        reqwest::Url::parse(&url_str).map_err(|e| HttpError::InvalidUrl(format!("{url_str} ({e})")))?;

    let mut headers = HeaderMap::new();
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        let k = scope.resolve(h.key.trim());
        let v = scope.resolve(&h.value);
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| HttpError::InvalidHeader(k.clone()))?;
        let val = HeaderValue::from_str(&v).map_err(|_| HttpError::InvalidHeader(format!("{k}: {v}")))?;
        headers.append(name, val);
    }

    let mut basic = None;
    let auth = auth.unwrap_or(&req.auth);
    match auth {
        Auth::Inherit | Auth::None => {}
        Auth::Bearer { token } => {
            let v = format!("Bearer {}", scope.resolve(token));
            headers.insert(
                reqwest::header::AUTHORIZATION,
                HeaderValue::from_str(&v).map_err(|_| HttpError::InvalidHeader("Authorization".into()))?,
            );
        }
        Auth::Basic { username, password } => {
            basic = Some((scope.resolve(username), scope.resolve(password)));
        }
        Auth::ApiKey { key, value, location } => {
            let k = scope.resolve(key);
            let v = scope.resolve(value);
            if !k.is_empty() {
                match location {
                    ApiKeyLocation::Header => {
                        let name = HeaderName::from_bytes(k.as_bytes())
                            .map_err(|_| HttpError::InvalidHeader(k.clone()))?;
                        let val = HeaderValue::from_str(&v)
                            .map_err(|_| HttpError::InvalidHeader(format!("{k}: {v}")))?;
                        headers.insert(name, val);
                    }
                    ApiKeyLocation::Query => {
                        url.query_pairs_mut().append_pair(&k, &v);
                    }
                }
            }
        }
        Auth::OAuth2(o) => {
            let token = scope.resolve(&o.access_token);
            if !token.trim().is_empty() {
                let prefix = scope.resolve(&o.header_prefix);
                let v = if prefix.trim().is_empty() { token.trim().to_string() } else { format!("{} {}", prefix.trim(), token.trim()) };
                headers.insert(
                    AUTHORIZATION,
                    HeaderValue::from_str(&v).map_err(|_| HttpError::InvalidHeader("Authorization".into()))?,
                );
            }
        }
        // Digest is resolved on send (it needs the server challenge) and
        // AWS at the end, once the body is built.
        Auth::Digest { .. } | Auth::AwsSigV4 { .. } => {}
    }

    let auto_ct = req.auto_header_on("Content-Type");
    let set_ct = |headers: &mut HeaderMap, ct: &str| {
        if auto_ct && !headers.contains_key(CONTENT_TYPE) {
            headers.insert(CONTENT_TYPE, HeaderValue::from_str(ct).expect("valid content-type"));
        }
    };

    let b = &req.body;
    let body = match b.mode {
        BodyMode::None => PreparedBody::None,
        BodyMode::Raw => {
            set_ct(&mut headers, b.raw_lang.content_type());
            PreparedBody::Bytes(scope.resolve(&b.raw_to_send()).into_bytes())
        }
        BodyMode::UrlEncoded => {
            set_ct(&mut headers, "application/x-www-form-urlencoded");
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for kv in b.urlencoded.iter().filter(|k| k.enabled && !k.key.is_empty()) {
                ser.append_pair(&scope.resolve(&kv.key), &scope.resolve(&kv.value));
            }
            PreparedBody::Bytes(ser.finish().into_bytes())
        }
        BodyMode::FormData => {
            let mut parts = Vec::new();
            for f in b.form_data.iter().filter(|f| f.enabled && !f.key.is_empty()) {
                let k = scope.resolve(&f.key);
                match f.kind {
                    FormFieldKind::Text => parts.push(MultipartPart::Text(k, scope.resolve(&f.value))),
                    FormFieldKind::File => {
                        let path = scope.resolve(&f.value);
                        let bytes = std::fs::read(&path).map_err(|e| HttpError::File(path.clone(), e))?;
                        let name = std::path::Path::new(&path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "file".into());
                        parts.push(MultipartPart::File(k, name, bytes));
                    }
                }
            }
            PreparedBody::Multipart(parts)
        }
        BodyMode::Binary => {
            let path = scope.resolve(&b.binary_path);
            if path.trim().is_empty() {
                PreparedBody::None
            } else {
                set_ct(&mut headers, "application/octet-stream");
                PreparedBody::Bytes(std::fs::read(&path).map_err(|e| HttpError::File(path.clone(), e))?)
            }
        }
        BodyMode::GraphQl => {
            set_ct(&mut headers, "application/json");
            let vars_txt = scope.resolve(&b.graphql_variables);
            let variables: serde_json::Value = if vars_txt.trim().is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&vars_txt).map_err(HttpError::GraphQlVariables)?
            };
            let payload = serde_json::json!({
                "query": scope.resolve(&b.graphql_query),
                "variables": variables,
            });
            PreparedBody::Bytes(serde_json::to_vec(&payload).expect("json"))
        }
    };

    if let Auth::AwsSigV4 { access_key, secret_key, region, service, session_token } = auth {
        let creds = crate::signing::AwsCredentials {
            access_key: scope.resolve(access_key).trim().to_string(),
            secret_key: scope.resolve(secret_key).trim().to_string(),
            region: scope.resolve(region).trim().to_string(),
            service: scope.resolve(service).trim().to_string(),
            session_token: scope.resolve(session_token).trim().to_string(),
        };
        let payload = match &body {
            PreparedBody::None => crate::signing::sha256_hex(b""),
            PreparedBody::Bytes(b) => crate::signing::sha256_hex(b),
            PreparedBody::Multipart(_) => "UNSIGNED-PAYLOAD".to_string(),
        };
        let current: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        let signed = crate::signing::aws_sigv4(&creds, req.method.as_str(), &url, &current, &payload, chrono::Utc::now());
        for (k, v) in signed {
            let name = HeaderName::from_bytes(k.as_bytes()).map_err(|_| HttpError::InvalidHeader(k.clone()))?;
            let val = HeaderValue::from_str(&v).map_err(|_| HttpError::InvalidHeader(k.clone()))?;
            headers.insert(name, val);
        }
    }

    Ok(Prepared {
        method: req.method.as_str().to_string(),
        url,
        headers,
        basic,
        body,
    })
}

/// Headers and authentication resolved as text pairs, for WebSocket and
/// gRPC. Returns `(headers, extra URL params)`; an API key in the query
/// goes in the second.
pub fn header_pairs(
    req: &Request,
    auth: Option<&Auth>,
    scope: &VarScope,
) -> Result<(Vec<(String, String)>, Vec<(String, String)>), HttpError> {
    use base64::Engine;
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut query = Vec::new();
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.trim().is_empty()) {
        let k = scope.resolve(h.key.trim());
        HeaderName::from_bytes(k.as_bytes()).map_err(|_| HttpError::InvalidHeader(k.clone()))?;
        headers.push((k, scope.resolve(&h.value)));
    }
    let set = |headers: &mut Vec<(String, String)>, k: &str, v: String| {
        headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(k));
        headers.push((k.to_string(), v));
    };
    match auth.unwrap_or(&req.auth) {
        Auth::Inherit | Auth::None => {}
        Auth::Bearer { token } => set(&mut headers, "authorization", format!("Bearer {}", scope.resolve(token))),
        Auth::Basic { username, password } => {
            let raw = format!("{}:{}", scope.resolve(username), scope.resolve(password));
            let enc = base64::engine::general_purpose::STANDARD.encode(raw);
            set(&mut headers, "authorization", format!("Basic {enc}"));
        }
        Auth::ApiKey { key, value, location } => {
            let k = scope.resolve(key);
            if !k.is_empty() {
                match location {
                    ApiKeyLocation::Header => {
                        HeaderName::from_bytes(k.as_bytes()).map_err(|_| HttpError::InvalidHeader(k.clone()))?;
                        set(&mut headers, &k.to_ascii_lowercase(), scope.resolve(value));
                    }
                    ApiKeyLocation::Query => query.push((k, scope.resolve(value))),
                }
            }
        }
        Auth::OAuth2(o) => {
            let r = crate::oauth2::resolved(o, scope);
            if let Some(t) = crate::oauth2::usable_token(&r) {
                let v = if r.header_prefix.is_empty() { t } else { format!("{} {t}", r.header_prefix) };
                set(&mut headers, "authorization", v);
            }
        }
        // They need the full HTTP request; they do not apply here.
        Auth::Digest { .. } | Auth::AwsSigV4 { .. } => {}
    }
    Ok((headers, query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{OAuth2Grant, Request};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Minimal server: /token hands out a token, /api returns the received
    /// Authorization and /dig asks for Digest.
    async fn test_server() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let mut n = 0;
                    loop {
                        let r = s.read(&mut buf[n..]).await.unwrap();
                        n += r;
                        if r == 0 || buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let auth = req
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                        .map(|l| l[14..].trim().to_string())
                        .unwrap_or_default();
                    if path.starts_with("/gz") {
                        use std::io::Write as _;
                        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
                        enc.write_all(b"hello hello hello hello").unwrap();
                        let gz = enc.finish().unwrap();
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", gz.len());
                        let _ = s.write_all(head.as_bytes()).await;
                        let _ = s.write_all(&gz).await;
                        return;
                    }
                    let (status, extra, body) = if path.starts_with("/redir") {
                        ("307 Temporary Redirect", "Location: /api\r\n".to_string(), String::new())
                    } else if path.starts_with("/token") {
                        ("200 OK", "Content-Type: application/json\r\n".to_string(), format!(r#"{{"access_token":"tok-{}","expires_in":3600}}"#, if auth.starts_with("Basic ") { "basic" } else { "body" }))
                    } else if path.starts_with("/dig") && !auth.starts_with("Digest ") {
                        ("401 Unauthorized", "WWW-Authenticate: Digest realm=\"r\", nonce=\"n1\", qop=\"auth\"\r\n".to_string(), String::new())
                    } else {
                        ("200 OK", String::new(), auth)
                    };
                    let resp = format!("HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn oauth2_credentials_and_digest() {
        let base = test_server().await;
        let client = HttpClient::new(&Settings::default()).unwrap();
        let scope = VarScope::new();

        let auth = Auth::OAuth2(OAuth2 {
            grant: OAuth2Grant::ClientCredentials,
            token_url: format!("{base}/token"),
            client_id: "app".into(),
            client_secret: "s".into(),
            ..Default::default()
        });
        let req = Request { url: format!("{base}/api"), ..Default::default() };
        let r = client.send(&req, Some(&auth), &scope).await.unwrap();
        assert_eq!(r.body_text(), "Bearer tok-basic");

        let auth = Auth::Digest { username: "u".into(), password: "p".into() };
        let req = Request { url: format!("{base}/dig?x=1"), ..Default::default() };
        let r = client.send(&req, Some(&auth), &scope).await.unwrap();
        assert_eq!(r.status, 200);
        let t = r.body_text();
        assert!(t.starts_with("Digest username=\"u\", realm=\"r\", nonce=\"n1\", uri=\"/dig?x=1\""), "{t}");

        let auth = Auth::AwsSigV4 {
            access_key: "AK".into(),
            secret_key: "SK".into(),
            region: "us-east-2".into(),
            service: "execute-api".into(),
            session_token: String::new(),
        };
        let req = Request { url: format!("{base}/api"), ..Default::default() };
        let r = client.send(&req, Some(&auth), &scope).await.unwrap();
        assert!(r.body_text().starts_with("AWS4-HMAC-SHA256 Credential=AK/"), "{}", r.body_text());
        assert!(r.body_text().contains("/us-east-2/execute-api/aws4_request, SignedHeaders=host;x-amz-date"));
    }

    #[tokio::test]
    async fn sent_request_has_every_header_the_body_and_the_redirects() {
        let base = test_server().await;
        let client = HttpClient::new(&Settings::default()).unwrap().without_cookies();
        let scope = VarScope::new();
        let mut req = Request { method: crate::model::Method::Post, url: format!("{base}/redir"), ..Default::default() };
        req.headers.push(crate::model::KeyValue::new("X-A", "1"));
        req.body.mode = crate::model::BodyMode::Raw;
        req.body.raw_lang = crate::model::RawLang::Json;
        req.body.raw = "{\"a\": 1}".into();
        let r = client.send(&req, None, &scope).await.unwrap();

        assert_eq!(r.redirects.len(), 1);
        assert_eq!(r.redirects[0].status, 307);
        assert!(r.redirects[0].from.ends_with("/redir") && r.redirects[0].to.ends_with("/api"));
        assert_eq!(r.sent.body, b"{\"a\": 1}");
        assert_eq!(r.sent.body_len, 8);
        let names: Vec<&str> = r.sent.headers.iter().map(|(k, _)| k.as_str()).collect();
        for h in ["host", "x-a", "content-type", "accept-encoding", "user-agent", "accept", "content-length"] {
            assert!(names.contains(&h), "{h} missing in {names:?}");
        }
        assert!(!r.sent.is_auto("X-A"));
        assert!(r.sent.is_auto("content-length") && r.sent.is_auto("host"));
        let raw = r.sent.raw(&r.http_version);
        assert!(raw.starts_with("POST /redir HTTP/1.1\nhost: 127.0.0.1:"), "{raw}");
        assert!(raw.ends_with("\n\n{\"a\": 1}"));
    }

    #[tokio::test]
    async fn a_request_can_change_how_it_is_sent() {
        let base = test_server().await;
        let client = HttpClient::new(&Settings::default()).unwrap().without_cookies();
        let scope = VarScope::new();
        let mut req = Request { url: format!("{base}/redir"), ..Default::default() };
        req.settings.follow_redirects = Some(false);
        req.settings.http_version = Some(crate::model::HttpVersion::Http1);
        req.settings.proxy = Some(String::new());
        let c = client.for_request(&req.settings).unwrap();
        assert!(!c.uses_cookies());
        assert!(!c.settings().follow_redirects && c.settings().no_proxy);
        let r = c.send(&req, None, &scope).await.unwrap();
        assert_eq!(r.status, 307);
        assert!(r.redirects.is_empty());

        // Only cookies changed: same connections, cookies on.
        let only = crate::model::RequestSettings { cookies: Some(true), ..Default::default() };
        assert!(!only.needs_client());
        assert!(client.for_request(&only).unwrap().uses_cookies());
        // The app's client is left as it was.
        assert!(client.settings().follow_redirects);
    }

    #[test]
    fn request_settings_save_only_what_changes() {
        let req = Request::default();
        assert!(!serde_json::to_string(&req).unwrap().contains("settings"));
        let mut req = Request::default();
        req.settings.timeout_secs = Some(5);
        req.settings.http_version = Some(crate::model::HttpVersion::Http2);
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["settings"], serde_json::json!({"timeout_secs": 5, "http_version": "http2"}));
        let back: Request = serde_json::from_value(json).unwrap();
        assert_eq!(back.settings, req.settings);
        assert_eq!(req.settings.count(), 2);
    }

    #[tokio::test]
    async fn compressed_responses_are_undone_and_their_size_kept() {
        let base = test_server().await;
        let client = HttpClient::new(&Settings::default()).unwrap().without_cookies();
        let req = Request { url: format!("{base}/gz"), ..Default::default() };
        let r = client.send(&req, None, &VarScope::new()).await.unwrap();
        assert_eq!(r.body, b"hello hello hello hello");
        assert!(r.wire_size.is_some_and(|n| n > 0 && n != r.body.len()));
        assert_eq!(r.encoding(), Some("gzip"));
        assert!(r.raw().starts_with("HTTP/1.1 200 OK\ncontent-encoding: gzip\n"));
    }

    #[test]
    fn decode_body_undoes_each_encoding() {
        use std::io::Write as _;
        let mut br = Vec::new();
        {
            let mut w = brotli::CompressorWriter::new(&mut br, 4096, 5, 22);
            w.write_all(b"abc").unwrap();
        }
        assert_eq!(decode_body(&br, "br").as_deref(), Some(&b"abc"[..]));
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(b"xyz").unwrap();
        assert_eq!(decode_body(&z.finish().unwrap(), "deflate").as_deref(), Some(&b"xyz"[..]));
        assert_eq!(decode_body(b"plain", "identity"), None);
        assert_eq!(decode_body(b"plain", "gzip"), None);
    }

    #[tokio::test]
    async fn content_type_follows_body_and_can_be_turned_off() {
        let base = test_server().await;
        let client = HttpClient::new(&Settings::default()).unwrap();
        let scope = VarScope::new();
        let ct = |r: &ResponseData| r.sent.headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.clone());

        let mut req = Request { url: format!("{base}/api"), ..Default::default() };
        req.body.mode = crate::model::BodyMode::Raw;
        req.body.raw_lang = crate::model::RawLang::Xml;
        req.body.raw = "<a/>".into();
        let r = client.send(&req, None, &scope).await.unwrap();
        assert_eq!(ct(&r).as_deref(), Some("application/xml"));

        req.set_auto_header("Content-Type", false);
        let r = client.send(&req, None, &scope).await.unwrap();
        assert_eq!(ct(&r), None);
    }
}
