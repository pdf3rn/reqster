//! Converts requests to and from cURL commands.

use crate::model::*;
use crate::vars::VarScope;

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Builds an equivalent cURL command (with variables already resolved).
pub fn to_curl(req: &Request, auth: &Auth, scope: &VarScope) -> String {
    let mut parts = vec!["curl".to_string()];
    if req.method != Method::Get {
        parts.push(format!("-X {}", req.method));
    }
    let mut url = scope.resolve(&req.url_with_path_vars());
    if let Auth::ApiKey { key, value, location: ApiKeyLocation::Query } = auth {
        let sep = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{sep}{}={}", scope.resolve(key), scope.resolve(value));
    }
    parts.push(quote(&url));
    for h in req.headers.iter().filter(|h| h.enabled && !h.key.is_empty()) {
        parts.push(format!("-H {}", quote(&format!("{}: {}", scope.resolve(&h.key), scope.resolve(&h.value)))));
    }
    match auth {
        Auth::Bearer { token } => parts.push(format!("-H {}", quote(&format!("Authorization: Bearer {}", scope.resolve(token))))),
        Auth::Basic { username, password } => {
            parts.push(format!("-u {}", quote(&format!("{}:{}", scope.resolve(username), scope.resolve(password)))))
        }
        Auth::ApiKey { key, value, location: ApiKeyLocation::Header } => {
            parts.push(format!("-H {}", quote(&format!("{}: {}", scope.resolve(key), scope.resolve(value)))))
        }
        Auth::OAuth2(o) => {
            let r = crate::oauth2::resolved(o, scope);
            let token = crate::oauth2::usable_token(&r).unwrap_or_else(|| "<token>".into());
            let v = if r.header_prefix.is_empty() { token } else { format!("{} {token}", r.header_prefix) };
            parts.push(format!("-H {}", quote(&format!("Authorization: {v}"))));
        }
        Auth::Digest { username, password } => {
            parts.push("--digest".into());
            parts.push(format!("-u {}", quote(&format!("{}:{}", scope.resolve(username), scope.resolve(password)))));
        }
        Auth::AwsSigV4 { access_key, secret_key, region, service, session_token } => {
            let region = scope.resolve(region);
            let region = if region.trim().is_empty() { "us-east-1".to_string() } else { region };
            parts.push(format!("--aws-sigv4 {}", quote(&format!("aws:amz:{}:{}", region.trim(), scope.resolve(service).trim()))));
            parts.push(format!("-u {}", quote(&format!("{}:{}", scope.resolve(access_key), scope.resolve(secret_key)))));
            let st = scope.resolve(session_token);
            if !st.trim().is_empty() {
                parts.push(format!("-H {}", quote(&format!("x-amz-security-token: {}", st.trim()))));
            }
        }
        _ => {}
    }
    let has_ct = !req.auto_header_on("Content-Type")
        || req.headers.iter().any(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"));
    let b = &req.body;
    match b.mode {
        BodyMode::None => {}
        BodyMode::Raw => {
            if !has_ct {
                parts.push(format!("-H {}", quote(&format!("Content-Type: {}", b.raw_lang.content_type()))));
            }
            parts.push(format!("--data-raw {}", quote(&scope.resolve(&b.raw_to_send()))));
        }
        BodyMode::UrlEncoded => {
            for kv in b.urlencoded.iter().filter(|k| k.enabled && !k.key.is_empty()) {
                parts.push(format!(
                    "--data-urlencode {}",
                    quote(&format!("{}={}", scope.resolve(&kv.key), scope.resolve(&kv.value)))
                ));
            }
        }
        BodyMode::FormData => {
            for f in b.form_data.iter().filter(|f| f.enabled && !f.key.is_empty()) {
                let v = match f.kind {
                    FormFieldKind::Text => scope.resolve(&f.value),
                    FormFieldKind::File => format!("@{}", scope.resolve(&f.value)),
                };
                parts.push(format!("-F {}", quote(&format!("{}={v}", scope.resolve(&f.key)))));
            }
        }
        BodyMode::Binary => {
            parts.push(format!("--data-binary {}", quote(&format!("@{}", scope.resolve(&b.binary_path)))));
        }
        BodyMode::GraphQl => {
            let vars: serde_json::Value =
                serde_json::from_str(&scope.resolve(&b.graphql_variables)).unwrap_or(serde_json::json!({}));
            let payload = serde_json::json!({"query": scope.resolve(&b.graphql_query), "variables": vars});
            if !has_ct {
                parts.push(format!("-H {}", quote("Content-Type: application/json")));
            }
            parts.push(format!("--data-raw {}", quote(&payload.to_string())));
        }
    }
    parts.join(" \\\n  ")
}

#[derive(Debug, thiserror::Error)]
pub enum CurlError {
    #[error("{}", crate::t!("Could not read the command: {e}", e = .0))]
    Parse(String),
    #[error("{}", crate::t!("The command has no URL"))]
    NoUrl,
}

/// Whether a text looks like a cURL command (starts with `curl` and a space).
pub fn looks_like_curl(text: &str) -> bool {
    let t = text.trim_start();
    t.len() > 5 && t[..4].eq_ignore_ascii_case("curl") && t[4..].starts_with([' ', '\t', '\n', '\r'])
}

/// Joins lines split with a trailing `\`. Also handles a command pasted into
/// a single-line field, where the line breaks disappeared and left `\`
/// followed by spaces before the next option. Nothing inside quotes is
/// touched.
fn join_continuations(cmd: &str) -> String {
    let chars: Vec<char> = cmd.chars().collect();
    let mut out = String::with_capacity(cmd.len());
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if q == '"' && c == '\\' && i + 1 < chars.len() {
                    out.push(c);
                    out.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                out.push(c);
            }
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                out.push(c);
            }
            None if c == '\\' => {
                let mut j = i + 1;
                while j < chars.len() && matches!(chars[j], ' ' | '\t' | '\r' | '\n') {
                    j += 1;
                }
                let gap = &chars[i + 1..j];
                let newline = gap.iter().any(|c| *c == '\n' || *c == '\r');
                let next_starts_arg = j >= chars.len() || matches!(chars[j], '-' | '\'' | '"');
                if !gap.is_empty() && (newline || next_starts_arg) {
                    out.push(' ');
                    i = j;
                    continue;
                }
                out.push(c);
            }
            None => out.push(c),
        }
        i += 1;
    }
    out
}

/// Turns a cURL command (like the one a browser copies) into a request.
pub fn from_curl(cmd: &str) -> Result<Request, CurlError> {
    let cleaned = join_continuations(cmd);
    let args = shell_words::split(&cleaned).map_err(|e| CurlError::Parse(e.to_string()))?;
    let mut it = args.into_iter().peekable();
    if it.peek().map(|a| a == "curl").unwrap_or(false) {
        it.next();
    }
    let mut req = Request {
        name: crate::t!("Imported from cURL").into(),
        auth: Auth::Inherit,
        ..Default::default()
    };
    let mut method: Option<Method> = None;
    let mut data: Vec<String> = Vec::new();
    let mut urlenc: Vec<KeyValue> = Vec::new();
    let mut form: Vec<FormField> = Vec::new();
    let mut get_mode = false;
    let mut url: Option<String> = None;
    let mut digest = false;
    let mut aws: Option<String> = None;

    while let Some(a) = it.next() {
        // supports --option=value
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let val = |it: &mut std::iter::Peekable<std::vec::IntoIter<String>>| inline.clone().or_else(|| it.next()).unwrap_or_default();
        match flag.as_str() {
            "-X" | "--request" => method = Method::parse(&val(&mut it)),
            "-H" | "--header" => {
                let h = val(&mut it);
                if let Some((k, v)) = h.split_once(':') {
                    req.headers.push(KeyValue::new(k.trim(), v.trim()));
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => data.push(val(&mut it)),
            "--data-urlencode" => {
                let d = val(&mut it);
                let (k, v) = d.split_once('=').unwrap_or((&d, ""));
                urlenc.push(KeyValue::new(k, v));
            }
            "-F" | "--form" | "--form-string" => {
                let f = val(&mut it);
                let (k, v) = f.split_once('=').unwrap_or((&f, ""));
                let (kind, v) = match v.strip_prefix('@') {
                    Some(p) if flag != "--form-string" => (FormFieldKind::File, p.to_string()),
                    _ => (FormFieldKind::Text, v.to_string()),
                };
                form.push(FormField { enabled: true, key: k.into(), value: v, kind });
            }
            "-u" | "--user" => {
                let u = val(&mut it);
                let (user, pass) = u.split_once(':').unwrap_or((&u, ""));
                req.auth = Auth::Basic { username: user.into(), password: pass.into() };
            }
            "-A" | "--user-agent" => req.headers.push(KeyValue::new("User-Agent", val(&mut it))),
            "-e" | "--referer" => req.headers.push(KeyValue::new("Referer", val(&mut it))),
            "-b" | "--cookie" => req.headers.push(KeyValue::new("Cookie", val(&mut it))),
            "--digest" => digest = true,
            "--basic" => digest = false,
            "--aws-sigv4" => aws = Some(val(&mut it)),
            "-G" | "--get" => get_mode = true,
            "-I" | "--head" => method = Some(Method::Head),
            "--url" => url = Some(val(&mut it)),
            // options that do not affect the request
            "-L" | "--location" | "-k" | "--insecure" | "-s" | "--silent" | "-v" | "--verbose" | "-i"
            | "--include" | "--compressed" | "-S" | "--show-error" | "-f" | "--fail" => {}
            "-o" | "--output" | "-m" | "--max-time" | "--connect-timeout" => {
                val(&mut it);
            }
            other if !other.starts_with('-') && url.is_none() => url = Some(other.to_string()),
            _ => {}
        }
    }

    req.url = url.ok_or(CurlError::NoUrl)?;
    if let Auth::Basic { username, password } = &req.auth {
        if let Some(spec) = &aws {
            // aws:amz:<region>:<service>
            let mut p = spec.split(':').skip(2);
            let region = p.next().unwrap_or_default().to_string();
            let service = p.next().unwrap_or_default().to_string();
            let token = req
                .headers
                .iter()
                .position(|h| h.key.eq_ignore_ascii_case("x-amz-security-token"))
                .map(|i| req.headers.remove(i).value)
                .unwrap_or_default();
            req.auth = Auth::AwsSigV4 {
                access_key: username.clone(),
                secret_key: password.clone(),
                region,
                service,
                session_token: token,
            };
        } else if digest {
            req.auth = Auth::Digest { username: username.clone(), password: password.clone() };
        }
    }
    if get_mode && !data.is_empty() {
        let sep = if req.url.contains('?') { "&" } else { "?" };
        req.url = format!("{}{sep}{}", req.url, data.join("&"));
        data.clear();
    }
    if !form.is_empty() {
        req.body.mode = BodyMode::FormData;
        req.body.form_data = form;
    } else if !urlenc.is_empty() {
        req.body.mode = BodyMode::UrlEncoded;
        req.body.urlencoded = urlenc;
    } else if !data.is_empty() {
        req.body.mode = BodyMode::Raw;
        req.body.raw = data.join("&");
        let ct = req
            .headers
            .iter()
            .find(|h| h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase())
            .unwrap_or_default();
        req.body.raw_lang = if ct.contains("json") || req.body.raw.trim_start().starts_with(['{', '[']) {
            RawLang::Json
        } else if ct.contains("xml") {
            RawLang::Xml
        } else {
            RawLang::Text
        };
        if ct.contains("x-www-form-urlencoded") {
            req.body.mode = BodyMode::UrlEncoded;
            req.body.urlencoded = req
                .body
                .raw
                .split('&')
                .map(|p| {
                    let (k, v) = p.split_once('=').unwrap_or((p, ""));
                    KeyValue::new(k, v)
                })
                .collect();
        }
    }
    let has_body = req.body.mode != BodyMode::None;
    req.method = method.unwrap_or(if has_body { Method::Post } else { Method::Get });
    req.sync_params_from_url();
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pasted_in_single_line() {
        // This is how a multi-line command pasted into the address bar looks:
        // the line breaks disappear and the backslashes remain.
        let r = from_curl(
            "curl 'https://api.x.io/v1/items?limit=5' \\  -H 'accept: application/json' \\  -H 'content-type: application/json' \\  --data-raw '{\"a\":\"b \\\\ c\"}'",
        )
        .unwrap();
        assert_eq!(r.method, Method::Post);
        assert_eq!(r.url, "https://api.x.io/v1/items?limit=5");
        assert_eq!(r.headers.len(), 2);
        assert_eq!(r.body.raw, "{\"a\":\"b \\\\ c\"}");
        assert!(looks_like_curl("  curl https://x.io"));
        assert!(looks_like_curl("CURL -X GET x"));
        assert!(!looks_like_curl("curlx"));
        assert!(!looks_like_curl("https://curl.se"));
    }

    #[test]
    fn parse_browser_curl() {
        let r = from_curl(
            "curl 'https://api.x.io/v1/items?limit=5' \\\n  -H 'accept: application/json' \\\n  -H 'content-type: application/json' \\\n  --data-raw '{\"a\":1}' --compressed",
        )
        .unwrap();
        assert_eq!(r.method, Method::Post);
        assert_eq!(r.params[0].key, "limit");
        assert_eq!(r.headers.len(), 2);
        assert_eq!(r.body.raw_lang, RawLang::Json);
    }

    #[test]
    fn roundtrip() {
        let mut r = Request::new(Method::Put, "https://h.io/a?x=1");
        r.headers.push(KeyValue::new("X-Test", "it's"));
        r.body.mode = BodyMode::Raw;
        r.body.raw = "{\"k\":\"v\"}".into();
        let cmd = to_curl(&r, &Auth::Bearer { token: "t".into() }, &VarScope::new());
        let back = from_curl(&cmd).unwrap();
        assert_eq!(back.method, Method::Put);
        assert_eq!(back.url, "https://h.io/a?x=1");
        assert!(back.headers.iter().any(|h| h.value == "it's"));
        assert!(back.headers.iter().any(|h| h.value == "Bearer t"));
        assert_eq!(back.body.raw, r.body.raw);
    }

    #[test]
    fn json_comments_stay_out_of_the_command() {
        let mut r = Request::new(Method::Post, "https://h.io/a");
        r.body.mode = BodyMode::Raw;
        r.body.raw = "{\n  // note\n  \"k\": \"v\" /* x */\n}".into();
        let cmd = to_curl(&r, &Auth::None, &VarScope::new());
        let back = from_curl(&cmd).unwrap();
        assert_eq!(back.body.raw, "{\n  \"k\": \"v\"\n}");
    }
}
