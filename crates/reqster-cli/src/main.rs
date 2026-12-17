//! reqster-cli: send HTTP, WebSocket and gRPC requests, and run
//! collections from the terminal.

use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use reqster_core::{
    codegen, curl, grpc, interchange, mqtt, script, socketio, sse, store, ws, BodyMode, Collection, HttpClient, KeyValue, Method,
    RawLang, Request, RequestKind, ResponseData, Settings, VarScope, t,
};

#[derive(Parser)]
#[command(name = "reqster-cli", version, about = "Reqster API client (command line)")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
    /// Timeout per request, in seconds
    #[arg(long, global = true, default_value_t = 30)]
    timeout: u64,
    /// Do not verify TLS certificates
    #[arg(short = 'k', long, global = true)]
    insecure: bool,
    /// HTTP proxy (http://host:port). Without it the system proxy is used
    #[arg(long, global = true, default_value = "")]
    proxy: String,
}

#[derive(Subcommand)]
enum Cmd {
    /// Send a request
    Send {
        /// URL (supports {{variables}})
        url: String,
        #[arg(short = 'X', long, default_value = "GET")]
        method: String,
        /// Header "Key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Raw body
        #[arg(short = 'd', long = "data")]
        data: Option<String>,
        /// Environment in JSON for the variables
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        /// Single variable key=value (can be repeated)
        #[arg(long = "var")]
        vars: Vec<String>,
        /// Also show the response headers
        #[arg(short = 'i', long)]
        include: bool,
        /// Pre-request script in JavaScript (rq API)
        #[arg(long = "pre-script", value_name = "FILE")]
        pre_script: Option<String>,
        /// Tests script in JavaScript (rq API)
        #[arg(long = "test-script", value_name = "FILE")]
        test_script: Option<String>,
    },
    /// Show the code to repeat a request in another language
    Code {
        /// URL (supports {{variables}})
        url: String,
        /// Language: curl, wget, httpie, powershell, fetch, axios, python,
        /// python-http-client, go, rust, java, kotlin, csharp, php, ruby or swift
        #[arg(short = 'l', long, default_value = "curl")]
        lang: String,
        #[arg(short = 'X', long, default_value = "GET")]
        method: String,
        /// Header "Key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Raw body
        #[arg(short = 'd', long = "data")]
        data: Option<String>,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Run a cURL command
    Curl {
        command: String,
        #[arg(short = 'i', long)]
        include: bool,
    },
    /// Open a WebSocket, send messages and show what arrives
    Ws {
        /// ws:// or wss:// URL (supports {{variables}})
        url: String,
        /// Header "Key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Text message to send on connect (can be repeated)
        #[arg(short = 'm', long = "message")]
        messages: Vec<String>,
        /// Seconds to wait for messages after sending (0 = until the server closes)
        #[arg(short = 'w', long, default_value_t = 2)]
        wait: u64,
        /// Read messages from standard input, one per line
        #[arg(short = 'i', long)]
        interactive: bool,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Connect to a Socket.IO server, emit events and show what arrives
    #[command(name = "socketio")]
    SocketIo {
        /// http:// or https:// URL; its path is the namespace (supports {{variables}})
        url: String,
        /// Header "Key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Event name for the messages
        #[arg(short = 'E', long, default_value = "message")]
        event: String,
        /// Message to emit on connect, JSON or text (can be repeated)
        #[arg(short = 'm', long = "message")]
        messages: Vec<String>,
        /// Ask the server to acknowledge each event
        #[arg(long)]
        ack: bool,
        /// Auth payload sent when joining the namespace (a JSON object)
        #[arg(long)]
        auth: Option<String>,
        /// Path of the Socket.IO server (default /socket.io/)
        #[arg(long)]
        path: Option<String>,
        /// Seconds to wait for events after sending (0 = until the server closes)
        #[arg(short = 'w', long, default_value_t = 2)]
        wait: u64,
        /// Read messages from standard input, one per line
        #[arg(short = 'i', long)]
        interactive: bool,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Connect to an MQTT broker, subscribe to topics and publish messages
    Mqtt {
        /// mqtt:// or mqtts:// URL, with user:password@ if needed (supports {{variables}})
        url: String,
        /// Topic to subscribe to, with + and # wildcards (can be repeated)
        #[arg(short = 't', long = "topic")]
        topics: Vec<String>,
        /// Topic to publish the messages to
        #[arg(short = 'p', long)]
        publish: Option<String>,
        /// Message to publish on connect (can be repeated)
        #[arg(short = 'm', long = "message")]
        messages: Vec<String>,
        /// Quality of service for subscriptions and publishing: 0, 1 or 2
        #[arg(short = 'q', long, default_value_t = 0)]
        qos: u8,
        /// Ask the broker to keep the published message for new subscribers
        #[arg(long)]
        retain: bool,
        /// Client ID (random when missing)
        #[arg(long)]
        client_id: Option<String>,
        /// Seconds to wait for messages (0 = until you stop it)
        #[arg(short = 'w', long, default_value_t = 2)]
        wait: u64,
        /// Read messages from standard input, one per line
        #[arg(short = 'i', long)]
        interactive: bool,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Listen to server-sent events (SSE, text/event-stream)
    Sse {
        /// URL (supports {{variables}})
        url: String,
        #[arg(short = 'X', long, default_value = "GET")]
        method: String,
        /// Header "Key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// Raw body
        #[arg(short = 'd', long = "data")]
        data: Option<String>,
        /// Seconds to listen (0 = until the server closes)
        #[arg(short = 'w', long, default_value_t = 0)]
        wait: u64,
        /// Stop after this many events
        #[arg(short = 'n', long)]
        max: Option<usize>,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Call a gRPC method (without a method, list the services)
    Grpc {
        /// Server: host:port, grpc://host:port or grpcs://host:port (TLS)
        target: String,
        /// Method: package.Service/Method
        method: Option<String>,
        /// Message in JSON (with client streaming, an array is a list of messages)
        #[arg(short = 'd', long = "data")]
        data: Option<String>,
        /// Metadata "key: value" (can be repeated)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
        /// .proto file (can be repeated). Without it server reflection is used
        #[arg(long = "proto")]
        protos: Vec<String>,
        /// Folder for .proto imports (can be repeated)
        #[arg(short = 'I', long = "import-path")]
        import_paths: Vec<String>,
        /// Show the method and a sample message instead of calling it
        #[arg(long)]
        describe: bool,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
    },
    /// Run every request in a collection
    Run {
        /// Collection in JSON or the name of a collection saved in the app
        collection: String,
        /// Environment: a JSON file or the name of an environment saved in the app
        #[arg(short = 'e', long)]
        env: Option<String>,
        #[arg(long = "var")]
        vars: Vec<String>,
        /// Stop at the first error
        #[arg(long)]
        bail: bool,
        /// How many times to go through the collection
        #[arg(short = 'n', long, default_value_t = 1)]
        iterations: usize,
        /// Data to iterate over: CSV with headers or a JSON array. One iteration per row
        #[arg(short = 'd', long = "iteration-data", value_name = "FILE")]
        data: Option<String>,
        /// Save the environment, with what the scripts left in it, to a JSON file
        #[arg(long = "export-environment", value_name = "FILE")]
        export_env: Option<String>,
        /// Do not show console.log output from scripts
        #[arg(short = 'q', long)]
        quiet: bool,
    },
    /// Serve a collection's saved response examples on a local port
    Mock {
        /// Collection in JSON or the name of a collection saved in the app
        collection: String,
        /// Port to listen on. Without it, the first free one from 4010
        #[arg(short = 'p', long)]
        port: Option<u16>,
    },
    /// Generate a collection's documentation (HTML or Markdown)
    Docs {
        /// Collection in JSON or the name of a collection saved in the app
        collection: String,
        /// Output file. Without it, it is written to standard output
        #[arg(short = 'o', long)]
        output: Option<String>,
        /// Markdown instead of HTML
        #[arg(long)]
        markdown: bool,
    },
}

fn load_env(path: &Option<String>) -> Result<Vec<KeyValue>> {
    Ok(load_env_named(path)?.variables)
}

/// The requested environment (an empty one with no name if none).
fn load_env_named(path: &Option<String>) -> Result<reqster_core::Environment> {
    let Some(p) = path else { return Ok(reqster_core::Environment::new("")) };
    if !std::path::Path::new(p).exists() {
        // Not a file: look for it among the environments saved in the app.
        let ws = store::load(&store::workspace_path())?;
        return ws
            .environments
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(p))
            .with_context(|| t!("no file or saved environment named '{p}'", p = p));
    }
    let text = std::fs::read_to_string(p).with_context(|| t!("could not read {p}", p = p))?;
    match interchange::import(&text)? {
        interchange::Imported::Environment(e) => Ok(e),
        _ => bail!(t!("{p} is not a JSON environment", p = p)),
    }
}

fn parse_vars(vars: &[String]) -> Vec<KeyValue> {
    vars.iter()
        .map(|v| {
            let (k, val) = v.split_once('=').unwrap_or((v, ""));
            KeyValue::new(k, val)
        })
        .collect()
}

fn print_response(r: &ResponseData, include: bool) {
    eprintln!(
        "{} {} {}  ·  {:.0} ms  ·  {} bytes",
        r.http_version,
        r.status,
        r.status_text,
        r.total_ms,
        r.body.len()
    );
    if include {
        for (k, v) in &r.headers {
            eprintln!("{k}: {v}");
        }
        eprintln!();
    }
    if r.is_binary() {
        eprintln!("{}", t!("(binary body of {n} bytes, not shown)", n = r.body.len()));
    } else {
        println!("{}", r.pretty_body());
    }
}

fn add_headers(req: &mut Request, headers: Vec<String>) -> Result<()> {
    for h in headers {
        let (k, v) = h.split_once(':').context(t!("headers go as 'Key: value'"))?;
        req.headers.push(KeyValue::new(k.trim(), v.trim()));
    }
    Ok(())
}

fn clock_time() -> String {
    chrono::Local::now().format("%H:%M:%S%.3f").to_string()
}

async fn run_sse(client: HttpClient, req: Request, scope: VarScope, wait: u64, max: Option<usize>) -> Result<bool> {
    let url = scope.resolve(&req.url);
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(sse::run(client, req, None, scope, cmd_rx, ev_tx));
    let deadline = (wait > 0).then(|| tokio::time::Instant::now() + std::time::Duration::from_secs(wait));
    let mut ok = true;
    let mut count = 0usize;
    let mut close_sent = false;
    loop {
        let ev = match deadline {
            Some(d) if !close_sent => match tokio::time::timeout_at(d, ev_rx.recv()).await {
                Ok(ev) => ev,
                Err(_) => {
                    close_sent = true;
                    let _ = cmd_tx.send(ws::WsCommand::Close);
                    continue;
                }
            },
            _ => ev_rx.recv().await,
        };
        match ev {
            None => break,
            Some(ws::WsEvent::Connected { status, ms, .. }) => {
                eprintln!("{}", t!("listening to {url} (HTTP {status}, {ms} ms)", url = url, status = status, ms = format!("{ms:.0}")))
            }
            Some(ws::WsEvent::Message(m)) => {
                println!("{} ← {}", clock_time(), m.display());
                count += 1;
                if max.is_some_and(|n| count >= n) && !close_sent {
                    close_sent = true;
                    let _ = cmd_tx.send(ws::WsCommand::Close);
                }
            }
            Some(ws::WsEvent::Closed { reason, by_server, .. }) => {
                if by_server {
                    eprintln!("{}{}", t!("the server ended the stream ({n} events)", n = count), if reason.is_empty() { String::new() } else { format!(": {reason}") });
                } else {
                    eprintln!("{}", t!("stopped listening ({n} events)", n = count));
                }
                break;
            }
            Some(ws::WsEvent::Error(e)) => {
                eprintln!("error: {e}");
                ok = false;
                break;
            }
        }
    }
    drop(cmd_tx);
    let _ = task.await;
    Ok(ok)
}

/// WebSocket, Socket.IO or MQTT, by the request's kind.
async fn run_ws(req: Request, scope: VarScope, settings: &Settings, wait: u64, interactive: bool) -> Result<bool> {
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let (url, task) = match req.kind {
        RequestKind::SocketIo => {
            let target = socketio::prepare(&req, None, &scope, settings)?;
            (scope.resolve(req.url.trim()), tokio::spawn(socketio::run(target, cmd_rx, ev_tx)))
        }
        RequestKind::Mqtt => {
            let target = mqtt::prepare(&req, None, &scope, settings)?;
            let url = format!("{}:{}", target.host, target.port);
            (url, tokio::spawn(mqtt::run(target, cmd_rx, ev_tx)))
        }
        _ => {
            let target = ws::prepare(&req, None, &scope, settings)?;
            (target.url.clone(), tokio::spawn(ws::run(target, cmd_rx, ev_tx)))
        }
    };
    // Text frames for WebSocket; events or publishes for the others.
    let w = req.ws.clone();
    let kind = req.kind;
    let event = scope.resolve(&w.event);
    let to_cmd = move |text: String| match kind {
        RequestKind::SocketIo | RequestKind::Mqtt => {
            ws::WsCommand::Emit { name: event.clone(), text, ack: w.ack, qos: w.qos, retain: w.retain }
        }
        _ => ws::WsCommand::Text(text),
    };
    let mut ok = true;
    // wait for the connection
    match ev_rx.recv().await {
        Some(ws::WsEvent::Connected { status: 0, ms, .. }) => {
            eprintln!("{}", t!("connected to {url} ({ms} ms)", url = url, ms = format!("{ms:.0}")))
        }
        Some(ws::WsEvent::Connected { status, ms, .. }) => {
            eprintln!("{}", t!("connected to {url} (HTTP {status}, {ms} ms)", url = url, status = status, ms = format!("{ms:.0}")))
        }
        Some(ws::WsEvent::Error(e)) => bail!(e),
        other => bail!(t!("the connection ended before opening: {what}", what = format!("{other:?}"))),
    }
    for m in &req.ws.saved {
        let _ = cmd_tx.send(to_cmd(scope.resolve(m)));
    }
    if interactive {
        let tx = cmd_tx.clone();
        let to_cmd = to_cmd.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                if tx.send(to_cmd(l)).is_err() {
                    break;
                }
            }
            // when input ends, wait for the last replies
            tokio::time::sleep(std::time::Duration::from_secs(wait.max(1))).await;
            let _ = tx.send(ws::WsCommand::Close);
        });
    }
    let deadline = (!interactive && wait > 0).then(|| tokio::time::Instant::now() + std::time::Duration::from_secs(wait));
    let mut close_sent = false;
    loop {
        let ev = match deadline {
            Some(d) if !close_sent => match tokio::time::timeout_at(d, ev_rx.recv()).await {
                Ok(ev) => ev,
                Err(_) => {
                    close_sent = true;
                    let _ = cmd_tx.send(ws::WsCommand::Close);
                    continue;
                }
            },
            _ => ev_rx.recv().await,
        };
        match ev {
            None => break,
            Some(ws::WsEvent::Message(m)) => {
                let arrow = if m.dir == ws::WsDir::Sent { "→" } else { "←" };
                let label = m.label.as_deref().map(|l| format!("[{l}] ")).unwrap_or_default();
                println!("{} {arrow} {label}{}", clock_time(), m.display());
            }
            Some(ws::WsEvent::Closed { code, reason, by_server }) => {
                let who = if by_server { t!("the server closed") } else { t!("connection closed") };
                eprintln!(
                    "{who} ({} {}{})",
                    t!("code"),
                    code.map(|c| c.to_string()).unwrap_or_else(|| "-".into()),
                    if reason.is_empty() { String::new() } else { format!(", {reason}") }
                );
                break;
            }
            Some(ws::WsEvent::Error(e)) => {
                eprintln!("error: {e}");
                ok = false;
                break;
            }
            Some(ws::WsEvent::Connected { .. }) => {}
        }
    }
    drop(cmd_tx);
    let _ = task.await;
    Ok(ok)
}

#[allow(clippy::too_many_arguments)]
async fn run_grpc(req: Request, scope: VarScope, settings: &Settings, describe: bool) -> Result<bool> {
    let target = grpc::prepare(&req, None, &scope, settings)?;
    let schema = if req.grpc.use_reflection {
        let ch = grpc::connect(&target).await?;
        grpc::load_reflection(ch, &target).await?
    } else {
        grpc::load_protos(&req.grpc.proto_files, &req.grpc.import_paths)?
    };
    if req.grpc.method.trim().is_empty() {
        eprintln!("{}", t!("Methods on {target} (from {source}):", target = target.display(), source = schema.source));
        for m in schema.methods() {
            println!("{}  ({}: {} → {})", m.full, m.kind_label(), m.input, m.output);
        }
        return Ok(true);
    }
    let name = scope.resolve(&req.grpc.method);
    let method = schema.find(&name).with_context(|| t!("there is no method '{name}'", name = name))?;
    if describe {
        let info = schema.methods().into_iter().find(|m| m.full.ends_with(&format!("/{}", method.name())));
        if let Some(i) = info {
            eprintln!("{} ({}: {} → {})", i.full, i.kind_label(), i.input, i.output);
        }
        println!("{}", schema.template(&name).unwrap_or_default());
        return Ok(true);
    }
    let r = grpc::invoke(&req, None, &scope, settings, Some(&schema)).await?;
    for m in &r.messages {
        println!("{m}");
    }
    let s = &r.status;
    eprintln!(
        "{} {}{}  ·  {:.0} ms  ·  {} {}",
        s.code,
        s.name(),
        if s.message.is_empty() { String::new() } else { format!(": {}", s.message) },
        s.ms,
        r.messages.len(),
        t!("message(s)")
    );
    for (k, v) in &s.trailers {
        eprintln!("  {k}: {v}");
    }
    Ok(s.ok())
}

fn find_collection(name_or_path: &str) -> Result<Collection> {
    if std::path::Path::new(name_or_path).exists() {
        let text = std::fs::read_to_string(name_or_path)?;
        return match interchange::import(&text)? {
            interchange::Imported::Collection(c) => Ok(c),
            _ => bail!(t!("the file is not a collection")),
        };
    }
    let ws = store::load(&store::workspace_path())?;
    ws.collections
        .into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(name_or_path))
        .with_context(|| t!("no collection named '{name}'", name = name_or_path))
}

async fn run(cli: Cli) -> Result<bool> {
    let settings = Settings {
        timeout_secs: cli.timeout,
        verify_tls: !cli.insecure,
        proxy: cli.proxy.clone(),
        // Client certificates set up in the app apply here too.
        client_certs: store::load(&store::workspace_path())
            .map(|w| w.settings.client_certs)
            .unwrap_or_default(),
        ..Default::default()
    };
    // Cookies last for this run only: the app's saved cookies stay in the app.
    let client = HttpClient::with_jar(&settings, std::sync::Arc::new(reqster_core::cookies::Jar::in_memory()))?;
    match cli.cmd {
        Cmd::Code { url, lang, method, headers, data, env, vars } => {
            let lang = codegen::Lang::parse(&lang).with_context(|| {
                let ids: Vec<&str> = codegen::Lang::ALL.iter().map(|l| l.id()).collect();
                t!("unknown language: {lang} (options: {list})", lang = lang, list = ids.join(", "))
            })?;
            let mut req = Request::new(
                Method::parse(&method).with_context(|| t!("unknown method: {method}", method = method))?,
                url,
            );
            add_headers(&mut req, headers)?;
            if let Some(d) = data {
                req.body.mode = BodyMode::Raw;
                req.body.raw_lang =
                    if d.trim_start().starts_with(['{', '[']) { RawLang::Json } else { RawLang::Text };
                req.body.raw = d;
            }
            let snap = snapshot(&env, &vars, Vec::new(), None)?;
            print!("{}", codegen::generate(lang, &req, &req.auth, &snap.scope()));
            Ok(true)
        }
        Cmd::Send { url, method, headers, data, env, vars, include, pre_script, test_script } => {
            let mut req = Request::new(
                Method::parse(&method).with_context(|| t!("unknown method: {method}", method = method))?,
                url,
            );
            add_headers(&mut req, headers)?;
            if let Some(d) = data {
                req.body.mode = BodyMode::Raw;
                req.body.raw_lang =
                    if d.trim_start().starts_with(['{', '[']) { RawLang::Json } else { RawLang::Text };
                req.body.raw = d;
            }
            if let Some(p) = pre_script {
                req.scripts.pre_request = std::fs::read_to_string(&p).with_context(|| t!("could not read {p}", p = p))?;
            }
            if let Some(p) = test_script {
                req.scripts.tests = std::fs::read_to_string(&p).with_context(|| t!("could not read {p}", p = p))?;
            }
            let mut snap = snapshot(&env, &vars, Vec::new(), None)?;
            let auth = req.auth.clone();
            let ex = script::execute(&client, &req, &auth, &[], &mut snap, 0).await;
            print_logs(&ex, 0);
            let r = match &ex.response {
                Ok(r) => r,
                Err(e) => bail!("{e}"),
            };
            print_response(r, include);
            if ex.has_scripts() {
                eprintln!();
                print_tests(&ex, 0);
            }
            Ok(r.status < 400 && ex.failed() == 0)
        }
        Cmd::Curl { command, include } => {
            let req = curl::from_curl(&command)?;
            let r = client.send(&req, None, &VarScope::new()).await?;
            print_response(&r, include);
            Ok(r.status < 400)
        }
        Cmd::Ws { url, headers, messages, wait, interactive, env, vars } => {
            let mut req = Request {
                url,
                kind: RequestKind::WebSocket,
                ..Default::default()
            };
            add_headers(&mut req, headers)?;
            req.ws.saved = messages;
            let scope = VarScope::new().with_vault().layer(&load_env(&env)?).layer(&parse_vars(&vars));
            run_ws(req, scope, &settings, wait, interactive).await
        }
        Cmd::SocketIo { url, headers, event, messages, ack, auth, path, wait, interactive, env, vars } => {
            let mut req = Request { url, kind: RequestKind::SocketIo, ..Default::default() };
            add_headers(&mut req, headers)?;
            req.ws.saved = messages;
            req.ws.event = event;
            req.ws.ack = ack;
            req.ws.auth_payload = auth.unwrap_or_default();
            req.ws.path = path.unwrap_or_default();
            let scope = VarScope::new().with_vault().layer(&load_env(&env)?).layer(&parse_vars(&vars));
            run_ws(req, scope, &settings, wait, interactive).await
        }
        Cmd::Mqtt { url, topics, publish, messages, qos, retain, client_id, wait, interactive, env, vars } => {
            let mut req = Request { url, kind: RequestKind::Mqtt, ..Default::default() };
            let qos = qos.min(2);
            req.ws.topics = topics.into_iter().map(|t| KeyValue::new(t, qos.to_string())).collect();
            if publish.is_none() && (!messages.is_empty() || interactive) {
                bail!(t!("Say where to publish the messages with --publish <topic>."));
            }
            req.ws.event = publish.unwrap_or_default();
            req.ws.saved = messages;
            req.ws.qos = qos;
            req.ws.retain = retain;
            req.ws.client_id = client_id.unwrap_or_default();
            let scope = VarScope::new().with_vault().layer(&load_env(&env)?).layer(&parse_vars(&vars));
            run_ws(req, scope, &settings, wait, interactive).await
        }
        Cmd::Sse { url, method, headers, data, wait, max, env, vars } => {
            let mut req = Request::new(
                Method::parse(&method).with_context(|| t!("unknown method: {method}", method = method))?,
                url,
            );
            req.kind = RequestKind::Sse;
            add_headers(&mut req, headers)?;
            if let Some(d) = data {
                req.body.mode = BodyMode::Raw;
                req.body.raw_lang =
                    if d.trim_start().starts_with(['{', '[']) { RawLang::Json } else { RawLang::Text };
                req.body.raw = d;
            }
            let snap = snapshot(&env, &vars, Vec::new(), None)?;
            run_sse(client, req, snap.scope(), wait, max).await
        }
        Cmd::Grpc { target, method, data, headers, protos, import_paths, describe, env, vars } => {
            let mut req = Request {
                url: target,
                kind: RequestKind::Grpc,
                ..Default::default()
            };
            add_headers(&mut req, headers)?;
            req.grpc.method = method.unwrap_or_default();
            req.grpc.message = data.unwrap_or_default();
            req.grpc.use_reflection = protos.is_empty();
            req.grpc.proto_files = protos;
            req.grpc.import_paths = import_paths;
            let scope = VarScope::new().with_vault().layer(&load_env(&env)?).layer(&parse_vars(&vars));
            run_grpc(req, scope, &settings, describe).await
        }
        Cmd::Mock { collection, port } => {
            let c = find_collection(&collection)?;
            let table = reqster_core::mock::MockTable::from_collection(&c);
            if table.is_empty() {
                bail!(t!("'{name}' has no saved response examples to serve", name = c.name));
            }
            let routes = table.describe();
            let srv = reqster_core::mock::start(table, port.unwrap_or(0))
                .await
                .with_context(|| t!("could not open the port"))?;
            eprintln!("{}", t!("Mock server for '{name}' at {url}", name = c.name, url = srv.url()));
            for r in routes {
                eprintln!("  {r}");
            }
            eprintln!("{}\n", t!("Press Ctrl+C to stop."));
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                let new: Vec<_> = srv.hits.lock().map(|mut h| std::mem::take(&mut *h)).unwrap_or_default();
                for h in new {
                    println!("{} {} {}  {}", h.status, h.method, h.path, h.source.unwrap_or_default());
                }
            }
        }
        Cmd::Docs { collection, output, markdown } => {
            let c = find_collection(&collection)?;
            let text = if markdown {
                reqster_core::docs::collection_markdown(&c)
            } else {
                reqster_core::docs::collection_html(&c)
            };
            match output {
                Some(p) => {
                    std::fs::write(&p, text).with_context(|| t!("could not write {p}", p = p))?;
                    eprintln!("{}", t!("Documentation for '{name}' saved to {p}", name = c.name, p = p));
                }
                None => print!("{text}"),
            }
            Ok(true)
        }
        Cmd::Run { collection, env, vars, bail: stop, iterations, data, export_env, quiet } => {
            let c = find_collection(&collection)?;
            let rows = match &data {
                Some(p) => {
                    let text = std::fs::read_to_string(p).with_context(|| t!("could not read {p}", p = p))?;
                    script::parse_iteration_data(&text).map_err(|e| anyhow::anyhow!("{p}: {e}"))?
                }
                None => Vec::new(),
            };
            let rounds = if rows.is_empty() { iterations.max(1) } else { rows.len() };
            let mut snap = snapshot(&env, &vars, c.variables.clone(), Some(c.id))?;
            let requests = c.requests();
            eprintln!(
                "▶ {} ({}{})\n",
                c.name,
                t!("{n} requests", n = requests.len()),
                if rounds > 1 { format!(", {}", t!("{n} iterations", n = rounds)) } else { String::new() }
            );
            let (mut ok, mut fail, mut passed, mut failed) = (0, 0, 0, 0);
            let mut total_ms = 0.0;
            let mut stopped = false;
            'rounds: for i in 0..rounds {
                if rounds > 1 {
                    println!("{}{}", if i > 0 { "\n" } else { "" }, t!("Iteration {n} of {total}", n = i + 1, total = rounds));
                }
                snap.data = rows.get(i).cloned().unwrap_or_default();
                snap.locals.clear();
                for (name, req) in &requests {
                    let auth = c.effective_auth(req.id);
                    snap.folders = c.folder_variables(req.id);
                    match req.kind {
                        RequestKind::WebSocket => {
                            println!("- {:<7} {:<40} {}", "WS", name, t!("skipped (WebSocket)"));
                            continue;
                        }
                        RequestKind::Sse => {
                            println!("- {:<7} {:<40} {}", "SSE", name, t!("skipped (server-sent events)"));
                            continue;
                        }
                        RequestKind::SocketIo | RequestKind::Mqtt => {
                            println!("- {:<7} {:<40} {}", if req.kind == RequestKind::Mqtt { "MQTT" } else { "SIO" }, name, t!("skipped (live connection)"));
                            continue;
                        }
                        RequestKind::Grpc => {
                            let scope = snap.scope();
                            let good = match grpc::invoke(req, Some(&auth), &scope, &settings, None).await {
                                Ok(r) => {
                                    total_ms += r.status.ms;
                                    let good = r.status.ok();
                                    println!(
                                        "{} {:<7} {:<40} {:<3} {:>7.0} ms",
                                        if good { "✓" } else { "✗" },
                                        "gRPC",
                                        name,
                                        r.status.name(),
                                        r.status.ms
                                    );
                                    good
                                }
                                Err(e) => {
                                    println!("✗ {:<7} {:<40} {e}", "gRPC", name);
                                    false
                                }
                            };
                            if good { ok += 1 } else { fail += 1 }
                            if !good && stop {
                                stopped = true;
                                break 'rounds;
                            }
                            continue;
                        }
                        RequestKind::Http => {}
                    }
                    let parents = c.parent_scripts(req.id);
                    let client = client.cookies_if(c.keep_cookies);
                    let ex = script::execute(&client, req, &auth, &parents, &mut snap, i).await;
                    let good = match &ex.response {
                        Ok(r) => {
                            total_ms += r.total_ms;
                            let good = r.status < 400 && ex.failed() == 0;
                            println!(
                                "{} {:<7} {:<40} {:<3} {:>7.0} ms",
                                if good { "✓" } else { "✗" },
                                ex.request.method.as_str(),
                                name,
                                r.status,
                                r.total_ms
                            );
                            good
                        }
                        Err(e) if ex.skipped => {
                            println!("- {:<7} {:<40} {e}", req.method.as_str(), name);
                            true
                        }
                        Err(e) => {
                            println!("✗ {:<7} {:<40} {e}", req.method.as_str(), name);
                            false
                        }
                    };
                    if !quiet {
                        print_logs(&ex, 4);
                    }
                    print_tests(&ex, 4);
                    passed += ex.passed();
                    failed += ex.failed();
                    if ex.skipped {
                        continue;
                    }
                    if good { ok += 1 } else { fail += 1 }
                    if !good && stop {
                        stopped = true;
                        break 'rounds;
                    }
                }
            }
            let tests = if passed + failed > 0 {
                format!(" · {}", t!("{passed} tests passed, {failed} failed", passed = passed, failed = failed))
            } else {
                String::new()
            };
            println!(
                "\n{}{tests} · {}{}",
                t!("{ok} passed, {fail} with errors", ok = ok, fail = fail),
                t!("{ms} ms in total", ms = format!("{total_ms:.0}")),
                if stopped { format!(" {}", t!("(stopped at the first error)")) } else { String::new() }
            );
            if let Some(p) = export_env {
                let name = if snap.environment_name.is_empty() { "Reqster".to_string() } else { snap.environment_name.clone() };
                let mut e = reqster_core::Environment::new(name);
                e.variables = snap.environment.clone().unwrap_or_default();
                for k in &snap.env_section {
                    e.variables.retain(|x| x.key != k.key);
                    e.variables.push(k.clone());
                }
                std::fs::write(&p, interchange::export_environment(&e)).with_context(|| t!("could not write {p}", p = p))?;
                eprintln!("{}", t!("Environment saved to {p}", p = p));
            }
            Ok(fail == 0)
        }
    }
}

/// Variables for the scripts: the requested environment (or an empty one), the
/// collection's, and the `--var` ones, which override all of them.
fn snapshot(env: &Option<String>, vars: &[String], collection: Vec<KeyValue>, collection_id: Option<reqster_core::uuid::Uuid>) -> Result<script::VarSnapshot> {
    let e = load_env_named(env)?;
    Ok(script::VarSnapshot {
        collection,
        env_section: collection_id.and_then(|c| e.section(c)).cloned().unwrap_or_default(),
        environment: Some(e.variables),
        environment_name: e.name,
        locals: parse_vars(vars).into_iter().map(|k| (k.key, k.value)).collect(),
        ..Default::default()
    })
}

fn print_logs(ex: &script::Exchange, indent: usize) {
    for l in ex.logs() {
        let mark = match l.level.as_str() {
            "warn" => "⚠ ",
            "error" => "✗ ",
            _ => "",
        };
        eprintln!("{:indent$}│ {mark}{}", "", l.text);
    }
    for w in &ex.warnings {
        eprintln!("{:indent$}⚠ {w}", "");
    }
}

fn print_tests(ex: &script::Exchange, indent: usize) {
    for t in ex.test_results() {
        if t.skipped {
            println!("{:indent$}○ {} ({})", "", t.name, t!("skipped"));
        } else if t.passed {
            println!("{:indent$}✓ {}", "", t.name);
        } else {
            println!("{:indent$}✗ {}: {}", "", t.name, t.error.as_deref().unwrap_or(""));
        }
    }
    for (src, e) in ex.script_errors() {
        println!("{:indent$}✗ {}", "", t!("script error in the {src}: {e}", src = src, e = e));
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    reqster_core::i18n::set_language(reqster_core::i18n::resolve(&reqster_core::spaces::load_index().language));
    match run(cli).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}
