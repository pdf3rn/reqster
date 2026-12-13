//! Generators for wget, axios, http.client, PHP, Java, C#, Kotlin, Swift
//! and Ruby. They use the already resolved request from [`super::Flat`].

use super::{dq, dq_js, is_json_ct, sh, urlencode, Flat, Part, Payload};

/// Fixed boundary for building multipart bodies by hand.
const BOUNDARY: &str = "ReqsterFormBoundary7MA4YWxk";

/// Piece of a hand-built multipart body: text or the contents of a file.
enum Seg {
    Text(String),
    File(String),
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn multipart_segments(parts: &[(String, Part)]) -> Vec<Seg> {
    let mut out = Vec::new();
    for (k, p) in parts {
        match p {
            Part::Text(v) => out.push(Seg::Text(format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
            ))),
            Part::File(path) => {
                out.push(Seg::Text(format!(
                    "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
                    basename(path)
                )));
                out.push(Seg::File(path.clone()));
                out.push(Seg::Text("\r\n".into()));
            }
        }
    }
    out.push(Seg::Text(format!("--{BOUNDARY}--\r\n")));
    out
}

fn form_string(kv: &[(String, String)]) -> String {
    kv.iter().map(|(k, v)| format!("{}={}", urlencode(k), urlencode(v))).collect::<Vec<_>>().join("&")
}

fn content_type(f: &Flat) -> Option<String> {
    f.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone())
}

/// Headers without Content-Type (for languages that set it on the body).
fn headers_no_ct(f: &Flat) -> Vec<&(String, String)> {
    f.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("content-type")).collect()
}

/// Headers, without Content-Type when the body is multipart.
fn headers_for(f: &Flat) -> Vec<&(String, String)> {
    let multipart = matches!(f.body, Payload::Multipart(_));
    f.headers.iter().filter(|(k, _)| !(multipart && k.eq_ignore_ascii_case("content-type"))).collect()
}

fn json_value(f: &Flat, t: &str) -> Option<serde_json::Value> {
    if is_json_ct(f) {
        serde_json::from_str(t).ok()
    } else {
        None
    }
}

// Multi-line bodies: each language has its own way of writing them
// without filling them with \n, so the JSON reads the same as in the editor.

fn java_body(t: &str) -> String {
    if !t.contains('\n') {
        return java_str(t);
    }
    let esc = t.replace('\\', "\\\\").replace("\"\"\"", "\\\"\"\"");
    format!("\"\"\"\n{esc}\"\"\"")
}

fn kt_body(t: &str) -> String {
    if !t.contains('\n') || t.contains("\"\"\"") {
        return kt_str(t);
    }
    format!("\"\"\"{}\"\"\"", t.replace('$', "${'$'}"))
}

fn swift_body(t: &str) -> String {
    if !t.contains('\n') {
        return dq(t);
    }
    let esc = t.replace('\\', "\\\\").replace("\"\"\"", "\\\"\"\"");
    format!("\"\"\"\n{esc}\n\"\"\"")
}

fn cs_body(t: &str) -> String {
    if !t.contains('\n') {
        return dq_js(t);
    }
    format!("@\"{}\"", t.replace('"', "\"\""))
}

fn rb_body(t: &str) -> String {
    if !t.contains('\n') || t.lines().any(|l| l == "BODY") {
        return rb_str(t);
    }
    let chomp = if t.ends_with('\n') { "" } else { ".chomp" };
    format!("<<'BODY'{chomp}\n{t}{}BODY", if t.ends_with('\n') { "" } else { "\n" })
}

// ---------------------------------------------------------------- wget

pub(super) fn wget(f: &Flat) -> String {
    let mut pre = String::new();
    let mut parts = vec!["wget --quiet".to_string(), format!("--method {}", f.method)];
    for (k, v) in &f.headers {
        parts.push(format!("--header {}", sh(&format!("{k}: {v}"))));
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => parts.push(format!("--body-data {}", sh(t))),
        Payload::Form(kv) => {
            if !f.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                parts.push(format!("--header {}", sh("Content-Type: application/x-www-form-urlencoded")));
            }
            parts.push(format!("--body-data {}", sh(&form_string(kv))));
        }
        Payload::Multipart(_) => {
            pre.push_str("# wget does not build multipart/form-data bodies: use the cURL version.\n");
        }
        Payload::File(path) => parts.push(format!("--body-file {}", sh(path))),
    }
    parts.push("--output-document -".into());
    parts.push(sh(&f.url));
    format!("{pre}{}\n", parts.join(" \\\n  "))
}

// --------------------------------------------------------------- axios

fn js_pretty(v: &serde_json::Value, indent: &str) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default().replace('\n', &format!("\n{indent}"))
}

pub(super) fn axios(f: &Flat) -> String {
    let mut o = String::from("const axios = require(\"axios\");\n");
    let mut data: Option<String> = None;
    let mut extra_headers = false;
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            data = Some(match json_value(f, t) {
                Some(v) => js_pretty(&v, "  "),
                None => dq_js(t),
            })
        }
        Payload::Form(kv) => {
            o.push_str("\nconst data = new URLSearchParams();\n");
            for (k, v) in kv {
                o.push_str(&format!("data.append({}, {});\n", dq_js(k), dq_js(v)));
            }
            data = Some("data".into());
        }
        Payload::Multipart(parts) => {
            o = String::from("const axios = require(\"axios\");\nconst FormData = require(\"form-data\");\nconst fs = require(\"fs\");\n\nconst data = new FormData();\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => o.push_str(&format!("data.append({}, {});\n", dq_js(k), dq_js(v))),
                    Part::File(path) => {
                        o.push_str(&format!("data.append({}, fs.createReadStream({}));\n", dq_js(k), dq_js(path)))
                    }
                }
            }
            data = Some("data".into());
            extra_headers = true;
        }
        Payload::File(path) => {
            o = format!("const axios = require(\"axios\");\nconst fs = require(\"fs\");\n\nconst data = fs.createReadStream({});\n", dq_js(path));
            data = Some("data".into());
        }
    }
    o.push_str("\naxios({\n");
    o.push_str(&format!("  method: {},\n", dq_js(&f.method.to_ascii_lowercase())));
    o.push_str(&format!("  url: {},\n", dq_js(&f.url)));
    let headers = headers_for(f);
    if !headers.is_empty() || extra_headers {
        o.push_str("  headers: {\n");
        for (k, v) in headers {
            o.push_str(&format!("    {}: {},\n", dq_js(k), dq_js(v)));
        }
        if extra_headers {
            o.push_str("    ...data.getHeaders(),\n");
        }
        o.push_str("  },\n");
    }
    if let Some(d) = data {
        o.push_str(&format!("  data: {d},\n"));
    }
    o.push_str("})\n  .then((response) => {\n    console.log(response.status);\n    console.log(response.data);\n  })\n  .catch((error) => console.error(error));\n");
    o
}

// ---------------------------------------------------------- http.client

pub(super) fn python_http_client(f: &Flat) -> String {
    let parsed = url::Url::parse(&f.url).ok();
    let (https, host, path) = match &parsed {
        Some(u) => {
            let mut host = u.host_str().unwrap_or("").to_string();
            if let Some(p) = u.port() {
                host = format!("{host}:{p}");
            }
            let mut path = u.path().to_string();
            if let Some(q) = u.query() {
                path = format!("{path}?{q}");
            }
            (u.scheme() == "https", host, path)
        }
        None => (true, f.url.clone(), "/".into()),
    };
    let mut imports = vec!["http.client"];
    let mut o = String::new();
    o.push_str(&format!("# {} {}\n", f.method, f.url));
    let mut body = "None".to_string();
    let mut tail = String::new();
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            o.push_str(&format!("payload = {}\n", dq_js(t)));
            body = "payload.encode(\"utf-8\")".into();
        }
        Payload::Form(kv) => {
            imports.push("urllib.parse");
            o.push_str(&format!("payload = urllib.parse.urlencode({})\n", super::py_dict(kv, "")));
            body = "payload".into();
            if content_type(f).is_none() {
                tail.push_str("headers[\"Content-Type\"] = \"application/x-www-form-urlencoded\"\n");
            }
        }
        Payload::Multipart(parts) => {
            o.push_str(&format!("boundary = {}\npayload = bytearray()\n", dq_js(BOUNDARY)));
            for seg in multipart_segments(parts) {
                match seg {
                    Seg::Text(t) => o.push_str(&format!("payload += {}.encode(\"utf-8\")\n", dq_js(&t))),
                    Seg::File(p) => o.push_str(&format!("with open({}, \"rb\") as fh:\n    payload += fh.read()\n", dq_js(&p))),
                }
            }
            body = "bytes(payload)".into();
            tail.push_str("headers[\"Content-Type\"] = \"multipart/form-data; boundary=\" + boundary\n");
        }
        Payload::File(p) => {
            o.push_str(&format!("with open({}, \"rb\") as fh:\n    payload = fh.read()\n", dq_js(p)));
            body = "payload".into();
        }
    }
    let headers: Vec<(String, String)> = headers_for(f).into_iter().cloned().collect();
    o.push_str(&format!("headers = {}\n", super::py_dict(&headers, "")));
    o.push_str(&tail);
    let conn = if https { "HTTPSConnection" } else { "HTTPConnection" };
    let mut head = imports.iter().map(|i| format!("import {i}\n")).collect::<String>();
    head.push('\n');
    head.push_str(&format!("conn = http.client.{conn}({})\n", dq_js(&host)));
    format!(
        "{head}{o}\nconn.request({}, {}, {body}, headers)\nres = conn.getresponse()\nprint(res.status)\nprint(res.read().decode(\"utf-8\"))\n",
        dq_js(&f.method),
        dq_js(&path)
    )
}

// ----------------------------------------------------------------- PHP

fn php_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub(super) fn php(f: &Flat) -> String {
    let mut o = String::from("<?php\n\n$curl = curl_init();\n\ncurl_setopt_array($curl, [\n");
    o.push_str(&format!("    CURLOPT_URL => {},\n", php_str(&f.url)));
    o.push_str("    CURLOPT_RETURNTRANSFER => true,\n    CURLOPT_FOLLOWLOCATION => true,\n");
    o.push_str(&format!("    CURLOPT_CUSTOMREQUEST => {},\n", php_str(&f.method)));
    if f.method == "HEAD" {
        o.push_str("    CURLOPT_NOBODY => true,\n");
    }
    let headers = headers_for(f);
    if !headers.is_empty() {
        o.push_str("    CURLOPT_HTTPHEADER => [\n");
        for (k, v) in headers {
            o.push_str(&format!("        {},\n", php_str(&format!("{k}: {v}"))));
        }
        o.push_str("    ],\n");
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => o.push_str(&format!("    CURLOPT_POSTFIELDS => {},\n", php_str(t))),
        Payload::Form(kv) => {
            o.push_str("    CURLOPT_POSTFIELDS => http_build_query([\n");
            for (k, v) in kv {
                o.push_str(&format!("        {} => {},\n", php_str(k), php_str(v)));
            }
            o.push_str("    ]),\n");
        }
        Payload::Multipart(parts) => {
            o.push_str("    CURLOPT_POSTFIELDS => [\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => o.push_str(&format!("        {} => {},\n", php_str(k), php_str(v))),
                    Part::File(path) => o.push_str(&format!(
                        "        {} => new CURLFile({}, 'application/octet-stream', {}),\n",
                        php_str(k),
                        php_str(path),
                        php_str(basename(path))
                    )),
                }
            }
            o.push_str("    ],\n");
        }
        Payload::File(path) => o.push_str(&format!("    CURLOPT_POSTFIELDS => file_get_contents({}),\n", php_str(path))),
    }
    o.push_str("]);\n\n$response = curl_exec($curl);\n$status = curl_getinfo($curl, CURLINFO_RESPONSE_CODE);\n");
    o.push_str("if ($response === false) {\n    echo 'Error: ' . curl_error($curl) . PHP_EOL;\n}\ncurl_close($curl);\n\n");
    o.push_str("echo $status . PHP_EOL;\necho $response;\n");
    o
}

// ---------------------------------------------------------------- Java

fn java_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            // \uXXXX is processed before compiling: a \u000a would break the line.
            c if (c as u32) < 0x20 => o.push_str(&format!("\\{:03o}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Headers that Java's HttpClient does not allow setting.
fn java_restricted(k: &str) -> bool {
    ["host", "content-length", "connection", "expect", "upgrade"].contains(&k.to_ascii_lowercase().as_str())
}

pub(super) fn java(f: &Flat) -> String {
    let mut pre = String::new();
    let mut extra = String::new();
    let publisher = match &f.body {
        Payload::None => "HttpRequest.BodyPublishers.noBody()".to_string(),
        Payload::Text(t) => format!("HttpRequest.BodyPublishers.ofString({})", java_body(t)),
        Payload::Form(kv) => {
            if content_type(f).is_none() {
                extra.push_str("            .header(\"Content-Type\", \"application/x-www-form-urlencoded\")\n");
            }
            format!("HttpRequest.BodyPublishers.ofString({})", java_str(&form_string(kv)))
        }
        Payload::Multipart(parts) => {
            pre.push_str(&format!("        String boundary = {};\n", java_str(BOUNDARY)));
            pre.push_str("        ByteArrayOutputStream body = new ByteArrayOutputStream();\n");
            for seg in multipart_segments(parts) {
                match seg {
                    Seg::Text(t) => pre.push_str(&format!(
                        "        body.write({}.getBytes(StandardCharsets.UTF_8));\n",
                        java_str(&t)
                    )),
                    Seg::File(p) => pre.push_str(&format!("        body.write(Files.readAllBytes(Path.of({})));\n", java_str(&p))),
                }
            }
            pre.push('\n');
            extra.push_str("            .header(\"Content-Type\", \"multipart/form-data; boundary=\" + boundary)\n");
            "HttpRequest.BodyPublishers.ofByteArray(body.toByteArray())".into()
        }
        Payload::File(p) => format!("HttpRequest.BodyPublishers.ofFile(Path.of({}))", java_str(p)),
    };
    let mut imports = vec!["java.net.URI", "java.net.http.HttpClient", "java.net.http.HttpRequest", "java.net.http.HttpResponse"];
    match &f.body {
        Payload::Multipart(_) => imports.extend([
            "java.io.ByteArrayOutputStream",
            "java.nio.charset.StandardCharsets",
            "java.nio.file.Files",
            "java.nio.file.Path",
        ]),
        Payload::File(_) => imports.push("java.nio.file.Path"),
        _ => {}
    }
    imports.sort();
    let mut o = imports.iter().map(|i| format!("import {i};\n")).collect::<String>();
    o.push_str("\npublic class Main {\n    public static void main(String[] args) throws Exception {\n");
    o.push_str(&pre);
    o.push_str("        HttpClient client = HttpClient.newBuilder()\n            .followRedirects(HttpClient.Redirect.NORMAL)\n            .build();\n");
    o.push_str("        HttpRequest request = HttpRequest.newBuilder()\n");
    o.push_str(&format!("            .uri(URI.create({}))\n", java_str(&f.url)));
    for (k, v) in headers_for(f) {
        if java_restricted(k) {
            continue;
        }
        o.push_str(&format!("            .header({}, {})\n", java_str(k), java_str(v)));
    }
    o.push_str(&extra);
    o.push_str(&format!("            .method({}, {})\n            .build();\n\n", java_str(&f.method), publisher));
    o.push_str("        HttpResponse<String> response = client.send(request, HttpResponse.BodyHandlers.ofString());\n");
    o.push_str("        System.out.println(response.statusCode());\n        System.out.println(response.body());\n    }\n}\n");
    o
}

// ------------------------------------------------------------------ C#

pub(super) fn csharp(f: &Flat) -> String {
    let mut o = String::from("using System.Net.Http.Headers;\n\nvar client = new HttpClient();\n");
    o.push_str(&format!(
        "var request = new HttpRequestMessage(new HttpMethod({}), {});\n",
        dq_js(&f.method),
        dq_js(&f.url)
    ));
    for (k, v) in headers_no_ct(f) {
        o.push_str(&format!("request.Headers.TryAddWithoutValidation({}, {});\n", dq_js(k), dq_js(v)));
    }
    let ct = content_type(f);
    let set_ct = |o: &mut String| {
        if let Some(ct) = &ct {
            o.push_str(&format!("request.Content.Headers.ContentType = MediaTypeHeaderValue.Parse({});\n", dq_js(ct)));
        }
    };
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => {
            o.push_str(&format!("request.Content = new StringContent({});\n", cs_body(t)));
            set_ct(&mut o);
        }
        Payload::Form(kv) => {
            o.push_str("request.Content = new FormUrlEncodedContent(new[]\n{\n");
            for (k, v) in kv {
                o.push_str(&format!("    new KeyValuePair<string, string>({}, {}),\n", dq_js(k), dq_js(v)));
            }
            o.push_str("});\n");
        }
        Payload::Multipart(parts) => {
            o.push_str("var form = new MultipartFormDataContent();\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => o.push_str(&format!("form.Add(new StringContent({}), {});\n", dq_js(v), dq_js(k))),
                    Part::File(path) => o.push_str(&format!(
                        "form.Add(new StreamContent(File.OpenRead({})), {}, {});\n",
                        dq_js(path),
                        dq_js(k),
                        dq_js(basename(path))
                    )),
                }
            }
            o.push_str("request.Content = form;\n");
        }
        Payload::File(path) => {
            o.push_str(&format!("request.Content = new StreamContent(File.OpenRead({}));\n", dq_js(path)));
            set_ct(&mut o);
        }
    }
    o.push_str("\nvar response = await client.SendAsync(request);\nConsole.WriteLine((int)response.StatusCode);\nConsole.WriteLine(await response.Content.ReadAsStringAsync());\n");
    o
}

// -------------------------------------------------------------- Kotlin

fn kt_str(s: &str) -> String {
    dq_js(s).replace('$', "\\$")
}

pub(super) fn kotlin(f: &Flat) -> String {
    let mut imports = vec!["okhttp3.OkHttpClient", "okhttp3.Request"];
    let mut pre = String::new();
    let ct = content_type(f);
    let media = |ct: &Option<String>| match ct {
        Some(c) => format!("{}.toMediaType()", kt_str(c)),
        None => "null".into(),
    };
    let body = match &f.body {
        Payload::None => {
            if ["POST", "PUT", "PATCH", "PROPPATCH", "REPORT"].contains(&f.method.as_str()) {
                imports.push("okhttp3.RequestBody.Companion.toRequestBody");
                "\"\".toRequestBody(null)".to_string()
            } else {
                "null".to_string()
            }
        }
        Payload::Text(t) => {
            imports.push("okhttp3.RequestBody.Companion.toRequestBody");
            if ct.is_some() {
                imports.push("okhttp3.MediaType.Companion.toMediaType");
            }
            pre.push_str(&format!("    val body = {}.toRequestBody({})\n", kt_body(t), media(&ct)));
            "body".into()
        }
        Payload::Form(kv) => {
            imports.push("okhttp3.FormBody");
            pre.push_str("    val body = FormBody.Builder()\n");
            for (k, v) in kv {
                pre.push_str(&format!("        .add({}, {})\n", kt_str(k), kt_str(v)));
            }
            pre.push_str("        .build()\n");
            "body".into()
        }
        Payload::Multipart(parts) => {
            imports.push("okhttp3.MultipartBody");
            pre.push_str("    val body = MultipartBody.Builder()\n        .setType(MultipartBody.FORM)\n");
            for (k, p) in parts {
                match p {
                    Part::Text(v) => pre.push_str(&format!("        .addFormDataPart({}, {})\n", kt_str(k), kt_str(v))),
                    Part::File(path) => {
                        imports.extend([
                            "java.io.File",
                            "okhttp3.MediaType.Companion.toMediaType",
                            "okhttp3.RequestBody.Companion.asRequestBody",
                        ]);
                        pre.push_str(&format!(
                            "        .addFormDataPart({}, {}, File({}).asRequestBody(\"application/octet-stream\".toMediaType()))\n",
                            kt_str(k),
                            kt_str(basename(path)),
                            kt_str(path)
                        ));
                    }
                }
            }
            pre.push_str("        .build()\n");
            "body".into()
        }
        Payload::File(path) => {
            imports.extend(["java.io.File", "okhttp3.RequestBody.Companion.asRequestBody"]);
            if ct.is_some() {
                imports.push("okhttp3.MediaType.Companion.toMediaType");
            }
            pre.push_str(&format!("    val body = File({}).asRequestBody({})\n", kt_str(path), media(&ct)));
            "body".into()
        }
    };
    imports.sort();
    imports.dedup();
    let mut o = imports.iter().map(|i| format!("import {i}\n")).collect::<String>();
    o.push_str("\nfun main() {\n    val client = OkHttpClient()\n");
    o.push_str(&pre);
    o.push_str("    val request = Request.Builder()\n");
    o.push_str(&format!("        .url({})\n", kt_str(&f.url)));
    o.push_str(&format!("        .method({}, {body})\n", kt_str(&f.method)));
    for (k, v) in headers_no_ct(f) {
        o.push_str(&format!("        .addHeader({}, {})\n", kt_str(k), kt_str(v)));
    }
    o.push_str("        .build()\n\n    client.newCall(request).execute().use { response ->\n        println(response.code)\n        println(response.body?.string())\n    }\n}\n");
    o
}

// --------------------------------------------------------------- Swift

pub(super) fn swift(f: &Flat) -> String {
    let mut o = String::from("import Foundation\n#if canImport(FoundationNetworking)\nimport FoundationNetworking\n#endif\n\n");
    o.push_str(&format!("var request = URLRequest(url: URL(string: {})!)\n", dq(&f.url)));
    o.push_str(&format!("request.httpMethod = {}\n", dq(&f.method)));
    for (k, v) in headers_for(f) {
        o.push_str(&format!("request.setValue({}, forHTTPHeaderField: {})\n", dq(v), dq(k)));
    }
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => o.push_str(&format!("request.httpBody = {}.data(using: .utf8)\n", swift_body(t))),
        Payload::Form(kv) => {
            if content_type(f).is_none() {
                o.push_str("request.setValue(\"application/x-www-form-urlencoded\", forHTTPHeaderField: \"Content-Type\")\n");
            }
            o.push_str(&format!("request.httpBody = {}.data(using: .utf8)\n", dq(&form_string(kv))));
        }
        Payload::Multipart(parts) => {
            o.push_str(&format!("\nlet boundary = {}\nvar body = Data()\n", dq(BOUNDARY)));
            for seg in multipart_segments(parts) {
                match seg {
                    Seg::Text(t) => o.push_str(&format!("body.append({}.data(using: .utf8)!)\n", dq(&t))),
                    Seg::File(p) => o.push_str(&format!("body.append(try! Data(contentsOf: URL(fileURLWithPath: {})))\n", dq(&p))),
                }
            }
            o.push_str("request.setValue(\"multipart/form-data; boundary=\\(boundary)\", forHTTPHeaderField: \"Content-Type\")\nrequest.httpBody = body\n");
        }
        Payload::File(p) => o.push_str(&format!("request.httpBody = try! Data(contentsOf: URL(fileURLWithPath: {}))\n", dq(p))),
    }
    o.push_str(
        "\nlet semaphore = DispatchSemaphore(value: 0)\nURLSession.shared.dataTask(with: request) { data, response, error in\n    if let error = error {\n        print(error)\n    } else {\n        if let http = response as? HTTPURLResponse { print(http.statusCode) }\n        if let data = data { print(String(decoding: data, as: UTF8.self)) }\n    }\n    semaphore.signal()\n}.resume()\nsemaphore.wait()\n",
    );
    o
}

// ---------------------------------------------------------------- Ruby

fn rb_str(s: &str) -> String {
    dq_js(s).replace('#', "\\#")
}

pub(super) fn ruby(f: &Flat) -> String {
    let mut o = String::from("require \"uri\"\nrequire \"net/http\"\n\n");
    o.push_str(&format!("url = URI({})\n", rb_str(&f.url)));
    o.push_str("http = Net::HTTP.new(url.host, url.port)\nhttp.use_ssl = url.scheme == \"https\"\n\n");
    let class = match f.method.as_str() {
        "GET" => Some("Get"),
        "POST" => Some("Post"),
        "PUT" => Some("Put"),
        "PATCH" => Some("Patch"),
        "DELETE" => Some("Delete"),
        "HEAD" => Some("Head"),
        "OPTIONS" => Some("Options"),
        _ => None,
    };
    match class {
        Some(c) => o.push_str(&format!("request = Net::HTTP::{c}.new(url)\n")),
        None => o.push_str(&format!(
            "request = Net::HTTPGenericRequest.new({}, true, true, url.request_uri)\n",
            rb_str(&f.method)
        )),
    }
    for (k, v) in headers_for(f) {
        o.push_str(&format!("request[{}] = {}\n", rb_str(k), rb_str(v)));
    }
    let hash = |kv: &[(String, String)]| {
        kv.iter().map(|(k, v)| format!("{} => {}", rb_str(k), rb_str(v))).collect::<Vec<_>>().join(", ")
    };
    match &f.body {
        Payload::None => {}
        Payload::Text(t) => o.push_str(&format!("request.body = {}\n", rb_body(t))),
        Payload::Form(kv) => o.push_str(&format!("request.set_form_data({{{}}})\n", hash(kv))),
        Payload::Multipart(parts) => {
            let items: Vec<String> = parts
                .iter()
                .map(|(k, p)| match p {
                    Part::Text(v) => format!("  [{}, {}]", rb_str(k), rb_str(v)),
                    Part::File(path) => format!("  [{}, File.open({})]", rb_str(k), rb_str(path)),
                })
                .collect();
            o.push_str(&format!("request.set_form([\n{}\n], \"multipart/form-data\")\n", items.join(",\n")));
        }
        Payload::File(p) => o.push_str(&format!("request.body = File.binread({})\n", rb_str(p))),
    }
    o.push_str("\nresponse = http.request(request)\nputs response.code\nputs response.read_body\n");
    o
}
