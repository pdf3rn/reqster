//! Generates code that repeats an HTTP request from other languages and
//! tools. `{{variables}}` are replaced using the given scope.

use crate::curl;
use crate::model::{ApiKeyLocation, Auth, BodyMode, FormFieldKind, Request};
use crate::vars::VarScope;
use base64::Engine;

mod more;

/// Available languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Curl,
    JsFetch,
    PythonRequests,
    GoNetHttp,
    RustReqwest,
    Httpie,
    PowerShell,
    Wget,
    NodeAxios,
    PythonHttpClient,
    PhpCurl,
    JavaHttpClient,
    CSharpHttpClient,
    KotlinOkHttp,
    SwiftUrlSession,
    RubyNetHttp,
}

impl Lang {
    pub const ALL: [Lang; 16] = [
        Lang::Curl,
        Lang::Wget,
        Lang::Httpie,
        Lang::PowerShell,
        Lang::JsFetch,
        Lang::NodeAxios,
        Lang::PythonRequests,
        Lang::PythonHttpClient,
        Lang::GoNetHttp,
        Lang::RustReqwest,
        Lang::JavaHttpClient,
        Lang::KotlinOkHttp,
        Lang::CSharpHttpClient,
        Lang::PhpCurl,
        Lang::RubyNetHttp,
        Lang::SwiftUrlSession,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Lang::Curl => "cURL",
            Lang::JsFetch => "JavaScript (fetch)",
            Lang::PythonRequests => "Python (requests)",
            Lang::GoNetHttp => "Go (net/http)",
            Lang::RustReqwest => "Rust (reqwest)",
            Lang::Httpie => "HTTPie",
            Lang::PowerShell => "PowerShell",
            Lang::Wget => "wget",
            Lang::NodeAxios => "Node.js (axios)",
            Lang::PythonHttpClient => "Python (http.client)",
            Lang::PhpCurl => "PHP (cURL)",
            Lang::JavaHttpClient => "Java (HttpClient)",
            Lang::CSharpHttpClient => "C# (HttpClient)",
            Lang::KotlinOkHttp => "Kotlin (OkHttp)",
            Lang::SwiftUrlSession => "Swift (URLSession)",
            Lang::RubyNetHttp => "Ruby (Net::HTTP)",
        }
    }

    /// Short name for the terminal (`--lang`).
    pub fn id(self) -> &'static str {
        match self {
            Lang::Curl => "curl",
            Lang::JsFetch => "fetch",
            Lang::PythonRequests => "python",
            Lang::GoNetHttp => "go",
            Lang::RustReqwest => "rust",
            Lang::Httpie => "httpie",
            Lang::PowerShell => "powershell",
            Lang::Wget => "wget",
            Lang::NodeAxios => "axios",
            Lang::PythonHttpClient => "python-http-client",
            Lang::PhpCurl => "php",
            Lang::JavaHttpClient => "java",
            Lang::CSharpHttpClient => "csharp",
            Lang::KotlinOkHttp => "kotlin",
            Lang::SwiftUrlSession => "swift",
            Lang::RubyNetHttp => "ruby",
        }
    }

    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.id() == s || l.label().to_ascii_lowercase() == s)
    }

    /// Suggested extension when saving the code to a file.
    pub fn extension(self) -> &'static str {
        match self {
            Lang::Curl | Lang::Httpie | Lang::Wget => "sh",
            Lang::PowerShell => "ps1",
            Lang::JsFetch | Lang::NodeAxios => "js",
            Lang::PythonRequests | Lang::PythonHttpClient => "py",
            Lang::GoNetHttp => "go",
            Lang::RustReqwest => "rs",
            Lang::PhpCurl => "php",
            Lang::JavaHttpClient => "java",
            Lang::CSharpHttpClient => "cs",
            Lang::KotlinOkHttp => "kt",
            Lang::SwiftUrlSession => "swift",
            Lang::RubyNetHttp => "rb",
        }
    }

    /// Language for editor highlighting.
    pub fn highlight(self) -> &'static str {
        match self {
            Lang::Curl | Lang::Httpie | Lang::Wget | Lang::PowerShell => "bash",
            Lang::JsFetch | Lang::NodeAxios => "javascript",
            Lang::PythonRequests | Lang::PythonHttpClient => "python",
            Lang::GoNetHttp => "go",
            Lang::RustReqwest => "rust",
            Lang::PhpCurl => "php",
            Lang::JavaHttpClient => "java",
            Lang::CSharpHttpClient => "csharp",
            Lang::KotlinOkHttp => "kotlin",
            Lang::SwiftUrlSession => "swift",
            Lang::RubyNetHttp => "ruby",
        }
    }
}

/// Body already resolved.
#[derive(Debug, Clone, PartialEq)]
enum Payload {
    None,
    Text(String),
    Form(Vec<(String, String)>),
    Multipart(Vec<(String, Part)>),
    File(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    File(String),
}

/// Normalized request: method, final URL, headers (with authentication
/// already applied) and body.
#[derive(Debug, Clone)]
struct Flat {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Payload,
}

fn flatten(req: &Request, auth: &Auth, scope: &VarScope) -> Flat {
    let mut url = scope.resolve(&req.url_with_path_vars());
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .map(|h| (scope.resolve(&h.key), scope.resolve(&h.value)))
        .collect();
    let has = |hs: &[(String, String)], k: &str| hs.iter().any(|(h, _)| h.eq_ignore_ascii_case(k));
    match auth {
        Auth::Bearer { token } => headers.push(("Authorization".into(), format!("Bearer {}", scope.resolve(token)))),
        Auth::Basic { username, password } => {
            let raw = format!("{}:{}", scope.resolve(username), scope.resolve(password));
            let enc = base64::engine::general_purpose::STANDARD.encode(raw);
            headers.push(("Authorization".into(), format!("Basic {enc}")));
        }
        Auth::ApiKey { key, value, location: ApiKeyLocation::Header } => {
            headers.push((scope.resolve(key), scope.resolve(value)))
        }
        Auth::ApiKey { key, value, location: ApiKeyLocation::Query } => {
            let sep = if url.contains('?') { '&' } else { '?' };
            url = format!(
                "{url}{sep}{}={}",
                urlencode(&scope.resolve(key)),
                urlencode(&scope.resolve(value))
            );
        }
        // OAuth 2.0: the current token goes in a header (if there is none
        // yet, the slot is left marked).
        Auth::OAuth2(o) => {
            let r = crate::oauth2::resolved(o, scope);
            let token = crate::oauth2::usable_token(&r).unwrap_or_else(|| "<token>".into());
            let v = if r.header_prefix.is_empty() { token } else { format!("{} {token}", r.header_prefix) };
            headers.push(("Authorization".into(), v));
        }
        _ => {}
    }
    let auto_ct = req.auto_header_on("Content-Type");
    let b = &req.body;
    let body = match b.mode {
        BodyMode::None => Payload::None,
        BodyMode::Raw => {
            if auto_ct && !has(&headers, "content-type") {
                headers.push(("Content-Type".into(), b.raw_lang.content_type().into()));
            }
            Payload::Text(scope.resolve(&b.raw_to_send()))
        }
        BodyMode::GraphQl => {
            let vars: serde_json::Value =
                serde_json::from_str(&scope.resolve(&b.graphql_variables)).unwrap_or(serde_json::json!({}));
            if auto_ct && !has(&headers, "content-type") {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            Payload::Text(serde_json::json!({"query": scope.resolve(&b.graphql_query), "variables": vars}).to_string())
        }
        BodyMode::UrlEncoded => Payload::Form(
            b.urlencoded
                .iter()
                .filter(|k| k.enabled && !k.key.is_empty())
                .map(|k| (scope.resolve(&k.key), scope.resolve(&k.value)))
                .collect(),
        ),
        BodyMode::FormData => Payload::Multipart(
            b.form_data
                .iter()
                .filter(|f| f.enabled && !f.key.is_empty())
                .map(|f| {
                    let v = scope.resolve(&f.value);
                    let part = match f.kind {
                        FormFieldKind::Text => Part::Text(v),
                        FormFieldKind::File => Part::File(v),
                    };
                    (scope.resolve(&f.key), part)
                })
                .collect(),
        ),
        BodyMode::Binary => Payload::File(scope.resolve(&b.binary_path)),
    };
    Flat { method: req.method.as_str().to_string(), url, headers, body }
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Double-quoted string with C/JS/Go/Rust/Python style escapes.
fn dq(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Like [`dq`] but with `\u00XX` for control characters (JS and Python).
fn dq_js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Go string literal: raw with backticks when possible.
fn go_str(s: &str) -> String {
    if s.contains('\n') && !s.contains('`') {
        format!("`{s}`")
    } else {
        let mut o = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                '\n' => o.push_str("\\n"),
                '\r' => o.push_str("\\r"),
                '\t' => o.push_str("\\t"),
                c if (c as u32) < 0x20 => o.push_str(&format!("\\x{:02x}", c as u32)),
                c => o.push(c),
            }
        }
        o.push('"');
        o
    }
}

/// Rust string literal: raw (r#"..."#) when it has line breaks or quotes.
fn rust_str(s: &str) -> String {
    if s.contains('\n') || s.contains('"') || s.contains('\\') {
        let mut hashes = 1;
        while s.contains(&format!("\"{}", "#".repeat(hashes))) {
            hashes += 1;
        }
        let h = "#".repeat(hashes);
        format!("r{h}\"{s}\"{h}")
    } else {
        format!("\"{s}\"")
    }
}

/// POSIX shell single quotes.
fn sh(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@=,+%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// PowerShell single quotes.
fn ps(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Generates the request code in the requested language.
pub fn generate(lang: Lang, req: &Request, auth: &Auth, scope: &VarScope) -> String {
    if lang == Lang::Curl {
        return curl::to_curl(req, auth, scope);
    }
    let f = flatten(req, auth, scope);
    match lang {
        Lang::Curl => unreachable!(),
        Lang::JsFetch => js_fetch(&f),
        Lang::PythonRequests => python(&f),
        Lang::GoNetHttp => go(&f),
        Lang::RustReqwest => rust(&f),
        Lang::Httpie => httpie(&f),
        Lang::PowerShell => powershell(&f),
        Lang::Wget => more::wget(&f),
        Lang::NodeAxios => more::axios(&f),
        Lang::PythonHttpClient => more::python_http_client(&f),
        Lang::PhpCurl => more::php(&f),
        Lang::JavaHttpClient => more::java(&f),
        Lang::CSharpHttpClient => more::csharp(&f),
        Lang::KotlinOkHttp => more::kotlin(&f),
        Lang::SwiftUrlSession => more::swift(&f),
        Lang::RubyNetHttp => more::ruby(&f),
    }
}

fn is_json_ct(f: &Flat) -> bool {
    f.headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().contains("json"))
}

fn js_fetch(f: &Flat) -> String {
    let mut o = String::new();
    let mut opts: Vec<String> = Vec::new();
    if f.method != "GET" {
        opts.push(format!("  method: {},", dq_js(&f.method)));
    }
    // With FormData the browser sets the Content-Type with the boundary.
    let headers: Vec<&(String, String)> = f
        .headers
        .iter()
        .filter(|(k, _)| !(matches!(f.body, Payload::Multipart(_)) && k.eq_ignore_ascii_case("content-type")))
        .collect();
    if !headers.is_empty() {
        let mut h = String::from("  headers: {\n");
        for (k, v) in &headers {
            h.push_str(&format!("    {}: {},\n", dq_js(k), dq_js(v)));
        }
        h.push_str("  },");
        opts.push(h);
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            let parsed = if is_json_ct(f) { serde_json::from_str::<serde_json::Value>(t).ok() } else { None };
            match parsed {
                Some(v) => {
                    let pretty = serde_json::to_string_pretty(&v).unwrap_or_default().replace('\n', "\n  ");
                    opts.push(format!("  body: JSON.stringify({pretty}),"));
                }
                None => opts.push(format!("  body: {},", dq_js(t))),
            }
        }
        Payload::Form(kv) => {
            o.push_str("const body = new URLSearchParams();\n");
            for (k, v) in kv {
                o.push_str(&format!("body.append({}, {});\n", dq_js(k), dq_js(v)));
            }
            o.push('\n');
            opts.push("  body,".into());
        }
        Payload::Multipart(parts) => {
            o.push_str("const body = new FormData();\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => o.push_str(&format!("body.append({}, {});\n", dq_js(k), dq_js(v))),
                    Part::File(path) => o.push_str(&format!(
                        "body.append({}, fileInput.files[0]); // {}\n",
                        dq_js(k),
                        path
                    )),
                }
            }
            o.push('\n');
            opts.push("  body,".into());
        }
        Payload::File(path) => {
            o.push_str(&format!("// Body: the contents of the file {path}\nconst body = fileInput.files[0];\n\n"));
            opts.push("  body,".into());
        }
    }
    if opts.is_empty() {
        o.push_str(&format!("const res = await fetch({});\n", dq_js(&f.url)));
    } else {
        o.push_str(&format!("const res = await fetch({}, {{\n{}\n}});\n", dq_js(&f.url), opts.join("\n")));
    }
    o.push_str("console.log(res.status, await res.text());\n");
    o
}

fn py_dict(kv: &[(String, String)], indent: &str) -> String {
    let mut s = String::from("{\n");
    for (k, v) in kv {
        s.push_str(&format!("{indent}    {}: {},\n", dq_js(k), dq_js(v)));
    }
    s.push_str(indent);
    s.push('}');
    s
}

/// JSON value written as a Python literal (True, False, None).
fn py_value(v: &serde_json::Value, depth: usize) -> String {
    use serde_json::Value as V;
    let pad = "    ".repeat(depth + 1);
    let end = "    ".repeat(depth);
    match v {
        V::Null => "None".into(),
        V::Bool(true) => "True".into(),
        V::Bool(false) => "False".into(),
        V::Number(n) => n.to_string(),
        V::String(s) => dq_js(s),
        V::Array(a) if a.is_empty() => "[]".into(),
        V::Array(a) => {
            let items: Vec<String> = a.iter().map(|x| format!("{pad}{},", py_value(x, depth + 1))).collect();
            format!("[\n{}\n{end}]", items.join("\n"))
        }
        V::Object(o) if o.is_empty() => "{}".into(),
        V::Object(o) => {
            let items: Vec<String> =
                o.iter().map(|(k, x)| format!("{pad}{}: {},", dq_js(k), py_value(x, depth + 1))).collect();
            format!("{{\n{}\n{end}}}", items.join("\n"))
        }
    }
}

fn python(f: &Flat) -> String {
    let mut o = String::from("import requests\n\n");
    o.push_str(&format!("url = {}\n", dq_js(&f.url)));
    let headers: Vec<(String, String)> = f
        .headers
        .iter()
        .filter(|(k, _)| !(matches!(f.body, Payload::Multipart(_)) && k.eq_ignore_ascii_case("content-type")))
        .cloned()
        .collect();
    let mut args = vec![dq_js(&f.method), "url".to_string()];
    if !headers.is_empty() {
        o.push_str(&format!("headers = {}\n", py_dict(&headers, "")));
        args.push("headers=headers".into());
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            match is_json_ct(f).then(|| serde_json::from_str::<serde_json::Value>(t).ok()).flatten() {
                Some(v) => {
                    o.push_str(&format!("payload = {}\n", py_value(&v, 0)));
                    args.push("json=payload".into());
                }
                None => {
                    o.push_str(&format!("payload = {}\n", dq_js(t)));
                    args.push("data=payload.encode(\"utf-8\")".into());
                }
            }
        }
        Payload::Form(kv) => {
            o.push_str(&format!("payload = {}\n", py_dict(kv, "")));
            args.push("data=payload".into());
        }
        Payload::Multipart(parts) => {
            let texts: Vec<(String, String)> = parts
                .iter()
                .filter_map(|(k, p)| match p {
                    Part::Text(v) => Some((k.clone(), v.clone())),
                    _ => None,
                })
                .collect();
            let files: Vec<(&String, &String)> = parts
                .iter()
                .filter_map(|(k, p)| match p {
                    Part::File(v) => Some((k, v)),
                    _ => None,
                })
                .collect();
            if !texts.is_empty() {
                o.push_str(&format!("payload = {}\n", py_dict(&texts, "")));
                args.push("data=payload".into());
            }
            if !files.is_empty() {
                o.push_str("files = {\n");
                for (k, p) in files {
                    o.push_str(&format!("    {}: open({}, \"rb\"),\n", dq_js(k), dq_js(p)));
                }
                o.push_str("}\n");
                args.push("files=files".into());
            }
        }
        Payload::File(path) => {
            o.push_str(&format!("payload = open({}, \"rb\")\n", dq_js(path)));
            args.push("data=payload".into());
        }
    }
    o.push_str(&format!("\nresponse = requests.request({})\n", args.join(", ")));
    o.push_str("print(response.status_code)\nprint(response.text)\n");
    o
}

fn go(f: &Flat) -> String {
    let mut imports = vec!["\"fmt\"", "\"io\"", "\"net/http\""];
    let mut pre = String::new();
    let body_expr;
    let mut extra_ct: Option<String> = None;
    match &f.body {
        Payload::None => body_expr = "nil".to_string(),
        Payload::Text(t) => {
            imports.push("\"strings\"");
            body_expr = format!("strings.NewReader({})", go_str(t));
        }
        Payload::Form(kv) => {
            imports.push("\"net/url\"");
            imports.push("\"strings\"");
            pre.push_str("\tform := url.Values{}\n");
            for (k, v) in kv {
                pre.push_str(&format!("\tform.Add({}, {})\n", go_str(k), go_str(v)));
            }
            body_expr = "strings.NewReader(form.Encode())".into();
            if !f.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                extra_ct = Some("\"application/x-www-form-urlencoded\"".into());
            }
        }
        Payload::Multipart(parts) => {
            imports.push("\"bytes\"");
            imports.push("\"mime/multipart\"");
            imports.push("\"os\"");
            imports.push("\"path/filepath\"");
            pre.push_str("\tbody := &bytes.Buffer{}\n\tw := multipart.NewWriter(body)\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => pre.push_str(&format!("\tw.WriteField({}, {})\n", go_str(k), go_str(v))),
                    Part::File(path) => pre.push_str(&format!(
                        "\tif f, err := os.Open({p}); err == nil {{\n\t\tpart, _ := w.CreateFormFile({k}, filepath.Base({p}))\n\t\tio.Copy(part, f)\n\t\tf.Close()\n\t}}\n",
                        p = go_str(path),
                        k = go_str(k)
                    )),
                }
            }
            pre.push_str("\tw.Close()\n");
            body_expr = "body".into();
            extra_ct = Some("w.FormDataContentType()".into());
        }
        Payload::File(path) => {
            imports.push("\"os\"");
            pre.push_str(&format!("\tbody, err := os.Open({})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n\tdefer body.Close()\n", go_str(path)));
            body_expr = "body".into();
        }
    }
    imports.sort();
    imports.dedup();
    let mut o = String::from("package main\n\nimport (\n");
    for i in &imports {
        o.push_str(&format!("\t{i}\n"));
    }
    o.push_str(")\n\nfunc main() {\n");
    o.push_str(&pre);
    o.push_str(&format!(
        "\treq, err := http.NewRequest({}, {}, {body_expr})\n\tif err != nil {{\n\t\tpanic(err)\n\t}}\n",
        go_str(&f.method),
        go_str(&f.url)
    ));
    for (k, v) in &f.headers {
        if matches!(f.body, Payload::Multipart(_)) && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        o.push_str(&format!("\treq.Header.Set({}, {})\n", go_str(k), go_str(v)));
    }
    if let Some(ct) = extra_ct {
        o.push_str(&format!("\treq.Header.Set(\"Content-Type\", {ct})\n"));
    }
    o.push_str(
        "\n\tres, err := http.DefaultClient.Do(req)\n\tif err != nil {\n\t\tpanic(err)\n\t}\n\tdefer res.Body.Close()\n\tdata, _ := io.ReadAll(res.Body)\n\tfmt.Println(res.Status)\n\tfmt.Println(string(data))\n}\n",
    );
    o
}

fn rust(f: &Flat) -> String {
    let multipart = matches!(f.body, Payload::Multipart(_));
    let mut o = String::from("// Cargo.toml: reqwest = { version = \"0.12\", features = [\"blocking\"");
    if multipart {
        o.push_str(", \"multipart\"");
    }
    o.push_str("] }\n\nfn main() -> Result<(), Box<dyn std::error::Error>> {\n");
    o.push_str("    let client = reqwest::blocking::Client::new();\n");
    let mut pre = String::new();
    let start = match f.method.as_str() {
        "GET" => format!("client.get({})", rust_str(&f.url)),
        "POST" => format!("client.post({})", rust_str(&f.url)),
        "PUT" => format!("client.put({})", rust_str(&f.url)),
        "PATCH" => format!("client.patch({})", rust_str(&f.url)),
        "DELETE" => format!("client.delete({})", rust_str(&f.url)),
        "HEAD" => format!("client.head({})", rust_str(&f.url)),
        m => format!("client.request(reqwest::Method::from_bytes(b{})?, {})", dq(m), rust_str(&f.url)),
    };
    let mut chain = vec![start];
    for (k, v) in &f.headers {
        if multipart && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        chain.push(format!(".header({}, {})", rust_str(k), rust_str(v)));
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => chain.push(format!(".body({})", rust_str(t))),
        Payload::Form(kv) => {
            let items: Vec<String> = kv.iter().map(|(k, v)| format!("({}, {})", rust_str(k), rust_str(v))).collect();
            chain.push(format!(".form(&[{}])", items.join(", ")));
        }
        Payload::Multipart(parts) => {
            pre.push_str("    let form = reqwest::blocking::multipart::Form::new()");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => pre.push_str(&format!("\n        .text({}, {})", rust_str(k), rust_str(v))),
                    Part::File(path) => pre.push_str(&format!("\n        .file({}, {})?", rust_str(k), rust_str(path))),
                }
            }
            pre.push_str(";\n");
            chain.push(".multipart(form)".into());
        }
        Payload::File(path) => chain.push(format!(".body(std::fs::read({})?)", rust_str(path))),
    }
    o.push_str(&pre);
    o.push_str(&format!("    let res = {}\n        .send()?;\n", chain.join("\n        ")));
    o.push_str("    println!(\"{}\", res.status());\n    println!(\"{}\", res.text()?);\n    Ok(())\n}\n");
    o
}

fn httpie(f: &Flat) -> String {
    let mut parts = vec!["http".to_string()];
    match &f.body {
        Payload::Form(_) => parts.push("--form".into()),
        Payload::Multipart(_) => parts.push("--multipart".into()),
        _ => {}
    }
    parts.push(f.method.clone());
    parts.push(sh(&f.url));
    for (k, v) in &f.headers {
        if matches!(f.body, Payload::Multipart(_)) && k.eq_ignore_ascii_case("content-type") {
            continue;
        }
        parts.push(sh(&format!("{k}:{v}")));
    }
    let mut prefix = String::new();
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => parts.push(format!("--raw {}", sh(t))),
        Payload::Form(kv) => {
            for (k, v) in kv {
                parts.push(sh(&format!("{k}={v}")));
            }
        }
        Payload::Multipart(ps) => {
            for (k, p) in ps {
                match p {
                    Part::Text(v) => parts.push(sh(&format!("{k}={v}"))),
                    Part::File(path) => parts.push(sh(&format!("{k}@{path}"))),
                }
            }
        }
        Payload::File(path) => prefix = format!("{} | ", ["cat", &sh(path)].join(" ")),
    }
    format!("{prefix}{}\n", parts.join(" \\\n  "))
}

fn powershell(f: &Flat) -> String {
    let mut o = String::new();
    let headers: Vec<&(String, String)> = f
        .headers
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
        .collect();
    let ct = f
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone());
    let mut args = vec![format!("-Uri {}", ps(&f.url)), format!("-Method {}", f.method)];
    if !headers.is_empty() {
        o.push_str("$headers = @{\n");
        for (k, v) in &headers {
            o.push_str(&format!("    {} = {}\n", ps(k), ps(v)));
        }
        o.push_str("}\n");
        args.push("-Headers $headers".into());
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            o.push_str(&format!("$body = @'\n{t}\n'@\n"));
            args.push("-Body $body".into());
            if let Some(ct) = &ct {
                args.push(format!("-ContentType {}", ps(ct)));
            }
        }
        Payload::Form(kv) => {
            o.push_str("$body = @{\n");
            for (k, v) in kv {
                o.push_str(&format!("    {} = {}\n", ps(k), ps(v)));
            }
            o.push_str("}\n");
            args.push("-Body $body".into());
            args.push("-ContentType 'application/x-www-form-urlencoded'".into());
        }
        Payload::Multipart(parts) => {
            o.push_str("$form = @{\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => o.push_str(&format!("    {} = {}\n", ps(k), ps(v))),
                    Part::File(path) => o.push_str(&format!("    {} = Get-Item -Path {}\n", ps(k), ps(path))),
                }
            }
            o.push_str("}\n");
            args.push("-Form $form".into());
        }
        Payload::File(path) => {
            args.push(format!("-InFile {}", ps(path)));
            if let Some(ct) = &ct {
                args.push(format!("-ContentType {}", ps(ct)));
            }
        }
    }
    o.push_str(&format!("$response = Invoke-WebRequest {}\n", args.join(" `\n    ")));
    o.push_str("$response.StatusCode\n$response.Content\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, KeyValue, Method, RawLang};

    fn sample() -> (Request, Auth, VarScope) {
        let mut req = Request::new(Method::Post, "{{base}}/users?x=1");
        req.headers.push(KeyValue::new("X-Trace", "a\"b"));
        req.body = Body {
            mode: BodyMode::Raw,
            raw: r#"{"name":"Ana","ok":true,"n":null}"#.into(),
            raw_lang: RawLang::Json,
            ..Default::default()
        };
        let mut scope = VarScope::new();
        scope.set("base", "https://api.test");
        (req, Auth::Bearer { token: "tk".into() }, scope)
    }

    #[test]
    fn all_languages_resolve_vars_and_auth() {
        let (req, auth, scope) = sample();
        for lang in Lang::ALL {
            let code = generate(lang, &req, &auth, &scope);
            assert!(code.contains("https://api.test/users?x=1"), "{lang:?}: {code}");
            assert!(code.contains("Bearer tk"), "{lang:?}: {code}");
            assert!(!code.contains("{{base}}"), "{lang:?}");
        }
    }

    #[test]
    fn python_uses_json_with_python_literals() {
        let (req, auth, scope) = sample();
        let code = generate(Lang::PythonRequests, &req, &auth, &scope);
        assert!(code.contains("json=payload"));
        assert!(code.contains("\"ok\": True"));
        assert!(code.contains("\"n\": None"));
        assert!(code.contains(r#""X-Trace": "a\"b""#));
    }

    #[test]
    fn fetch_and_go_and_rust_shapes() {
        let (req, auth, scope) = sample();
        let js = generate(Lang::JsFetch, &req, &auth, &scope);
        assert!(js.contains("method: \"POST\""));
        assert!(js.contains("JSON.stringify({"));
        let go = generate(Lang::GoNetHttp, &req, &auth, &scope);
        assert!(go.contains("http.NewRequest(\"POST\""));
        assert!(go.contains("\"strings\""));
        let rs = generate(Lang::RustReqwest, &req, &auth, &scope);
        assert!(rs.contains(".body(r#\""));
    }

    #[test]
    fn every_language_has_unique_id_and_extension() {
        let mut ids: Vec<&str> = Lang::ALL.iter().map(|l| l.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Lang::ALL.len());
        for l in Lang::ALL {
            assert_eq!(Lang::parse(l.id()), Some(l));
            assert!(!l.extension().is_empty());
        }
    }

    #[test]
    fn more_languages_shapes() {
        let (req, auth, scope) = sample();
        let g = |l| generate(l, &req, &auth, &scope);
        assert!(g(Lang::Wget).contains("--method POST"));
        assert!(g(Lang::NodeAxios).contains("method: \"post\""));
        let hc = g(Lang::PythonHttpClient);
        assert!(hc.contains("http.client.HTTPSConnection(\"api.test\")"));
        assert!(hc.contains("\"/users?x=1\""));
        assert!(g(Lang::PhpCurl).contains("CURLOPT_CUSTOMREQUEST => 'POST'"));
        assert!(g(Lang::JavaHttpClient).contains(".method(\"POST\", HttpRequest.BodyPublishers.ofString("));
        assert!(g(Lang::CSharpHttpClient).contains("MediaTypeHeaderValue.Parse(\"application/json\")"));
        assert!(g(Lang::KotlinOkHttp).contains("toRequestBody(\"application/json\".toMediaType())"));
        assert!(g(Lang::SwiftUrlSession).contains("request.httpMethod = \"POST\""));
        assert!(g(Lang::RubyNetHttp).contains("Net::HTTP::Post.new(url)"));
    }

    #[test]
    fn multipart_in_new_languages() {
        let mut req = Request::new(Method::Post, "http://h/up");
        req.body.mode = BodyMode::FormData;
        req.body.form_data = vec![
            crate::model::FormField { key: "note".into(), value: "hello $x #{y}".into(), kind: FormFieldKind::Text, enabled: true },
            crate::model::FormField { key: "doc".into(), value: "/tmp/a.pdf".into(), kind: FormFieldKind::File, enabled: true },
        ];
        let s = VarScope::new();
        let a = Auth::None;
        let kt = generate(Lang::KotlinOkHttp, &req, &a, &s);
        assert!(kt.contains("hello \\$x"));
        assert!(kt.contains(".addFormDataPart(\"doc\", \"a.pdf\", File(\"/tmp/a.pdf\")"));
        let rb = generate(Lang::RubyNetHttp, &req, &a, &s);
        assert!(rb.contains("\\#{y}"));
        assert!(rb.contains("File.open(\"/tmp/a.pdf\")"));
        let java = generate(Lang::JavaHttpClient, &req, &a, &s);
        assert!(java.contains("Files.readAllBytes(Path.of(\"/tmp/a.pdf\"))"));
        assert!(java.contains("filename=\\\"a.pdf\\\""));
        assert!(generate(Lang::PhpCurl, &req, &a, &s).contains("new CURLFile('/tmp/a.pdf', 'application/octet-stream', 'a.pdf')"));
        assert!(generate(Lang::Wget, &req, &a, &s).starts_with("# wget does not build"));
    }

    #[test]
    fn multiline_bodies_stay_readable() {
        let (req, auth, scope) = sample();
        let mut req = req;
        req.body.raw = "{\n  \"a\": \"$x\"\n}".into();
        let g = |l| generate(l, &req, &auth, &scope);
        assert!(g(Lang::JavaHttpClient).contains("ofString(\"\"\"\n{\n  \"a\""));
        assert!(g(Lang::KotlinOkHttp).contains("\"\"\"{\n  \"a\": \"${'$'}x\"\n}\"\"\""));
        assert!(g(Lang::SwiftUrlSession).contains("\"\"\"\n{\n"));
        assert!(g(Lang::CSharpHttpClient).contains("@\"{\n  \"\"a\"\""));
        assert!(g(Lang::RubyNetHttp).contains("<<'BODY'.chomp\n{\n"));
    }

    #[test]
    fn basic_auth_and_form() {
        let mut req = Request::new(Method::Post, "http://h/f");
        req.body.mode = BodyMode::UrlEncoded;
        req.body.urlencoded = vec![KeyValue::new("a", "1 2")];
        let auth = Auth::Basic { username: "u".into(), password: "p".into() };
        let code = generate(Lang::Httpie, &req, &auth, &VarScope::new());
        assert!(code.contains("--form"));
        assert!(code.contains("'Authorization:Basic dTpw'"));
        assert!(code.contains("'a=1 2'"));
        assert_eq!(Lang::parse("python"), Some(Lang::PythonRequests));
    }
}
