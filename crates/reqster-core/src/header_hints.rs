//! Suggestions for the headers table: common request header names, and
//! the usual values of some of them.

/// Common request headers, most used first, so a short prefix lands on
/// the likely one.
const NAMES: &[&str] = &[
    "Content-Type",
    "Accept",
    "Authorization",
    "User-Agent",
    "Cache-Control",
    "Accept-Encoding",
    "Accept-Language",
    "Connection",
    "Cookie",
    "Origin",
    "Referer",
    "Host",
    "Content-Length",
    "X-API-Key",
    "X-Request-ID",
    "X-Correlation-ID",
    "X-Requested-With",
    "X-CSRF-Token",
    "If-None-Match",
    "If-Match",
    "If-Modified-Since",
    "If-Unmodified-Since",
    "If-Range",
    "Idempotency-Key",
    "Prefer",
    "Pragma",
    "Range",
    "Content-Encoding",
    "Content-Disposition",
    "Content-Language",
    "Accept-Charset",
    "Access-Control-Request-Method",
    "Access-Control-Request-Headers",
    "Proxy-Authorization",
    "X-Forwarded-For",
    "X-Forwarded-Host",
    "X-Forwarded-Proto",
    "Forwarded",
    "X-HTTP-Method-Override",
    "Traceparent",
    "Tracestate",
    "Upgrade",
    "Upgrade-Insecure-Requests",
    "Expect",
    "Transfer-Encoding",
    "TE",
    "DNT",
    "Date",
    "From",
    "Via",
    "Max-Forwards",
];

const MEDIA: &[&str] = &[
    "application/json",
    "application/x-www-form-urlencoded",
    "multipart/form-data",
    "text/plain",
    "application/xml",
    "text/html",
    "application/octet-stream",
    "application/graphql",
    "application/ld+json",
    "text/csv",
];

const ENCODINGS: &[&str] = &["gzip, deflate, br", "gzip", "deflate", "br", "zstd", "identity"];

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// Usual values for `name`, compared without case. Empty when the header
/// has no fixed set (tokens, dates, addresses).
pub fn values_for(name: &str) -> &'static [&'static str] {
    match name.trim().to_ascii_lowercase().as_str() {
        "content-type" => MEDIA,
        "accept" => &[
            "application/json",
            "*/*",
            "text/html",
            "application/xml",
            "text/plain",
            "text/event-stream",
            "application/json, text/plain, */*",
        ],
        "authorization" | "proxy-authorization" => &["Bearer ", "Basic "],
        "cache-control" => &["no-cache", "no-store", "max-age=0", "must-revalidate", "no-cache, no-store, must-revalidate"],
        "pragma" => &["no-cache"],
        "accept-encoding" => ENCODINGS,
        "content-encoding" => &["gzip", "deflate", "br", "zstd"],
        "accept-language" => &["en-US,en;q=0.9", "es-ES,es;q=0.9", "es-AR,es;q=0.9,en;q=0.8", "*"],
        "accept-charset" => &["utf-8", "iso-8859-1"],
        "connection" => &["keep-alive", "close", "Upgrade"],
        "upgrade" => &["websocket", "h2c"],
        "x-requested-with" => &["XMLHttpRequest"],
        "prefer" => &["return=representation", "return=minimal", "respond-async", "wait=5"],
        "content-disposition" => &["attachment", "inline", "form-data; name=\"\""],
        "access-control-request-method" | "x-http-method-override" => METHODS,
        "range" => &["bytes=0-", "bytes=0-1023"],
        "expect" => &["100-continue"],
        "transfer-encoding" => &["chunked"],
        "te" => &["trailers"],
        "upgrade-insecure-requests" | "dnt" => &["1"],
        "x-forwarded-proto" => &["https", "http"],
        _ => &[],
    }
}

/// Matches `partial` against `list`, without case: entries that start with
/// it first, then entries that contain it, each group in list order. An
/// entry equal to `partial` means the field is already filled, so nothing
/// is suggested.
fn rank(list: &[&'static str], partial: &str, skip: &[String], max: usize) -> Vec<&'static str> {
    let p = partial.trim().to_ascii_lowercase();
    if list.iter().any(|x| x.to_ascii_lowercase() == p) && !p.is_empty() {
        return Vec::new();
    }
    let mut starts = Vec::new();
    let mut rest = Vec::new();
    for &x in list {
        if skip.iter().any(|s| s.eq_ignore_ascii_case(x)) {
            continue;
        }
        let low = x.to_ascii_lowercase();
        if low.starts_with(&p) {
            starts.push(x);
        } else if low.contains(&p) {
            rest.push(x);
        }
    }
    starts.extend(rest);
    starts.truncate(max);
    starts
}

/// Header names for what is typed in a key cell. `used` are the names in
/// the other rows, which are left out. Nothing until something is typed.
pub fn names(partial: &str, used: &[String], max: usize) -> Vec<&'static str> {
    if partial.trim().is_empty() {
        return Vec::new();
    }
    rank(NAMES, partial, used, max)
}

/// Values for the header `name` matching what is typed in its value cell.
/// With an empty cell, every usual value.
pub fn values(name: &str, partial: &str, max: usize) -> Vec<&'static str> {
    rank(values_for(name), partial, &[], max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_by_prefix_then_contains() {
        assert_eq!(names("acc", &[], 3), vec!["Accept", "Accept-Encoding", "Accept-Language"]);
        assert_eq!(names("au", &[], 2), vec!["Authorization", "Proxy-Authorization"]);
        assert!(names("", &[], 8).is_empty());
        assert!(names("content-type", &[], 8).is_empty());
    }

    #[test]
    fn names_skip_used_rows() {
        let used = vec!["accept".to_string()];
        assert_eq!(names("acc", &used, 1), vec!["Accept-Encoding"]);
    }

    #[test]
    fn values_follow_the_header() {
        assert_eq!(values("content-type", "", 2), vec!["application/json", "application/x-www-form-urlencoded"]);
        assert_eq!(values("Content-Type", "xml", 8), vec!["application/xml"]);
        assert_eq!(values("Authorization", "b", 8), vec!["Bearer ", "Basic "]);
        assert!(values("Content-Type", "application/json", 8).is_empty());
        assert!(values("X-API-Key", "", 8).is_empty());
    }
}
