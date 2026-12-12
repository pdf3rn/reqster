//! Cliente gRPC dinámico: no hace falta generar código. El esquema se obtiene
//! del servidor (server reflection) o de archivos .proto (con protox), y los
//! mensajes se escriben y se muestran en JSON (prost-reflect).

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
use crate::vars::VarScope;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct GrpcError(pub String);

fn err(s: impl Into<String>) -> GrpcError {
    GrpcError(s.into())
}

// ---------------------------------------------------------------- destino

/// Servidor y metadatos ya resueltos.
#[derive(Clone, Debug)]
pub struct GrpcTarget {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub verify_tls: bool,
    pub timeout: Option<Duration>,
    pub connect_timeout: Duration,
    pub metadata: Vec<(String, String)>,
    /// Proxy de Ajustes (vacío = el del sistema).
    pub proxy: String,
    /// Certificado de cliente que corresponde al servidor.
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

/// Interpreta la dirección del servidor. Sin esquema o con `grpc://` /
/// `http://` es sin cifrar; con `grpcs://` o `https://` usa TLS. El puerto
/// por omisión es 443 con TLS y 80 sin TLS.
pub fn parse_address(raw: &str) -> Result<(String, u16, bool), GrpcError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err(err("la dirección del servidor está vacía"));
    }
    let (tls, rest) = if let Some(r) = raw.strip_prefix("grpcs://").or_else(|| raw.strip_prefix("https://")) {
        (true, r)
    } else if let Some(r) = raw.strip_prefix("grpc://").or_else(|| raw.strip_prefix("http://")) {
        (false, r)
    } else if raw.contains("://") {
        return Err(err(format!("esquema no válido para gRPC en «{raw}» (usá grpc:// o grpcs://)")));
    } else {
        (false, raw)
    };
    let rest = rest.split('/').next().unwrap_or("");
    let u = url::Url::parse(&format!("http://{rest}")).map_err(|e| err(format!("dirección inválida «{raw}»: {e}")))?;
    let host = u
        .host_str()
        .ok_or_else(|| err(format!("falta el servidor en «{raw}»")))?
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
    // en gRPC no hay query: una API Key "en query" se manda como metadato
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

// ---------------------------------------------------------------- conexión

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Abre un canal HTTP/2. El TLS lo ponemos nosotros (rustls) para poder
/// respetar la opción de no verificar certificados.
pub async fn connect(target: &GrpcTarget) -> Result<Channel, GrpcError> {
    let scheme = if target.tls { "https" } else { "http" };
    let endpoint = Endpoint::from_shared(format!("http://{}", target.authority()))
        .map_err(|e| err(format!("dirección inválida: {e}")))?
        .origin(
            format!("{scheme}://{}", target.authority())
                .parse()
                .map_err(|e| err(format!("dirección inválida: {e}")))?,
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
            ". El certificado no es de confianza; si es un servidor de prueba, desactivá la verificación TLS en Ajustes (o usá -k en la terminal)"
        } else if detail.contains("frame with invalid size") || detail.contains("HTTP/1") {
            ". Puede que el servidor use TLS: probá con grpcs://"
        } else {
            ""
        };
        err(format!("No se pudo conectar a {}: {detail}{hint}", target.display()))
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

// ---------------------------------------------------------------- esquema

#[derive(Clone, Debug)]
pub struct MethodInfo {
    /// `paquete.Servicio/Metodo`
    pub full: String,
    pub client_streaming: bool,
    pub server_streaming: bool,
    pub input: String,
    pub output: String,
}

impl MethodInfo {
    pub fn kind_label(&self) -> &'static str {
        match (self.client_streaming, self.server_streaming) {
            (false, false) => "unario",
            (false, true) => "stream del servidor",
            (true, false) => "stream del cliente",
            (true, true) => "bidireccional",
        }
    }
}

#[derive(Clone, Debug)]
pub struct GrpcSchema {
    pub pool: DescriptorPool,
    /// De dónde salió: "reflexión" o la lista de archivos.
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

    /// Busca un método. Acepta `pkg.Svc/Metodo` y también `pkg.Svc.Metodo`.
    pub fn find(&self, full: &str) -> Option<MethodDescriptor> {
        let full = full.trim().trim_start_matches('/');
        let (svc, m) = full.rsplit_once('/').or_else(|| full.rsplit_once('.'))?;
        self.pool.get_service_by_name(svc)?.methods().find(|x| x.name() == m)
    }

    /// Ejemplo de mensaje de entrada en JSON, con todos los campos.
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
        // en JSON los enteros de 64 bits van como texto
        Kind::Int64 | Kind::Sint64 | Kind::Sfixed64 | Kind::Uint64 | Kind::Fixed64 => json!("0"),
        Kind::Bool => json!(false),
        Kind::String => json!(""),
        Kind::Bytes => json!(""),
        Kind::Enum(e) => json!(e.values().next().map(|v| v.name().to_string()).unwrap_or_default()),
        Kind::Message(m) => example(m, depth + 1),
    }
}

/// Compila archivos .proto. Las carpetas de los archivos se agregan solas a
/// las rutas de importación.
pub fn load_protos(files: &[String], import_paths: &[String]) -> Result<GrpcSchema, GrpcError> {
    let files: Vec<String> = files.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    if files.is_empty() {
        return Err(err("No hay archivos .proto. Agregá uno o activá la reflexión del servidor."));
    }
    let mut includes: Vec<std::path::PathBuf> = import_paths
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .collect();
    for f in &files {
        if !std::path::Path::new(f).exists() {
            return Err(err(format!("No existe el archivo {f}")));
        }
        if let Some(parent) = std::path::Path::new(f).parent() {
            let p = if parent.as_os_str().is_empty() { std::path::PathBuf::from(".") } else { parent.to_path_buf() };
            if !includes.contains(&p) {
                includes.push(p);
            }
        }
    }
    let fds = protox::compile(&files, &includes).map_err(|e| err(format!("Error al compilar los .proto: {e}")))?;
    let pool = DescriptorPool::from_file_descriptor_set(fds).map_err(|e| err(format!("Esquema inválido: {e}")))?;
    Ok(GrpcSchema {
        pool,
        source: files.join(", "),
    })
}

/// Pide el esquema al servidor por reflexión (v1, y si no la tiene, v1alpha).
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
        source: "reflexión del servidor".into(),
    })
}

fn reflection_error(e: &Status) -> GrpcError {
    if e.code() == tonic::Code::Unimplemented {
        err("El servidor no tiene reflexión activada. Cargá los archivos .proto del servicio.")
    } else {
        err(format!("No se pudo leer el esquema por reflexión: {}", status_text(e)))
    }
}

/// Arma el pool agregando primero las dependencias.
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
            // las dependencias de Google suelen estar ya en el pool global
            if let Some(g) = DescriptorPool::global().get_file_by_name(name) {
                pool.add_file_descriptor_proto(g.file_descriptor_proto().clone())
                    .map_err(|e| err(format!("Esquema inválido: {e}")))?;
                return Ok(());
            }
            if name.starts_with("google/protobuf/") {
                let fds = protox::Compiler::with_file_resolver(protox::file::GoogleFileResolver::new())
                    .include_imports(true)
                    .open_file(name)
                    .map(|c| c.file_descriptor_set())
                    .map_err(|e| err(format!("Falta la dependencia {name}: {e}")))?;
                for f in fds.file {
                    let n = f.name().to_string();
                    if pool.get_file_by_name(&n).is_none() {
                        pool.add_file_descriptor_proto(f).map_err(|e| err(format!("Esquema inválido: {e}")))?;
                    }
                }
                return Ok(());
            }
            return Err(err(format!("El servidor no envió la dependencia {name}")));
        };
        for dep in &fd.dependency {
            add(dep, files, pool, added)?;
        }
        pool.add_file_descriptor_proto(fd.clone())
            .map_err(|e| err(format!("Esquema inválido en {name}: {e}")))?;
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
                        None => Err(Status::internal("respuesta vacía")),
                    },
                    Some(Err(e)) => Err(e),
                    None => Err(Status::internal("el servidor cerró la reflexión")),
                }
            }

            fn absorb(m: MessageResponse, files: &mut BTreeMap<String, FileDescriptorProto>) -> Result<(), Status> {
                if let MessageResponse::FileDescriptorResponse(fdr) = m {
                    for raw in fdr.file_descriptor_proto {
                        let fd = FileDescriptorProto::decode(raw.as_slice())
                            .map_err(|e| Status::internal(format!("descriptor inválido: {e}")))?;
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
                    .map_err(|_| Status::cancelled("canal cerrado"))
                };
                // el primer pedido tiene que estar listo antes de abrir el stream
                send(MessageRequest::ListServices(String::new()))?;
                let mut stream = client.server_reflection_info(request).await?.into_inner();
                let services = match next(&mut stream).await? {
                    MessageResponse::ListServicesResponse(l) => l.service.into_iter().map(|s| s.name).collect::<Vec<_>>(),
                    _ => return Err(Status::internal("respuesta inesperada a la lista de servicios")),
                };
                let mut files: BTreeMap<String, FileDescriptorProto> = BTreeMap::new();
                for s in services.iter().filter(|s| !s.starts_with("grpc.reflection.")) {
                    send(MessageRequest::FileContainingSymbol(s.clone()))?;
                    let m = next(&mut stream).await?;
                    absorb(m, &mut files)?;
                }
                // dependencias que el servidor no mandó junto con el archivo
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
                            // si no la tiene, se intenta con las de Google más tarde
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

/// Carga el esquema según la configuración de la petición.
pub async fn load_schema(cfg: &GrpcConfig, target: &GrpcTarget) -> Result<GrpcSchema, GrpcError> {
    if cfg.use_reflection {
        let ch = connect(target).await?;
        load_reflection(ch, target).await
    } else {
        load_protos(&cfg.proto_files, &cfg.import_paths)
    }
}

// ---------------------------------------------------------------- llamada

fn apply_metadata(map: &mut MetadataMap, pairs: &[(String, String)]) -> Result<(), GrpcError> {
    for (k, v) in pairs {
        let k = k.to_ascii_lowercase();
        if k.ends_with("-bin") {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(v.trim())
                .map_err(|_| err(format!("El metadato «{k}» termina en -bin y tiene que ir en base64")))?;
            let key = MetadataKey::from_bytes(k.as_bytes()).map_err(|_| err(format!("Metadato inválido «{k}»")))?;
            map.append_bin(key, MetadataValue::from_bytes(&bytes));
        } else {
            let key = MetadataKey::from_bytes(k.as_bytes()).map_err(|_| err(format!("Metadato inválido «{k}»")))?;
            let val: MetadataValue<_> = v.parse().map_err(|_| err(format!("Valor inválido en el metadato «{k}»")))?;
            map.append(key, val);
        }
    }
    Ok(())
}

fn metadata_pairs(map: &MetadataMap) -> Vec<(String, String)> {
    map.clone()
        .into_headers()
        .iter()
        // el estado ya se muestra aparte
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
    /// Metadatos de respuesta (headers) y cuánto tardaron.
    Headers(Vec<(String, String)>, f64),
    /// Un mensaje de respuesta en JSON con sangría.
    Message(String),
    /// Fin de la llamada.
    Done(GrpcStatus),
}

/// Convierte el JSON del usuario en mensajes. Con streaming del cliente, un
/// arreglo JSON es una lista de mensajes.
pub fn parse_messages(method: &MethodDescriptor, json: &str) -> Result<Vec<DynamicMessage>, GrpcError> {
    let input = method.input();
    let text = if json.trim().is_empty() { "{}" } else { json.trim() };
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| err(format!("El mensaje no es JSON válido: {e}")))?;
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
                err(format!("El mensaje{n} no coincide con {}: {e}", input.full_name()))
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
        Err(e) => format!("(no se pudo mostrar el mensaje: {e})"),
    }
}

/// Hace la llamada y va mandando eventos. Sirve para los cuatro tipos de
/// método: todos viajan igual en HTTP/2.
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
            let _ = events.send(done(13, format!("ruta inválida: {e}"), vec![]));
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
        let _ = events.send(done(14, format!("El servidor no está disponible: {}", chain(&e)), vec![]));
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

/// Resultado completo de una llamada (para la CLI y el ejecutor de colección).
#[derive(Clone, Debug)]
pub struct GrpcResult {
    pub headers: Vec<(String, String)>,
    pub messages: Vec<String>,
    pub status: GrpcStatus,
}

/// Arma todo y hace la llamada de una petición, esperando el final.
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
        .ok_or_else(|| err(format!("No existe el método «{method_name}» en el esquema")))?;
    let messages = parse_messages(&method, &scope.resolve(&req.grpc.message))?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    call(channel, method, messages, &target, tx).await;
    let mut result = GrpcResult {
        headers: vec![],
        messages: vec![],
        status: GrpcStatus { code: 2, message: "la llamada terminó sin estado".into(), trailers: vec![], ms: 0.0 },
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

// ---------------------------------------------------------------- códec

/// Códec para mensajes dinámicos: codifica cualquier `DynamicMessage` y
/// decodifica con el descriptor del tipo de salida.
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
        item.encode(dst).map_err(|e| Status::internal(format!("no se pudo codificar: {e}")))
    }
}

struct DynDecoder(MessageDescriptor);

impl Decoder for DynDecoder {
    type Item = DynamicMessage;
    type Error = Status;

    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Self::Item>, Self::Error> {
        DynamicMessage::decode(self.0.clone(), src)
            .map(Some)
            .map_err(|e| Status::internal(format!("respuesta inválida: {e}")))
    }
}
