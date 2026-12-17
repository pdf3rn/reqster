//! Imports and exports collections and environments in the collection JSON format (v2.0 and v2.1).

use serde_json::{json, Map, Value};

use crate::model::*;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0}")]
    Parse(String),
    #[error("{}", crate::t!("This does not look like a collection, an environment or an OpenAPI spec"))]
    Unknown,
}

/// What was found in an imported file.
#[derive(Debug)]
pub enum Imported {
    Collection(Collection),
    Environment(Environment),
}

/// Detects whether the text is a collection, an environment or an
/// OpenAPI/Swagger spec (JSON or YAML) and converts it.
pub fn import(text: &str) -> Result<Imported, ImportError> {
    let v: Value = crate::openapi::parse_text(text).map_err(ImportError::Parse)?;
    if crate::openapi::is_openapi(&v) {
        return Ok(Imported::Collection(crate::openapi::collection_from_openapi(&v)));
    }
    if v.get("info").is_some() && v.get("item").is_some() {
        return Ok(Imported::Collection(collection_from_value(&v)));
    }
    if v.get("values").map(|x| x.is_array()).unwrap_or(false) {
        return Ok(Imported::Environment(environment_from_value(&v)));
    }
    Err(ImportError::Unknown)
}

fn s(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn description(v: Option<&Value>) -> String {
    match v {
        Some(Value::Object(o)) => s(o.get("content")),
        other => s(other),
    }
}

fn kv_list(v: Option<&Value>) -> Vec<KeyValue> {
    v.and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .map(|e| KeyValue {
                    enabled: !e.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false)
                        && e.get("enabled").and_then(|d| d.as_bool()).unwrap_or(true),
                    key: s(e.get("key")),
                    value: s(e.get("value")),
                    description: description(e.get("description")),
                    secret: e.get("type").and_then(|t| t.as_str()) == Some("secret"),
                    sealed: String::new(),
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn environment_from_value(v: &Value) -> Environment {
    Environment {
        id: uuid::Uuid::new_v4(),
        name: s(v.get("name")),
        variables: kv_list(v.get("values")),
        collections: Vec::new(),
        color: None,
    }
}

/// Reads the `event` scripts (prerequest and test). `exec` can come as
/// text or as a list of lines.
fn scripts(v: Option<&Value>) -> Scripts {
    let mut out = Scripts::default();
    for ev in v.and_then(|x| x.as_array()).into_iter().flatten() {
        if ev.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false) {
            continue;
        }
        let exec = ev.get("script").and_then(|s| s.get("exec"));
        let code = match exec {
            Some(Value::Array(lines)) => lines.iter().map(|l| s(Some(l))).collect::<Vec<_>>().join("\n"),
            other => s(other),
        };
        let code = crate::model::legacy_api(&code);
        match s(ev.get("listen")).as_str() {
            "prerequest" => out.pre_request = code,
            "test" => out.tests = code,
            _ => {}
        }
    }
    out
}

fn events_json(sc: &Scripts) -> Option<Value> {
    let mut evs = Vec::new();
    for (listen, code) in [("prerequest", &sc.pre_request), ("test", &sc.tests)] {
        if !code.trim().is_empty() {
            evs.push(json!({
                "listen": listen,
                "script": {"type": "text/javascript", "exec": code.lines().collect::<Vec<_>>()},
            }));
        }
    }
    (!evs.is_empty()).then(|| Value::Array(evs))
}

pub fn collection_from_value(v: &Value) -> Collection {
    let info = v.get("info");
    Collection {
        id: uuid::Uuid::new_v4(),
        name: s(info.and_then(|i| i.get("name"))),
        description: description(info.and_then(|i| i.get("description"))),
        items: items(v.get("item")),
        variables: kv_list(v.get("variable")),
        auth: auth(v.get("auth")).unwrap_or(Auth::None),
        scripts: scripts(v.get("event")),
        keep_cookies: true,
    }
}

fn items(v: Option<&Value>) -> Vec<Item> {
    v.and_then(|x| x.as_array())
        .map(|arr| arr.iter().filter_map(item).collect())
        .unwrap_or_default()
}

fn item(v: &Value) -> Option<Item> {
    let name = s(v.get("name"));
    if v.get("item").is_some() {
        return Some(Item::Folder(Folder {
            id: uuid::Uuid::new_v4(),
            name,
            description: description(v.get("description")),
            items: items(v.get("item")),
            auth: auth(v.get("auth")).unwrap_or(Auth::Inherit),
            scripts: scripts(v.get("event")),
            variables: kv_list(v.get("variable")),
        }));
    }
    let r = v.get("request")?;
    let mut req = Request {
        name,
        auth: Auth::Inherit,
        scripts: scripts(v.get("event")),
        ..Default::default()
    };
    match r {
        Value::String(url) => {
            req.url = url.clone();
        }
        Value::Object(o) => {
            req.method = Method::parse(&s(o.get("method"))).unwrap_or(Method::Get);
            req.url = url(o.get("url"));
            req.headers = kv_list(o.get("header"));
            req.description = description(o.get("description").or(v.get("description")));
            if let Some(a) = auth(o.get("auth")) {
                req.auth = a;
            }
            req.body = body(o.get("body"));
        }
        _ => return None,
    }
    req.sync_params_from_url();
    req.sync_path_vars_from_url();
    if let Some(Value::Object(u)) = r.get("url") {
        for v in kv_list(u.get("variable")) {
            if let Some(p) = req.path_vars.iter_mut().find(|p| p.key == v.key) {
                p.value = v.value;
                p.description = v.description;
            }
        }
    }
    // disabled query params
    if let Some(Value::Object(u)) = r.get("url") {
        for q in kv_list(u.get("query")).into_iter().filter(|q| !q.enabled) {
            req.params.push(q);
        }
    }
    if let Some(Value::Array(list)) = v.get("response") {
        req.examples = list.iter().filter_map(example).collect();
    }
    Some(Item::Request(req))
}

/// Saved response (an item's `response`).
fn example(v: &Value) -> Option<Example> {
    let o = v.as_object()?;
    let status = o.get("code").and_then(|c| c.as_u64()).unwrap_or(0) as u16;
    let mut ex = Example::new(s(o.get("name")), status);
    let text = s(o.get("status"));
    if !text.is_empty() {
        ex.status_text = text;
    }
    if ex.name.trim().is_empty() {
        ex.name = format!("{} {}", ex.status, ex.status_text).trim().to_string();
    }
    ex.headers = kv_list(o.get("header"));
    ex.body = s(o.get("body"));
    Some(ex)
}

fn example_json(ex: &Example, original: &Value) -> Value {
    let mut o = json!({
        "name": ex.name,
        "originalRequest": original,
        "code": ex.status,
        "header": kv_json(&ex.headers),
        "body": ex.body,
    });
    if !ex.status_text.is_empty() {
        o["status"] = json!(ex.status_text);
    }
    o
}

fn url(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => {
            if let Some(raw) = o.get("raw").and_then(|r| r.as_str()) {
                return raw.to_string();
            }
            // rebuild from parts
            let protocol = s(o.get("protocol"));
            let host = match o.get("host") {
                Some(Value::Array(a)) => a.iter().map(|x| s(Some(x))).collect::<Vec<_>>().join("."),
                other => s(other),
            };
            let path = match o.get("path") {
                Some(Value::Array(a)) => a.iter().map(|x| s(Some(x))).collect::<Vec<_>>().join("/"),
                other => s(other),
            };
            let mut out = String::new();
            if !protocol.is_empty() {
                out.push_str(&protocol);
                out.push_str("://");
            }
            out.push_str(&host);
            if !path.is_empty() {
                out.push('/');
                out.push_str(path.trim_start_matches('/'));
            }
            let q: Vec<KeyValue> = kv_list(o.get("query"));
            crate::urlparts::join_query(&out, &q)
        }
        _ => String::new(),
    }
}

/// Reads auth values both in v2.1 format (key/value list) and v2.0 (object).
fn auth_field(o: &Map<String, Value>, kind: &str, field: &str) -> String {
    match o.get(kind) {
        Some(Value::Array(arr)) => arr
            .iter()
            .find(|e| e.get("key").and_then(|k| k.as_str()) == Some(field))
            .map(|e| s(e.get("value")))
            .unwrap_or_default(),
        Some(Value::Object(m)) => s(m.get(field)),
        _ => String::new(),
    }
}

fn auth(v: Option<&Value>) -> Option<Auth> {
    let o = v?.as_object()?;
    let t = o.get("type")?.as_str()?;
    Some(match t {
        "noauth" => Auth::None,
        "bearer" => Auth::Bearer {
            token: auth_field(o, "bearer", "token"),
        },
        "basic" => Auth::Basic {
            username: auth_field(o, "basic", "username"),
            password: auth_field(o, "basic", "password"),
        },
        "apikey" => Auth::ApiKey {
            key: auth_field(o, "apikey", "key"),
            value: auth_field(o, "apikey", "value"),
            location: if auth_field(o, "apikey", "in") == "query" {
                ApiKeyLocation::Query
            } else {
                ApiKeyLocation::Header
            },
        },
        "oauth2" => {
            let f = |k: &str| auth_field(o, "oauth2", k);
            let grant = match f("grant_type").as_str() {
                "client_credentials" => OAuth2Grant::ClientCredentials,
                "password_credentials" | "password" => OAuth2Grant::Password,
                _ => OAuth2Grant::AuthorizationCode,
            };
            let d = OAuth2::default();
            let or = |v: String, def: &str| if v.is_empty() { def.to_string() } else { v };
            Auth::OAuth2(OAuth2 {
                grant,
                auth_url: f("authUrl"),
                token_url: f("accessTokenUrl"),
                client_id: f("clientId"),
                client_secret: f("clientSecret"),
                scope: f("scope"),
                username: f("username"),
                password: f("password"),
                redirect_uri: or(f("redirect_uri"), &d.redirect_uri),
                pkce: f("grant_type") != "authorization_code",
                client_auth: if f("client_authentication") == "body" { OAuth2ClientAuth::Body } else { OAuth2ClientAuth::Header },
                header_prefix: or(f("headerPrefix"), "Bearer"),
                access_token: f("accessToken"),
                ..d
            })
        }
        "digest" => Auth::Digest {
            username: auth_field(o, "digest", "username"),
            password: auth_field(o, "digest", "password"),
        },
        "awsv4" => Auth::AwsSigV4 {
            access_key: auth_field(o, "awsv4", "accessKey"),
            secret_key: auth_field(o, "awsv4", "secretKey"),
            region: auth_field(o, "awsv4", "region"),
            service: auth_field(o, "awsv4", "service"),
            session_token: auth_field(o, "awsv4", "sessionToken"),
        },
        // types not supported yet (ntlm, hawk...): left as inherited
        _ => Auth::Inherit,
    })
}

fn body(v: Option<&Value>) -> Body {
    let mut b = Body::default();
    let Some(o) = v.and_then(|x| x.as_object()) else {
        return b;
    };
    match o.get("mode").and_then(|m| m.as_str()).unwrap_or("") {
        "raw" => {
            b.mode = BodyMode::Raw;
            b.raw = s(o.get("raw"));
            let lang = o
                .get("options")
                .and_then(|x| x.get("raw"))
                .and_then(|x| x.get("language"))
                .and_then(|x| x.as_str())
                .unwrap_or("text");
            b.raw_lang = match lang {
                "json" => RawLang::Json,
                "xml" => RawLang::Xml,
                "html" => RawLang::Html,
                "javascript" => RawLang::JavaScript,
                _ => RawLang::Text,
            };
        }
        "urlencoded" => {
            b.mode = BodyMode::UrlEncoded;
            b.urlencoded = kv_list(o.get("urlencoded"));
        }
        "formdata" => {
            b.mode = BodyMode::FormData;
            b.form_data = o
                .get("formdata")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|e| {
                            let is_file = e.get("type").and_then(|t| t.as_str()) == Some("file");
                            FormField {
                                enabled: !e.get("disabled").and_then(|d| d.as_bool()).unwrap_or(false),
                                key: s(e.get("key")),
                                value: if is_file {
                                    match e.get("src") {
                                        Some(Value::Array(a)) => a.first().map(|x| s(Some(x))).unwrap_or_default(),
                                        other => s(other),
                                    }
                                } else {
                                    s(e.get("value"))
                                },
                                kind: if is_file { FormFieldKind::File } else { FormFieldKind::Text },
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
        }
        "file" => {
            b.mode = BodyMode::Binary;
            b.binary_path = s(o.get("file").and_then(|f| f.get("src")));
        }
        "graphql" => {
            b.mode = BodyMode::GraphQl;
            let g = o.get("graphql");
            b.graphql_query = s(g.and_then(|g| g.get("query")));
            b.graphql_variables = s(g.and_then(|g| g.get("variables")));
        }
        _ => {}
    }
    b
}

// ---------------------------------------------------------------- export

fn kv_json(list: &[KeyValue]) -> Value {
    Value::Array(
        list.iter()
            .filter(|k| !k.is_blank())
            .map(|k| {
                let mut o = json!({"key": k.key, "value": k.value});
                if !k.enabled {
                    o["disabled"] = json!(true);
                }
                if !k.description.is_empty() {
                    o["description"] = json!(k.description);
                }
                o
            })
            .collect(),
    )
}

fn auth_json(a: &Auth) -> Option<Value> {
    let kv = |pairs: &[(&str, &str)]| {
        Value::Array(
            pairs
                .iter()
                .map(|(k, v)| json!({"key": k, "value": v, "type": "string"}))
                .collect(),
        )
    };
    Some(match a {
        Auth::Inherit => return None,
        Auth::None => json!({"type": "noauth"}),
        Auth::Bearer { token } => json!({"type": "bearer", "bearer": kv(&[("token", token)])}),
        Auth::Basic { username, password } => {
            json!({"type": "basic", "basic": kv(&[("username", username), ("password", password)])})
        }
        Auth::ApiKey { key, value, location } => json!({"type": "apikey", "apikey": kv(&[
            ("key", key),
            ("value", value),
            ("in", if *location == ApiKeyLocation::Query { "query" } else { "header" }),
        ])}),
        Auth::OAuth2(o) => {
            let grant = match o.grant {
                OAuth2Grant::AuthorizationCode if o.pkce => "authorization_code_with_pkce",
                OAuth2Grant::AuthorizationCode => "authorization_code",
                OAuth2Grant::ClientCredentials => "client_credentials",
                OAuth2Grant::Password => "password_credentials",
            };
            let mut pairs: Vec<(&str, &str)> = vec![
                ("grant_type", grant),
                ("authUrl", &o.auth_url),
                ("accessTokenUrl", &o.token_url),
                ("clientId", &o.client_id),
                ("clientSecret", &o.client_secret),
                ("scope", &o.scope),
                ("redirect_uri", &o.redirect_uri),
                ("client_authentication", if o.client_auth == OAuth2ClientAuth::Body { "body" } else { "header" }),
                ("headerPrefix", &o.header_prefix),
                ("addTokenTo", "header"),
            ];
            if o.grant == OAuth2Grant::Password {
                pairs.push(("username", &o.username));
                pairs.push(("password", &o.password));
            }
            json!({"type": "oauth2", "oauth2": kv(&pairs)})
        }
        Auth::Digest { username, password } => {
            json!({"type": "digest", "digest": kv(&[("username", username), ("password", password)])})
        }
        Auth::AwsSigV4 { access_key, secret_key, region, service, session_token } => json!({"type": "awsv4", "awsv4": kv(&[
            ("accessKey", access_key),
            ("secretKey", secret_key),
            ("region", region),
            ("service", service),
            ("sessionToken", session_token),
        ])}),
    })
}

fn body_json(b: &Body) -> Option<Value> {
    Some(match b.mode {
        BodyMode::None => return None,
        BodyMode::Raw => {
            let lang = match b.raw_lang {
                RawLang::Json => "json",
                RawLang::Text => "text",
                RawLang::Xml => "xml",
                RawLang::Html => "html",
                RawLang::JavaScript => "javascript",
            };
            json!({"mode": "raw", "raw": b.raw, "options": {"raw": {"language": lang}}})
        }
        BodyMode::UrlEncoded => json!({"mode": "urlencoded", "urlencoded": kv_json(&b.urlencoded)}),
        BodyMode::FormData => json!({"mode": "formdata", "formdata": b.form_data.iter().filter(|f| !f.is_blank()).map(|f| {
            let mut o = match f.kind {
                FormFieldKind::Text => json!({"key": f.key, "value": f.value, "type": "text"}),
                FormFieldKind::File => json!({"key": f.key, "src": f.value, "type": "file"}),
            };
            if !f.enabled { o["disabled"] = json!(true); }
            o
        }).collect::<Vec<_>>()}),
        BodyMode::Binary => json!({"mode": "file", "file": {"src": b.binary_path}}),
        BodyMode::GraphQl => json!({"mode": "graphql", "graphql": {"query": b.graphql_query, "variables": b.graphql_variables}}),
    })
}

/// The v2.1 collection format only describes HTTP requests;
/// WebSocket and gRPC ones are left out on export.
fn items_json(items: &[Item]) -> Vec<Value> {
    items
        .iter()
        .filter(|i| !matches!(i, Item::Request(r) if !r.kind.is_http()))
        .map(item_json)
        .collect()
}

fn item_json(it: &Item) -> Value {
    match it {
        Item::Folder(f) => {
            let mut o = json!({"name": f.name, "item": items_json(&f.items)});
            if !f.description.is_empty() {
                o["description"] = json!(f.description);
            }
            if let Some(a) = auth_json(&f.auth) {
                o["auth"] = a;
            }
            if let Some(e) = events_json(&f.scripts) {
                o["event"] = e;
            }
            if !f.variables.is_empty() {
                o["variable"] = kv_json(&f.variables);
            }
            o
        }
        Item::Request(r) => {
            let (base, _) = crate::urlparts::split_query(&r.url);
            let mut url = json!({"raw": r.url});
            // approximate host/path so other clients show the URL properly
            let no_scheme = base.split("://").nth(1).unwrap_or(&base);
            let mut segs = no_scheme.splitn(2, '/');
            url["host"] = json!(segs.next().unwrap_or("").split('.').collect::<Vec<_>>());
            if let Some(p) = segs.next() {
                url["path"] = json!(p.split('/').collect::<Vec<_>>());
            }
            if let Some(proto) = base.split("://").next().filter(|_| base.contains("://")) {
                url["protocol"] = json!(proto);
            }
            if !r.params.is_empty() {
                url["query"] = kv_json(&r.params);
            }
            if !r.path_vars.is_empty() {
                url["variable"] = kv_json(&r.path_vars);
            }
            let mut req = json!({
                "method": r.method.as_str(),
                "header": kv_json(&r.headers),
                "url": url,
            });
            if let Some(b) = body_json(&r.body) {
                req["body"] = b;
            }
            if let Some(a) = auth_json(&r.auth) {
                req["auth"] = a;
            }
            if !r.description.is_empty() {
                req["description"] = json!(r.description);
            }
            let responses: Vec<Value> = r.examples.iter().map(|e| example_json(e, &req)).collect();
            let mut o = json!({"name": r.name, "request": req, "response": responses});
            if let Some(e) = events_json(&r.scripts) {
                o["event"] = e;
            }
            o
        }
    }
}

/// Exports in collection format v2.1.
pub fn export_collection(c: &Collection) -> String {
    let mut v = json!({
        "info": {
            "id": c.id.to_string(),
            "name": c.name,
        },
        "item": items_json(&c.items),
    });
    if !c.description.is_empty() {
        v["info"]["description"] = json!(c.description);
    }
    if !c.variables.is_empty() {
        v["variable"] = kv_json(&c.variables);
    }
    if let Some(a) = auth_json(&c.auth) {
        v["auth"] = a;
    }
    if let Some(e) = events_json(&c.scripts) {
        v["event"] = e;
    }
    serde_json::to_string_pretty(&v).expect("json")
}

/// Exports an environment in JSON format.
pub fn export_environment(e: &Environment) -> String {
    let v = json!({
        "id": e.id.to_string(),
        "name": e.name,
        "values": e.variables.iter().filter(|k| !k.is_blank()).map(|k| json!({
            "key": k.key, "value": k.value, "enabled": k.enabled,
            "type": if k.secret { "secret" } else { "default" }
        })).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&v).expect("json")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "info": {"name": "Demo"},
      "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
      "variable": [{"key": "base", "value": "https://httpbin.org"}],
      "item": [
        {"name": "Users", "item": [
          {"name": "List", "request": {"method": "GET", "header": [{"key": "Accept", "value": "application/json"}],
            "url": {"raw": "{{base}}/get?page=1", "host": ["{{base}}"], "path": ["get"],
                    "query": [{"key": "page", "value": "1"}, {"key": "off", "value": "x", "disabled": true}]}}},
          {"name": "Create", "request": {"method": "POST", "url": "{{base}}/post",
            "body": {"mode": "raw", "raw": "{\"a\":1}", "options": {"raw": {"language": "json"}}}}}
        ]},
        {"name": "Public", "request": {"method": "GET", "auth": {"type": "noauth"}, "url": "{{base}}/uuid"}}
      ]
    }"#;

    #[test]
    fn path_variables_roundtrip() {
        let src = r#"{"info": {"name": "P"}, "item": [{"name": "Uno", "request": {"method": "GET",
            "url": {"raw": "{{base}}/users/:id", "variable": [{"key": "id", "value": "7", "description": "User"}]}}}]}"#;
        let Imported::Collection(c) = import(src).unwrap() else { panic!() };
        let r = c.requests()[0].1.clone();
        assert_eq!(r.path_vars.len(), 1);
        assert_eq!(r.path_vars[0].value, "7");
        assert_eq!(r.url_with_path_vars(), "{{base}}/users/7");
        let Imported::Collection(again) = import(&export_collection(&c)).unwrap() else { panic!() };
        assert_eq!(again.requests()[0].1.path_vars[0].value, "7");
        assert_eq!(again.requests()[0].1.path_vars[0].description, "User");
    }

    #[test]
    fn import_collection() {
        let Imported::Collection(c) = import(SAMPLE).unwrap() else { panic!() };
        assert_eq!(c.name, "Demo");
        assert_eq!(c.variables[0].key, "base");
        let reqs = c.requests();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].0, "Users / List");
        assert_eq!(reqs[0].1.params.len(), 2);
        assert!(!reqs[0].1.params[1].enabled);
        assert_eq!(reqs[1].1.body.mode, BodyMode::Raw);
        assert_eq!(c.effective_auth(reqs[0].1.id), Auth::Bearer { token: "{{token}}".into() });
        assert_eq!(c.effective_auth(reqs[2].1.id), Auth::None);
    }

    #[test]
    fn export_roundtrip() {
        let Imported::Collection(c) = import(SAMPLE).unwrap() else { panic!() };
        let out = export_collection(&c);
        let Imported::Collection(c2) = import(&out).unwrap() else { panic!() };
        assert_eq!(c2.requests().len(), 3);
        assert_eq!(c2.requests()[1].1.body.raw, "{\"a\":1}");
        assert_eq!(c2.auth, c.auth);
    }

    #[test]
    fn import_env() {
        let Imported::Environment(e) =
            import(r#"{"name":"Dev","values":[{"key":"token","value":"abc","enabled":true}]}"#).unwrap()
        else {
            panic!()
        };
        assert_eq!(e.name, "Dev");
        assert_eq!(e.variables[0].value, "abc");
    }
}

#[cfg(test)]
mod script_tests {
    use super::*;

    #[test]
    fn scripts_roundtrip() {
        let src = r#"{
          "info": {"name": "S"},
          "event": [{"listen": "prerequest", "script": {"exec": ["console.log('col')"]}}],
          "item": [{"name": "F", "event": [{"listen": "test", "script": {"exec": "pm.test('f', () => {})"}}],
            "item": [{"name": "R", "request": {"method": "GET", "url": "http://x"},
              "event": [{"listen": "test", "script": {"exec": ["pm.test('a', () => {", "  pm.response.to.have.status(200);", "});"]}}]}]}]
        }"#;
        let Imported::Collection(c) = import(src).unwrap() else { panic!() };
        let (_, r) = c.requests()[0];
        assert_eq!(r.scripts.tests.lines().count(), 3);
        assert!(r.scripts.tests.starts_with("rq.test('a'"));
        assert!(r.scripts.tests.contains("  rq.response.to.have.status(200);"));
        let chain = c.parent_scripts(r.id);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain[0].1.pre_request, "console.log('col')");
        let out = export_collection(&c);
        let Imported::Collection(c2) = import(&out).unwrap() else { panic!() };
        assert_eq!(c2.requests()[0].1.scripts, r.scripts);
        assert_eq!(c2.scripts, c.scripts);
    }

    #[test]
    fn legacy_api_only_touches_the_object() {
        let src = "pm.test('x', () => {}); var npm = 1; a.pm.b; 'pm'; pm['env']";
        assert_eq!(crate::model::legacy_api(src), "rq.test('x', () => {}); var npm = 1; a.pm.b; 'pm'; rq['env']");
    }
}

#[cfg(test)]
mod realtime_export_tests {
    use super::*;
    use crate::model::{Collection, Request, RequestKind};

    #[test]
    fn export_leaves_out_websocket_and_grpc() {
        let mut c = Collection::new("test");
        let mut http = Request::default();
        http.name = "uno".into();
        let mut ws = Request::default();
        ws.kind = RequestKind::WebSocket;
        let mut g = Request::default();
        g.kind = RequestKind::Grpc;
        c.items = vec![Item::Request(http), Item::Request(ws), Item::Request(g)];
        let v: Value = serde_json::from_str(&export_collection(&c)).unwrap();
        assert_eq!(v["item"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn examples_roundtrip() {
        let src = r#"{"info":{"name":"C","schema":"collection/v2.1.0/collection.json"},
          "item":[{"name":"Uno","request":{"method":"GET","url":"https://x.com/a"},
            "response":[{"name":"Good","code":200,"status":"OK","header":[{"key":"Content-Type","value":"application/json"}],"body":"{\"ok\":true}"},
                        {"code":404,"body":""}]}]}"#;
        let Imported::Collection(c) = import(src).unwrap() else { panic!() };
        let r = c.requests()[0].1;
        assert_eq!(r.examples.len(), 2);
        assert_eq!(r.examples[0].name, "Good");
        assert_eq!(r.examples[0].content_type(), "application/json");
        assert_eq!(r.examples[1].name, "404 Not Found");
        let Imported::Collection(again) = import(&export_collection(&c)).unwrap() else { panic!() };
        assert_eq!(again.requests()[0].1.examples, r.examples.iter().cloned().map(|mut e| { e.id = again.requests()[0].1.examples.iter().find(|x| x.name == e.name).unwrap().id; e }).collect::<Vec<_>>());
    }
}
