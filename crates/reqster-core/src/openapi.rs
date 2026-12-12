//! Importar una especificación OpenAPI 3.x o Swagger 2.0 (JSON o YAML) como
//! colección: una carpeta por etiqueta, una petición por operación, con sus
//! parámetros, un cuerpo de ejemplo y la autenticación declarada.

use serde_json::{Map, Value};

use crate::model::*;

const METHODS: [&str; 7] = ["get", "post", "put", "patch", "delete", "head", "options"];

/// Lee JSON o, si no lo es, YAML.
pub fn parse_text(text: &str) -> Result<Value, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(v) => Ok(v),
        Err(json_err) => match serde_norway::from_str::<Value>(text) {
            Ok(v) if v.is_object() => Ok(v),
            Ok(_) => Err(format!("JSON inválido: {json_err}")),
            Err(e) => Err(format!("No es JSON ni YAML válido: {e}")),
        },
    }
}

pub fn is_openapi(v: &Value) -> bool {
    (v.get("openapi").is_some() || v.get("swagger").is_some()) && v.get("paths").is_some()
}

fn st(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Valor como texto para una celda: las cadenas sin comillas.
fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

struct Spec<'a> {
    root: &'a Value,
    swagger2: bool,
}

impl<'a> Spec<'a> {
    /// Sigue un `$ref` local (`#/components/...`). Las referencias a otros
    /// archivos no se pueden seguir y quedan como objeto vacío.
    fn deref(&self, v: &'a Value) -> &'a Value {
        let mut cur = v;
        for _ in 0..16 {
            let Some(r) = cur.get("$ref").and_then(|r| r.as_str()) else {
                return cur;
            };
            match r.strip_prefix('#').and_then(|p| self.root.pointer(p)) {
                Some(next) => cur = next,
                None => return &Value::Null,
            }
        }
        cur
    }

    fn base_url(&self) -> String {
        if self.swagger2 {
            let host = st(self.root.get("host"));
            let base = st(self.root.get("basePath"));
            let scheme = self
                .root
                .get("schemes")
                .and_then(|s| s.as_array())
                .and_then(|a| {
                    a.iter()
                        .find(|x| x.as_str() == Some("https"))
                        .or_else(|| a.first())
                })
                .and_then(|x| x.as_str())
                .unwrap_or("https");
            if host.is_empty() {
                return base.trim_end_matches('/').to_string();
            }
            return format!("{scheme}://{host}{}", base.trim_end_matches('/'));
        }
        let Some(server) = self.root.get("servers").and_then(|s| s.as_array()).and_then(|a| a.first()) else {
            return String::new();
        };
        let mut url = st(server.get("url"));
        if let Some(vars) = server.get("variables").and_then(|v| v.as_object()) {
            for (name, def) in vars {
                url = url.replace(&format!("{{{name}}}"), &st(def.get("default")));
            }
        }
        url.trim_end_matches('/').to_string()
    }

    /// Ejemplo a partir de un esquema JSON. `depth` corta los esquemas que
    /// se referencian a sí mismos.
    fn example(&self, schema: &Value, depth: usize) -> Value {
        let s = self.deref(schema);
        if depth > 8 {
            return Value::Null;
        }
        if let Some(e) = s.get("example") {
            return e.clone();
        }
        if let Some(e) = s.get("examples").and_then(|e| e.as_array()).and_then(|a| a.first()) {
            return e.clone();
        }
        if let Some(d) = s.get("default") {
            return d.clone();
        }
        if let Some(e) = s.get("enum").and_then(|e| e.as_array()).and_then(|a| a.first()) {
            return e.clone();
        }
        if let Some(all) = s.get("allOf").and_then(|a| a.as_array()) {
            let mut out = Map::new();
            for part in all {
                if let Value::Object(o) = self.example(part, depth + 1) {
                    out.extend(o);
                }
            }
            return Value::Object(out);
        }
        for key in ["oneOf", "anyOf"] {
            if let Some(first) = s.get(key).and_then(|a| a.as_array()).and_then(|a| a.first()) {
                return self.example(first, depth + 1);
            }
        }
        let ty = match s.get("type") {
            Some(Value::String(t)) => t.as_str(),
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).find(|t| *t != "null").unwrap_or("string"),
            _ if s.get("properties").is_some() => "object",
            _ if s.get("items").is_some() => "array",
            _ => "",
        };
        match ty {
            "object" => {
                let mut out = Map::new();
                if let Some(props) = s.get("properties").and_then(|p| p.as_object()) {
                    for (k, p) in props {
                        let p2 = self.deref(p);
                        if p2.get("readOnly").and_then(|r| r.as_bool()) == Some(true) {
                            continue;
                        }
                        out.insert(k.clone(), self.example(p, depth + 1));
                    }
                }
                Value::Object(out)
            }
            "array" => match s.get("items") {
                Some(items) => Value::Array(vec![self.example(items, depth + 1)]),
                None => Value::Array(Vec::new()),
            },
            "integer" => Value::from(0),
            "number" => Value::from(0.0),
            "boolean" => Value::Bool(false),
            "string" => Value::String(
                match st(s.get("format")).as_str() {
                    "date-time" => "2024-01-01T00:00:00Z",
                    "date" => "2024-01-01",
                    "email" => "usuario@ejemplo.com",
                    "uuid" => "00000000-0000-0000-0000-000000000000",
                    "uri" | "url" => "https://ejemplo.com",
                    "binary" | "byte" => "",
                    _ => "texto",
                }
                .into(),
            ),
            _ => Value::Null,
        }
    }

    /// Ejemplo de un parámetro como texto.
    fn param_example(&self, p: &Value) -> String {
        if let Some(e) = p.get("example") {
            return cell(e);
        }
        if let Some(e) = p
            .get("examples")
            .and_then(|e| e.as_object())
            .and_then(|o| o.values().next())
            .map(|e| self.deref(e))
            .and_then(|e| e.get("value"))
        {
            return cell(e);
        }
        let schema = p.get("schema").unwrap_or(p);
        let s = self.deref(schema);
        for key in ["example", "default"] {
            if let Some(v) = s.get(key) {
                return cell(v);
            }
        }
        if let Some(v) = s.get("enum").and_then(|e| e.as_array()).and_then(|a| a.first()) {
            return cell(v);
        }
        String::new()
    }
}

/// Convierte la especificación en una colección.
pub fn collection_from_openapi(v: &Value) -> Collection {
    let spec = Spec { root: v, swagger2: v.get("swagger").is_some() };
    let info = v.get("info");
    let title = st(info.and_then(|i| i.get("title")));
    let mut c = Collection::new(if title.trim().is_empty() { "API importada".to_string() } else { title });
    c.description = st(info.and_then(|i| i.get("description")));
    c.variables.push(KeyValue::new("baseUrl", &spec.base_url()));

    // Autenticación
    let schemes: Map<String, Value> = if spec.swagger2 {
        v.get("securityDefinitions").and_then(|s| s.as_object()).cloned().unwrap_or_default()
    } else {
        v.pointer("/components/securitySchemes").and_then(|s| s.as_object()).cloned().unwrap_or_default()
    };
    let mut extra_vars: Vec<KeyValue> = Vec::new();
    let mut auth_for = |name: &str, scopes: &[String]| -> Option<Auth> {
        let s = spec.deref(schemes.get(name)?);
        let a = scheme_auth(s, spec.swagger2, scopes, &mut extra_vars)?;
        Some(a)
    };
    let global = first_requirement(v.get("security"));
    let global_name = global.as_ref().map(|(n, _)| n.clone());
    if let Some((name, scopes)) = &global {
        if let Some(a) = auth_for(name, scopes) {
            c.auth = a;
        }
    }

    // Operaciones agrupadas por la primera etiqueta, en el orden de la lista
    // de etiquetas de la especificación.
    let mut folders: Vec<Folder> = Vec::new();
    if let Some(tags) = v.get("tags").and_then(|t| t.as_array()) {
        for t in tags {
            let name = st(t.get("name"));
            if !name.is_empty() && !folders.iter().any(|f| f.name == name) {
                let mut f = Folder::new(name);
                f.description = st(t.get("description"));
                folders.push(f);
            }
        }
    }
    let mut loose: Vec<(String, Request)> = Vec::new();
    let mut used = vec![false; folders.len()];

    let consumes_global = string_list(v.get("consumes"));
    if let Some(paths) = v.get("paths").and_then(|p| p.as_object()) {
        for (path, item) in paths {
            let item = spec.deref(item);
            let shared: Vec<&Value> = item
                .get("parameters")
                .and_then(|p| p.as_array())
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            for m in METHODS {
                let Some(op) = item.get(m) else { continue };
                let mut req = operation(&spec, path, m, op, &shared, &consumes_global);
                // Autenticación propia de la operación
                if let Some(sec) = op.get("security") {
                    match first_requirement(Some(sec)) {
                        None => req.auth = Auth::None,
                        Some((name, scopes)) => {
                            if Some(&name) != global_name.as_ref() {
                                if let Some(a) = auth_for(&name, &scopes) {
                                    req.auth = a;
                                }
                            }
                        }
                    }
                }
                let tag = op
                    .get("tags")
                    .and_then(|t| t.as_array())
                    .and_then(|a| a.first())
                    .and_then(|t| t.as_str())
                    .map(str::to_string);
                match tag {
                    Some(tag) => {
                        let ix = match folders.iter().position(|f| f.name == tag) {
                            Some(ix) => ix,
                            None => {
                                folders.push(Folder::new(tag));
                                used.push(false);
                                folders.len() - 1
                            }
                        };
                        used[ix] = true;
                        folders[ix].items.push(Item::Request(req));
                    }
                    None => loose.push((path_group(path), req)),
                }
            }
        }
    }
    for (f, u) in folders.into_iter().zip(used) {
        if u {
            c.items.push(Item::Folder(f));
        }
    }
    // Sin etiqueta: se agrupan por el primer tramo de la ruta, salvo los
    // grupos de una sola petición.
    let mut groups: Vec<(String, Vec<Request>)> = Vec::new();
    for (g, r) in loose {
        match groups.iter_mut().find(|(n, _)| *n == g) {
            Some((_, v)) => v.push(r),
            None => groups.push((g, vec![r])),
        }
    }
    let mut singles = Vec::new();
    for (g, mut reqs) in groups {
        if g.is_empty() || reqs.len() == 1 {
            singles.extend(reqs.drain(..).map(Item::Request));
        } else {
            let mut f = Folder::new(g);
            f.items = reqs.into_iter().map(Item::Request).collect();
            c.items.push(Item::Folder(f));
        }
    }
    c.items.extend(singles);
    for kv in extra_vars {
        if !c.variables.iter().any(|x| x.key == kv.key) {
            c.variables.push(kv);
        }
    }
    c
}

/// Primer tramo de la ruta que sirve de nombre: se saltan las versiones
/// (`v1`), `api` y las variables.
fn path_group(path: &str) -> String {
    path.split('/')
        .filter(|seg| !seg.is_empty() && !seg.starts_with('{'))
        .find(|seg| {
            let lower = seg.to_ascii_lowercase();
            let version = lower.len() > 1 && lower.starts_with('v') && lower[1..].chars().all(|c| c.is_ascii_digit() || c == '.');
            !version && lower != "api"
        })
        .unwrap_or("")
        .to_string()
}

fn string_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Primer esquema de seguridad pedido. `Some` con nombre vacío no se da: una
/// lista vacía (`security: []`) devuelve `None`, que significa "sin auth".
fn first_requirement(v: Option<&Value>) -> Option<(String, Vec<String>)> {
    let arr = v?.as_array()?;
    let first = arr.iter().find_map(|r| r.as_object().filter(|o| !o.is_empty()))?;
    let (name, scopes) = first.iter().next()?;
    Some((name.clone(), string_list(Some(scopes))))
}

fn var(name: &str, out: &mut Vec<KeyValue>) -> String {
    if !out.iter().any(|k| k.key == name) {
        out.push(KeyValue::new(name, ""));
    }
    format!("{{{{{name}}}}}")
}

fn scheme_auth(s: &Value, swagger2: bool, scopes: &[String], vars: &mut Vec<KeyValue>) -> Option<Auth> {
    let ty = st(s.get("type"));
    match ty.as_str() {
        "http" => match st(s.get("scheme")).to_ascii_lowercase().as_str() {
            "bearer" => Some(Auth::Bearer { token: var("token", vars) }),
            "basic" => Some(Auth::Basic { username: var("username", vars), password: var("password", vars) }),
            "digest" => Some(Auth::Digest { username: var("username", vars), password: var("password", vars) }),
            _ => None,
        },
        "basic" => Some(Auth::Basic { username: var("username", vars), password: var("password", vars) }),
        "apiKey" => {
            let location = match st(s.get("in")).as_str() {
                "query" => ApiKeyLocation::Query,
                "header" => ApiKeyLocation::Header,
                _ => return None,
            };
            Some(Auth::ApiKey { key: st(s.get("name")), value: var("apiKey", vars), location })
        }
        "oauth2" => {
            let mut o = OAuth2 {
                client_id: var("clientId", vars),
                client_secret: var("clientSecret", vars),
                scope: scopes.join(" "),
                ..OAuth2::default()
            };
            if swagger2 {
                o.grant = match st(s.get("flow")).as_str() {
                    "application" => OAuth2Grant::ClientCredentials,
                    "password" => OAuth2Grant::Password,
                    _ => OAuth2Grant::AuthorizationCode,
                };
                o.auth_url = st(s.get("authorizationUrl"));
                o.token_url = st(s.get("tokenUrl"));
            } else {
                let flows = s.get("flows").and_then(|f| f.as_object())?;
                let (grant, flow) = [
                    ("authorizationCode", OAuth2Grant::AuthorizationCode),
                    ("clientCredentials", OAuth2Grant::ClientCredentials),
                    ("password", OAuth2Grant::Password),
                ]
                .into_iter()
                .find_map(|(k, g)| flows.get(k).map(|f| (g, f)))?;
                o.grant = grant;
                o.auth_url = st(flow.get("authorizationUrl"));
                o.token_url = st(flow.get("tokenUrl"));
                if o.scope.is_empty() {
                    if let Some(sc) = flow.get("scopes").and_then(|s| s.as_object()) {
                        o.scope = sc.keys().cloned().collect::<Vec<_>>().join(" ");
                    }
                }
            }
            if o.grant == OAuth2Grant::Password {
                o.username = var("username", vars);
                o.password = var("password", vars);
            }
            Some(Auth::OAuth2(o))
        }
        _ => None,
    }
}

fn operation(spec: &Spec, path: &str, method: &str, op: &Value, shared: &[&Value], consumes_global: &[String]) -> Request {
    let m = Method::parse(method).unwrap_or(Method::Get);
    // `{id}` pasa a `:id`, que es como se escriben las variables de ruta aquí.
    let mut route = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find('{') {
        match rest[open..].find('}') {
            Some(close) => {
                route.push_str(&rest[..open]);
                route.push(':');
                route.push_str(&rest[open + 1..open + close]);
                rest = &rest[open + close + 1..];
            }
            None => break,
        }
    }
    route.push_str(rest);

    let mut req = Request::new(m, format!("{{{{baseUrl}}}}{route}"));
    let summary = st(op.get("summary"));
    let op_id = st(op.get("operationId"));
    req.name = if !summary.trim().is_empty() {
        summary.trim().to_string()
    } else if !op_id.is_empty() {
        op_id
    } else {
        format!("{} {path}", m.as_str())
    };
    req.description = st(op.get("description"));
    req.auth = Auth::Inherit;

    // Parámetros de la ruta y de la operación; los de la operación ganan.
    let mut params: Vec<&Value> = Vec::new();
    let own: Vec<&Value> = op
        .get("parameters")
        .and_then(|p| p.as_array())
        .map(|a| a.iter().map(|p| spec.deref(p)).collect())
        .unwrap_or_default();
    for p in shared.iter().map(|p| spec.deref(p)) {
        let key = (st(p.get("name")), st(p.get("in")));
        if !own.iter().any(|o| (st(o.get("name")), st(o.get("in"))) == key) {
            params.push(p);
        }
    }
    params.extend(own);

    let mut path_vals: Vec<(String, String, String)> = Vec::new();
    let mut form: Vec<&Value> = Vec::new();
    for p in &params {
        let name = st(p.get("name"));
        let required = p.get("required").and_then(|r| r.as_bool()).unwrap_or(false);
        let desc = st(p.get("description"));
        match st(p.get("in")).as_str() {
            "query" => req.params.push(KeyValue {
                enabled: required,
                key: name,
                value: spec.param_example(p),
                description: desc,
                secret: false,
            }),
            "header" => {
                let lower = name.to_ascii_lowercase();
                if lower == "accept" || lower == "content-type" || lower == "authorization" {
                    continue;
                }
                req.headers.push(KeyValue { enabled: true, key: name, value: spec.param_example(p), description: desc, secret: false })
            }
            "path" => path_vals.push((name, spec.param_example(p), desc)),
            "body" => {
                let schema = p.get("schema").unwrap_or(&Value::Null);
                set_json(&mut req, spec.example(schema, 0));
            }
            "formData" => form.push(p),
            _ => {}
        }
    }
    // Las opcionales van desactivadas: quedan a mano pero no salen en la URL.
    req.params.sort_by_key(|p| !p.enabled);
    req.sync_url_from_params();
    req.sync_path_vars_from_url();
    for (name, value, desc) in path_vals {
        if let Some(v) = req.path_vars.iter_mut().find(|v| v.key == name) {
            v.value = value;
            v.description = desc;
        }
    }

    // Formularios de Swagger 2
    if !form.is_empty() {
        let consumes = {
            let own = string_list(op.get("consumes"));
            if own.is_empty() { consumes_global.to_vec() } else { own }
        };
        let multipart = consumes.iter().any(|c| c.contains("multipart")) || form.iter().any(|p| st(p.get("type")) == "file");
        if multipart {
            req.body.mode = BodyMode::FormData;
            req.body.form_data = form
                .iter()
                .map(|p| FormField {
                    enabled: true,
                    key: st(p.get("name")),
                    value: if st(p.get("type")) == "file" { String::new() } else { spec.param_example(p) },
                    kind: if st(p.get("type")) == "file" { FormFieldKind::File } else { FormFieldKind::Text },
                })
                .collect();
        } else {
            req.body.mode = BodyMode::UrlEncoded;
            req.body.urlencoded = form
                .iter()
                .map(|p| KeyValue {
                    enabled: true,
                    key: st(p.get("name")),
                    value: spec.param_example(p),
                    description: st(p.get("description")),
                    secret: false,
                })
                .collect();
        }
    }

    // Cuerpo de OpenAPI 3
    if let Some(rb) = op.get("requestBody").map(|r| spec.deref(r)) {
        if let Some(content) = rb.get("content").and_then(|c| c.as_object()) {
            let pick = content
                .keys()
                .find(|k| k.contains("json"))
                .or_else(|| content.keys().find(|k| k.contains("x-www-form-urlencoded")))
                .or_else(|| content.keys().find(|k| k.contains("multipart")))
                .or_else(|| content.keys().next())
                .cloned();
            if let Some(ct) = pick {
                let media = &content[&ct];
                let schema = media.get("schema").unwrap_or(&Value::Null);
                let example = media
                    .get("example")
                    .cloned()
                    .or_else(|| {
                        media
                            .get("examples")
                            .and_then(|e| e.as_object())
                            .and_then(|o| o.values().next())
                            .map(|e| spec.deref(e))
                            .and_then(|e| e.get("value"))
                            .cloned()
                    })
                    .unwrap_or_else(|| spec.example(schema, 0));
                if ct.contains("json") {
                    set_json(&mut req, example);
                } else if ct.contains("x-www-form-urlencoded") || ct.contains("multipart") {
                    let props = spec.deref(schema).get("properties").and_then(|p| p.as_object()).cloned().unwrap_or_default();
                    let obj = example.as_object().cloned().unwrap_or_default();
                    if ct.contains("multipart") {
                        req.body.mode = BodyMode::FormData;
                        req.body.form_data = props
                            .iter()
                            .map(|(k, p)| {
                                let file = st(spec.deref(p).get("format")) == "binary";
                                FormField {
                                    enabled: true,
                                    key: k.clone(),
                                    value: if file { String::new() } else { obj.get(k).map(cell).unwrap_or_default() },
                                    kind: if file { FormFieldKind::File } else { FormFieldKind::Text },
                                }
                            })
                            .collect();
                    } else {
                        req.body.mode = BodyMode::UrlEncoded;
                        req.body.urlencoded =
                            props.keys().map(|k| KeyValue::new(k, &obj.get(k).map(cell).unwrap_or_default())).collect();
                    }
                } else if ct.contains("xml") || ct.starts_with("text/") {
                    req.body.mode = BodyMode::Raw;
                    req.body.raw_lang = if ct.contains("xml") { RawLang::Xml } else { RawLang::Text };
                    req.body.raw = match example {
                        Value::String(s) => s,
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                } else if ct == "application/octet-stream" {
                    req.body.mode = BodyMode::Binary;
                }
            }
        }
    }
    req.examples = response_examples(spec, op);
    req
}

/// Respuestas documentadas de la operación como ejemplos guardados.
fn response_examples(spec: &Spec, op: &Value) -> Vec<Example> {
    let Some(responses) = op.get("responses").and_then(|r| r.as_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (code, resp) in responses {
        let Ok(status) = code.parse::<u16>() else { continue };
        let resp = spec.deref(resp);
        let desc = st(resp.get("description"));
        let base_name = if desc.trim().is_empty() || desc.len() > 60 {
            format!("{status} {}", reason_phrase(status)).trim().to_string()
        } else {
            desc.trim().to_string()
        };
        let make = |name: String, ct: &str, v: Value| {
            let mut ex = Example::new(name, status);
            ex.headers.push(KeyValue::new("Content-Type", ct));
            ex.body = match v {
                Value::String(s) if !ct.contains("json") => s,
                Value::Null => String::new(),
                other => serde_json::to_string_pretty(&other).unwrap_or_default(),
            };
            ex
        };
        if let Some(content) = resp.get("content").and_then(|c| c.as_object()) {
            // OpenAPI 3
            let Some(ct) = content.keys().find(|k| k.contains("json")).or_else(|| content.keys().next()).cloned() else { continue };
            let media = &content[&ct];
            if let Some(named) = media.get("examples").and_then(|e| e.as_object()).filter(|o| !o.is_empty()) {
                for (key, e) in named.iter().take(4) {
                    let e = spec.deref(e);
                    let summary = st(e.get("summary"));
                    let name = if summary.trim().is_empty() { format!("{base_name} ({key})") } else { summary };
                    out.push(make(name, &ct, e.get("value").cloned().unwrap_or(Value::Null)));
                }
            } else if let Some(v) = media.get("example") {
                out.push(make(base_name, &ct, v.clone()));
            } else if let Some(schema) = media.get("schema") {
                out.push(make(base_name, &ct, spec.example(schema, 0)));
            }
        } else if let Some(v) = resp.get("examples").and_then(|e| e.get("application/json")) {
            // Swagger 2
            out.push(make(base_name, "application/json", v.clone()));
        } else if let Some(schema) = resp.get("schema") {
            out.push(make(base_name, "application/json", spec.example(schema, 0)));
        }
        if out.len() >= 8 {
            break;
        }
    }
    out
}

fn set_json(req: &mut Request, v: Value) {
    req.body.mode = BodyMode::Raw;
    req.body.raw_lang = RawLang::Json;
    req.body.raw = if v.is_null() { String::new() } else { serde_json::to_string_pretty(&v).unwrap_or_default() };
}

#[cfg(test)]
mod tests {
    use super::*;

    const PETS: &str = r#"
openapi: 3.0.3
info:
  title: Tienda de mascotas
  description: Ejemplo
servers:
  - url: https://{region}.api.ejemplo.com/v1
    variables:
      region:
        default: eu
tags:
  - name: mascotas
security:
  - bearer: []
paths:
  /pets:
    get:
      tags: [mascotas]
      summary: Listar mascotas
      parameters:
        - name: limit
          in: query
          required: true
          schema: { type: integer, default: 20 }
        - name: tipo
          in: query
          schema: { type: string, enum: [perro, gato] }
      responses:
        '200':
          description: Lista de mascotas
          content:
            application/json:
              schema: { type: array, items: { $ref: '#/components/schemas/Mascota' } }
        '404':
          description: No hay
          content:
            application/json:
              example: { error: sin mascotas }
    post:
      tags: [mascotas]
      operationId: crearMascota
      requestBody:
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/Mascota'
  /pets/{petId}:
    parameters:
      - name: petId
        in: path
        required: true
        schema: { type: string, example: "42" }
    delete:
      tags: [mascotas]
      summary: Borrar
      security: []
  /salud:
    get:
      summary: Estado
      security:
        - clave: []
components:
  securitySchemes:
    bearer: { type: http, scheme: bearer }
    clave: { type: apiKey, in: header, name: X-Clave }
  schemas:
    Mascota:
      type: object
      properties:
        id: { type: integer, readOnly: true }
        nombre: { type: string, example: Firulais }
        nacido: { type: string, format: date }
        etiquetas: { type: array, items: { type: string } }
        duenio: { $ref: '#/components/schemas/Mascota' }
"#;

    fn requests(items: &[Item]) -> Vec<&Request> {
        let mut out = Vec::new();
        for it in items {
            match it {
                Item::Request(r) => out.push(r),
                Item::Folder(f) => out.extend(requests(&f.items)),
            }
        }
        out
    }

    #[test]
    fn importa_openapi_3_en_yaml() {
        let v = parse_text(PETS).unwrap();
        assert!(is_openapi(&v));
        let c = collection_from_openapi(&v);
        assert_eq!(c.name, "Tienda de mascotas");
        assert_eq!(c.variables[0].value, "https://eu.api.ejemplo.com/v1");
        assert!(matches!(&c.auth, Auth::Bearer { token } if token == "{{token}}"));
        assert!(matches!(&c.items[0], Item::Folder(f) if f.name == "mascotas" && f.items.len() == 3));
        let reqs = requests(&c.items);
        assert_eq!(reqs.len(), 4);

        let list = reqs[0];
        assert_eq!(list.name, "Listar mascotas");
        assert_eq!(list.url, "{{baseUrl}}/pets?limit=20");
        assert_eq!(list.params.len(), 2);
        assert!(!list.params[1].enabled);
        assert_eq!(list.params[1].value, "perro");
        assert_eq!(list.examples.len(), 2);
        assert_eq!(list.examples[0].name, "Lista de mascotas");
        assert_eq!(list.examples[0].status, 200);
        assert!(list.examples[0].body.contains("Firulais"));
        assert_eq!(list.examples[1].status_text, "Not Found");
        assert!(list.examples[1].body.contains("sin mascotas"));

        let create = reqs[1];
        assert_eq!(create.name, "crearMascota");
        assert_eq!(create.body.mode, BodyMode::Raw);
        let body: Value = serde_json::from_str(&create.body.raw).unwrap();
        assert_eq!(body["nombre"], "Firulais");
        assert_eq!(body["nacido"], "2024-01-01");
        assert!(body.get("id").is_none());

        let del = reqs[2];
        assert_eq!(del.url, "{{baseUrl}}/pets/:petId");
        assert_eq!(del.path_vars[0].value, "42");
        assert_eq!(del.auth, Auth::None);

        let salud = reqs[3];
        assert!(matches!(&salud.auth, Auth::ApiKey { key, .. } if key == "X-Clave"));
    }

    #[test]
    fn importa_swagger_2_en_json() {
        let v: Value = serde_json::json!({
            "swagger": "2.0",
            "info": { "title": "Viejo" },
            "host": "api.ejemplo.com",
            "basePath": "/v2",
            "schemes": ["http", "https"],
            "securityDefinitions": {
                "o": { "type": "oauth2", "flow": "application", "tokenUrl": "https://auth/token", "scopes": { "leer": "" } }
            },
            "security": [ { "o": ["leer"] } ],
            "paths": {
                "/subir": { "post": {
                    "consumes": ["multipart/form-data"],
                    "parameters": [
                        { "name": "archivo", "in": "formData", "type": "file" },
                        { "name": "nota", "in": "formData", "type": "string", "default": "hola" }
                    ]
                } }
            }
        });
        let c = collection_from_openapi(&v);
        assert_eq!(c.variables[0].value, "https://api.ejemplo.com/v2");
        match &c.auth {
            Auth::OAuth2(o) => {
                assert_eq!(o.grant, OAuth2Grant::ClientCredentials);
                assert_eq!(o.token_url, "https://auth/token");
                assert_eq!(o.scope, "leer");
            }
            other => panic!("{other:?}"),
        }
        let Item::Request(r) = &c.items[0] else { panic!() };
        assert_eq!(r.name, "POST /subir");
        assert_eq!(r.body.mode, BodyMode::FormData);
        assert_eq!(r.body.form_data[0].kind, FormFieldKind::File);
        assert_eq!(r.body.form_data[1].value, "hola");
    }
}
