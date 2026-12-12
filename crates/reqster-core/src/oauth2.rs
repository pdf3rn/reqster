//! OAuth 2.0: pedir, renovar y guardar tokens.
//!
//! Los tokens que se piden solos (credenciales del cliente, usuario y
//! contraseña, o renovación) quedan en memoria mientras la app está abierta,
//! así sirven también para la autorización heredada de una colección. Los que
//! pide el usuario con «Obtener token» además se guardan en la petición.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::model::{OAuth2, OAuth2ClientAuth, OAuth2Grant};
use crate::vars::VarScope;

/// Un token recibido del servidor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Token {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Vencimiento en segundos Unix.
    pub expires_at: Option<i64>,
    pub token_type: Option<String>,
    pub scope: Option<String>,
}

impl Token {
    fn valid(&self, now: i64) -> bool {
        !self.access_token.is_empty() && self.expires_at.is_none_or(|t| t > now + 30)
    }
}

static CACHE: LazyLock<Mutex<HashMap<String, Token>>> = LazyLock::new(Default::default);

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn cache_key(o: &OAuth2) -> String {
    format!("{:?}|{}|{}|{}|{}", o.grant, o.token_url, o.client_id, o.scope, o.username)
}

/// Copia con todas las variables reemplazadas.
pub fn resolved(o: &OAuth2, scope: &VarScope) -> OAuth2 {
    let r = |s: &String| scope.resolve(s).trim().to_string();
    OAuth2 {
        auth_url: r(&o.auth_url),
        token_url: r(&o.token_url),
        client_id: r(&o.client_id),
        client_secret: r(&o.client_secret),
        scope: r(&o.scope),
        username: r(&o.username),
        password: scope.resolve(&o.password),
        redirect_uri: r(&o.redirect_uri),
        header_prefix: r(&o.header_prefix),
        access_token: r(&o.access_token),
        refresh_token: r(&o.refresh_token),
        ..o.clone()
    }
}

/// Guarda el token en la configuración (para la petición) y en memoria.
pub fn store(o: &mut OAuth2, t: &Token) {
    o.access_token = t.access_token.clone();
    if let Some(r) = &t.refresh_token {
        o.refresh_token = r.clone();
    }
    o.expires_at = t.expires_at;
}

fn remember(o: &OAuth2, t: &Token) {
    let mut t = t.clone();
    if t.refresh_token.is_none() && !o.refresh_token.is_empty() {
        t.refresh_token = Some(o.refresh_token.clone());
    }
    CACHE.lock().unwrap().insert(cache_key(o), t);
}

/// Olvida los tokens en memoria de esta configuración.
pub fn forget(o: &OAuth2, scope: &VarScope) {
    CACHE.lock().unwrap().remove(&cache_key(&resolved(o, scope)));
}

/// Un token que se puede usar ya, sin pedir nada al servidor. `o` tiene que
/// venir con las variables reemplazadas.
pub fn usable_token(o: &OAuth2) -> Option<String> {
    let t = now();
    if o.token_valid(t) {
        return Some(o.access_token.clone());
    }
    CACHE.lock().unwrap().get(&cache_key(o)).filter(|c| c.valid(t)).map(|c| c.access_token.clone())
}

/// Devuelve un token válido: el guardado, el de memoria, uno renovado o uno
/// nuevo si el tipo lo permite sin intervención. `o` viene resuelto.
pub async fn ensure_token(client: &reqwest::Client, o: &OAuth2) -> Result<String, String> {
    if let Some(t) = usable_token(o) {
        return Ok(t);
    }
    let cached_refresh = CACHE.lock().unwrap().get(&cache_key(o)).and_then(|c| c.refresh_token.clone());
    let refresh = cached_refresh.or_else(|| Some(o.refresh_token.clone()).filter(|r| !r.is_empty()));
    if let Some(rt) = refresh {
        if let Ok(t) = refresh_token(client, o, &rt).await {
            return Ok(t.access_token);
        }
    }
    if o.grant.is_automatic() {
        return obtain(client, o).await.map(|t| t.access_token);
    }
    Err("Falta el token de OAuth 2.0: en Autorización tocá «Obtener token».".into())
}

/// Pide un token nuevo con credenciales del cliente o usuario y contraseña.
pub async fn obtain(client: &reqwest::Client, o: &OAuth2) -> Result<Token, String> {
    let mut form: Vec<(&str, String)> = match o.grant {
        OAuth2Grant::ClientCredentials => vec![("grant_type", "client_credentials".into())],
        OAuth2Grant::Password => vec![
            ("grant_type", "password".into()),
            ("username", o.username.clone()),
            ("password", o.password.clone()),
        ],
        OAuth2Grant::AuthorizationCode => {
            return Err("El código de autorización se pide desde el navegador.".into());
        }
    };
    if !o.scope.is_empty() {
        form.push(("scope", o.scope.clone()));
    }
    let t = token_request(client, o, form).await?;
    remember(o, &t);
    Ok(t)
}

/// Renueva el token con el de renovación.
pub async fn refresh_token(client: &reqwest::Client, o: &OAuth2, rt: &str) -> Result<Token, String> {
    let mut form = vec![("grant_type", "refresh_token".to_string()), ("refresh_token", rt.to_string())];
    if !o.scope.is_empty() {
        form.push(("scope", o.scope.clone()));
    }
    let mut t = token_request(client, o, form).await?;
    if t.refresh_token.is_none() {
        t.refresh_token = Some(rt.to_string());
    }
    remember(o, &t);
    Ok(t)
}

/// POST al endpoint del token y lectura de la respuesta.
async fn token_request(client: &reqwest::Client, o: &OAuth2, mut form: Vec<(&str, String)>) -> Result<Token, String> {
    if o.token_url.is_empty() {
        return Err("Falta la URL del token.".into());
    }
    let mut rb = client.post(&o.token_url).header("accept", "application/json");
    let basic = o.client_auth == OAuth2ClientAuth::Header && !o.client_secret.is_empty();
    if basic {
        rb = rb.basic_auth(&o.client_id, Some(&o.client_secret));
    } else {
        if !o.client_id.is_empty() {
            form.push(("client_id", o.client_id.clone()));
        }
        if !o.client_secret.is_empty() {
            form.push(("client_secret", o.client_secret.clone()));
        }
    }
    let body = {
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &form {
            ser.append_pair(k, v);
        }
        ser.finish()
    };
    let resp = rb
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("No se pudo pedir el token: {}", crate::http::describe_error(&e)))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("No se pudo leer el token: {e}"))?;
    parse_token_response(status.as_u16(), &text, now())
}

/// Lee la respuesta del servidor de tokens (JSON o formulario).
pub fn parse_token_response(status: u16, text: &str, now: i64) -> Result<Token, String> {
    let fields: HashMap<String, String> = match serde_json::from_str::<serde_json::Value>(text) {
        Ok(serde_json::Value::Object(m)) => m
            .into_iter()
            .map(|(k, v)| {
                let s = match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                };
                (k, s)
            })
            .collect(),
        _ => url::form_urlencoded::parse(text.as_bytes()).into_owned().collect(),
    };
    if let Some(err) = fields.get("error") {
        let desc = fields.get("error_description").map(|d| format!(": {d}")).unwrap_or_default();
        return Err(format!("El servidor rechazó el pedido del token ({err}{desc})."));
    }
    if !(200..300).contains(&status) {
        let snippet: String = text.chars().take(200).collect();
        return Err(format!("El servidor del token respondió {status}: {snippet}"));
    }
    let access = fields.get("access_token").cloned().unwrap_or_default();
    if access.is_empty() {
        return Err("La respuesta no trae access_token.".into());
    }
    let expires_at = fields.get("expires_in").and_then(|e| e.trim().parse::<f64>().ok()).map(|s| now + s as i64);
    Ok(Token {
        access_token: access,
        refresh_token: fields.get("refresh_token").cloned().filter(|r| !r.is_empty()),
        expires_at,
        token_type: fields.get("token_type").cloned(),
        scope: fields.get("scope").cloned(),
    })
}

fn random_text() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

/// Desafío PKCE (S256) para un verificador.
pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// URL para iniciar sesión en el navegador.
pub fn authorize_url(o: &OAuth2, state: &str, challenge: Option<&str>) -> Result<String, String> {
    let mut u = url::Url::parse(&o.auth_url).map_err(|_| "La URL de autorización no es válida.".to_string())?;
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("response_type", "code");
        q.append_pair("client_id", &o.client_id);
        q.append_pair("redirect_uri", &o.redirect_uri);
        if !o.scope.is_empty() {
            q.append_pair("scope", &o.scope);
        }
        q.append_pair("state", state);
        if let Some(c) = challenge {
            q.append_pair("code_challenge", c);
            q.append_pair("code_challenge_method", "S256");
        }
    }
    Ok(u.to_string())
}

/// Abre una URL en el navegador del sistema.
pub fn open_in_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

const PAGINA_LISTO: &str = "<!doctype html><meta charset=utf-8><title>Reqster</title>\
<body style=\"font-family:system-ui,sans-serif;display:grid;place-items:center;height:90vh;color:#222\">\
<div style=\"text-align:center\"><h2>Listo</h2><p>Ya podés cerrar esta pestaña y volver a Reqster.</p></div>";

/// Código de autorización: abre el navegador, espera la vuelta en la URL de
/// retorno local (hasta 5 minutos) y cambia el código por el token.
pub async fn authorize_interactive(
    client: &reqwest::Client,
    o: &OAuth2,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<Token, String> {
    if o.auth_url.is_empty() {
        return Err("Falta la URL de autorización.".into());
    }
    let redirect_txt = if o.redirect_uri.is_empty() { OAuth2::DEFAULT_REDIRECT } else { &o.redirect_uri };
    let redirect = url::Url::parse(redirect_txt).map_err(|_| "La URL de retorno no es válida.".to_string())?;
    let host = redirect.host_str().unwrap_or_default().to_string();
    if redirect.scheme() != "http" || !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]") {
        return Err(format!(
            "La URL de retorno tiene que ser local, por ejemplo {}. Registrala también en el proveedor.",
            OAuth2::DEFAULT_REDIRECT
        ));
    }
    let port = redirect.port().unwrap_or(80);
    let bind = if host == "[::1]" { format!("[::1]:{port}") } else { format!("127.0.0.1:{port}") };
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .map_err(|e| format!("No se pudo escuchar en {bind} para la vuelta del navegador: {e}"))?;

    let mut cfg = o.clone();
    cfg.redirect_uri = redirect_txt.to_string();
    let state = uuid::Uuid::new_v4().simple().to_string();
    let verifier = random_text();
    let challenge = cfg.pkce.then(|| pkce_challenge(&verifier));
    let url = authorize_url(&cfg, &state, challenge.as_deref())?;
    open(&url)?;

    let wait = async {
        loop {
            let (mut sock, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; 8192];
            let mut n = 0;
            while n < buf.len() {
                let r = sock.read(&mut buf[n..]).await.map_err(|e| e.to_string())?;
                if r == 0 {
                    break;
                }
                n += r;
                if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let target = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_string();
            let full = url::Url::parse("http://local").and_then(|b| b.join(&target));
            let Ok(full) = full else { continue };
            if full.path() != redirect.path() {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                continue;
            }
            let q: HashMap<String, String> = full.query_pairs().into_owned().collect();
            let body = PAGINA_LISTO;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
            return Ok::<_, String>(q);
        }
    };
    let q = tokio::time::timeout(Duration::from_secs(300), wait)
        .await
        .map_err(|_| "Pasaron 5 minutos sin volver del navegador.".to_string())??;
    if let Some(err) = q.get("error") {
        let desc = q.get("error_description").map(|d| format!(": {d}")).unwrap_or_default();
        return Err(format!("El inicio de sesión no se completó ({err}{desc})."));
    }
    if q.get("state").map(String::as_str) != Some(state.as_str()) {
        return Err("La respuesta del navegador no coincide con el pedido (state distinto).".into());
    }
    let code = q.get("code").cloned().ok_or("La vuelta del navegador no trae el código.")?;
    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", cfg.redirect_uri.clone()),
    ];
    if cfg.pkce {
        form.push(("code_verifier", verifier));
    }
    let t = token_request(client, &cfg, form).await?;
    remember(&cfg, &t);
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_respuestas_de_token() {
        let t = parse_token_response(
            200,
            r#"{"access_token":"abc","token_type":"Bearer","expires_in":3600,"refresh_token":"r1"}"#,
            1000,
        )
        .unwrap();
        assert_eq!(t.access_token, "abc");
        assert_eq!(t.expires_at, Some(4600));
        assert_eq!(t.refresh_token.as_deref(), Some("r1"));
        let t = parse_token_response(200, "access_token=xyz&scope=repo&token_type=bearer", 0).unwrap();
        assert_eq!(t.access_token, "xyz");
        assert_eq!(t.expires_at, None);
        let e = parse_token_response(400, r#"{"error":"invalid_client","error_description":"mal"}"#, 0).unwrap_err();
        assert!(e.contains("invalid_client: mal"));
        assert!(parse_token_response(500, "boom", 0).unwrap_err().contains("500"));
    }

    #[test]
    fn pkce_s256_sin_relleno() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mJ0kXYFbuJhcDqvO9LQ3NoKC-o7rrs"),
            "RKN35_2oV8QZhy1snW7tQJm2fbv5eEVw_EhXrJT-8AQ"
        );
    }

    #[test]
    fn url_de_autorizacion() {
        let o = OAuth2 {
            auth_url: "https://auth.example.com/authorize?audience=api".into(),
            client_id: "app".into(),
            scope: "read write".into(),
            ..Default::default()
        };
        let u = authorize_url(&o, "s1", Some("ch")).unwrap();
        assert!(u.starts_with("https://auth.example.com/authorize?audience=api&response_type=code&client_id=app"));
        assert!(u.contains("scope=read+write"));
        assert!(u.contains("code_challenge=ch&code_challenge_method=S256"));
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A7777%2Fcallback"));
    }
}
