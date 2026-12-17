//! Readable documentation of a collection: a self-contained HTML page that
//! opens in the browser, or Markdown.

use crate::model::*;
use crate::t;
use crate::vars::VarScope;

// ---------------------------------------------------------------- model

/// A request inside the document, with its location.
#[derive(Clone, Debug)]
pub struct DocEntry<'a> {
    /// Folders that contain it, from outermost to innermost.
    pub path: Vec<&'a str>,
    pub request: &'a Request,
    /// Authorization used when sending it (its own or the inherited one).
    pub auth: Auth,
    pub anchor: String,
}

/// The collection's requests in order, with their effective authorization.
pub fn entries(c: &Collection) -> Vec<DocEntry<'_>> {
    fn walk<'a>(c: &'a Collection, items: &'a [Item], path: &mut Vec<&'a str>, out: &mut Vec<DocEntry<'a>>) {
        for it in items {
            match it {
                Item::Request(r) => {
                    let auth = c.effective_auth(r.id);
                    out.push(DocEntry { path: path.clone(), request: r, auth, anchor: format!("r-{}", r.id.simple()) });
                }
                Item::Folder(f) => {
                    path.push(&f.name);
                    walk(c, &f.items, path, out);
                    path.pop();
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(c, &c.items, &mut Vec::new(), &mut out);
    out
}

/// Authorization with values replaced by placeholders, to show how it is
/// sent without publishing secrets. `{{x}}` variables are kept.
pub fn redacted_auth(a: &Auth) -> Auth {
    let keep = |v: &str, ph: &str| if v.trim().starts_with("{{") && v.trim().ends_with("}}") { v.to_string() } else { ph.to_string() };
    match a {
        Auth::Bearer { token } => Auth::Bearer { token: keep(token, "<token>") },
        Auth::Basic { username, password } => Auth::Basic { username: keep(username, t!("<username>")), password: keep(password, t!("<password>")) },
        Auth::Digest { username, password } => Auth::Digest { username: keep(username, t!("<username>")), password: keep(password, t!("<password>")) },
        Auth::ApiKey { key, value, location } => Auth::ApiKey { key: key.clone(), value: keep(value, t!("<value>")), location: *location },
        Auth::OAuth2(_) => Auth::Bearer { token: "<token>".into() },
        other => other.clone(),
    }
}

/// Request without the values marked as secret.
fn redacted_request(r: &Request) -> Request {
    let mut r = r.clone();
    for kv in r.headers.iter_mut().chain(r.params.iter_mut()).chain(r.body.urlencoded.iter_mut()) {
        if kv.secret {
            kv.value = "<secreto>".into();
        }
    }
    r
}

/// Example cURL command, without secrets and with variables unresolved.
pub fn curl_example(e: &DocEntry) -> String {
    crate::curl::to_curl(&redacted_request(e.request), &redacted_auth(&e.auth), &VarScope::new())
}

/// Short phrase that describes the authorization.
pub fn auth_summary(a: &Auth) -> String {
    match a {
        Auth::Inherit | Auth::None => t!("No authentication").into(),
        Auth::Bearer { .. } => t!("Bearer token in the Authorization header").into(),
        Auth::Basic { .. } => t!("Basic Auth (username and password)").into(),
        Auth::Digest { .. } => t!("Digest Auth (username and password)").into(),
        Auth::ApiKey { key, location: ApiKeyLocation::Header, .. } => t!("API key in the {key} header", key = key),
        Auth::ApiKey { key, location: ApiKeyLocation::Query, .. } => t!("API key in the {key} URL parameter", key = key),
        Auth::OAuth2(o) => format!("OAuth 2.0 ({})", o.grant.label().to_lowercase()),
        Auth::AwsSigV4 { service, .. } if !service.is_empty() => t!("AWS Signature v4 (service {service})", service = service),
        Auth::AwsSigV4 { .. } => "AWS Signature v4".into(),
    }
}

fn shown_value(kv: &KeyValue) -> &str {
    if kv.secret {
        "••••••"
    } else {
        &kv.value
    }
}

fn body_lang(r: &Request) -> &'static str {
    match r.body.mode {
        BodyMode::Raw => match r.body.raw_lang {
            RawLang::Json => "json",
            RawLang::Xml => "xml",
            RawLang::Html => "html",
            RawLang::JavaScript => "javascript",
            _ => "",
        },
        BodyMode::GraphQl => "graphql",
        _ => "",
    }
}

fn example_body(ex: &Example) -> (String, &'static str) {
    let ct = ex.content_type().to_ascii_lowercase();
    let looks_json = ct.contains("json") || matches!(ex.body.trim_start().chars().next(), Some('{') | Some('['));
    if looks_json {
        if let Ok(p) = crate::formatting::pretty_json(&ex.body) {
            return (p, "json");
        }
    }
    (ex.body.clone(), if ct.contains("xml") { "xml" } else if ct.contains("html") { "html" } else { "" })
}

// ---------------------------------------------------------------- Markdown

fn md_table(rows: &[&KeyValue]) -> String {
    let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let mut s = format!("| {} | {} | {} |\n| --- | --- | --- |\n", t!("Name"), t!("Value"), t!("Description"));
    for kv in rows {
        let name = if kv.enabled { format!("`{}`", cell(&kv.key)) } else { format!("`{}` ({})", cell(&kv.key), t!("disabled")) };
        s.push_str(&format!("| {name} | {} | {} |\n", cell(shown_value(kv)), cell(&kv.description)));
    }
    s
}

fn fence(text: &str, lang: &str) -> String {
    let ticks = if text.contains("```") { "````" } else { "```" };
    format!("{ticks}{lang}\n{}\n{ticks}\n", text.trim_end())
}

/// Markdown document.
pub fn collection_markdown(c: &Collection) -> String {
    let mut s = format!("# {}\n\n", c.name);
    if !c.description.trim().is_empty() {
        s.push_str(c.description.trim());
        s.push_str("\n\n");
    }
    if !matches!(c.auth, Auth::Inherit | Auth::None) {
        s.push_str(&format!("**{}:** {}\n\n", t!("Authorization"), auth_summary(&c.auth)));
    }
    let vars: Vec<&KeyValue> = c.variables.iter().filter(|v| !v.key.is_empty()).collect();
    if !vars.is_empty() {
        s.push_str("## Variables\n\n");
        s.push_str(&md_table(&vars));
        s.push('\n');
    }
    let list = entries(c);
    let mut last_path: Vec<&str> = Vec::new();
    for e in &list {
        if e.path != last_path {
            if !e.path.is_empty() {
                s.push_str(&format!("## {}\n\n", e.path.join(" / ")));
                if let Some(Item::Folder(f)) = folder_at(c, &e.path) {
                    if !f.description.trim().is_empty() {
                        s.push_str(f.description.trim());
                        s.push_str("\n\n");
                    }
                }
            }
            last_path = e.path.clone();
        }
        let r = e.request;
        s.push_str(&format!("### {}\n\n", r.name));
        s.push_str(&format!("`{} {}`\n\n", method_label(r), r.url));
        if !r.description.trim().is_empty() {
            s.push_str(r.description.trim());
            s.push_str("\n\n");
        }
        if !matches!(e.auth, Auth::None) {
            s.push_str(&format!("**{}:** {}\n\n", t!("Authorization"), auth_summary(&e.auth)));
        }
        let sections: [(&str, Vec<&KeyValue>); 3] = [
            (t!("Path variables"), r.path_vars.iter().collect()),
            (t!("Parameters"), r.params.iter().filter(|p| !p.key.is_empty()).collect()),
            (t!("Headers"), r.headers.iter().filter(|p| !p.key.is_empty()).collect()),
        ];
        for (title, rows) in sections {
            if !rows.is_empty() {
                s.push_str(&format!("**{title}**\n\n{}\n", md_table(&rows)));
            }
        }
        match r.body.mode {
            BodyMode::Raw if !r.body.raw.trim().is_empty() => {
                s.push_str(&format!("**{}**\n\n{}\n", t!("Body"), fence(&r.body.raw, body_lang(r))));
            }
            BodyMode::GraphQl => {
                s.push_str(&format!("**{}**\n\n{}\n", t!("GraphQL query"), fence(&r.body.graphql_query, "graphql")));
                if !r.body.graphql_variables.trim().is_empty() {
                    s.push_str(&format!("**Variables**\n\n{}\n", fence(&r.body.graphql_variables, "json")));
                }
            }
            BodyMode::UrlEncoded => {
                let rows: Vec<&KeyValue> = r.body.urlencoded.iter().filter(|p| !p.key.is_empty()).collect();
                s.push_str(&format!("**{}**\n\n{}\n", t!("Body (form)"), md_table(&rows)));
            }
            BodyMode::FormData => {
                s.push_str(&format!("**{}**\n\n| {} | {} |\n| --- | --- |\n", t!("Body (multipart)"), t!("Name"), t!("Value")));
                for f in r.body.form_data.iter().filter(|f| !f.key.is_empty()) {
                    let v = if f.kind == FormFieldKind::File { t!("file {path}", path = f.value) } else { f.value.clone() };
                    s.push_str(&format!("| `{}` | {} |\n", f.key, v.replace('|', "\\|")));
                }
                s.push('\n');
            }
            _ => {}
        }
        if r.kind.is_http() {
            s.push_str(&format!("**{}**\n\n{}\n", t!("Example"), fence(&curl_example(e), "bash")));
        }
        for ex in &r.examples {
            let (body, lang) = example_body(ex);
            s.push_str(&format!("**{}: {}** ({} {})\n\n", t!("Example response"), ex.name, ex.status, ex.status_text));
            if !body.trim().is_empty() {
                s.push_str(&fence(&body, lang));
            }
            s.push('\n');
        }
    }
    s
}

fn method_label(r: &Request) -> &'static str {
    match r.kind {
        RequestKind::WebSocket => "WS",
        RequestKind::Grpc => "gRPC",
        RequestKind::Sse => "SSE",
        RequestKind::SocketIo => "SIO",
        RequestKind::Mqtt => "MQTT",
        RequestKind::Http => r.method.as_str(),
    }
}

fn folder_at<'a>(c: &'a Collection, path: &[&str]) -> Option<&'a Item> {
    let mut items = &c.items;
    let mut found = None;
    for name in path {
        found = items.iter().find(|i| matches!(i, Item::Folder(f) if f.name == *name));
        match found {
            Some(Item::Folder(f)) => items = &f.items,
            _ => return None,
        }
    }
    found
}

// ---------------------------------------------------------------- HTML

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// Text with basic Markdown formatting (paragraphs, headings, lists, code,
/// bold, italics and http links) turned into safe HTML.
pub fn markdown_to_html(src: &str) -> String {
    fn inline(s: &str) -> String {
        let e = esc(s);
        let mut out = String::new();
        let mut rest = e.as_str();
        // `code`
        while let Some(a) = rest.find('`') {
            match rest[a + 1..].find('`') {
                Some(b) => {
                    out.push_str(&emph(&rest[..a]));
                    out.push_str(&format!("<code>{}</code>", &rest[a + 1..a + 1 + b]));
                    rest = &rest[a + 2 + b..];
                }
                None => break,
            }
        }
        out.push_str(&emph(rest));
        out
    }
    fn emph(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        // [text](https://...)
        while let Some(a) = rest.find('[') {
            let Some(b) = rest[a..].find("](") else { break };
            let Some(c) = rest[a + b..].find(')') else { break };
            let label = &rest[a + 1..a + b];
            let href = &rest[a + b + 2..a + b + c];
            out.push_str(&bold(&rest[..a]));
            if href.starts_with("https://") || href.starts_with("http://") {
                out.push_str(&format!("<a href=\"{href}\">{}</a>", bold(label)));
            } else {
                out.push_str(&bold(&rest[a..a + b + c + 1]));
            }
            rest = &rest[a + b + c + 1..];
        }
        out.push_str(&bold(rest));
        out
    }
    fn bold(s: &str) -> String {
        let mut out = String::new();
        let parts: Vec<&str> = s.split("**").collect();
        for (i, p) in parts.iter().enumerate() {
            if i % 2 == 1 && i + 1 < parts.len() {
                out.push_str(&format!("<strong>{p}</strong>"));
            } else {
                if i % 2 == 1 {
                    out.push_str("**");
                }
                out.push_str(p);
            }
        }
        out
    }
    let mut html = String::new();
    let mut para: Vec<&str> = Vec::new();
    let mut list: Option<&str> = None;
    let mut code: Option<Vec<&str>> = None;
    let flush_para = |para: &mut Vec<&str>, html: &mut String| {
        if !para.is_empty() {
            html.push_str(&format!("<p>{}</p>\n", para.iter().map(|l| inline(l.trim())).collect::<Vec<_>>().join("<br>")));
            para.clear();
        }
    };
    for line in src.lines() {
        if let Some(c) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                html.push_str(&format!("<pre><code>{}</code></pre>\n", esc(&c.join("\n"))));
                code = None;
            } else {
                c.push(line);
            }
            continue;
        }
        let t = line.trim();
        if t.starts_with("```") {
            flush_para(&mut para, &mut html);
            if let Some(tag) = list.take() {
                html.push_str(&format!("</{tag}>\n"));
            }
            code = Some(Vec::new());
            continue;
        }
        let bullet = t.strip_prefix("- ").or_else(|| t.strip_prefix("* "));
        let numbered = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).map(|(_, r)| r);
        if let Some(item) = bullet.or(numbered) {
            flush_para(&mut para, &mut html);
            let tag = if bullet.is_some() { "ul" } else { "ol" };
            if list != Some(tag) {
                if let Some(old) = list {
                    html.push_str(&format!("</{old}>\n"));
                }
                html.push_str(&format!("<{tag}>\n"));
                list = Some(tag);
            }
            html.push_str(&format!("<li>{}</li>\n", inline(item)));
            continue;
        }
        if let Some(tag) = list.take() {
            html.push_str(&format!("</{tag}>\n"));
        }
        if t.is_empty() {
            flush_para(&mut para, &mut html);
        } else if let Some(h) = t.strip_prefix("### ") {
            flush_para(&mut para, &mut html);
            html.push_str(&format!("<h5>{}</h5>\n", inline(h)));
        } else if let Some(h) = t.strip_prefix("## ").or_else(|| t.strip_prefix("# ")) {
            flush_para(&mut para, &mut html);
            html.push_str(&format!("<h4>{}</h4>\n", inline(h)));
        } else {
            para.push(line);
        }
    }
    if let Some(c) = code {
        html.push_str(&format!("<pre><code>{}</code></pre>\n", esc(&c.join("\n"))));
    }
    if let Some(tag) = list {
        html.push_str(&format!("</{tag}>\n"));
    }
    flush_para(&mut para, &mut html);
    html
}

fn html_table(rows: &[&KeyValue]) -> String {
    let mut s = format!("<table><thead><tr><th>{}</th><th>{}</th><th>{}</th></tr></thead><tbody>", t!("Name"), t!("Value"), t!("Description"));
    for kv in rows {
        let off = format!(" class=\"off\" title=\"{}\"", t!("Disabled"));
        s.push_str(&format!(
            "<tr{}><td><code>{}</code></td><td>{}</td><td>{}</td></tr>",
            if kv.enabled { "" } else { off.as_str() },
            esc(&kv.key),
            esc(shown_value(kv)),
            esc(&kv.description)
        ));
    }
    s.push_str("</tbody></table>");
    s
}

fn method_class(r: &Request) -> &'static str {
    match r.kind {
        RequestKind::Http => match r.method {
            Method::Get => "get",
            Method::Post => "post",
            Method::Put => "put",
            Method::Patch => "patch",
            Method::Delete => "delete",
            _ => "other",
        },
        _ => "other",
    }
}

const CSS: &str = r#"
:root{--bg:#fbfbfa;--fg:#1d1d1f;--muted:#6b6b70;--line:#e6e6e3;--panel:#f2f2ef;--code:#f4f4f1;--accent:#3b5bdb;
--get:#2f9e44;--post:#e8590c;--put:#1971c2;--patch:#9c36b5;--delete:#e03131;--other:#495057}
@media (prefers-color-scheme:dark){:root{--bg:#16171a;--fg:#e9e9ec;--muted:#9a9aa3;--line:#2b2d33;--panel:#1d1f23;--code:#202228;--accent:#8ea2ff;
--get:#51cf66;--post:#ff922b;--put:#4dabf7;--patch:#cc5de8;--delete:#ff6b6b;--other:#adb5bd}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.6 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}
nav{position:fixed;top:0;bottom:0;left:0;width:280px;overflow:auto;padding:28px 18px;border-right:1px solid var(--line);background:var(--panel)}
nav .title{font-weight:650;font-size:16px;margin:0 0 18px}
nav .folder{margin:16px 0 4px;font-size:12px;font-weight:600;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
nav a{display:flex;gap:8px;align-items:baseline;padding:3px 6px;border-radius:6px;color:var(--fg);font-size:14px}
nav a:hover{background:var(--line);text-decoration:none}
nav .m{font:600 10px/1 ui-monospace,monospace;width:44px;flex:none}
main{margin-left:280px;max-width:960px;padding:40px 56px 120px}
h1{font-size:30px;margin:0 0 12px;letter-spacing:-.01em}
h2{font-size:20px;margin:56px 0 8px;padding-top:8px;border-top:1px solid var(--line)}
h3{font-size:18px;margin:0}
h4,h5{margin:18px 0 6px}
.req{margin:36px 0 0;padding-top:20px;border-top:1px solid var(--line)}
.head{display:flex;gap:10px;align-items:center;margin-bottom:10px}
.badge{font:700 11px/1 ui-monospace,monospace;padding:5px 7px;border-radius:5px;color:#fff;background:var(--other)}
.get{background:var(--get)}.post{background:var(--post)}.put{background:var(--put)}.patch{background:var(--patch)}.delete{background:var(--delete)}
nav .get{color:var(--get);background:none}nav .post{color:var(--post);background:none}nav .put{color:var(--put);background:none}
nav .patch{color:var(--patch);background:none}nav .delete{color:var(--delete);background:none}nav .other{color:var(--other);background:none}
.url{font:13px/1.5 ui-monospace,SFMono-Regular,Menlo,monospace;background:var(--code);border:1px solid var(--line);border-radius:8px;padding:8px 12px;word-break:break-all}
.label{font-size:12px;font-weight:600;color:var(--muted);text-transform:uppercase;letter-spacing:.04em;margin:20px 0 6px}
.auth{color:var(--muted);font-size:14px;margin:8px 0}
pre{background:var(--code);border:1px solid var(--line);border-radius:8px;padding:12px 14px;overflow:auto;font:12.5px/1.55 ui-monospace,SFMono-Regular,Menlo,monospace;margin:0}
code{font:0.9em ui-monospace,SFMono-Regular,Menlo,monospace}
p code,li code,td code{background:var(--code);padding:1px 5px;border-radius:4px}
table{border-collapse:collapse;width:100%;font-size:14px}
th{text-align:left;font-weight:600;color:var(--muted);font-size:12px;border-bottom:1px solid var(--line);padding:6px 8px}
td{border-bottom:1px solid var(--line);padding:6px 8px;vertical-align:top}
tr.off td{opacity:.5}
.ex{margin-top:12px}.ex summary{cursor:pointer;font-size:14px;margin-bottom:8px}
.st{font:600 12px ui-monospace,monospace;padding:2px 6px;border-radius:4px;background:var(--line)}
.desc{margin:8px 0}
footer{margin-top:80px;color:var(--muted);font-size:13px}
@media (max-width:900px){nav{position:static;width:auto;border-right:0;border-bottom:1px solid var(--line)}main{margin:0;padding:24px}}
"#;

/// Full HTML page, with its own styles and no external dependencies.
pub fn collection_html(c: &Collection) -> String {
    let list = entries(c);
    let mut nav = format!("<p class=\"title\">{}</p>", esc(&c.name));
    let mut body = format!("<h1>{}</h1>", esc(&c.name));
    if !c.description.trim().is_empty() {
        body.push_str(&format!("<div class=\"desc\">{}</div>", markdown_to_html(&c.description)));
    }
    if !matches!(c.auth, Auth::Inherit | Auth::None) {
        body.push_str(&format!("<p class=\"auth\">{}: {}</p>", t!("Authorization"), esc(&auth_summary(&c.auth))));
    }
    let vars: Vec<&KeyValue> = c.variables.iter().filter(|v| !v.key.is_empty()).collect();
    if !vars.is_empty() {
        body.push_str(&format!("<div class=\"label\">Variables</div>{}", html_table(&vars)));
    }
    let mut last_path: Vec<&str> = Vec::new();
    for e in &list {
        let r = e.request;
        if e.path != last_path {
            if !e.path.is_empty() {
                let title = e.path.join(" / ");
                nav.push_str(&format!("<div class=\"folder\">{}</div>", esc(&title)));
                body.push_str(&format!("<h2>{}</h2>", esc(&title)));
                if let Some(Item::Folder(f)) = folder_at(c, &e.path) {
                    if !f.description.trim().is_empty() {
                        body.push_str(&format!("<div class=\"desc\">{}</div>", markdown_to_html(&f.description)));
                    }
                }
            }
            last_path = e.path.clone();
        }
        let m = method_label(r);
        let cls = method_class(r);
        nav.push_str(&format!(
            "<a href=\"#{}\"><span class=\"m {cls}\">{m}</span><span>{}</span></a>",
            e.anchor,
            esc(&r.name)
        ));
        body.push_str(&format!(
            "<section class=\"req\" id=\"{}\"><div class=\"head\"><span class=\"badge {cls}\">{m}</span><h3>{}</h3></div><div class=\"url\">{}</div>",
            e.anchor,
            esc(&r.name),
            esc(&r.url)
        ));
        if !r.description.trim().is_empty() {
            body.push_str(&format!("<div class=\"desc\">{}</div>", markdown_to_html(&r.description)));
        }
        if !matches!(e.auth, Auth::None) {
            body.push_str(&format!("<p class=\"auth\">{}: {}</p>", t!("Authorization"), esc(&auth_summary(&e.auth))));
        }
        let sections: [(&str, Vec<&KeyValue>); 3] = [
            (t!("Path variables"), r.path_vars.iter().collect()),
            (t!("Parameters"), r.params.iter().filter(|p| !p.key.is_empty()).collect()),
            (t!("Headers"), r.headers.iter().filter(|p| !p.key.is_empty()).collect()),
        ];
        for (title, rows) in sections {
            if !rows.is_empty() {
                body.push_str(&format!("<div class=\"label\">{title}</div>{}", html_table(&rows)));
            }
        }
        match r.body.mode {
            BodyMode::Raw if !r.body.raw.trim().is_empty() => {
                body.push_str(&format!("<div class=\"label\">{}</div><pre><code>{}</code></pre>", t!("Body"), esc(&r.body.raw)));
            }
            BodyMode::GraphQl => {
                body.push_str(&format!("<div class=\"label\">{}</div><pre><code>{}</code></pre>", t!("GraphQL query"), esc(&r.body.graphql_query)));
                if !r.body.graphql_variables.trim().is_empty() {
                    body.push_str(&format!("<div class=\"label\">Variables</div><pre><code>{}</code></pre>", esc(&r.body.graphql_variables)));
                }
            }
            BodyMode::UrlEncoded => {
                let rows: Vec<&KeyValue> = r.body.urlencoded.iter().filter(|p| !p.key.is_empty()).collect();
                body.push_str(&format!("<div class=\"label\">{}</div>{}", t!("Body (form)"), html_table(&rows)));
            }
            BodyMode::FormData => {
                let rows: Vec<KeyValue> = r
                    .body
                    .form_data
                    .iter()
                    .filter(|f| !f.key.is_empty())
                    .map(|f| KeyValue {
                        enabled: f.enabled,
                        key: f.key.clone(),
                        value: if f.kind == FormFieldKind::File { t!("file {path}", path = f.value) } else { f.value.clone() },
                        description: String::new(),
                        secret: false,
                        sealed: String::new(),
                    })
                    .collect();
                let refs: Vec<&KeyValue> = rows.iter().collect();
                body.push_str(&format!("<div class=\"label\">{}</div>{}", t!("Body (multipart)"), html_table(&refs)));
            }
            _ => {}
        }
        if r.kind.is_http() {
            body.push_str(&format!("<div class=\"label\">{}</div><pre><code>{}</code></pre>", t!("Example"), esc(&curl_example(e))));
        }
        if !r.examples.is_empty() {
            body.push_str(&format!("<div class=\"label\">{}</div>", t!("Example responses")));
            for (i, ex) in r.examples.iter().enumerate() {
                let (text, _) = example_body(ex);
                body.push_str(&format!(
                    "<details class=\"ex\"{}><summary><span class=\"st\">{}</span> {}</summary><pre><code>{}</code></pre></details>",
                    if i == 0 { " open" } else { "" },
                    ex.status,
                    esc(&ex.name),
                    esc(&text)
                ));
            }
        }
        body.push_str("</section>");
    }
    body.push_str(&format!(
        "<footer>{}</footer>",
        t!("{n} requests · Generated with Reqster on {date}", n = list.len(), date = chrono::Local::now().format("%Y-%m-%d"))
    ));
    format!(
        "<!DOCTYPE html>\n<html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>{CSS}</style></head><body><nav>{nav}</nav><main>{body}</main></body></html>\n",
        crate::i18n::language().code(),
        esc(&c.name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coll() -> Collection {
        let mut c = Collection::new("Shop <API>");
        c.description = "All about **orders**. See the [guide](https://example.com) and `x`.".into();
        c.auth = Auth::Bearer { token: "top-secret".into() };
        let mut r = Request::new(Method::Post, "{{base}}/orders");
        r.name = "Create order".into();
        r.description = "- one\n- two".into();
        r.headers.push(KeyValue { secret: true, ..KeyValue::new("X-Key", "abc123") });
        r.body.mode = BodyMode::Raw;
        r.body.raw = "{\"a\":1}".into();
        let mut ex = Example::new("Created", 201);
        ex.body = "{\"id\":7}".into();
        r.examples.push(ex);
        let mut f = Folder::new("Orders");
        f.items.push(Item::Request(r));
        c.items.push(Item::Folder(f));
        c
    }

    #[test]
    fn html_without_secrets_and_escaped() {
        let h = collection_html(&coll());
        assert!(h.contains("Shop &lt;API&gt;"));
        assert!(!h.contains("top-secret"));
        assert!(!h.contains("abc123"));
        assert!(h.contains("Authorization: Bearer &lt;token&gt;"));
        assert!(h.contains("<strong>orders</strong>"));
        assert!(h.contains("<a href=\"https://example.com\">guide</a>"));
        assert!(h.contains("<li>one</li>"));
        assert!(h.contains("&quot;id&quot;: 7"));
        assert!(h.contains("<h2>Orders</h2>"));
    }

    #[test]
    fn markdown_with_examples() {
        let m = collection_markdown(&coll());
        assert!(m.contains("### Create order"));
        assert!(m.contains("`POST {{base}}/orders`"));
        assert!(m.contains("Example response: Created** (201 Created)"));
        assert!(!m.contains("abc123"));
        assert!(m.contains("**Authorization:** Bearer token"));
    }

    #[test]
    fn dangerous_links_are_dropped() {
        let h = markdown_to_html("[x](javascript:alert(1)) <script>");
        assert!(!h.contains("href=\"javascript"));
        assert!(h.contains("&lt;script&gt;"));
    }
}
