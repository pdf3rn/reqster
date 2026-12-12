//! Firmas que dependen de la petición: Digest (RFC 7616) y AWS Signature
//! Version 4.

use hmac::{Hmac, Mac};
use md5::Md5;
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

fn hmac256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac acepta cualquier clave");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

// --- Digest --------------------------------------------------------------

/// Lo que pide el servidor en `WWW-Authenticate: Digest ...`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DigestChallenge {
    pub realm: String,
    pub nonce: String,
    pub opaque: Option<String>,
    pub qop: Option<String>,
    pub algorithm: String,
}

/// Lee el desafío Digest de un encabezado `WWW-Authenticate`.
pub fn parse_digest_challenge(header: &str) -> Option<DigestChallenge> {
    let rest = header.trim();
    let rest = rest.get(..6).filter(|p| p.eq_ignore_ascii_case("digest")).map(|_| &rest[6..])?;
    let mut c = DigestChallenge { algorithm: "MD5".into(), ..Default::default() };
    let mut s = rest.trim_start();
    while !s.is_empty() {
        let eq = s.find('=')?;
        let key = s[..eq].trim().trim_start_matches(',').trim().to_ascii_lowercase();
        s = s[eq + 1..].trim_start();
        let value;
        if let Some(r) = s.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = r.char_indices();
            let mut end = r.len();
            while let Some((i, ch)) = chars.next() {
                match ch {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    _ => out.push(ch),
                }
            }
            value = out;
            s = &r[end.min(r.len())..];
        } else {
            let end = s.find(',').unwrap_or(s.len());
            value = s[..end].trim().to_string();
            s = &s[end..];
        }
        s = s.trim_start().trim_start_matches(',').trim_start();
        match key.as_str() {
            "realm" => c.realm = value,
            "nonce" => c.nonce = value,
            "opaque" => c.opaque = Some(value),
            "qop" => c.qop = Some(value),
            "algorithm" => c.algorithm = value,
            _ => {}
        }
    }
    if c.nonce.is_empty() {
        return None;
    }
    Some(c)
}

/// Arma el encabezado `Authorization: Digest ...` para responder al desafío.
pub fn digest_authorization(
    c: &DigestChallenge,
    user: &str,
    pass: &str,
    method: &str,
    uri: &str,
    cnonce: &str,
    nc: u32,
) -> String {
    let algo = c.algorithm.to_ascii_uppercase();
    let sha = algo.starts_with("SHA-256");
    let h = |s: &str| -> String {
        if sha {
            hex(&Sha256::digest(s.as_bytes()))
        } else {
            hex(&Md5::digest(s.as_bytes()))
        }
    };
    let mut ha1 = h(&format!("{user}:{}:{pass}", c.realm));
    if algo.ends_with("-SESS") {
        ha1 = h(&format!("{ha1}:{}:{cnonce}", c.nonce));
    }
    let ha2 = h(&format!("{method}:{uri}"));
    // Solo "auth": "auth-int" necesita el cuerpo y casi nadie lo usa.
    let qop = c
        .qop
        .as_deref()
        .and_then(|q| q.split(',').map(str::trim).find(|q| q.eq_ignore_ascii_case("auth")).map(|_| "auth"));
    let nc = format!("{nc:08x}");
    let response = match qop {
        Some(q) => h(&format!("{ha1}:{}:{nc}:{cnonce}:{q}:{ha2}", c.nonce)),
        None => h(&format!("{ha1}:{}:{ha2}", c.nonce)),
    };
    let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", algorithm={}, response=\"{}\"",
        q(user),
        q(&c.realm),
        q(&c.nonce),
        q(uri),
        c.algorithm,
        response
    );
    if let Some(qop) = qop {
        out.push_str(&format!(", qop={qop}, nc={nc}, cnonce=\"{cnonce}\""));
    }
    if let Some(o) = &c.opaque {
        out.push_str(&format!(", opaque=\"{}\"", q(o)));
    }
    out
}

// --- AWS Signature Version 4 ---------------------------------------------

/// Datos de la firma ya con las variables reemplazadas.
#[derive(Clone, Debug, Default)]
pub struct AwsCredentials {
    pub access_key: String,
    pub secret_key: String,
    pub region: String,
    pub service: String,
    pub session_token: String,
}

/// Codificación que pide AWS: todo menos A-Z a-z 0-9 - _ . ~
fn aws_encode(s: &str, keep_slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b'/' if keep_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let hexval = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (hexval(bytes[i + 1]), hexval(bytes[i + 2])) {
                out.push(a * 16 + b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Firma una petición. `headers` son los encabezados que ya lleva (se firman
/// `host`, `content-type` si está y los `x-amz-*`); `payload_hash` es el
/// SHA-256 del cuerpo en hexadecimal (o `UNSIGNED-PAYLOAD`). Devuelve los
/// encabezados a agregar, `Authorization` incluido.
pub fn aws_sigv4(
    creds: &AwsCredentials,
    method: &str,
    url: &url::Url,
    headers: &[(String, String)],
    payload_hash: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(String, String)> {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = now.format("%Y%m%d").to_string();
    let region = if creds.region.trim().is_empty() { "us-east-1" } else { creds.region.trim() };
    let service = creds.service.trim();
    let s3 = service == "s3";

    let mut extra: Vec<(String, String)> = vec![("x-amz-date".into(), amz_date.clone())];
    if s3 {
        extra.push(("x-amz-content-sha256".into(), payload_hash.to_string()));
    }
    if !creds.session_token.is_empty() {
        extra.push(("x-amz-security-token".into(), creds.session_token.clone()));
    }

    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    let mut signed: Vec<(String, String)> = vec![("host".into(), host)];
    for (k, v) in headers.iter().chain(extra.iter()) {
        let k = k.to_ascii_lowercase();
        if k == "content-type" || k.starts_with("x-amz-") {
            signed.retain(|(sk, _)| *sk != k);
            signed.push((k, v.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    signed.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers = signed.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");

    // Ruta: S3 la usa tal cual; el resto de los servicios la codifica dos veces.
    let path = if url.path().is_empty() { "/" } else { url.path() };
    let canonical_uri = if s3 {
        aws_encode(&percent_decode(path), true)
    } else {
        path.split('/').map(|seg| aws_encode(&aws_encode(&percent_decode(seg), false), false)).collect::<Vec<_>>().join("/")
    };
    let mut query: Vec<(String, String)> = url
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            let dec = |x: &str| percent_decode(&x.replace('+', " "));
            (aws_encode(&dec(k), false), aws_encode(&dec(v), false))
        })
        .collect();
    query.sort();
    let canonical_query = query.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");

    let canonical = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha256_hex(canonical.as_bytes()));
    let k_date = hmac256(format!("AWS4{}", creds.secret_key).as_bytes(), date.as_bytes());
    let k_region = hmac256(&k_date, region.as_bytes());
    let k_service = hmac256(&k_region, service.as_bytes());
    let k_signing = hmac256(&k_service, b"aws4_request");
    let signature = hex(&hmac256(&k_signing, to_sign.as_bytes()));

    extra.push((
        "authorization".into(),
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            creds.access_key
        ),
    ));
    extra
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn digest_rfc2617() {
        let h = r#"Digest realm="testrealm@host.com", qop="auth,auth-int", nonce="dcd98b7102dd2f0e8b11d0f600bfb0c093", opaque="5ccc069c403ebaf9f0171e9517f40e41""#;
        let c = parse_digest_challenge(h).unwrap();
        assert_eq!(c.realm, "testrealm@host.com");
        assert_eq!(c.opaque.as_deref(), Some("5ccc069c403ebaf9f0171e9517f40e41"));
        let a = digest_authorization(&c, "Mufasa", "Circle Of Life", "GET", "/dir/index.html", "0a4f113b", 1);
        assert!(a.contains("response=\"6629fae49393a05397450978507c4ef1\""), "{a}");
        assert!(a.contains("qop=auth, nc=00000001, cnonce=\"0a4f113b\""));
        assert!(parse_digest_challenge("Basic realm=\"x\"").is_none());
    }

    #[test]
    fn sigv4_get_vanilla() {
        let creds = AwsCredentials {
            access_key: "AKIDEXAMPLE".into(),
            secret_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            region: "us-east-1".into(),
            service: "service".into(),
            session_token: String::new(),
        };
        let url = url::Url::parse("https://example.amazonaws.com/").unwrap();
        let now = chrono::Utc.with_ymd_and_hms(2015, 8, 30, 12, 36, 0).unwrap();
        let out = aws_sigv4(&creds, "GET", &url, &[], &sha256_hex(b""), now);
        let auth = &out.iter().find(|(k, _)| k == "authorization").unwrap().1;
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/service/aws4_request, SignedHeaders=host;x-amz-date, Signature=5fa00fa31553b73ebf1942676e86291e8372ff2a2260956d9b8aae1d763fbf31"
        );
        // query ordenada: get-vanilla-query-order-key-case
        let url = url::Url::parse("https://example.amazonaws.com/?Param2=value2&Param1=value1").unwrap();
        let out = aws_sigv4(&creds, "GET", &url, &[], &sha256_hex(b""), now);
        let auth = &out.iter().find(|(k, _)| k == "authorization").unwrap().1;
        assert!(auth.ends_with("Signature=b97d918cfa904a5beff61c982a1b6f458b799221646efd99d3219ec94cdf2500"), "{auth}");
    }
}
