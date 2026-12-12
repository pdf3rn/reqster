//! Scripts de petición con la API `pm`, corridos en un motor de
//! JavaScript escrito en Rust (Boa). El script previo puede cambiar
//! variables, la URL, el método y los encabezados; el de pruebas lee la
//! respuesta, registra pruebas con `pm.test` y puede guardar valores en
//! variables para encadenar peticiones.

use boa_engine::{Context, Source};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::http::ResponseData;
use crate::model::{KeyValue, Request, Workspace};
use crate::vars::VarScope;

const PRELUDE: &str = include_str!("script_prelude.js");
/// Corta bucles infinitos sin colgar la app.
const LOOP_LIMIT: u64 = 5_000_000;
const RECURSION_LIMIT: usize = 400;
/// Cuántas veces puede llamar un script a `pm.sendRequest`.
const SEND_LIMIT: u32 = 50;

/// Envía una petición hecha por `pm.sendRequest` y espera la respuesta.
/// Lo arma [`execute`] con el cliente HTTP de la app.
pub type Sender = std::sync::Arc<dyn Fn(Request) -> Result<ResponseData, String> + Send + Sync>;

/// Arma un [`Sender`] que usa el cliente dado. Las variables ya vienen
/// reemplazadas desde el script, así que no se resuelven otra vez.
pub fn http_sender(client: &crate::http::HttpClient) -> Sender {
    let client = client.clone();
    std::sync::Arc::new(move |req: Request| {
        let fut = async {
            client
                .send(&req, None, &VarScope::new())
                .await
                .map_err(|e| e.to_string())
        };
        block_on(fut)
    })
}

/// Espera un futuro desde código síncrono (el motor de scripts).
fn block_on<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(h) if h.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| h.block_on(fut))
        }
        Ok(_) => {
            // Runtime de un solo hilo: no se puede bloquear acá, se usa un hilo aparte.
            std::thread::scope(|sc| {
                sc.spawn(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("runtime")
                        .block_on(fut)
                })
                .join()
                .expect("hilo de pm.sendRequest")
            })
        }
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(fut),
    }
}

/// Lo que manda el script en `pm.sendRequest`, ya con variables reemplazadas.
#[derive(Deserialize)]
struct SendSpec {
    url: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    /// "raw", "urlencoded" o vacío.
    #[serde(default)]
    mode: String,
    #[serde(default)]
    raw: String,
    #[serde(default)]
    urlencoded: Vec<(String, String)>,
}

fn spec_to_request(spec: SendSpec) -> Request {
    let mut req = Request {
        name: "pm.sendRequest".into(),
        url: spec.url,
        ..Default::default()
    };
    req.method = crate::model::Method::parse(if spec.method.is_empty() { "GET" } else { &spec.method })
        .unwrap_or(crate::model::Method::Get);
    req.sync_params_from_url();
    req.headers = spec.headers.iter().map(|(k, v)| KeyValue::new(k, v)).collect();
    match spec.mode.as_str() {
        "raw" => {
            req.body.mode = crate::model::BodyMode::Raw;
            req.body.raw = spec.raw;
            // Sin tipo declarado, se manda como texto (salvo que el script ponga Content-Type).
            req.body.raw_lang = crate::model::RawLang::Text;
        }
        "urlencoded" => {
            req.body.mode = crate::model::BodyMode::UrlEncoded;
            req.body.urlencoded = spec.urlencoded.iter().map(|(k, v)| KeyValue::new(k, v)).collect();
        }
        _ => req.body.mode = crate::model::BodyMode::None,
    }
    req
}

fn register_sender(ctx: &mut Context, sender: Option<&Sender>) {
    use boa_engine::{JsString, JsValue, NativeFunction};
    let sender = sender.cloned();
    let count = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let f = move |_: &JsValue, args: &[JsValue], ctx: &mut Context| -> boa_engine::JsResult<JsValue> {
        let reply = |v: serde_json::Value| Ok(JsValue::from(JsString::from(v.to_string().as_str())));
        let Some(sender) = &sender else {
            return reply(json!({"err": "pm.sendRequest no está disponible acá"}));
        };
        if count.get() >= SEND_LIMIT {
            return reply(json!({"err": format!("un script puede usar pm.sendRequest hasta {SEND_LIMIT} veces")}));
        }
        count.set(count.get() + 1);
        let text = args
            .first()
            .map(|a| a.to_string(ctx))
            .transpose()?
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        let spec: SendSpec = match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(e) => return reply(json!({"err": format!("petición inválida: {e}")})),
        };
        if spec.url.trim().is_empty() {
            return reply(json!({"err": "falta la URL"}));
        }
        match sender(spec_to_request(spec)) {
            Ok(resp) => reply(json!({"ok": response_json(&resp)})),
            Err(e) => reply(json!({"err": e})),
        }
    };
    // SAFETY: el cierre no captura valores del recolector de basura de Boa
    // (solo un Arc de Rust y un contador).
    let native = unsafe { NativeFunction::from_closure(f) };
    let _ = ctx.register_global_callable(JsString::from("__sendNative"), 1, native);
}

/// Ámbito donde un script guardó o borró una variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VarTarget {
    Globals,
    Collection,
    Environment,
    /// `pm.variables.set`: vale solo durante esta ejecución.
    Local,
}

impl VarTarget {
    pub fn label(self) -> &'static str {
        match self {
            VarTarget::Globals => "globales",
            VarTarget::Collection => "colección",
            VarTarget::Environment => "entorno",
            VarTarget::Local => "locales",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VarChange {
    pub scope: VarTarget,
    pub key: String,
    /// `None` cuando se borró.
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub skipped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    pub level: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct HeaderOp {
    op: String,
    key: String,
    value: String,
}

/// Lo que dejó un script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptRun {
    pub tests: Vec<TestResult>,
    pub changes: Vec<VarChange>,
    pub logs: Vec<LogLine>,
    /// Error que cortó el script (de sintaxis o sin atrapar).
    pub error: Option<String>,
    /// El script previo pidió no enviar la petición.
    pub skip: bool,
    url: Option<String>,
    method: Option<String>,
    header_ops: Vec<HeaderOp>,
}

impl ScriptRun {
    pub fn passed(&self) -> usize {
        self.tests.iter().filter(|t| t.passed && !t.skipped).count()
    }

    pub fn failed(&self) -> usize {
        self.tests.iter().filter(|t| !t.passed).count()
    }

    /// Aplica a la petición los cambios del script previo.
    pub fn apply_to_request(&self, req: &mut Request) {
        if let Some(u) = &self.url {
            req.url = u.clone();
            req.sync_params_from_url();
        }
        if let Some(m) = self.method.as_deref().and_then(crate::model::Method::parse) {
            req.method = m;
        }
        for op in &self.header_ops {
            match op.op.as_str() {
                "add" => req.headers.push(KeyValue::new(&op.key, &op.value)),
                "upsert" => {
                    match req
                        .headers
                        .iter_mut()
                        .find(|h| h.enabled && h.key.eq_ignore_ascii_case(&op.key))
                    {
                        Some(h) => h.value = op.value.clone(),
                        None => req.headers.push(KeyValue::new(&op.key, &op.value)),
                    }
                }
                "remove" => req.headers.retain(|h| !h.key.eq_ignore_ascii_case(&op.key)),
                _ => {}
            }
        }
    }
}

/// Copia de las variables que ve un script. Se va actualizando con lo que
/// guardan los scripts, así una ejecución de colección encadena valores.
#[derive(Clone, Debug, Default)]
pub struct VarSnapshot {
    pub globals: Vec<KeyValue>,
    pub collection: Vec<KeyValue>,
    /// `None` si no hay un entorno activo.
    pub environment: Option<Vec<KeyValue>>,
    pub environment_name: String,
    /// Fila del archivo de datos de la iteración actual (`pm.iterationData`).
    pub data: Vec<(String, String)>,
    pub locals: Vec<(String, String)>,
}

fn enabled_pairs(kvs: &[KeyValue]) -> Vec<(String, String)> {
    kvs.iter()
        .filter(|k| k.enabled && !k.key.is_empty())
        .map(|k| (k.key.clone(), k.value.clone()))
        .collect()
}

fn set_kv(list: &mut Vec<KeyValue>, key: &str, value: Option<&str>) {
    match value {
        Some(v) => match list.iter_mut().find(|k| k.key == key) {
            Some(k) => {
                k.value = v.to_string();
                k.enabled = true;
            }
            None => list.push(KeyValue::new(key, v)),
        },
        None => list.retain(|k| k.key != key),
    }
}

impl VarSnapshot {
    pub fn from_workspace(ws: &Workspace, collection: Option<uuid::Uuid>) -> Self {
        let env = ws.active_env();
        Self {
            globals: ws.globals.clone(),
            collection: collection
                .and_then(|id| ws.collection(id))
                .map(|c| c.variables.clone())
                .unwrap_or_default(),
            environment: env.map(|e| e.variables.clone()),
            environment_name: env.map(|e| e.name.clone()).unwrap_or_default(),
            data: Vec::new(),
            locals: Vec::new(),
        }
    }

    /// Ámbito para resolver `{{var}}`: globales < colección < entorno <
    /// datos de la iteración < locales.
    pub fn scope(&self) -> VarScope {
        let mut s = VarScope::new().layer(&self.globals).layer(&self.collection);
        if let Some(env) = &self.environment {
            s = s.layer(env);
        }
        for (k, v) in self.data.iter().chain(&self.locals) {
            s.set(k.clone(), v.clone());
        }
        s
    }

    /// Aplica los cambios. Devuelve avisos para mostrar (por ejemplo, si se
    /// guardó en el entorno sin tener uno activo).
    pub fn apply(&mut self, changes: &[VarChange]) -> Vec<String> {
        let mut warnings = Vec::new();
        for c in changes {
            match c.scope {
                VarTarget::Globals => set_kv(&mut self.globals, &c.key, c.value.as_deref()),
                VarTarget::Collection => set_kv(&mut self.collection, &c.key, c.value.as_deref()),
                VarTarget::Environment => match &mut self.environment {
                    Some(env) => set_kv(env, &c.key, c.value.as_deref()),
                    None => {
                        let w = format!(
                            "No hay un entorno activo, así que «{}» no se guardó en el entorno.",
                            c.key
                        );
                        if !warnings.contains(&w) {
                            warnings.push(w);
                        }
                    }
                },
                VarTarget::Local => {
                    self.locals.retain(|(k, _)| k != &c.key);
                    if let Some(v) = &c.value {
                        self.locals.push((c.key.clone(), v.clone()));
                    }
                }
            }
        }
        warnings
    }
}

/// Guarda en el espacio de trabajo los cambios de variables que dejó un
/// script (las locales no se guardan). Devuelve cuántos se aplicaron.
pub fn apply_to_workspace(ws: &mut Workspace, collection: Option<uuid::Uuid>, changes: &[VarChange]) -> usize {
    let mut n = 0;
    for c in changes {
        let target: Option<&mut Vec<KeyValue>> = match c.scope {
            VarTarget::Globals => Some(&mut ws.globals),
            VarTarget::Collection => collection
                .and_then(|id| ws.collection_mut(id))
                .map(|c| &mut c.variables),
            VarTarget::Environment => {
                let id = ws.active_environment;
                id.and_then(|id| ws.environments.iter_mut().find(|e| e.id == id))
                    .map(|e| &mut e.variables)
            }
            VarTarget::Local => None,
        };
        if let Some(list) = target {
            set_kv(list, &c.key, c.value.as_deref());
            n += 1;
        }
    }
    n
}

/// Datos de la petición que ve el script.
fn request_json(req: &Request) -> serde_json::Value {
    let headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .map(|h| (h.key.clone(), h.value.clone()))
        .collect();
    let body = match req.body.mode {
        crate::model::BodyMode::Raw => json!({"mode": "raw", "raw": req.body.raw}),
        crate::model::BodyMode::GraphQl => json!({"mode": "graphql", "graphql": {
            "query": req.body.graphql_query, "variables": req.body.graphql_variables}}),
        crate::model::BodyMode::UrlEncoded => json!({"mode": "urlencoded", "urlencoded": req.body.urlencoded
            .iter().filter(|k| k.enabled).map(|k| json!({"key": k.key, "value": k.value})).collect::<Vec<_>>()}),
        crate::model::BodyMode::FormData => json!({"mode": "formdata"}),
        crate::model::BodyMode::Binary => json!({"mode": "file"}),
        crate::model::BodyMode::None => json!({}),
    };
    json!({
        "name": req.name,
        "url": req.url,
        "method": req.method.as_str(),
        "headers": headers,
        "body": body,
    })
}

fn response_json(resp: &ResponseData) -> serde_json::Value {
    let cookies: Vec<(String, String)> = resp.cookies.iter().map(|c| (c.name.clone(), c.value.clone())).collect();
    json!({
        "code": resp.status,
        "status": resp.status_text,
        "time": resp.total_ms.round(),
        "size": resp.body.len(),
        "headers": resp.headers,
        "cookies": cookies,
        "body": resp.body_text(),
    })
}

#[derive(Deserialize)]
struct RawOut {
    tests: Vec<TestResult>,
    changes: Vec<RawChange>,
    logs: Vec<LogLine>,
    #[serde(rename = "headerOps")]
    header_ops: Vec<HeaderOp>,
    url: Option<String>,
    method: Option<String>,
    #[serde(default)]
    skip: bool,
}

#[derive(Deserialize)]
struct RawChange {
    scope: String,
    key: String,
    value: Option<String>,
}

fn js_error(ctx: &mut Context, e: boa_engine::JsError) -> String {
    match e.try_native(ctx) {
        Ok(native) => native.to_string(),
        Err(_) => e
            .as_opaque()
            .and_then(|v| v.to_string(ctx).ok())
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_else(|| e.to_string()),
    }
}

/// Corre el script previo a la petición.
pub fn run_pre_request(script: &str, req: &Request, vars: &VarSnapshot, iteration: usize) -> ScriptRun {
    run("pre", script, req, None, vars, iteration, None)
}

/// Como [`run_pre_request`], con `pm.sendRequest` disponible.
pub fn run_pre_request_with(
    script: &str,
    req: &Request,
    vars: &VarSnapshot,
    iteration: usize,
    sender: &Sender,
) -> ScriptRun {
    run("pre", script, req, None, vars, iteration, Some(sender))
}

/// Corre el script de pruebas con la respuesta recibida.
pub fn run_tests(script: &str, req: &Request, resp: &ResponseData, vars: &VarSnapshot, iteration: usize) -> ScriptRun {
    run("test", script, req, Some(resp), vars, iteration, None)
}

/// Como [`run_tests`], con `pm.sendRequest` disponible.
pub fn run_tests_with(
    script: &str,
    req: &Request,
    resp: &ResponseData,
    vars: &VarSnapshot,
    iteration: usize,
    sender: &Sender,
) -> ScriptRun {
    run("test", script, req, Some(resp), vars, iteration, Some(sender))
}

fn run(
    phase: &str,
    script: &str,
    req: &Request,
    resp: Option<&ResponseData>,
    vars: &VarSnapshot,
    iteration: usize,
    sender: Option<&Sender>,
) -> ScriptRun {
    let input = json!({
        "phase": phase,
        "iteration": iteration,
        "globals": enabled_pairs(&vars.globals),
        "collection": enabled_pairs(&vars.collection),
        "environment": vars.environment.as_deref().map(enabled_pairs).unwrap_or_default(),
        "hasEnvironment": vars.environment.is_some(),
        "environmentName": vars.environment_name,
        "locals": vars.locals,
        "data": vars.data,
        "request": request_json(req),
        "response": resp.map(response_json),
    });
    let mut ctx = Context::default();
    ctx.runtime_limits_mut().set_loop_iteration_limit(LOOP_LIMIT);
    ctx.runtime_limits_mut().set_recursion_limit(RECURSION_LIMIT);
    register_sender(&mut ctx, sender);

    let header = format!("var __INPUT = {};\n", serde_json::to_string(&input.to_string()).expect("json"));
    let mut out = ScriptRun::default();
    if let Err(e) = ctx.eval(Source::from_bytes(&format!("{header}{PRELUDE}"))) {
        out.error = Some(format!("Error interno de scripts: {}", js_error(&mut ctx, e)));
        return out;
    }
    let user_error = ctx
        .eval(Source::from_bytes(script))
        .and_then(|_| ctx.run_jobs())
        .err()
        .map(|e| js_error(&mut ctx, e));
    // __finish no corre código del usuario salvo los getters de `tests`.
    ctx.runtime_limits_mut().set_loop_iteration_limit(u64::MAX);
    let finished = ctx
        .eval(Source::from_bytes("__finish()"))
        .map_err(|e| js_error(&mut ctx, e))
        .and_then(|v| {
            v.as_string()
                .map(|s| s.to_std_string_escaped())
                .ok_or_else(|| "sin resultado".to_string())
        });
    match finished.and_then(|s| serde_json::from_str::<RawOut>(&s).map_err(|e| e.to_string())) {
        Ok(raw) => {
            out.tests = raw.tests;
            out.logs = raw.logs;
            out.url = raw.url;
            out.method = raw.method;
            out.header_ops = raw.header_ops;
            out.skip = raw.skip;
            out.changes = raw
                .changes
                .into_iter()
                .filter_map(|c| {
                    let scope = match c.scope.as_str() {
                        "globals" => VarTarget::Globals,
                        "collection" => VarTarget::Collection,
                        "environment" => VarTarget::Environment,
                        "local" => VarTarget::Local,
                        _ => return None,
                    };
                    Some(VarChange { scope, key: c.key, value: c.value })
                })
                .collect();
        }
        Err(e) => {
            if user_error.is_none() {
                out.error = Some(format!("Error interno de scripts: {e}"));
            }
        }
    }
    if let Some(e) = user_error {
        out.error = Some(e);
    }
    out
}

/// Un script corrido, con de dónde venía (colección, carpeta o petición).
#[derive(Clone, Debug)]
pub struct ScriptStep {
    pub source: String,
    pub run: ScriptRun,
}

/// Una petición HTTP completa: scripts previos, envío y pruebas.
#[derive(Clone, Debug)]
pub struct Exchange {
    /// La petición tal como se envió (después del script previo).
    pub request: Request,
    pub pre: Vec<ScriptStep>,
    pub response: Result<ResponseData, String>,
    pub tests: Vec<ScriptStep>,
    /// Cambios de variables para guardar (sin las locales), en orden.
    pub changes: Vec<VarChange>,
    pub warnings: Vec<String>,
    pub skipped: bool,
}

impl Exchange {
    pub fn has_scripts(&self) -> bool {
        !self.pre.is_empty() || !self.tests.is_empty()
    }

    pub fn test_results(&self) -> impl Iterator<Item = &TestResult> {
        self.pre.iter().chain(&self.tests).flat_map(|s| s.run.tests.iter())
    }

    pub fn passed(&self) -> usize {
        self.test_results().filter(|t| t.passed && !t.skipped).count()
    }

    /// Pruebas que fallaron más scripts que se cortaron por un error.
    pub fn failed(&self) -> usize {
        self.test_results().filter(|t| !t.passed).count() + self.script_errors().count()
    }

    pub fn script_errors(&self) -> impl Iterator<Item = (&str, &str)> {
        self.pre
            .iter()
            .chain(&self.tests)
            .filter_map(|s| s.run.error.as_deref().map(|e| (s.source.as_str(), e)))
    }

    pub fn logs(&self) -> impl Iterator<Item = &LogLine> {
        self.pre.iter().chain(&self.tests).flat_map(|s| s.run.logs.iter())
    }
}

fn record(vars: &mut VarSnapshot, run: &ScriptRun, changes: &mut Vec<VarChange>, warnings: &mut Vec<String>) {
    for w in vars.apply(&run.changes) {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    changes.extend(run.changes.iter().filter(|c| c.scope != VarTarget::Local).cloned());
}

/// Envía una petición HTTP corriendo antes y después los scripts de la
/// colección, de sus carpetas (`parents`, de afuera hacia adentro) y de la
/// propia petición. `vars` queda con los valores que guardaron los scripts.
pub async fn execute(
    client: &crate::http::HttpClient,
    req: &Request,
    auth: &crate::model::Auth,
    parents: &[(String, crate::model::Scripts)],
    vars: &mut VarSnapshot,
    iteration: usize,
) -> Exchange {
    let mut sources: Vec<(String, &crate::model::Scripts)> =
        parents.iter().map(|(n, s)| (n.clone(), s)).collect();
    sources.push(("petición".to_string(), &req.scripts));
    let sender = http_sender(client);

    let mut ex = Exchange {
        request: req.clone(),
        pre: Vec::new(),
        response: Err(String::new()),
        tests: Vec::new(),
        changes: Vec::new(),
        warnings: Vec::new(),
        skipped: false,
    };
    for (source, sc) in &sources {
        if sc.pre_request.trim().is_empty() {
            continue;
        }
        let run = run_pre_request_with(&sc.pre_request, &ex.request, vars, iteration, &sender);
        record(vars, &run, &mut ex.changes, &mut ex.warnings);
        run.apply_to_request(&mut ex.request);
        let failed = run.error.clone();
        let skip = run.skip;
        ex.pre.push(ScriptStep { source: source.clone(), run });
        if let Some(e) = failed {
            ex.response = Err(format!("No se envió: el script previo de la {source} falló ({e})"));
            return ex;
        }
        if skip {
            ex.skipped = true;
            ex.response = Err("El script previo pidió saltear esta petición".into());
            return ex;
        }
    }

    let scope = vars.scope();
    ex.response = client.send(&ex.request, Some(auth), &scope).await.map_err(|e| e.to_string());

    if let Ok(resp) = &ex.response {
        for (source, sc) in &sources {
            if sc.tests.trim().is_empty() {
                continue;
            }
            let run = run_tests_with(&sc.tests, &ex.request, resp, vars, iteration, &sender);
            record(vars, &run, &mut ex.changes, &mut ex.warnings);
            ex.tests.push(ScriptStep { source: source.clone(), run });
        }
    }
    ex
}

/// Lee un archivo de datos para iterar una colección: un arreglo JSON de
/// objetos o un CSV con encabezados en la primera línea.
pub fn parse_iteration_data(text: &str) -> Result<Vec<Vec<(String, String)>>, String> {
    let t = text.trim_start_matches('\u{feff}').trim();
    if t.starts_with('[') {
        let v: serde_json::Value = serde_json::from_str(t).map_err(|e| format!("JSON inválido: {e}"))?;
        let rows = v.as_array().ok_or("se esperaba un arreglo de objetos")?;
        return rows
            .iter()
            .map(|r| {
                let o = r.as_object().ok_or("cada elemento tiene que ser un objeto")?;
                Ok(o.iter()
                    .map(|(k, v)| {
                        let s = match v {
                            serde_json::Value::String(s) => s.clone(),
                            serde_json::Value::Null => String::new(),
                            other => other.to_string(),
                        };
                        (k.clone(), s)
                    })
                    .collect())
            })
            .collect();
    }
    let mut lines = csv_records(t).into_iter();
    let header = lines.next().ok_or("el archivo está vacío")?;
    Ok(lines
        .filter(|r| !(r.len() == 1 && r[0].is_empty()))
        .map(|r| header.iter().cloned().zip(r.into_iter().chain(std::iter::repeat(String::new()))).collect())
        .collect())
}

/// CSV simple con comillas dobles (admite comas y saltos de línea dentro de comillas).
fn csv_records(text: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => quoted = true,
            (false, ',') => row.push(std::mem::take(&mut field)),
            (false, '\r') => {}
            (false, '\n') => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::SentRequest;
    use crate::model::{Environment, Method};

    fn resp(status: u16, body: &str) -> ResponseData {
        ResponseData {
            status,
            status_text: "OK".into(),
            http_version: "HTTP/1.1".into(),
            final_url: "http://x/".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            cookies: vec![],
            body: body.as_bytes().to_vec(),
            ttfb_ms: 10.0,
            total_ms: 42.0,
            timing: None,
            sent: SentRequest { method: "GET".into(), url: "http://x/".into(), headers: vec![] },
        }
    }

    fn snap() -> VarSnapshot {
        VarSnapshot {
            environment: Some(vec![KeyValue::new("base", "http://localhost")]),
            environment_name: "Local".into(),
            ..Default::default()
        }
    }

    #[test]
    fn tests_pass_and_fail() {
        let req = Request::new(Method::Get, "{{base}}/users");
        let script = r#"
            pm.test("estado 200", function () { pm.response.to.have.status(200); });
            pm.test("tiene id", () => { pm.expect(pm.response.json()).to.have.property('id', 7); });
            pm.test("nombre", () => { pm.expect(pm.response.json().name).to.eql('Ana'); });
            pm.test("rápido", () => { pm.expect(pm.response.responseTime).to.be.below(500); });
            pm.test("header", () => { pm.response.to.have.header('content-type'); });
            pm.test("lista", () => { pm.expect([1, 2, 3]).to.include(2).and.have.lengthOf(3); });
            pm.test("negación", () => { pm.expect('abc').to.not.equal('x'); });
        "#;
        let r = run_tests(script, &req, &resp(200, r#"{"id":7,"name":"Luis"}"#), &snap(), 0);
        assert_eq!(r.error, None);
        assert_eq!(r.tests.len(), 7);
        assert_eq!(r.failed(), 1, "{:?}", r.tests);
        let bad = r.tests.iter().find(|t| !t.passed).unwrap();
        assert_eq!(bad.name, "nombre");
        assert!(bad.error.as_deref().unwrap().contains("'Ana'"));
    }

    #[test]
    fn variables_chain() {
        let req = Request::new(Method::Post, "{{base}}/login");
        let script = r#"
            const data = pm.response.json();
            pm.environment.set("token", data.token);
            pm.collectionVariables.set("n", 3);
            pm.globals.unset("viejo");
            console.log("token", data.token);
        "#;
        let mut vars = snap();
        vars.globals.push(KeyValue::new("viejo", "1"));
        let r = run_tests(script, &req, &resp(200, r#"{"token":"abc"}"#), &vars, 0);
        assert_eq!(r.error, None);
        assert_eq!(r.changes.len(), 3);
        assert_eq!(r.logs[0].text, "token abc");
        vars.apply(&r.changes);
        let scope = vars.scope();
        assert_eq!(scope.resolve("{{token}}-{{n}}"), "abc-3");
        assert!(vars.globals.is_empty());

        let mut ws = Workspace::default();
        let env = Environment::new("Local");
        ws.active_environment = Some(env.id);
        ws.environments.push(env);
        assert_eq!(apply_to_workspace(&mut ws, None, &r.changes), 2);
        assert_eq!(ws.active_env().unwrap().variables[0].value, "abc");
    }

    #[test]
    fn pre_request_edits_request() {
        let mut req = Request::new(Method::Get, "http://localhost/a");
        req.headers.push(KeyValue::new("X-Old", "1"));
        let script = r#"
            pm.variables.set("ts", "123");
            pm.request.headers.add({ key: "X-Trace", value: pm.variables.get("ts") });
            pm.request.headers.upsert({ key: "X-Old", value: "2" });
            pm.request.url = pm.request.url.toString() + "?q=1";
            pm.request.method = "post";
        "#;
        let r = run_pre_request(script, &req, &snap(), 0);
        assert_eq!(r.error, None);
        r.apply_to_request(&mut req);
        assert_eq!(req.url, "http://localhost/a?q=1");
        assert_eq!(req.params.len(), 1);
        assert_eq!(req.method, Method::Post);
        assert_eq!(req.headers.iter().find(|h| h.key == "X-Old").unwrap().value, "2");
        assert_eq!(req.headers.iter().find(|h| h.key == "X-Trace").unwrap().value, "123");
    }

    #[test]
    fn errors_and_limits() {
        let req = Request::new(Method::Get, "http://x");
        let r = run_tests("pm.test('a', () => {}); throw new Error('boom');", &req, &resp(200, "{}"), &snap(), 0);
        assert_eq!(r.tests.len(), 1);
        assert!(r.error.unwrap().contains("boom"));

        let r = run_pre_request("while (true) {}", &req, &snap(), 0);
        assert!(r.error.is_some());

        let r = run_pre_request("let x = ;", &req, &snap(), 0);
        assert!(r.error.unwrap().to_lowercase().contains("syntax"));
    }

    #[test]
    fn iteration_data() {
        let rows = parse_iteration_data("id,nombre\n1,\"Ana, la primera\"\n2,Luis\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1], ("nombre".to_string(), "Ana, la primera".to_string()));
        let rows = parse_iteration_data(r#"[{"id": 1, "ok": true}]"#).unwrap();
        assert_eq!(rows[0], vec![("id".into(), "1".into()), ("ok".into(), "true".into())]);

        let mut vars = snap();
        vars.data = rows[0].clone();
        let req = Request::new(Method::Get, "http://x");
        let r = run_pre_request("pm.variables.set('x', pm.iterationData.get('id') + '-' + pm.info.iteration)", &req, &vars, 2);
        assert_eq!(r.error, None);
        assert_eq!(r.changes[0].value.as_deref(), Some("1-2"));
        assert_eq!(vars.scope().resolve("{{id}}"), "1");
    }

    #[test]
    fn legacy_api() {
        let req = Request::new(Method::Get, "http://x");
        let script = r#"
            tests["Status code is 200"] = responseCode.code === 200;
            var j = JSON.parse(responseBody);
            pm.environment.set("id", j.id);
        "#;
        let r = run_tests(script, &req, &resp(200, r#"{"id":5}"#), &snap(), 0);
        assert_eq!(r.error, None);
        assert_eq!(r.passed(), 1);
        assert_eq!(r.changes[0].value.as_deref(), Some("5"));
    }

    #[test]
    fn send_request_callback_and_promise() {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let seen2 = seen.clone();
        let sender: Sender = Arc::new(move |r: Request| {
            seen2.lock().unwrap().push(r.clone());
            if r.url.contains("falla") {
                Err("conexión rechazada".into())
            } else {
                Ok(resp(201, r#"{"token":"t-9"}"#))
            }
        });
        let req = Request::new(Method::Get, "http://x");
        let script = r#"
            pm.sendRequest({
                url: '{{base}}/login', method: 'post',
                header: { 'X-Uno': '1' },
                body: { mode: 'raw', raw: JSON.stringify({u: 'ana'}), options: { raw: { language: 'json' } } }
            }, function (err, res) {
                pm.test('login', function () { pm.expect(err).to.eql(null); res.to.have.status(201); });
                pm.environment.set('token', res.json().token);
            });
            pm.sendRequest('{{base}}/falla', function (err, res) {
                pm.test('error', function () { pm.expect(err.message).to.include('rechazada'); pm.expect(res).to.eql(null); });
            });
            pm.sendRequest('{{base}}/otra').then(function (res) { pm.variables.set('p', res.code); });
        "#;
        let r = run_pre_request_with(script, &req, &snap(), 0, &sender);
        assert_eq!(r.error, None, "{:?}", r.logs);
        assert_eq!(r.passed(), 2, "{:?}", r.tests);
        assert!(r.changes.iter().any(|c| c.key == "token" && c.value.as_deref() == Some("t-9")));
        assert!(r.changes.iter().any(|c| c.key == "p" && c.value.as_deref() == Some("201")));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].url, "http://localhost/login");
        assert_eq!(seen[0].method, Method::Post);
        assert_eq!(seen[0].body.raw, r#"{"u":"ana"}"#);
        assert!(seen[0].headers.iter().any(|h| h.key == "X-Uno" && h.value == "1"));
        assert!(seen[0].headers.iter().any(|h| h.key == "Content-Type" && h.value == "application/json"));
    }

    #[test]
    fn send_request_without_sender_reports_error() {
        let req = Request::new(Method::Get, "http://x");
        let r = run_pre_request(
            "pm.sendRequest('http://y', function (err) { pm.test('sin envío', function () { pm.expect(err).to.not.eql(null); }); });",
            &req,
            &snap(),
            0,
        );
        assert_eq!(r.error, None);
        assert_eq!(r.passed(), 1);
    }
}
