//! Formats a JSON body without changing the order of the keys or the form of
//! the numbers, and keeping `{{name}}` variables written outside quotes (for
//! example `"id": {{id}}`).

use crate::t;

/// Returns the JSON indented with two spaces, or a message that says on
/// which line and column the error is.
pub fn pretty_json(src: &str) -> Result<String, String> {
    if src.trim().is_empty() {
        return Err(t!("The body is empty.").into());
    }
    validate(src)?;
    Ok(reindent(src))
}

/// Checks that it is valid JSON, taking each bare variable as a value.
fn validate(src: &str) -> Result<(), String> {
    let mut probe = String::with_capacity(src.len());
    let mut chars = src.char_indices().peekable();
    let mut in_str = false;
    let mut escaped = false;
    while let Some((i, c)) = chars.next() {
        if in_str {
            probe.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            probe.push(c);
        } else if c == '{' && src[i..].starts_with("{{") {
            if let Some(end) = src[i + 2..].find("}}") {
                // Same length as the variable, so the error column is useful.
                let len = end + 4;
                probe.push('0');
                for _ in 1..len {
                    probe.push(' ');
                }
                let stop = i + len;
                while let Some(&(j, _)) = chars.peek() {
                    if j >= stop {
                        break;
                    }
                    chars.next();
                }
            } else {
                probe.push(c);
            }
        } else {
            probe.push(c);
        }
    }
    match serde_json::from_str::<serde::de::IgnoredAny>(&probe) {
        Ok(_) => Ok(()),
        Err(e) => {
            let why = if after_comma(&probe, e.line(), e.column()) && !e.is_eof() {
                t!("there is an extra comma before the closing bracket").to_string()
            } else {
                describe(&e)
            };
            Err(t!("Not valid JSON (line {line}, column {column}): {why}", line = e.line(), column = e.column(), why = why))
        }
    }
}

/// Whether the last thing before the error (ignoring spaces) is a comma.
fn after_comma(text: &str, line: usize, column: usize) -> bool {
    let mut offset = 0;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            let col = column.saturating_sub(1).min(l.len());
            let mut cut = offset + col;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            return text[..cut].trim_end().ends_with(',');
        }
        offset += l.len();
    }
    false
}

fn describe(e: &serde_json::Error) -> String {
    let msg = e.to_string();
    let base = msg.split(" at line").next().unwrap_or(&msg);
    match base {
        b if b.starts_with("trailing comma") => t!("there is an extra comma").into(),
        b if b.starts_with("expected `,` or `}`") => t!("a comma or a closing brace is missing").into(),
        b if b.starts_with("expected `,` or `]`") => t!("a comma or a closing bracket is missing").into(),
        b if b.starts_with("expected `:`") => t!("the colon after the key is missing").into(),
        b if b.starts_with("key must be a string") => t!("keys go in double quotes").into(),
        b if b.starts_with("EOF while parsing") => t!("the text ends before everything is closed").into(),
        b if b.starts_with("trailing characters") => t!("there is extra text at the end").into(),
        b if b.starts_with("expected value") => t!("a value was expected").into(),
        b if b.starts_with("control character") => t!("there is a line break inside a string").into(),
        b => b.to_string(),
    }
}

fn reindent(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + src.len() / 4);
    let mut depth: usize = 0;
    let mut chars = src.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                out.push('"');
                let mut escaped = false;
                for d in chars.by_ref() {
                    out.push(d);
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == '"' {
                        break;
                    }
                }
            }
            '{' if chars.peek() == Some(&'{') => {
                // Bare variable: copied as is.
                out.push('{');
                let mut prev = '{';
                for d in chars.by_ref() {
                    out.push(d);
                    if prev == '}' && d == '}' {
                        break;
                    }
                    prev = d;
                }
            }
            '{' | '[' => {
                out.push(c);
                let close = if c == '{' { '}' } else { ']' };
                while chars.peek().is_some_and(|d| d.is_whitespace()) {
                    chars.next();
                }
                if chars.peek() == Some(&close) {
                    chars.next();
                    out.push(close);
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// Language of a text for syntax highlighting: the name the editor uses
/// ("json", "html", "javascript", "css", "yaml" or "text").
pub fn syntax_for(content_type: &str, text: &str) -> &'static str {
    let ct = content_type.to_ascii_lowercase();
    let head = text.trim_start();
    if ct.contains("json") {
        "json"
    } else if ct.contains("xml") || ct.contains("html") {
        "html"
    } else if ct.contains("javascript") || ct.contains("ecmascript") {
        "javascript"
    } else if ct.contains("css") {
        "css"
    } else if ct.contains("yaml") {
        "yaml"
    } else if (head.starts_with('{') || head.starts_with('[')) && validate(head).is_ok() {
        "json"
    } else if head.starts_with('<') {
        "html"
    } else {
        "text"
    }
}

/// Puts `<base href>` in a web page so its relative links and images point
/// to the server it came from when it is opened from a file. A page that
/// already has a `<base>` is left as is.
pub fn with_base_href(html: &str, base: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if base.is_empty() || lower.contains("<base ") || lower.contains("<base>") {
        return html.to_string();
    }
    let tag = format!("<base href=\"{}\">", base.replace('"', "%22"));
    if let Some(i) = lower.find("<head") {
        if let Some(end) = lower[i..].find('>') {
            let at = i + end + 1;
            return format!("{}{}{}", &html[..at], tag, &html[at..]);
        }
    }
    format!("{tag}{html}")
}

/// The page without its `<head>`, for the on-screen preview: the title and
/// the page's metadata are not part of what a browser shows in the page.
pub fn without_head(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<head") else { return html.to_string() };
    // `<header>` is part of the page.
    if lower[start + 5..].starts_with('e') {
        return html.to_string();
    }
    match lower[start..].find("</head>") {
        Some(end) => format!("{}{}", &html[..start], &html[start + end + 7..]),
        None => html.to_string(),
    }
}

/// Turns a link from a web page into a full address, using the page's own
/// address for relative links. Returns `None` for links that go nowhere
/// (`#top`, `javascript:`) or cannot be read.
pub fn resolve_link(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.to_ascii_lowercase().starts_with("javascript:") {
        return None;
    }
    if let Ok(u) = url::Url::parse(href) {
        return Some(u.to_string());
    }
    url::Url::parse(base).ok()?.join(href).ok().map(|u| u.to_string())
}

/// Formats XML or HTML: one tag per line indented with 2 spaces. An element
/// with short text stays on one line, and the content of `script`, `style`,
/// `pre` and `textarea` is copied as is. With `strict` (XML) it reports tags
/// that do not close properly.
pub fn pretty_markup(src: &str, strict: bool) -> Result<String, String> {
    let tokens = markup_tokens(src)?;
    let mut out = String::with_capacity(src.len() + src.len() / 4);
    let mut stack: Vec<String> = Vec::new();
    let mut i = 0;
    let line = |out: &mut String, depth: usize, text: &str| {
        if !out.is_empty() {
            out.push('\n');
        }
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(text);
    };
    while i < tokens.len() {
        match &tokens[i] {
            Tok::Text(t) => {
                let t = t.trim();
                if !t.is_empty() {
                    for l in t.lines() {
                        line(&mut out, stack.len(), l.trim());
                    }
                }
            }
            Tok::Other(t) => line(&mut out, stack.len(), t.trim()),
            Tok::Close(name, raw) => {
                if let Some(pos) = stack.iter().rposition(|n| n.eq_ignore_ascii_case(name)) {
                    if strict && pos + 1 != stack.len() {
                        return Err(t!("The tag <{open}> is not closed before </{name}>.", open = stack[stack.len() - 1], name = name));
                    }
                    stack.truncate(pos);
                } else if strict {
                    return Err(t!("Extra </{name}>: there is no open tag with that name.", name = name));
                }
                line(&mut out, stack.len(), raw);
            }
            Tok::Open { name, raw, self_closing } => {
                let lname = name.to_ascii_lowercase();
                let void = !strict && VOID.contains(&lname.as_str());
                if *self_closing || void {
                    line(&mut out, stack.len(), raw);
                } else if !strict && RAW_TEXT.contains(&lname.as_str()) {
                    // content copied as is until the closing tag
                    line(&mut out, stack.len(), raw);
                    let mut j = i + 1;
                    let mut inner = String::new();
                    while j < tokens.len() {
                        if let Tok::Close(n, _) = &tokens[j] {
                            if n.eq_ignore_ascii_case(name) {
                                break;
                            }
                        }
                        inner.push_str(tokens[j].source());
                        j += 1;
                    }
                    if !inner.trim().is_empty() {
                        out.push_str(&inner);
                    }
                    if let Some(Tok::Close(_, close)) = tokens.get(j) {
                        if inner.contains('\n') {
                            line(&mut out, stack.len(), close);
                        } else {
                            out.push_str(close);
                        }
                    }
                    i = j + 1;
                    continue;
                } else if let (Some(Tok::Text(t)), Some(Tok::Close(n, close))) = (tokens.get(i + 1), tokens.get(i + 2)) {
                    // <a>short text</a> on one line
                    let t = t.trim();
                    if n.eq_ignore_ascii_case(name) && !t.contains('\n') && t.len() <= 80 {
                        line(&mut out, stack.len(), &format!("{raw}{t}{close}"));
                        i += 3;
                        continue;
                    }
                    line(&mut out, stack.len(), raw);
                    stack.push(name.clone());
                } else if let Some(Tok::Close(n, close)) = tokens.get(i + 1) {
                    if n.eq_ignore_ascii_case(name) {
                        line(&mut out, stack.len(), &format!("{raw}{close}"));
                        i += 2;
                        continue;
                    }
                    line(&mut out, stack.len(), raw);
                    stack.push(name.clone());
                } else {
                    line(&mut out, stack.len(), raw);
                    stack.push(name.clone());
                }
            }
        }
        i += 1;
    }
    if strict {
        if let Some(open) = stack.last() {
            return Err(t!("The tag <{open}> is not closed.", open = open));
        }
    }
    Ok(out)
}

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];
const RAW_TEXT: [&str; 4] = ["script", "style", "pre", "textarea"];

enum Tok {
    Text(String),
    /// Comment, CDATA, doctype or `<?...?>` instruction.
    Other(String),
    Open { name: String, raw: String, self_closing: bool },
    Close(String, String),
}

impl Tok {
    fn source(&self) -> &str {
        match self {
            Tok::Text(t) | Tok::Other(t) => t,
            Tok::Open { raw, .. } => raw,
            Tok::Close(_, raw) => raw,
        }
    }
}

fn markup_tokens(src: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let mut rest = src;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            toks.push(Tok::Text(rest.to_string()));
            break;
        };
        if lt > 0 {
            toks.push(Tok::Text(rest[..lt].to_string()));
            rest = &rest[lt..];
        }
        let (end_pat, other) = if rest.starts_with("<!--") {
            ("-->", true)
        } else if rest.starts_with("<![CDATA[") {
            ("]]>", true)
        } else if rest.starts_with("<?") {
            ("?>", true)
        } else if rest.starts_with("<!") {
            (">", true)
        } else {
            ("", false)
        };
        if other {
            let end = rest.find(end_pat).map(|e| e + end_pat.len()).unwrap_or(rest.len());
            toks.push(Tok::Other(rest[..end].to_string()));
            rest = &rest[end..];
            continue;
        }
        // tag: look for the '>' that is not inside quotes
        let mut quote: Option<char> = None;
        let mut end = None;
        for (ix, c) in rest.char_indices().skip(1) {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '>' => {
                    end = Some(ix + 1);
                    break;
                }
                None if c == '<' => break,
                None => {}
            }
        }
        let Some(end) = end else {
            // a stray '<': treated as text
            toks.push(Tok::Text(rest[..1].to_string()));
            rest = &rest[1..];
            continue;
        };
        let raw = rest[..end].to_string();
        rest = &rest[end..];
        let inner = raw[1..raw.len() - 1].trim();
        if let Some(name) = inner.strip_prefix('/') {
            toks.push(Tok::Close(name.trim().to_string(), raw));
        } else {
            let name: String = inner.chars().take_while(|c| !c.is_whitespace() && *c != '/').collect();
            if name.is_empty() {
                toks.push(Tok::Text(raw));
                continue;
            }
            let self_closing = inner.ends_with('/');
            toks.push(Tok::Open { name, raw, self_closing });
        }
    }
    Ok(toks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_drops_the_head() {
        assert_eq!(without_head("<html><HEAD><title>t</title></head><body>b</body></html>"), "<html><body>b</body></html>");
        assert_eq!(without_head("<header>h</header><p>x</p>"), "<header>h</header><p>x</p>");
        assert_eq!(without_head("<p>x</p>"), "<p>x</p>");
    }

    #[test]
    fn links_resolve_against_the_page() {
        assert_eq!(resolve_link("http://h/a/b", "c").as_deref(), Some("http://h/a/c"));
        assert_eq!(resolve_link("http://h/a/b", "/x?y=1").as_deref(), Some("http://h/x?y=1"));
        assert_eq!(resolve_link("http://h/a/b", "https://o.org/").as_deref(), Some("https://o.org/"));
        assert_eq!(resolve_link("http://h/", "#top"), None);
        assert_eq!(resolve_link("http://h/", "javascript:void(0)"), None);
    }

    #[test]
    fn base_href_goes_inside_head() {
        let page = "<html><head><title>x</title></head><body><img src=\"a.png\"></body></html>";
        assert_eq!(
            with_base_href(page, "http://h/p/"),
            "<html><head><base href=\"http://h/p/\"><title>x</title></head><body><img src=\"a.png\"></body></html>"
        );
        assert_eq!(with_base_href("<p>hi</p>", "http://h/"), "<base href=\"http://h/\"><p>hi</p>");
        let own = "<head><base href=\"/x/\"></head>";
        assert_eq!(with_base_href(own, "http://h/"), own);
    }

    #[test]
    fn keeps_order_numbers_and_variables() {
        let src = r#"{"z":1.50,"a":[1,2,{}],"id":{{id}},"t":"a, b: {c}","e":[ ]}"#;
        let out = pretty_json(src).unwrap();
        assert_eq!(
            out,
            "{\n  \"z\": 1.50,\n  \"a\": [\n    1,\n    2,\n    {}\n  ],\n  \"id\": {{id}},\n  \"t\": \"a, b: {c}\",\n  \"e\": []\n}"
        );
        // Formatting twice changes nothing.
        assert_eq!(pretty_json(&out).unwrap(), out);
    }

    #[test]
    fn explains_errors() {
        let e = pretty_json("{\n  \"a\": 1,\n}").unwrap_err();
        assert!(e.contains("line 3"), "{e}");
        assert!(e.contains("extra comma"), "{e}");
        assert!(pretty_json("   ").is_err());
        assert!(pretty_json("{\"a\" 1}").unwrap_err().contains("colon"));
    }

    #[test]
    fn formats_xml_and_html() {
        let x = pretty_markup("<?xml version=\"1.0\"?><a x=\"1>2\"><b>hello</b><c/><d><e>1</e></d><!-- note --></a>", true).unwrap();
        assert_eq!(
            x,
            "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>hello</b>\n  <c/>\n  <d>\n    <e>1</e>\n  </d>\n  <!-- note -->\n</a>"
        );
        assert!(pretty_markup("<a><b></a>", true).is_err());
        assert!(pretty_markup("<a>", true).is_err());
        let h = pretty_markup("<html><head><meta charset=utf-8><script>if (a<b) {x()}</script></head><body><p>Hello<br>world</p></body></html>", false).unwrap();
        assert!(h.contains("  <head>\n    <meta charset=utf-8>\n    <script>if (a<b) {x()}</script>"), "{h}");
        assert!(h.contains("<br>"));
        assert_eq!(syntax_for("application/xml; charset=utf-8", ""), "html");
        assert_eq!(syntax_for("", "  {\"a\":1}"), "json");
        assert_eq!(syntax_for("text/plain", "hello"), "text");
    }
}
