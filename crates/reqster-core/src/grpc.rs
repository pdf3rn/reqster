//! Dynamic gRPC client: no code generation needed. The schema comes from the
//! server (server reflection) or from .proto files (with protox), and
//! messages are written and shown as JSON (prost-reflect).

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use prost::Message as _;
use prost_reflect::{
    DescriptorPool, DynamicMessage, Kind, MessageDescriptor, MethodDescriptor, SerializeOptions,
};
use prost_types::FileDescriptorProto;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::UnboundedSender;
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::metadata::{MetadataKey, MetadataMap, MetadataValue};
use tonic::transport::{Channel, Endpoint};
use tonic::Status;

use crate::http::header_pairs;
use crate::model::{Auth, GrpcConfig, Request, Settings};
use crate::t;
use crate::vars::VarScope;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct GrpcError(pub String);

fn err(s: impl Into<String>) -> GrpcError {
    GrpcError(s.into())
}

// ---------------------------------------------------------------- target

/// Server and metadata already resolved.
#[derive(Clone, Debug)]
pub struct GrpcTarget {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub verify_tls: bool,
    pub timeout: Option<Duration>,
    pub connect_timeout: Duration,
    pub metadata: Vec<(String, String)>,
    /// Proxy from Settings (empty = the system one).
    pub proxy: String,
    /// Client certificate that matches the server.
    pub client_cert: Option<crate::model::ClientCert>,
}

impl GrpcTarget {
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub fn display(&self) -> String {
        format!("{}://{}", if self.tls { "grpcs" } else { "grpc" }, self.authority())
    }
}

/// Parses the server address. With no scheme, or with `grpc://` / `http://`,
/// it is unencrypted; with `grpcs://` or `https://` it uses TLS. The default
/// port is 443 with TLS and 80 without.
pub fn parse_address(raw: &str) -> Result<(String, u16, bool), GrpcError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(err(t!("the server address is empty")));
    }
    let (tls, rest) = if let Some(r) = raw.strip_prefix("grpcs://").or_else(|| raw.strip_prefix("https://")) {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("grpc://").or_else(|| raw.strip_prefix("http://")) {
        (false, r)
    } else if raw.contains("://") {
        return Err(err(t!("scheme not valid for gRPC in \"{raw}\" (use grpc:// or grpcs://)", raw = raw)));
    } else {
        (false, raw)
    };
    let rest = rest.split('/').next().unwrap_or("");
    let u = url::Url::parse(&format!("http://{rest}")).map_err(|e| err(t!("invalid address \"{raw}\": {e}", raw = raw, e = e)))?;
    let host = u
        .host_str()
        .ok_or_else(|| err(t!("the server is missing in \"{raw}\"", raw = raw)))?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    let port = u.port().unwrap_or(if tls { 443 } else { 80 });
    Ok((host, port, tls))
}

pub fn prepare(
    req: &Request,
    auth: Option<&Auth>,
    scope: &VarScope,
    settings: &Settings,
) -> Result<GrpcTarget, GrpcError> {
    let (host, port, tls) = parse_address(&scope.resolve(&req.url))?;
    let (mut metadata, query) = header_pairs(req, auth, scope).map_err(|e| err(e.to_string()))?;
    // gRPC has no query: an API key "in the query" is sent as metadata
    metadata.extend(query);
    let client_cert = if tls { crate::model::ClientCert::find(&settings.client_certs, &host, port).cloned() } else { None };
    Ok(GrpcTarget {
        client_cert,
        host,
        port,
        tls,
        verify_tls: settings.verify_tls,
        timeout: (settings.timeout_secs > 0).then(|| Duration::from_secs(settings.timeout_secs)),
        connect_timeout: Duration::from_secs(settings.timeout_secs.clamp(1, 30)),
        metadata: metadata.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect(),
        proxy: settings.proxy.clone(),
    })
}

// ---------------------------------------------------------------- connection

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Opens an HTTP/2 channel. We set up TLS ourselves (rustls) so the option to
/// skip certificate verification is respected.
pub async fn connect(target: &GrpcTarget) -> Result<Channel, GrpcError> {
    let scheme = if target.tls { "https" } else { "http" };
    let endpoint = Endpoint::from_shared(format!("http://{}", target.authority()))
        .map_err(|e| err(t!("invalid address: {e}", e = e)))?
        .origin(
            format!("{scheme}://{}", target.authority())
                .parse()
                .map_err(|e| err(t!("invalid address: {e}", e = e)))?,
        )
        .connect_timeout(target.connect_timeout)
        .user_agent(concat!("Reqster/", env!("CARGO_PKG_VERSION")))
        .map_err(|e| err(e.to_string()))?;

    let tls = match target.tls {
        true => Some(tokio_rustls::TlsConnector::from(
            crate::tls::config_for(target.verify_tls, &[b"h2"], target.client_cert.as_ref()).map_err(err)?,
        )),
        false => None,
    };
    let host = target.host.clone();
    let port = target.port;
    let proxy = target.proxy.clone();
    let use_tls = target.tls;
    let ctimeout = target.connect_timeout;
    let svc = tower::service_fn(move |_uri: http::Uri| {
        let tls = tls.clone();
        let host = host.clone();
        let proxy = proxy.clone();
        async move {
            let tcp = crate::net::open(&host, port, use_tls, &proxy, ctimeout).await?;
            let io: Box<dyn Io> = match tls {
                Some(c) => {
                    let name = rustls::pki_types::ServerName::try_from(host.clone())
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
                    Box::new(c.connect(name, tcp).await?)
                }
                None => Box::new(tcp),
            };
            Ok::<_, std::io::Error>(hyper_util::rt::TokioIo::new(io))
        }
    });
    endpoint.connect_with_connector(svc).await.map_err(|e| {
        let detail = chain(&e);
        let hint = if detail.contains("certificate") {
            t!(". The certificate is not trusted; if it is a test server, turn off TLS verification in Settings (or use -k in the terminal)")
        } else if detail.contains("frame with invalid size") || detail.contains("HTTP/1") {
            t!(". The server may use TLS: try grpcs://")
        } else {
            ""
        };
        err(t!("Could not connect to {target}: {detail}{hint}", target = target.display(), detail = detail, hint = hint))
    })
}

fn chain(e: &dyn std::error::Error) -> String {
    let mut s = e.to_string();
    let mut src = e.source();
    while let Some(x) = src {
        let t = x.to_string();
        if !s.contains(&t) {
            s.push_str(": ");
            s.push_str(&t);
        }
        src = x.source();
    }
    s
}

// ---------------------------------------------------------------- schema

#[derive(Clone, Debug)]
pub struct MethodInfo {
    /// `package.Service/Method`
    pub full: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
    pub input: String,
    pub output: String,
}

impl MethodInfo {
    pub fn kind_label(&self) -> &'static str {
        match (self.client_streaming, self.server_streaming) {
            (false, false) => t!("unary"),
            (false, true) => t!("server stream"),
            (true, false) => t!("client stream"),
            (true, true) => t!("bidirectional"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct GrpcSchema {
    pub pool: DescriptorPool,
    /// Where it came from: server reflection or the list of files.
    pub source: String,
}

impl GrpcSchema {
    pub fn methods(&self) -> Vec<MethodInfo> {
        let mut out = Vec::new();
        for svc in self.pool.services() {
            if svc.full_name().starts_with("grpc.reflection.") {
                continue;
            }
            for m in svc.methods() {
                out.push(MethodInfo {
                    full: format!("{}/{}", svc.full_name(), m.name()),
                    client_streaming: m.is_client_streaming(),
                    server_streaming: m.is_server_streaming(),
                    input: m.input().full_name().to_string(),
                    output: m.output().full_name().to_string(),
                });
            }
        }
        out
    }

    /// Looks up a method. Accepts `pkg.Svc/Method` and also `pkg.Svc.Method`.
    pub fn find(&self, full: &str) -> Option<MethodDescriptor> {
        let full = full.trim().trim_start_matches('/');
        let (svc, m) = full.rsplit_once('/').or_else(|| full.rsplit_once('.'))?;
        self.pool.get_service_by_name(svc)?.methods().find(|x| x.name() == m)
    }

    /// Example input message in JSON, with every field.
    pub fn template(&self, full: &str) -> Option<String> {
        let m = self.find(full)?;
        let v = example(&m.input(), 0);
        let v = if m.is_client_streaming() { serde_json::Value::Array(vec![v]) } else { v };
        serde_json::to_string_pretty(&v).ok()
    }
}

fn example(desc: &MessageDescriptor, depth: usize) -> serde_json::Value {
    use serde_json::{json, Value};
    match desc.full_name() {
        "google.protobuf.Timestamp" => return json!("1970-01-01T00:00:00Z"),
        "google.protobuf.Duration" => return json!("0s"),
        "google.protobuf.Struct" | "google.protobuf.Any" => return json!({}),
        "google.protobuf.Value" => return Value::Null,
        "google.protobuf.Empty" => return json!({}),
        n if n.starts_with("google.protobuf.") && n.ends_with("Value") => {
            if let Some(f) = desc.get_field_by_name("value") {
                return scalar_example(&f.kind(), depth);
            }
        }
        _ => {}
    }
    let mut obj = serde_json::Map::new();
    if depth > 4 {
        return Value::Object(obj);
    }
    for f in desc.fields() {
        let v = if f.is_map() {
            json!({})
        } else {
            let one = scalar_example(&f.kind(), depth);
            if f.is_list() {
                Value::Array(vec![one])
            } else {
                one
            }
        };
        obj.insert(f.json_name().to_string(), v);
    }
    Value::Object(obj)
}

fn scalar_example(kind: &Kind, depth: usize) -> serde_json::Value {
    use serde_json::json;
    match kind {
        Kind::Double | Kind::Float => json!(0.0),
        Kind::Int32 | Kind::Sint32 | Kind::Sfixed32 | Kind::Uint32 | Kind::Fixed32 => json!(0),
        // in JSON, 64-bit integers go as strings
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => json!("0"),
        Kind::Bool => json!(false),
        Kind::String => json!(""),
        Kind::Bytes => json!(""),
        Kind::Enum(e) => json!(e.values().next().map(|v| v.name().to_string()).unwrap_or_default()),
        Kind::Message(m) => example(m, depth + 1),
    }
}

/// Compiles .proto files. The folders of the files are added to the import
/// paths automatically.
pub fn load_protos(files: &[String], import_paths: &[String]) -> Result<GrpcSchema, GrpcError> {
    let files: Vec<String> = files.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    if files.is_empty() {
        return Err(err(t!("There are no .proto files. Add one or turn on server reflection.")));
    }
    let mut includes: Vec<std::path::PathBuf> = import_paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .collect();
    for f in &files {
        if !std::path::Path::new(f).exists() {
            return Err(err(t!("The file {file} does not exist", file = f)));
        }
        if let Some(parent) = std::path::Path::new(f).parent() {
            let p = if parent.as_os_str().is_empty() { std::path::PathBuf::from(".") } else { parent.to_path_buf() };
            if !includes.contains(&p) {
                includes.push(p);
            }
        }
    }
    let fds = protox::compile(&files, &includes).map_err(|e| err(t!("Error compiling the .proto files: {e}", e = e)))?;
    let pool = DescriptorPool::from_file_descriptor_set(fds).map_err(|e| err(t!("Invalid schema: {e}", e = e)))?;
    Ok(GrpcSchema {
        pool,
        source: files.join(", "),
    })
}

/// Asks the server for the schema through reflection (v1, or v1alpha if it lacks v1).
pub async fn load_reflection(channel: Channel, target: &GrpcTarget) -> Result<GrpcSchema, GrpcError> {
    let files = match reflect_v1::fetch(channel.clone(), target).await {
        Ok(f) => f,
        Err(e) if e.code() == tonic::Code::Unimplemented => reflect_v1alpha::fetch(channel, target)
            .await
            .map_err(|e| reflection_error(&e))?,
        Err(e) => return Err(reflection_error(&e)),
    };
    let pool = build_pool(files)?;
    Ok(GrpcSchema {
        pool,
        source: t!("server reflection").into(),
    })
}

fn reflection_error(e: &Status) -> GrpcError {
    if e.code() == tonic::Code::Unimplemented {
        err(t!("The server does not have reflection turned on. Load the service's .proto files."))
    } else {
        err(t!("Could not read the schema through reflection: {e}", e = status_text(e)))
    }
}

/// Builds the pool, adding the dependencies first.
fn build_pool(files: BTreeMap<String, FileDescriptorProto>) -> Result<DescriptorPool, GrpcError> {
    let mut pool = DescriptorPool::new();
    let mut added: HashSet<String> = HashSet::new();
    fn add(
        name: &str,
        files: &BTreeMap<String, FileDescriptorProto>,
        pool: &mut DescriptorPool,
        added: &mut HashSet<String>,
    ) -> Result<(), GrpcError> {
        if added.contains(name) {
            return Ok(());
        }
        added.insert(name.to_string());
        let Some(fd) = files.get(name) else {
            // Google's dependencies are usually already in the global pool
            if let Some(g) = DescriptorPool::global().get_file_by_name(name) {
                pool.add_file_descriptor_proto(g.file_descriptor_proto().clone())
                    .map_err(|e| err(t!("Invalid schema: {e}", e = e)))?;
                return Ok(());
            }
            if name.starts_with("google/protobuf/") {
                let fds = protox::Compiler::with_file_resolver(protox::file::GoogleFileResolver::new())
                    .include_imports(true)
                    .open_file(name)
                    .map(|c| c.file_descriptor_set())
                    .map_err(|e| err(t!("Missing dependency {name}: {e}", name = name, e = e)))?;
                for f in fds.file {
                    let n = f.name().to_string();
                    if pool.get_file_by_name(&n).is_none() {
                        pool.add_file_descriptor_proto(f).map_err(|e| err(t!("Invalid schema: {e}", e = e)))?;
                    }
                }
                return Ok(());
            }
            return Err(err(t!("The server did not send the dependency {name}", name = name)));
        };
        for dep in &fd.dependency {
            add(dep, files, pool, added)?;
        }
        pool.add_file_descriptor_proto(fd.clone())
            .map_err(|e| err(t!("Invalid schema in {name}: {e}", name = name, e = e)))?;
        Ok(())
    }
    for name in files.keys() {
        add(name, &files, &mut pool, &mut added)?;
    }
    Ok(pool)
}

macro_rules! reflection_client {
    ($modname:ident, $pb:path) => {
        mod $modname {
            use std::collections::BTreeMap;

            use prost::Message as _;
            use prost_types::FileDescriptorProto;
            use tokio_stream::StreamExt;
            use tonic::transport::Channel;
            use tonic::Status;

            use $pb as pb;
            use pb::server_reflection_client::ServerReflectionClient;
            use pb::server_reflection_request::MessageRequest;
            use pb::server_reflection_response::MessageResponse;
            use pb::ServerReflectionRequest;

            use super::GrpcTarget;

            async fn next(
                stream: &mut tonic::Streaming<pb::ServerReflectionResponse>,
            ) -> Result<MessageResponse, Status> {
                match stream.next().await {
                    Some(Ok(r)) => match r.message_response {
                        Some(MessageResponse::ErrorResponse(e)) => {
                            Err(Status::new(tonic::Code::from_i32(e.error_code), e.error_message))
                        }
                        Some(m) => Ok(m),
                        None => Err(Status::internal(crate::t!("empty response"))),
                    },
                    Some(Err(e)) => Err(e),
                    None => Err(Status::internal(crate::t!("the server closed the reflection stream"))),
                }
            }

            fn absorb(m: MessageResponse, files: &mut BTreeMap<String, FileDescriptorProto>) -> Result<(), Status> {
                if let MessageResponse::FileDescriptorResponse(fdr) = m {
                    for raw in fdr.file_descriptor_proto {
                        let fd = FileDescriptorProto::decode(raw.as_slice())
                            .map_err(|e| Status::internal(crate::t!("invalid descriptor: {e}", e = e)))?;
                        files.insert(fd.name().to_string(), fd);
                    }
                }
                Ok(())
            }

            pub async fn fetch(
                channel: Channel,
                target: &GrpcTarget,
            ) -> Result<BTreeMap<String, FileDescriptorProto>, Status> {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<ServerReflectionRequest>();
                let mut client = ServerReflectionClient::new(channel);
                let mut request = tonic::Request::new(tokio_stream::wrappers::UnboundedReceiverStream::new(rx));
                super::apply_metadata(request.metadata_mut(), &target.metadata)
                    .map_err(|e| Status::invalid_argument(e.0))?;
                if let Some(t) = target.timeout {
                    request.set_timeout(t);
                }
                let host = target.host.clone();
                let send = |m: MessageRequest| {
                    tx.send(ServerReflectionRequest {
                        host: host.clone(),
                        message_request: Some(m),
                    })
                    .map_err(|_| Status::cancelled(crate::t!("channel closed")))
                };
                // the first request must be ready before opening the stream
                send(MessageRequest::ListServices(String::new()))?;
                let mut stream = client.server_reflection_info(request).await?.into_inner();
                let services = match next(&mut stream).await? {
                    MessageResponse::ListServicesResponse(l) => l.service.into_iter().map(|s| s.name).collect::<Vec<_>>(),
                    _ => return Err(Status::internal(crate::t!("unexpected response to the service list"))),
                };
                let mut files: BTreeMap<String, FileDescriptorProto> = BTreeMap::new();
                for s in services.iter().filter(|s| !s.starts_with("grpc.reflection.")) {
                    send(MessageRequest::FileContainingSymbol(s.clone()))?;
                    let m = next(&mut stream).await?;
                    absorb(m, &mut files)?;
                }
                // dependencies the server did not send along with the file
                loop {
                    let missing: Vec<String> = files
                        .values()
                        .flat_map(|f| f.dependency.iter().cloned())
                        .filter(|d| !files.contains_key(d))
                        .collect::<std::collections::BTreeSet<_>>()
                        .into_iter()
                        .collect();
                    let mut progressed = false;
                    for d in missing {
                        send(MessageRequest::FileByFilename(d.clone()))?;
                        match next(&mut stream).await {
                            Ok(m) => {
                                let before = files.len();
                                absorb(m, &mut files)?;
                                progressed |= files.len() > before;
                            }
                            // if it does not have it, Google's are tried later
                            Err(e) if e.code() == tonic::Code::NotFound => {}
                            Err(e) => return Err(e),
                        }
                    }
                    if !progressed {
                        break;
                    }
                }
                drop(tx);
                Ok(files)
            }
        }
    };
}

reflection_client!(reflect_v1, tonic_reflection::pb::v1);
reflection_client!(reflect_v1alpha, tonic_reflection::pb::v1alpha);

/// Loads the schema according to the request's settings.
pub async fn load_schema(cfg: &GrpcConfig, target: &GrpcTarget) -> Result<GrpcSchema, GrpcError> {
    if cfg.use_reflection {
        let ch = connect(target).await?;
        load_reflection(ch, target).await
    } else {
        load_protos(&cfg.proto_files, &cfg.import_paths)
    }
}

// ---------------------------------------------------------------- call

fn apply_metadata(map: &mut MetadataMap, pairs: &[(String, String)]) -> Result<(), GrpcError> {
    for (k, v) in pairs {
        let k = k.to_ascii_lowercase();
        if k.ends_with("-bin") {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(v.trim())
                .map_err(|_| err(t!("The metadata \"{key}\" ends in -bin and must be base64", key = k)))?;
            let key = MetadataKey::from_bytes(k.as_bytes()).map_err(|_| err(t!("Invalid metadata \"{key}\"", key = k)))?;
            map.append_bin(key, MetadataValue::from_bytes(&bytes));
        } else {
            let key = MetadataKey::from_bytes(k.as_bytes()).map_err(|_| err(t!("Invalid metadata \"{key}\"", key = k)))?;
            let val: MetadataValue<_> = v.parse().map_err(|_| err(t!("Invalid value in the metadata \"{key}\"", key = k)))?;
            map.append(key, val);
        }
    }
    Ok(())
}

fn metadata_pairs(map: &MetadataMap) -> Vec<(String, String)> {
    map.clone()
        .into_headers()
        .iter()
        // the status is already shown separately
        .filter(|(k, _)| !matches!(k.as_str(), "grpc-status" | "grpc-message" | "grpc-status-details-bin"))
        .map(|(k, v)| (k.to_string(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
        .collect()
}

pub const CODE_NAMES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

pub fn code_name(code: i32) -> &'static str {
    CODE_NAMES.get(code as usize).copied().unwrap_or("UNKNOWN")
}

fn status_text(s: &Status) -> String {
    let code = s.code() as i32;
    if s.message().is_empty() {
        format!("{} {}", code, code_name(code))
    } else {
        format!("{} {}: {}", code, code_name(code), s.message())
    }
}

#[derive(Clone, Debug)]
pub struct GrpcStatus {
    pub code: i32,
    pub message: String,
    pub trailers: Vec<(String, String)>,
    pub ms: f64,
}

impl GrpcStatus {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    pub fn name(&self) -> &'static str {
        code_name(self.code)
    }
}

#[derive(Clone, Debug)]
pub enum GrpcEvent {
    /// Response metadata (headers) and how long they took.
    Headers(Vec<(String, String)>, f64),
    /// One response message as indented JSON.
    Message(String),
    /// End of the call.
    Done(GrpcStatus),
}

/// Turns the user's JSON into messages. With client streaming, a JSON array
/// is a list of messages.
pub fn parse_messages(method: &MethodDescriptor, json: &str) -> Result<Vec<DynamicMessage>, GrpcError> {
    let input = method.input();
    let text = if json.trim().is_empty() { "{}" } else { json.trim() };
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| err(t!("The message is not valid JSON: {e}", e = e)))?;
    let values = match value {
        serde_json::Value::Array(items) if method.is_client_streaming() => items,
        other => vec![other],
    };
    values
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            DynamicMessage::deserialize(input.clone(), v).map_err(|e| {
                let n = if method.is_client_streaming() { format!(" {}", i + 1) } else { String::new() };
                err(t!("The message{n} does not match {name}: {e}", n = n, name = input.full_name(), e = e))
            })
        })
        .collect()
}

pub fn to_json(msg: &DynamicMessage) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(b"  "));
    let opts = SerializeOptions::new().skip_default_fields(false);
    match msg.serialize_with_options(&mut ser, &opts) {
        Ok(()) => String::from_utf8(out).unwrap_or_default(),
        Err(e) => t!("(could not show the message: {e})", e = e),
    }
}

/// Makes the call and sends events as they come. Works for all four kinds
/// of method: they all travel the same way over HTTP/2.
pub async fn call(
    channel: Channel,
    method: MethodDescriptor,
    messages: Vec<DynamicMessage>,
    target: &GrpcTarget,
    events: UnboundedSender<GrpcEvent>,
) {
    let start = Instant::now();
    let done = |code: i32, message: String, trailers: Vec<(String, String)>| GrpcEvent::Done(GrpcStatus {
        code,
        message,
        trailers,
        ms: start.elapsed().as_secs_f64() * 1000.0,
    });
    let path = match http::uri::PathAndQuery::from_maybe_shared(format!(
        "/{}/{}",
        method.parent_service().full_name(),
        method.name()
    )) {
        Ok(p) => p,
        Err(e) => {
            let _ = events.send(done(13, t!("invalid path: {e}", e = e), vec![]));
            return;
        }
    };
    let mut request = tonic::Request::new(tokio_stream::iter(messages));
    if let Err(e) = apply_metadata(request.metadata_mut(), &target.metadata) {
        let _ = events.send(done(3, e.0, vec![]));
        return;
    }
    if let Some(t) = target.timeout {
        request.set_timeout(t);
    }
    let mut grpc = tonic::client::Grpc::new(channel);
    if let Err(e) = grpc.ready().await {
        let _ = events.send(done(14, t!("The server is not available: {e}", e = chain(&e)), vec![]));
        return;
    }
    let codec = DynCodec { output: method.output() };
    match grpc.streaming(request, path, codec).await {
        Err(s) => {
            let _ = events.send(done(s.code() as i32, s.message().to_string(), metadata_pairs(s.metadata())));
        }
        Ok(resp) => {
            let _ = events.send(GrpcEvent::Headers(
                metadata_pairs(resp.metadata()),
                start.elapsed().as_secs_f64() * 1000.0,
            ));
            let mut stream = resp.into_inner();
            loop {
                match stream.message().await {
                    Ok(Some(m)) => {
                        let _ = events.send(GrpcEvent::Message(to_json(&m)));
                    }
                    Ok(None) => {
                        let trailers = match stream.trailers().await {
                            Ok(Some(t)) => metadata_pairs(&t),
                            _ => vec![],
                        };
                        let _ = events.send(done(0, String::new(), trailers));
                        return;
                    }
                    Err(s) => {
                        let _ = events.send(done(s.code() as i32, s.message().to_string(), metadata_pairs(s.metadata())));
                        return;
                    }
                }
            }
        }
    }
}

/// Full result of a call (for the CLI and the collection runner).
#[derive(Clone, Debug)]
pub struct GrpcResult {
    pub headers: Vec<(String, String)>,
    pub messages: Vec<String>,
    pub status: GrpcStatus,
}

/// Builds everything and makes a request's call, waiting for the end.
pub async fn invoke(
    req: &Request,
    auth: Option<&Auth>,
    scope: &VarScope,
    settings: &Settings,
    schema: Option<&GrpcSchema>,
) -> Result<GrpcResult, GrpcError> {
    let target = prepare(req, auth, scope, settings)?;
    let channel = connect(&target).await?;
    let loaded;
    let schema = match schema {
        Some(s) => s,
        None => {
            loaded = if req.grpc.use_reflection {
                load_reflection(channel.clone(), &target).await?
            } else {
                load_protos(&req.grpc.proto_files, &req.grpc.import_paths)?
            };
            &loaded
        }
    };
    let method_name = scope.resolve(&req.grpc.method);
    let method = schema
        .find(&method_name)
        .ok_or_else(|| err(t!("The method \"{method}\" does not exist in the schema", method = method_name)))?;
    let messages = parse_messages(&method, &scope.resolve(&req.grpc.message))?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    call(channel, method, messages, &target, tx).await;
    let mut result = GrpcResult {
        headers: vec![],
        messages: vec![],
        status: GrpcStatus { code: 2, message: t!("the call ended without a status").into(), trailers: vec![], ms: 0.0 },
    };
    while let Some(ev) = rx.recv().await {
        match ev {
            GrpcEvent::Headers(h, _) => result.headers = h,
            GrpcEvent::Message(m) => result.messages.push(m),
            GrpcEvent::Done(s) => result.status = s,
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------- codec

/// Codec for dynamic messages: encodes any `DynamicMessage` and decodes with
/// the descriptor of the output type.
#[derive(Clone)]
struct DynCodec {
    output: MessageDescriptor,
}

impl Codec for DynCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynEncoder;
    type Decoder = DynDecoder;

    fn encoder(&mut self) -> Self::Encoder {
        DynEncoder
    }

    fn decoder(&mut self) -> Self::Decoder {
        DynDecoder(self.output.clone())
    }
}

struct DynEncoder;

impl Encoder for DynEncoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn encode(&mut self, item: Self::Item, dst: &mut EncodeBuf<'_>) -> Result<(), Self::Error> {
        item.encode(dst).map_err(|e| Status::internal(t!("could not encode: {e}", e = e)))
    }
}

struct DynDecoder(MessageDescriptor);

impl Decoder for DynDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
        DynamicMessage::decode(self.0.clone(), src)
            .map(Some)
            .map_err(|e| Status::internal(t!("invalid response: {e}", e = e)))
    }
}
