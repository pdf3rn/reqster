//! Request scripts with the `rq` API, run in a JavaScript engine written
//! in Rust (Boa). The pre-request script can change variables, the URL, the
//! method and the headers; the tests script reads the response, registers
//! tests with `rq.test` and can save values in variables to chain requests.

use boa_engine::{Context, Source};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::http::ResponseData;
use crate::model::{KeyValue, Request, Workspace};
use crate::vars::VarScope;

const PRELUDE: &str = include_str!("script_prelude.js");

/// Libraries a script can load with `require`. They ship inside the binary
/// and are only parsed when a script asks for them.
const MODULES: &[(&str, &str)] = &[
    ("crypto-js", include_str!("../js/crypto-js.js")),
    ("lodash", include_str!("../js/lodash.min.js")),
    ("moment", include_str!("../js/moment.min.js")),
    ("tv4", include_str!("../js/tv4.js")),
];

/// Names `require` understands: the bundled libraries plus the small ones
/// written in the prelude.
pub const MODULE_NAMES: &[&str] = &["atob", "btoa", "crypto-js", "lodash", "moment", "tv4", "uuid"];

fn register_modules(ctx: &mut Context) {
    use boa_engine::{JsString, JsValue, NativeFunction};
    fn load(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
        let name = args
            .first()
            .map(|a| a.to_string(ctx))
            .transpose()?
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_default();
        Ok(MODULES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, src)| JsValue::from(JsString::from(*src)))
            .unwrap_or_else(JsValue::undefined))
    }
    let native = NativeFunction::from_fn_ptr(load);
    let _ = ctx.register_global_callable(JsString::from("__loadModule"), 1, native);
    fn random32(_: &JsValue, _: &[JsValue], _: &mut Context) -> boa_engine::JsResult<JsValue> {
        Ok(JsValue::from(uuid::Uuid::new_v4().as_u128() as u32))
    }
    let _ = ctx.register_global_callable(JsString::from("__random32"), 0, NativeFunction::from_fn_ptr(random32));
}
/// Stops infinite loops without hanging the app.
const LOOP_LIMIT: u64 = 5_000_000;
const RECURSION_LIMIT: usize = 400;
/// How many times a script can call `rq.sendRequest`.
const SEND_LIMIT: u32 = 50;

/// Sends a request made by `rq.sendRequest` and waits for the response.
/// Built by [`execute`] with the app's HTTP client.
pub type Sender = std::sync::Arc<dyn Fn(Request) -> Result<ResponseData, String> + Send + Sync>;

/// Builds a [`Sender`] that uses the given client. Variables already come
/// replaced from the script, so they are not resolved again.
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

/// Waits on a future from synchronous code (the script engine).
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
            // Single threaded runtime: cannot block here, so a separate thread is used.
            std::thread::scope(|sc| {
                sc.spawn(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("runtime")
                        .block_on(fut)
                })
                .join()
                .expect("rq.sendRequest thread")
            })
        }
        Err(_) => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(fut),
    }
}

/// What the script sends in `rq.sendRequest`, with variables already replaced.
#[derive(Deserialize)]
struct SendSpec {
    url: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    /// "raw", "urlencoded" or empty.
    #[serde(default)]
    mode: String,
    #[serde(default)]
    raw: String,
    #[serde(default)]
    urlencoded: Vec<(String, String)>,
}

fn spec_to_request(spec: SendSpec) -> Request {
    let mut req = Request {
        name: "rq.sendRequest".into(),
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
            // With no declared type it is sent as text (unless the script sets Content-Type).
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
            return reply(json!({"err": crate::t!("rq.sendRequest is not available here")}));
        };
        if count.get() >= SEND_LIMIT {
            return reply(json!({"err": crate::t!("a script can use rq.sendRequest up to {n} times", n = SEND_LIMIT)}));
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
            Err(e) => return reply(json!({"err": crate::t!("invalid request: {e}", e = e)})),
        };
        if spec.url.trim().is_empty() {
            return reply(json!({"err": crate::t!("the URL is missing")}));
        }
        match sender(spec_to_request(spec)) {
            Ok(resp) => reply(json!({"ok": response_json(&resp)})),
            Err(e) => reply(json!({"err": e})),
        }
    };
    // SAFETY: the closure captures no values from Boa's garbage collector
    // (only a Rust Arc and a counter).
    let native = unsafe { NativeFunction::from_closure(f) };
    let _ = ctx.register_global_callable(JsString::from("__sendNative"), 1, native);
}

/// Scope where a script saved or removed a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VarTarget {
    Globals,
    Collection,
    Environment,
    /// `rq.variables.set`: only lasts for this run.
    Local,
}

impl VarTarget {
    pub fn label(self) -> &'static str {
        match self {
            VarTarget::Globals => crate::t!("globals"),
            VarTarget::Collection => crate::t!("collection"),
            VarTarget::Environment => crate::t!("environment"),
            VarTarget::Local => crate::t!("locals"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VarChange {
    pub scope: VarTarget,
    pub key: String,
    /// `None` when it was removed.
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

/// What a script left behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScriptRun {
    pub tests: Vec<TestResult>,
    pub changes: Vec<VarChange>,
    pub logs: Vec<LogLine>,
    /// Error that stopped the script (syntax or uncaught).
    pub error: Option<String>,
    /// The pre-request script asked not to send the request.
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

    /// Applies the pre-request script changes to the request.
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

/// Copy of the variables a script sees. It is updated with what the scripts
/// save, so a collection run chains values.
#[derive(Clone, Debug, Default)]
pub struct VarSnapshot {
    pub globals: Vec<KeyValue>,
    pub collection: Vec<KeyValue>,
    /// Variables of the request's folders, outer first. Scripts can read
    /// them but not change them.
    pub folders: Vec<KeyValue>,
    /// Shared variables of the active environment; `None` if there is no
    /// active environment.
    pub environment: Option<Vec<KeyValue>>,
    /// Variables of the active environment for this collection.
    pub env_section: Vec<KeyValue>,
    pub environment_name: String,
    /// Row of the data file for the current iteration (`rq.iterationData`).
    pub data: Vec<(String, String)>,
    pub locals: Vec<(String, String)>,
}

fn enabled_pairs(kvs: &[KeyValue]) -> Vec<(String, String)> {
    kvs.iter()
        .filter(|k| k.enabled && !k.key.is_empty())
        .map(|k| (k.key.clone(), k.value.clone()))
        .collect()
}

use crate::model::set_kv;

impl VarSnapshot {
    pub fn from_workspace(ws: &Workspace, collection: Option<uuid::Uuid>) -> Self {
        let env = ws.active_env();
        Self {
            globals: ws.globals.clone(),
            collection: collection
                .and_then(|id| ws.collection(id))
                .map(|c| c.variables.clone())
                .unwrap_or_default(),
            folders: Vec::new(),
            environment: env.map(|e| e.variables.clone()),
            env_section: env.zip(collection).and_then(|(e, c)| e.section(c)).cloned().unwrap_or_default(),
            environment_name: env.map(|e| e.name.clone()).unwrap_or_default(),
            data: Vec::new(),
            locals: Vec::new(),
        }
    }

    /// Same, with the variables of the folders that hold `item`.
    pub fn for_item(ws: &Workspace, collection: Option<uuid::Uuid>, item: uuid::Uuid) -> Self {
        let mut s = Self::from_workspace(ws, collection);
        s.folders = collection.and_then(|id| ws.collection(id)).map(|c| c.folder_variables(item)).unwrap_or_default();
        s
    }

    /// Scope to resolve `{{var}}`: vault, globals < environment (shared,
    /// then for the collection) < collection < folders < iteration data <
    /// locals.
    pub fn scope(&self) -> VarScope {
        let mut s = VarScope::new().with_vault().layer(&self.globals);
        if let Some(env) = &self.environment {
            s = s.layer(env).layer(&self.env_section);
        }
        s = s.layer(&self.collection).layer(&self.folders);
        for (k, v) in self.data.iter().chain(&self.locals) {
            s.set(k.clone(), v.clone());
        }
        s
    }

    /// Applies the changes. Returns warnings to show (for example, when it
    /// saved to the environment with no active environment).
    pub fn apply(&mut self, changes: &[VarChange]) -> Vec<String> {
        let mut warnings = Vec::new();
        for c in changes {
            match c.scope {
                VarTarget::Globals => set_kv(&mut self.globals, &c.key, c.value.as_deref()),
                VarTarget::Collection => set_kv(&mut self.collection, &c.key, c.value.as_deref()),
                VarTarget::Environment => match &mut self.environment {
                    Some(env) => {
                        let in_section = self.env_section.iter().any(|k| k.key == c.key);
                        if in_section || !env.iter().any(|k| k.key == c.key) {
                            set_kv(&mut self.env_section, &c.key, c.value.as_deref());
                        } else {
                            set_kv(env, &c.key, c.value.as_deref());
                        }
                    }
                    None => {
                        let w = crate::t!(
                            "There is no active environment, so '{key}' was not saved in the environment.",
                            key = c.key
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

/// Saves in the workspace the variable changes a script left (locals are
/// not saved). Returns how many were applied.
pub fn apply_to_workspace(ws: &mut Workspace, collection: Option<uuid::Uuid>, changes: &[VarChange]) -> usize {
    let mut n = 0;
    for c in changes {
        if c.scope == VarTarget::Environment {
            let id = ws.active_environment;
            if let Some(e) = id.and_then(|id| ws.environments.iter_mut().find(|e| e.id == id)) {
                e.set_for(collection, &c.key, c.value.as_deref());
                n += 1;
            }
            continue;
        }
        let target: Option<&mut Vec<KeyValue>> = match c.scope {
            VarTarget::Globals => Some(&mut ws.globals),
            VarTarget::Collection => collection
                .and_then(|id| ws.collection_mut(id))
                .map(|c| &mut c.variables),
            VarTarget::Environment | VarTarget::Local => None,
        };
        if let Some(list) = target {
            set_kv(list, &c.key, c.value.as_deref());
            n += 1;
        }
    }
    n
}

/// Request data the script sees.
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

/// Runs the pre-request script.
pub fn run_pre_request(script: &str, req: &Request, vars: &VarSnapshot, iteration: usize) -> ScriptRun {
    run("pre", script, req, None, vars, iteration, None)
}

/// Like [`run_pre_request`], with `rq.sendRequest` available.
pub fn run_pre_request_with(
    script: &str,
    req: &Request,
    vars: &VarSnapshot,
    iteration: usize,
    sender: &Sender,
) -> ScriptRun {
    run("pre", script, req, None, vars, iteration, Some(sender))
}

/// Runs the tests script with the received response.
pub fn run_tests(script: &str, req: &Request, resp: &ResponseData, vars: &VarSnapshot, iteration: usize) -> ScriptRun {
    run("test", script, req, Some(resp), vars, iteration, None)
}

/// Like [`run_tests`], with `rq.sendRequest` available.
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

/// Stack for the script thread. The bundled libraries are large files and
/// the parser needs more room than a default thread has.
const SCRIPT_STACK: usize = 64 * 1024 * 1024;

fn run(
    phase: &str,
    script: &str,
    req: &Request,
    resp: Option<&ResponseData>,
    vars: &VarSnapshot,
    iteration: usize,
    sender: Option<&Sender>,
) -> ScriptRun {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("script".into())
            .stack_size(SCRIPT_STACK)
            .spawn_scoped(scope, || run_here(phase, script, req, resp, vars, iteration, sender))
            .ok()
            .and_then(|h| h.join().ok())
            .unwrap_or_else(|| ScriptRun {
                error: Some(crate::t!("The script stopped unexpectedly.").to_string()),
                ..Default::default()
            })
    })
}

fn run_here(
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
        "environment": vars
            .environment
            .as_deref()
            .map(|env| {
                let mut all = enabled_pairs(env);
                for (k, v) in enabled_pairs(&vars.env_section) {
                    all.retain(|(x, _)| x != &k);
                    all.push((k, v));
                }
                all
            })
            .unwrap_or_default(),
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
    register_modules(&mut ctx);

    let header = format!("var __INPUT = {};\n", serde_json::to_string(&input.to_string()).expect("json"));
    let mut out = ScriptRun::default();
    if let Err(e) = ctx.eval(Source::from_bytes(&format!("{header}{PRELUDE}"))) {
        out.error = Some(crate::t!("Internal script error: {e}", e = js_error(&mut ctx, e)));
        return out;
    }
    let user_error = ctx
        .eval(Source::from_bytes(script))
        .and_then(|_| ctx.run_jobs())
        .err()
        .map(|e| js_error(&mut ctx, e));
    // __finish runs no user code except the getters of `tests`.
    ctx.runtime_limits_mut().set_loop_iteration_limit(u64::MAX);
    let finished = ctx
        .eval(Source::from_bytes("__finish()"))
        .map_err(|e| js_error(&mut ctx, e))
        .and_then(|v| {
            v.as_string()
                .map(|s| s.to_std_string_escaped())
                .ok_or_else(|| crate::t!("no result").to_string())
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
                out.error = Some(crate::t!("Internal script error: {e}", e = e));
            }
        }
    }
    if let Some(e) = user_error {
        out.error = Some(e);
    }
    out
}

/// A script that ran, with where it came from (collection, folder or request).
#[derive(Clone, Debug)]
pub struct ScriptStep {
    pub source: String,
    pub run: ScriptRun,
}

/// A full HTTP request: pre-request scripts, send and tests.
#[derive(Clone, Debug)]
pub struct Exchange {
    /// The request as it was sent (after the pre-request script).
    pub request: Request,
    pub pre: Vec<ScriptStep>,
    pub response: Result<ResponseData, String>,
    pub tests: Vec<ScriptStep>,
    /// Variable changes to save (without the locals), in order.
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

    /// Tests that failed plus scripts that stopped with an error.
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

/// Sends an HTTP request running the scripts of the collection, its folders
/// (`parents`, from the outside in) and the request itself before and after.
/// `vars` ends up with the values the scripts saved.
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
    sources.push((crate::t!("request").to_string(), &req.scripts));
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
            ex.response = Err(crate::t!("Not sent: the pre-request script of the {source} failed ({e})", source = source, e = e));
            return ex;
        }
        if skip {
            ex.skipped = true;
            ex.response = Err(crate::t!("The pre-request script asked to skip this request").into());
            return ex;
        }
    }

    let scope = vars.scope();
    ex.response = match client.for_request(&ex.request.settings) {
        Ok(c) => c.send(&ex.request, Some(auth), &scope).await.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };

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

/// Reads a data file to iterate a collection: a JSON array of objects or a
/// CSV with headers on the first line.
pub fn parse_iteration_data(text: &str) -> Result<Vec<Vec<(String, String)>>, String> {
    let t = text.trim_start_matches('\u{feff}').trim();
    if t.starts_with('[') {
        let v: serde_json::Value = serde_json::from_str(t).map_err(|e| crate::t!("Invalid JSON: {e}", e = e))?;
        let rows = v.as_array().ok_or(crate::t!("an array of objects was expected"))?;
        return rows
            .iter()
            .map(|r| {
                let o = r.as_object().ok_or(crate::t!("every element has to be an object"))?;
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
    let header = lines.next().ok_or(crate::t!("the file is empty"))?;
    Ok(lines
        .filter(|r| !(r.len() == 1 && r[0].is_empty()))
        .map(|r| header.iter().cloned().zip(r.into_iter().chain(std::iter::repeat(String::new()))).collect())
        .collect())
}

/// Simple CSV with double quotes (allows commas and line breaks inside quotes).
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
            sent: SentRequest { method: "GET".into(), url: "http://x/".into(), ..Default::default() },
            ..Default::default()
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
            rq.test("status 200", function () { rq.response.to.have.status(200); });
            rq.test("has id", () => { rq.expect(rq.response.json()).to.have.property('id', 7); });
            rq.test("name", () => { rq.expect(rq.response.json().name).to.eql('Ana'); });
            rq.test("fast", () => { rq.expect(rq.response.responseTime).to.be.below(500); });
            rq.test("header", () => { rq.response.to.have.header('content-type'); });
            rq.test("list", () => { rq.expect([1, 2, 3]).to.include(2).and.have.lengthOf(3); });
            rq.test("negation", () => { rq.expect('abc').to.not.equal('x'); });
        "#;
        let r = run_tests(script, &req, &resp(200, r#"{"id":7,"name":"Luis"}"#), &snap(), 0);
        assert_eq!(r.error, None);
        assert_eq!(r.tests.len(), 7);
        assert_eq!(r.failed(), 1, "{:?}", r.tests);
        let bad = r.tests.iter().find(|t| !t.passed).unwrap();
        assert_eq!(bad.name, "name");
        assert!(bad.error.as_deref().unwrap().contains("'Ana'"));
    }

    #[test]
    fn bundled_libraries_load_with_require() {
        let req = Request::new(Method::Get, "{{base}}/users");
        let script = r#"
            var CJ = require('crypto-js');
            rq.test("hmac", () => {
                rq.expect(CJ.HmacSHA256('hello', 'key').toString()).to.eql('9307b3b915efb5171ff14d8cb55fbcc798c6c0ef1456d66ded1a6aa723a58b7b');
            });
            rq.test("md5 global", () => { rq.expect(CryptoJS.MD5('abc').toString()).to.eql('900150983cd24fb0d6963f7d28e17f72'); });
            rq.test("base64", () => {
                rq.expect(CJ.enc.Base64.stringify(CJ.enc.Utf8.parse('hi'))).to.eql('aGk=');
                rq.expect(btoa('hi')).to.eql('aGk=');
                rq.expect(atob('aGk=')).to.eql('hi');
            });
            rq.test("aes round trip", () => {
                var enc = CJ.AES.encrypt('secret', 'pass').toString();
                rq.expect(CJ.AES.decrypt(enc, 'pass').toString(CJ.enc.Utf8)).to.eql('secret');
            });
            rq.test("lodash", () => {
                var _l = require('lodash');
                rq.expect(_l.chunk([1, 2, 3], 2)).to.eql([[1, 2], [3]]);
                rq.expect(_.get({ a: { b: 3 } }, 'a.b')).to.eql(3);
            });
            rq.test("moment", () => {
                rq.expect(require('moment').utc('2024-01-02').add(1, 'day').format('YYYY-MM-DD')).to.eql('2024-01-03');
            });
            rq.test("tv4", () => {
                rq.expect(tv4.validate({ id: 1 }, { type: 'object', required: ['id'] })).to.be.true;
            });
            rq.test("uuid", () => { rq.expect(require('uuid').v4()).to.match(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/); });
            rq.test("missing", () => { require('left-pad'); });
        "#;
        let r = run_tests(script, &req, &resp(200, "{}"), &snap(), 0);
        assert_eq!(r.error, None);
        let failed: Vec<_> = r.tests.iter().filter(|t| !t.passed).map(|t| (&t.name, &t.error)).collect();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(failed[0].0, "missing");
        assert!(failed[0].1.as_deref().unwrap().contains("Cannot find module"));
    }

    #[test]
    fn variables_chain() {
        let req = Request::new(Method::Post, "{{base}}/login");
        let script = r#"
            const data = rq.response.json();
            rq.environment.set("token", data.token);
            rq.collectionVariables.set("n", 3);
            rq.globals.unset("old");
            console.log("token", data.token);
        "#;
        let mut vars = snap();
        vars.globals.push(KeyValue::new("old", "1"));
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
            rq.variables.set("ts", "123");
            rq.request.headers.add({ key: "X-Trace", value: rq.variables.get("ts") });
            rq.request.headers.upsert({ key: "X-Old", value: "2" });
            rq.request.url = rq.request.url.toString() + "?q=1";
            rq.request.method = "post";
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
        let r = run_tests("rq.test('a', () => {}); throw new Error('boom');", &req, &resp(200, "{}"), &snap(), 0);
        assert_eq!(r.tests.len(), 1);
        assert!(r.error.unwrap().contains("boom"));

        let r = run_pre_request("while (true) {}", &req, &snap(), 0);
        assert!(r.error.is_some());

        let r = run_pre_request("let x = ;", &req, &snap(), 0);
        assert!(r.error.unwrap().to_lowercase().contains("syntax"));
    }

    #[test]
    fn iteration_data() {
        let rows = parse_iteration_data("id,name\n1,\"Ana, the first\"\n2,Luis\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1], ("name".to_string(), "Ana, the first".to_string()));
        let rows = parse_iteration_data(r#"[{"id": 1, "ok": true}]"#).unwrap();
        assert_eq!(rows[0], vec![("id".into(), "1".into()), ("ok".into(), "true".into())]);

        let mut vars = snap();
        vars.data = rows[0].clone();
        let req = Request::new(Method::Get, "http://x");
        let r = run_pre_request("rq.variables.set('x', rq.iterationData.get('id') + '-' + rq.info.iteration)", &req, &vars, 2);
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
            rq.environment.set("id", j.id);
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
            if r.url.contains("fails") {
                Err("connection refused".into())
            } else {
                Ok(resp(201, r#"{"token":"t-9"}"#))
            }
        });
        let req = Request::new(Method::Get, "http://x");
        let script = r#"
            rq.sendRequest({
                url: '{{base}}/login', method: 'post',
                header: { 'X-One': '1' },
                body: { mode: 'raw', raw: JSON.stringify({u: 'ana'}), options: { raw: { language: 'json' } } }
            }, function (err, res) {
                rq.test('login', function () { rq.expect(err).to.eql(null); res.to.have.status(201); });
                rq.environment.set('token', res.json().token);
            });
            rq.sendRequest('{{base}}/fails', function (err, res) {
                rq.test('error', function () { rq.expect(err.message).to.include('refused'); rq.expect(res).to.eql(null); });
            });
            rq.sendRequest('{{base}}/other').then(function (res) { rq.variables.set('p', res.code); });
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
        assert!(seen[0].headers.iter().any(|h| h.key == "X-One" && h.value == "1"));
        assert!(seen[0].headers.iter().any(|h| h.key == "Content-Type" && h.value == "application/json"));
    }

    #[test]
    fn send_request_without_sender_reports_error() {
        let req = Request::new(Method::Get, "http://x");
        let r = run_pre_request(
            "rq.sendRequest('http://y', function (err) { rq.test('no sender', function () { rq.expect(err).to.not.eql(null); }); });",
            &req,
            &snap(),
            0,
        );
        assert_eq!(r.error, None);
        assert_eq!(r.passed(), 1);
    }
}
