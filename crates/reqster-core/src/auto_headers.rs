//! Headers that Reqster adds by itself when it sends an HTTP request.
//!
//! The editor lists them under the user's headers so it is clear what goes
//! out: the `Content-Type` that follows the body type, the length, the host
//! and the client headers. A header the user writes with the same name
//! replaces the automatic one, and the `Content-Type` can be turned off.

use crate::model::{BodyMode, Request};

/// Value reqwest sends in `Accept-Encoding` with the gzip, brotli and
/// deflate features on.
pub const ACCEPT_ENCODING: &str = "gzip, br, deflate";

/// One automatic header as the editor shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoHeader {
    pub name: &'static str,
    pub value: String,
    /// The user can turn it off (only `Content-Type` for now).
    pub can_turn_off: bool,
    /// It is on: not turned off by the user.
    pub on: bool,
    /// A header the user wrote with the same name is sent instead.
    pub replaced: bool,
}

impl AutoHeader {
    /// It goes out as shown.
    pub fn sent(&self) -> bool {
        self.on && !self.replaced
    }
}

/// `Content-Type` the body type implies, if any.
pub fn body_content_type(req: &Request) -> Option<String> {
    let b = &req.body;
    Some(match b.mode {
        BodyMode::None => return None,
        BodyMode::Raw => b.raw_lang.content_type().to_string(),
        BodyMode::UrlEncoded => "application/x-www-form-urlencoded".to_string(),
        BodyMode::FormData => format!("multipart/form-data; boundary={}", crate::t!("<calculated when sent>")),
        BodyMode::Binary => "application/octet-stream".to_string(),
        BodyMode::GraphQl => "application/json".to_string(),
    })
}

/// Host part of the URL as written (variables are left as they are).
pub fn url_host(url: &str) -> String {
    let rest = url.trim();
    let rest = rest.split_once("://").map(|(_, r)| r).unwrap_or(rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    // Drop `user:pass@` if the URL carries it.
    host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host).to_string()
}

/// The automatic headers of an HTTP request, in the order they are listed.
pub fn auto_headers(req: &Request) -> Vec<AutoHeader> {
    let user_has = |name: &str| {
        req.headers
            .iter()
            .any(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(name))
    };
    let mut out = Vec::new();
    let mut push = |name: &'static str, value: String, can_turn_off: bool| {
        let on = !can_turn_off || req.auto_header_on(name);
        out.push(AutoHeader { name, value, can_turn_off, on, replaced: user_has(name) });
    };
    if let Some(ct) = body_content_type(req) {
        // The multipart boundary is made when sending, so that one stays.
        push("Content-Type", ct, req.body.mode != BodyMode::FormData);
        push("Content-Length", crate::t!("<calculated when sent>").to_string(), false);
    }
    let host = url_host(&req.url);
    if !host.is_empty() {
        push("Host", host, false);
    }
    push("User-Agent", concat!("Reqster/", env!("CARGO_PKG_VERSION")).to_string(), false);
    push("Accept", "*/*".to_string(), false);
    push("Accept-Encoding", ACCEPT_ENCODING.to_string(), false);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{KeyValue, Method, RawLang};

    fn find<'a>(list: &'a [AutoHeader], name: &str) -> Option<&'a AutoHeader> {
        list.iter().find(|h| h.name == name)
    }

    #[test]
    fn content_type_follows_the_body() {
        let mut r = Request::new(Method::Post, "https://api.example.com:8443/users?x=1");
        assert!(find(&auto_headers(&r), "Content-Type").is_none());
        r.body.mode = BodyMode::Raw;
        r.body.raw_lang = RawLang::Json;
        let list = auto_headers(&r);
        assert_eq!(find(&list, "Content-Type").unwrap().value, "application/json");
        assert_eq!(find(&list, "Host").unwrap().value, "api.example.com:8443");
        r.body.raw_lang = RawLang::Xml;
        assert_eq!(find(&auto_headers(&r), "Content-Type").unwrap().value, "application/xml");
        r.body.mode = BodyMode::UrlEncoded;
        assert_eq!(find(&auto_headers(&r), "Content-Type").unwrap().value, "application/x-www-form-urlencoded");
        r.body.mode = BodyMode::FormData;
        let ct = find(&auto_headers(&r), "Content-Type").unwrap().clone();
        assert!(ct.value.starts_with("multipart/form-data"));
        assert!(!ct.can_turn_off);
    }

    #[test]
    fn user_header_replaces_and_turning_off_works() {
        let mut r = Request::new(Method::Post, "{{base}}/items");
        r.body.mode = BodyMode::Raw;
        assert_eq!(find(&auto_headers(&r), "Host").unwrap().value, "{{base}}");
        r.headers.push(KeyValue { enabled: true, key: "content-type".into(), value: "text/csv".into(), ..Default::default() });
        assert!(find(&auto_headers(&r), "Content-Type").unwrap().replaced);
        r.headers.clear();
        r.set_auto_header("Content-Type", false);
        let ct = find(&auto_headers(&r), "Content-Type").unwrap().clone();
        assert!(!ct.on && !ct.sent());
        r.set_auto_header("Content-Type", true);
        assert!(r.auto_headers_off.is_empty());
    }

    #[test]
    fn host_without_credentials() {
        assert_eq!(url_host("http://u:p@localhost:3000/a"), "localhost:3000");
        assert_eq!(url_host("example.com/path"), "example.com");
    }
}
