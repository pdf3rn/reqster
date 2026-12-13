//! Splits and joins the query string of a URL as the user types it (without
//! decoding, so `{{variables}}` and values stay intact).

use crate::model::KeyValue;

/// Returns (url without query, params). The `#...` fragment stays in the base.
pub fn split_query(url: &str) -> (String, Vec<KeyValue>) {
    let (no_frag, frag) = match url.find('#') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    match no_frag.find('?') {
        None => (url.to_string(), Vec::new()),
        Some(i) => {
            let base = format!("{}{}", &no_frag[..i], frag);
            let query = &no_frag[i + 1..];
            let params = query
                .split('&')
                .filter(|s| !s.is_empty())
                .map(|pair| match pair.find('=') {
                    Some(eq) => KeyValue::new(&pair[..eq], &pair[eq + 1..]),
                    None => KeyValue::new(pair, ""),
                })
                .collect();
            (base, params)
        }
    }
}

/// Joins the base with the enabled params.
pub fn join_query(base: &str, params: &[KeyValue]) -> String {
    let (no_frag, frag) = match base.find('#') {
        Some(i) => (&base[..i], &base[i..]),
        None => (base, ""),
    };
    let q: Vec<String> = params
        .iter()
        .filter(|p| p.enabled && !(p.key.is_empty() && p.value.is_empty()))
        .map(|p| {
            if p.value.is_empty() && !p.key.is_empty() {
                p.key.clone()
            } else {
                format!("{}={}", p.key, p.value)
            }
        })
        .collect();
    if q.is_empty() {
        format!("{no_frag}{frag}")
    } else {
        format!("{no_frag}?{}{frag}", q.join("&"))
    }
}

/// End of the path part: before the query or the fragment.
fn path_end(url: &str) -> usize {
    url.find(['?', '#']).unwrap_or(url.len())
}

fn is_var_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Positions of the path variables (`/:id`): (start of the `:`, end, name).
fn path_var_spans(url: &str) -> Vec<(usize, usize, String)> {
    let end = path_end(url);
    let path = &url[..end];
    let mut out = Vec::new();
    let bytes = path.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'/' && bytes[i + 1] == b':' {
            let start = i + 1;
            let name: String = path[start + 1..].chars().take_while(|c| is_var_char(*c)).collect();
            let stop = start + 1 + name.len();
            // Only if the name fills the whole segment (or an extension follows it).
            let next = path[stop..].chars().next();
            if !name.is_empty() && matches!(next, None | Some('/') | Some('.') | Some(';')) {
                out.push((start, stop, name));
            }
            i = stop.max(i + 1);
        } else {
            i += 1;
        }
    }
    out
}

/// Names of the path variables in order, without repeats.
pub fn path_var_names(url: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (_, _, n) in path_var_spans(url) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// Replaces each `/:name` with its value. Those with no value stay as they
/// are, like the server does when it receives the path as is.
pub fn apply_path_vars(url: &str, vars: &[KeyValue]) -> String {
    let spans = path_var_spans(url);
    if spans.is_empty() {
        return url.to_string();
    }
    let mut out = String::with_capacity(url.len());
    let mut last = 0;
    for (start, stop, name) in spans {
        let value = vars.iter().find(|v| v.enabled && v.key == name && !v.value.is_empty());
        if let Some(v) = value {
            out.push_str(&url[last..start]);
            out.push_str(&v.value);
            last = stop;
        }
    }
    out.push_str(&url[last..]);
    out
}

/// What a highlighted part of the URL is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlTokenKind {
    /// `{{name}}`, anywhere in the URL.
    Variable,
    /// `:name` as a whole path segment.
    PathVariable,
}

/// A variable inside the URL, with its byte range (braces or `:` included).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlToken {
    pub range: std::ops::Range<usize>,
    pub kind: UrlTokenKind,
    pub name: String,
}

/// The `{{variables}}` and `:path` variables of a URL, in order.
pub fn url_tokens(url: &str) -> Vec<UrlToken> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(start) = url[from..].find("{{").map(|i| from + i) {
        let Some(end) = url[start + 2..].find("}}").map(|i| start + 2 + i) else {
            break;
        };
        let name = url[start + 2..end].trim().to_string();
        if !name.is_empty() {
            out.push(UrlToken { range: start..end + 2, kind: UrlTokenKind::Variable, name });
        }
        from = end + 2;
    }
    for (start, stop, name) in path_var_spans(url) {
        if !out.iter().any(|t| t.range.contains(&start)) {
            out.push(UrlToken { range: start..stop, kind: UrlTokenKind::PathVariable, name });
        }
    }
    out.sort_by_key(|t| t.range.start);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_variables_and_path_variables() {
        let url = "{{base_url}}/users/:id/posts/{{ post }}?q={{q}}&x=:not";
        let t = url_tokens(url);
        let got: Vec<(&str, UrlTokenKind, &str)> = t.iter().map(|t| (&url[t.range.clone()], t.kind, t.name.as_str())).collect();
        assert_eq!(
            got,
            vec![
                ("{{base_url}}", UrlTokenKind::Variable, "base_url"),
                (":id", UrlTokenKind::PathVariable, "id"),
                ("{{ post }}", UrlTokenKind::Variable, "post"),
                ("{{q}}", UrlTokenKind::Variable, "q"),
            ]
        );
        assert!(url_tokens("https://x.io/{{open").is_empty());
    }

    #[test]
    fn roundtrip() {
        let (b, p) = split_query("https://x.io/a?b=1&c={{v}}&flag#top");
        assert_eq!(b, "https://x.io/a#top");
        assert_eq!(p.len(), 3);
        assert_eq!(p[1].value, "{{v}}");
        assert_eq!(join_query(&b, &p), "https://x.io/a?b=1&c={{v}}&flag#top");
    }

    #[test]
    fn no_query() {
        let (b, p) = split_query("https://x.io");
        assert_eq!(b, "https://x.io");
        assert!(p.is_empty());
    }

    #[test]
    fn path_variables() {
        let url = "{{base}}/users/:id/posts/:post_id.json?x=:no#:tampoco";
        assert_eq!(path_var_names(url), vec!["id", "post_id"]);
        assert_eq!(path_var_names("http://localhost:8080/a/:x"), vec!["x"]);
        assert!(path_var_names("http://[::1]:80/a:b/c").is_empty());
        let vars = vec![KeyValue::new("id", "42"), KeyValue::new("post_id", "{{p}}")];
        assert_eq!(apply_path_vars(url, &vars), "{{base}}/users/42/posts/{{p}}.json?x=:no#:tampoco");
        // With no value, it stays as it is.
        assert_eq!(apply_path_vars("/a/:id/:otra", &vars[..1]), "/a/42/:otra");
    }
}
