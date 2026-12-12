//! Modelo de datos: peticiones, colecciones, entornos, historial y ajustes.

use std::collections::VecDeque;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl Method {
    pub const ALL: [Method; 7] = [
        Method::Get,
        Method::Post,
        Method::Put,
        Method::Patch,
        Method::Delete,
        Method::Head,
        Method::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
        }
    }

    pub fn parse(s: &str) -> Option<Method> {
        Method::ALL
            .into_iter()
            .find(|m| m.as_str().eq_ignore_ascii_case(s.trim()))
    }
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fila clave/valor que se puede activar o desactivar (params, headers, variables...).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct KeyValue {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Variable secreta: el valor se oculta en pantalla.
    #[serde(default, skip_serializing_if = "is_false")]
    pub secret: bool,
}

fn yes() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl KeyValue {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            enabled: true,
            key: key.into(),
            value: value.into(),
            description: String::new(),
            secret: false,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.key.is_empty() && self.value.is_empty() && self.description.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    /// Hereda la autenticación de la carpeta o colección que la contiene.
    #[default]
    Inherit,
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        location: ApiKeyLocation,
    },
    #[serde(rename = "oauth2")]
    OAuth2(OAuth2),
    Digest {
        username: String,
        password: String,
    },
    #[serde(rename = "aws_sigv4")]
    AwsSigV4 {
        #[serde(default)]
        access_key: String,
        #[serde(default)]
        secret_key: String,
        #[serde(default)]
        region: String,
        #[serde(default)]
        service: String,
        #[serde(default)]
        session_token: String,
    },
}

/// Cómo se consigue el token de OAuth 2.0.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuth2Grant {
    /// Se abre el navegador para iniciar sesión (con PKCE).
    #[default]
    AuthorizationCode,
    /// Solo con el id y el secreto del cliente (servidor a servidor).
    ClientCredentials,
    /// Usuario y contraseña del dueño de la cuenta.
    Password,
}

impl OAuth2Grant {
    pub const ALL: [OAuth2Grant; 3] = [OAuth2Grant::AuthorizationCode, OAuth2Grant::ClientCredentials, OAuth2Grant::Password];
    pub fn label(self) -> &'static str {
        match self {
            OAuth2Grant::AuthorizationCode => "Código de autorización",
            OAuth2Grant::ClientCredentials => "Credenciales del cliente",
            OAuth2Grant::Password => "Usuario y contraseña",
        }
    }
    /// Se puede pedir el token sin que el usuario intervenga.
    pub fn is_automatic(self) -> bool {
        !matches!(self, OAuth2Grant::AuthorizationCode)
    }
}

/// Dónde van el id y el secreto del cliente al pedir el token.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuth2ClientAuth {
    /// Encabezado Authorization: Basic.
    #[default]
    Header,
    /// Campos client_id y client_secret en el cuerpo.
    Body,
}

/// Configuración de OAuth 2.0 y el último token obtenido.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct OAuth2 {
    pub grant: OAuth2Grant,
    pub auth_url: String,
    pub token_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub username: String,
    pub password: String,
    pub redirect_uri: String,
    pub pkce: bool,
    pub client_auth: OAuth2ClientAuth,
    /// Prefijo del encabezado Authorization (casi siempre "Bearer").
    pub header_prefix: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Vencimiento del token en segundos Unix.
    pub expires_at: Option<i64>,
}

impl Default for OAuth2 {
    fn default() -> Self {
        Self {
            grant: OAuth2Grant::default(),
            auth_url: String::new(),
            token_url: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            scope: String::new(),
            username: String::new(),
            password: String::new(),
            redirect_uri: OAuth2::DEFAULT_REDIRECT.into(),
            pkce: true,
            client_auth: OAuth2ClientAuth::default(),
            header_prefix: "Bearer".into(),
            access_token: String::new(),
            refresh_token: String::new(),
            expires_at: None,
        }
    }
}

impl OAuth2 {
    pub const DEFAULT_REDIRECT: &'static str = "http://127.0.0.1:7777/callback";

    /// El token guardado sirve todavía (con un margen de 30 s).
    pub fn token_valid(&self, now: i64) -> bool {
        !self.access_token.trim().is_empty() && self.expires_at.is_none_or(|t| t > now + 30)
    }
}

/// Campos de texto editables de cada tipo de autenticación: (id, etiqueta).
pub const AUTH_FIELD_LABELS: &[(&str, &str)] = &[
    ("token", "Token"),
    ("username", "Usuario"),
    ("password", "Contraseña"),
    ("key", "Nombre"),
    ("value", "Valor"),
    ("auth_url", "URL de autorización"),
    ("token_url", "URL del token"),
    ("client_id", "Id del cliente"),
    ("client_secret", "Secreto del cliente"),
    ("scope", "Alcance (scope)"),
    ("redirect_uri", "URL de retorno"),
    ("header_prefix", "Prefijo del encabezado"),
    ("access_token", "Token de acceso"),
    ("refresh_token", "Token de renovación"),
    ("access_key", "Access key"),
    ("secret_key", "Secret key"),
    ("region", "Región"),
    ("service", "Servicio"),
    ("session_token", "Session token"),
];

impl Auth {
    pub fn label(&self) -> &'static str {
        match self {
            Auth::Inherit => "Heredar del padre",
            Auth::None => "Sin autenticación",
            Auth::Bearer { .. } => "Bearer Token",
            Auth::Basic { .. } => "Basic Auth",
            Auth::ApiKey { .. } => "API Key",
            Auth::OAuth2(_) => "OAuth 2.0",
            Auth::Digest { .. } => "Digest Auth",
            Auth::AwsSigV4 { .. } => "AWS Signature",
        }
    }

    /// Los campos de texto de este tipo, con su id (ver `AUTH_FIELD_LABELS`).
    pub fn text_fields(&self) -> Vec<(&'static str, &str)> {
        match self {
            Auth::Inherit | Auth::None => vec![],
            Auth::Bearer { token } => vec![("token", token)],
            Auth::Basic { username, password } | Auth::Digest { username, password } => {
                vec![("username", username), ("password", password)]
            }
            Auth::ApiKey { key, value, .. } => vec![("key", key), ("value", value)],
            Auth::OAuth2(o) => vec![
                ("auth_url", &o.auth_url),
                ("token_url", &o.token_url),
                ("client_id", &o.client_id),
                ("client_secret", &o.client_secret),
                ("scope", &o.scope),
                ("username", &o.username),
                ("password", &o.password),
                ("redirect_uri", &o.redirect_uri),
                ("header_prefix", &o.header_prefix),
                ("access_token", &o.access_token),
                ("refresh_token", &o.refresh_token),
            ],
            Auth::AwsSigV4 { access_key, secret_key, region, service, session_token } => vec![
                ("access_key", access_key),
                ("secret_key", secret_key),
                ("region", region),
                ("service", service),
                ("session_token", session_token),
            ],
        }
    }

    /// El campo de texto con ese id, si este tipo lo tiene.
    pub fn field_mut(&mut self, id: &str) -> Option<&mut String> {
        match (self, id) {
            (Auth::Bearer { token }, "token") => Some(token),
            (Auth::Basic { username, .. } | Auth::Digest { username, .. }, "username") => Some(username),
            (Auth::Basic { password, .. } | Auth::Digest { password, .. }, "password") => Some(password),
            (Auth::ApiKey { key, .. }, "key") => Some(key),
            (Auth::ApiKey { value, .. }, "value") => Some(value),
            (Auth::OAuth2(o), id) => match id {
                "auth_url" => Some(&mut o.auth_url),
                "token_url" => Some(&mut o.token_url),
                "client_id" => Some(&mut o.client_id),
                "client_secret" => Some(&mut o.client_secret),
                "scope" => Some(&mut o.scope),
                "username" => Some(&mut o.username),
                "password" => Some(&mut o.password),
                "redirect_uri" => Some(&mut o.redirect_uri),
                "header_prefix" => Some(&mut o.header_prefix),
                "access_token" => Some(&mut o.access_token),
                "refresh_token" => Some(&mut o.refresh_token),
                _ => None,
            },
            (Auth::AwsSigV4 { access_key, .. }, "access_key") => Some(access_key),
            (Auth::AwsSigV4 { secret_key, .. }, "secret_key") => Some(secret_key),
            (Auth::AwsSigV4 { region, .. }, "region") => Some(region),
            (Auth::AwsSigV4 { service, .. }, "service") => Some(service),
            (Auth::AwsSigV4 { session_token, .. }, "session_token") => Some(session_token),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BodyMode {
    #[default]
    None,
    Raw,
    UrlEncoded,
    FormData,
    Binary,
    GraphQl,
}

impl BodyMode {
    pub const ALL: [BodyMode; 6] = [
        BodyMode::None,
        BodyMode::FormData,
        BodyMode::UrlEncoded,
        BodyMode::Raw,
        BodyMode::Binary,
        BodyMode::GraphQl,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BodyMode::None => "none",
            BodyMode::Raw => "raw",
            BodyMode::UrlEncoded => "x-www-form-urlencoded",
            BodyMode::FormData => "form-data",
            BodyMode::Binary => "binary",
            BodyMode::GraphQl => "GraphQL",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RawLang {
    #[default]
    Json,
    Text,
    Xml,
    Html,
    JavaScript,
}

impl RawLang {
    pub const ALL: [RawLang; 5] = [
        RawLang::Json,
        RawLang::Text,
        RawLang::Xml,
        RawLang::Html,
        RawLang::JavaScript,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RawLang::Json => "JSON",
            RawLang::Text => "Text",
            RawLang::Xml => "XML",
            RawLang::Html => "HTML",
            RawLang::JavaScript => "JavaScript",
        }
    }

    /// Lenguaje para el resaltado de sintaxis del editor.
    pub fn highlight(self) -> &'static str {
        match self {
            RawLang::Json => "json",
            RawLang::Text => "text",
            RawLang::Xml | RawLang::Html => "html",
            RawLang::JavaScript => "javascript",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            RawLang::Json => "application/json",
            RawLang::Text => "text/plain",
            RawLang::Xml => "application/xml",
            RawLang::Html => "text/html",
            RawLang::JavaScript => "application/javascript",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FormFieldKind {
    #[default]
    Text,
    File,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct FormField {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub key: String,
    /// Texto, o ruta del archivo si `kind == File`.
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub kind: FormFieldKind,
}

impl FormField {
    pub fn is_blank(&self) -> bool {
        self.key.is_empty() && self.value.is_empty()
    }
}

/// Cuerpo de la petición. Se guardan los datos de todos los
/// modos para no perder nada al cambiar de uno a otro.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Body {
    pub mode: BodyMode,
    pub raw: String,
    pub raw_lang: RawLang,
    pub urlencoded: Vec<KeyValue>,
    pub form_data: Vec<FormField>,
    pub binary_path: String,
    pub graphql_query: String,
    pub graphql_variables: String,
}

/// Tipo de petición: HTTP clásico, WebSocket, gRPC o eventos del servidor (SSE).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    #[default]
    Http,
    WebSocket,
    Grpc,
    /// Eventos enviados por el servidor: una petición HTTP que se queda abierta.
    Sse,
}

impl RequestKind {
    pub fn label(self) -> &'static str {
        match self {
            RequestKind::Http => "HTTP",
            RequestKind::WebSocket => "WebSocket",
            RequestKind::Grpc => "gRPC",
            RequestKind::Sse => "SSE",
        }
    }

    pub fn is_http(&self) -> bool {
        matches!(self, RequestKind::Http)
    }
}

/// Datos propios de una petición WebSocket.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct WsConfig {
    /// Mensaje que se está escribiendo para enviar.
    pub message: String,
    /// Mensajes guardados para reenviar con un clic.
    pub saved: Vec<String>,
}

impl WsConfig {
    pub fn is_empty(&self) -> bool {
        self.message.is_empty() && self.saved.is_empty()
    }
}

/// Datos propios de una petición gRPC.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GrpcConfig {
    /// Método completo: `paquete.Servicio/Metodo`.
    pub method: String,
    /// Pedir el esquema al servidor (server reflection). Si es `false` se
    /// usan los archivos .proto.
    pub use_reflection: bool,
    pub proto_files: Vec<String>,
    pub import_paths: Vec<String>,
    /// Mensaje en JSON. Para métodos con streaming del cliente se puede
    /// pasar un arreglo JSON: cada elemento es un mensaje.
    pub message: String,
}

impl Default for GrpcConfig {
    fn default() -> Self {
        Self {
            method: String::new(),
            use_reflection: true,
            proto_files: Vec::new(),
            import_paths: Vec::new(),
            message: String::new(),
        }
    }
}

impl GrpcConfig {
    pub fn is_default(&self) -> bool {
        *self == GrpcConfig::default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Request {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub method: Method,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub params: Vec<KeyValue>,
    /// Valores de las variables de ruta (`/usuarios/:id`), en el orden en que
    /// aparecen en la URL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_vars: Vec<KeyValue>,
    #[serde(default)]
    pub headers: Vec<KeyValue>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub body: Body,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Se guarda como "protocol" porque "kind" ya lo usa `Item`.
    #[serde(default, rename = "protocol", skip_serializing_if = "RequestKind::is_http")]
    pub kind: RequestKind,
    #[serde(default, skip_serializing_if = "WsConfig::is_empty")]
    pub ws: WsConfig,
    #[serde(default, skip_serializing_if = "GrpcConfig::is_default")]
    pub grpc: GrpcConfig,
    /// Scripts en JavaScript con la API `pm`.
    #[serde(default, skip_serializing_if = "Scripts::is_empty")]
    pub scripts: Scripts,
    /// Respuestas guardadas como ejemplo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
}

/// Respuesta guardada como ejemplo de una petición.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Example {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status_text: String,
    #[serde(default)]
    pub headers: Vec<KeyValue>,
    #[serde(default)]
    pub body: String,
}

impl Example {
    pub fn new(name: impl Into<String>, status: u16) -> Self {
        Example {
            id: Uuid::new_v4(),
            name: name.into(),
            status,
            status_text: reason_phrase(status).to_string(),
            headers: Vec::new(),
            body: String::new(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }

    pub fn content_type(&self) -> &str {
        self.header("content-type").unwrap_or("")
    }
}

/// Texto estándar de un código de estado HTTP ("OK", "Not Found"...).
pub fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        412 => "Precondition Failed",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// Scripts de una petición: el previo corre antes de enviarla y el de
/// pruebas después de recibir la respuesta.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scripts {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pre_request: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tests: String,
}

impl Scripts {
    pub fn is_empty(&self) -> bool {
        self.pre_request.trim().is_empty() && self.tests.trim().is_empty()
    }
}

impl Default for Request {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "Nueva petición".into(),
            method: Method::Get,
            url: String::new(),
            params: Vec::new(),
            path_vars: Vec::new(),
            headers: Vec::new(),
            auth: Auth::Inherit,
            body: Body::default(),
            description: String::new(),
            kind: RequestKind::Http,
            ws: WsConfig::default(),
            grpc: GrpcConfig::default(),
            scripts: Scripts::default(),
            examples: Vec::new(),
        }
    }
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        let mut r = Request {
            method,
            url: url.into(),
            ..Default::default()
        };
        r.sync_params_from_url();
        r
    }

    /// Nombres de las variables `{{...}}` que usa la petición, en el orden
    /// en que aparecen (sin repetir y sin las dinámicas como `$guid`).
    pub fn variable_names(&self) -> Vec<String> {
        let mut texts: Vec<&str> = vec![&self.url];
        for kv in self.params.iter().chain(&self.headers).chain(&self.body.urlencoded).filter(|k| k.enabled) {
            texts.push(&kv.key);
            texts.push(&kv.value);
        }
        for f in self.body.form_data.iter().filter(|f| f.enabled) {
            texts.push(&f.key);
            texts.push(&f.value);
        }
        match self.body.mode {
            BodyMode::Raw => texts.push(&self.body.raw),
            BodyMode::GraphQl => {
                texts.push(&self.body.graphql_query);
                texts.push(&self.body.graphql_variables);
            }
            BodyMode::Binary => texts.push(&self.body.binary_path),
            _ => {}
        }
        for (_, t) in self.auth.text_fields() {
            texts.push(t);
        }
        texts.push(&self.ws.message);
        texts.push(&self.grpc.message);
        let mut out: Vec<String> = Vec::new();
        for t in texts {
            for n in crate::vars::names_in(t) {
                if !n.starts_with('$') && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        out
    }

    /// Reconstruye la tabla de params a partir de la URL. Los params
    /// desactivados se conservan al final.
    pub fn sync_params_from_url(&mut self) {
        let (_, parsed) = crate::urlparts::split_query(&self.url);
        let disabled: Vec<KeyValue> = self.params.iter().filter(|p| !p.enabled).cloned().collect();
        let mut new: Vec<KeyValue> = parsed;
        // conservar descripciones de params que siguen existiendo
        for p in &mut new {
            if let Some(old) = self.params.iter().find(|o| o.enabled && o.key == p.key) {
                p.description = old.description.clone();
            }
        }
        new.extend(disabled);
        self.params = new;
    }

    /// Deja una variable de ruta por cada `/:nombre` de la URL, conservando
    /// los valores y descripciones que ya tenían. Devuelve si cambió la lista
    /// de nombres.
    pub fn sync_path_vars_from_url(&mut self) -> bool {
        let names = crate::urlparts::path_var_names(&self.url);
        let changed = names.len() != self.path_vars.len()
            || names.iter().zip(&self.path_vars).any(|(n, v)| *n != v.key);
        if changed {
            let old = std::mem::take(&mut self.path_vars);
            self.path_vars = names
                .into_iter()
                .map(|n| match old.iter().find(|v| v.key == n) {
                    Some(v) => KeyValue { enabled: true, ..v.clone() },
                    None => KeyValue::new(&n, ""),
                })
                .collect();
        }
        changed
    }

    /// URL con las variables de ruta ya puestas (las `{{variables}}` siguen
    /// sin resolver).
    pub fn url_with_path_vars(&self) -> String {
        crate::urlparts::apply_path_vars(&self.url, &self.path_vars)
    }

    /// Reescribe la query de la URL a partir de los params activos.
    pub fn sync_url_from_params(&mut self) {
        let (base, _) = crate::urlparts::split_query(&self.url);
        self.url = crate::urlparts::join_query(&base, &self.params);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Folder {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default, skip_serializing_if = "Scripts::is_empty")]
    pub scripts: Scripts,
}

impl Folder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            items: Vec::new(),
            auth: Auth::Inherit,
            scripts: Scripts::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Folder(Folder),
    Request(Request),
}

impl Item {
    pub fn id(&self) -> Uuid {
        match self {
            Item::Folder(f) => f.id,
            Item::Request(r) => r.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Item::Folder(f) => &f.name,
            Item::Request(r) => &r.name,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Collection {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub variables: Vec<KeyValue>,
    #[serde(default = "no_auth")]
    pub auth: Auth,
    /// Scripts que corren antes y después de cada petición de la colección.
    #[serde(default, skip_serializing_if = "Scripts::is_empty")]
    pub scripts: Scripts,
}

fn no_auth() -> Auth {
    Auth::None
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            items: Vec::new(),
            variables: Vec::new(),
            auth: Auth::None,
            scripts: Scripts::default(),
        }
    }

    /// Busca un ítem por id en todo el árbol.
    pub fn find(&self, id: Uuid) -> Option<&Item> {
        fn walk(items: &[Item], id: Uuid) -> Option<&Item> {
            for it in items {
                if it.id() == id {
                    return Some(it);
                }
                if let Item::Folder(f) = it {
                    if let Some(x) = walk(&f.items, id) {
                        return Some(x);
                    }
                }
            }
            None
        }
        walk(&self.items, id)
    }

    pub fn find_mut(&mut self, id: Uuid) -> Option<&mut Item> {
        fn walk(items: &mut [Item], id: Uuid) -> Option<&mut Item> {
            for it in items {
                if it.id() == id {
                    return Some(it);
                }
                if let Item::Folder(f) = it {
                    if let Some(x) = walk(&mut f.items, id) {
                        return Some(x);
                    }
                }
            }
            None
        }
        walk(&mut self.items, id)
    }

    /// Lista de hijos de una carpeta (o de la raíz si `parent` es `None`).
    pub fn children_mut(&mut self, parent: Option<Uuid>) -> Option<&mut Vec<Item>> {
        match parent {
            None => Some(&mut self.items),
            Some(pid) => match self.find_mut(pid) {
                Some(Item::Folder(f)) => Some(&mut f.items),
                _ => None,
            },
        }
    }

    /// Quita un ítem del árbol y lo devuelve.
    pub fn remove(&mut self, id: Uuid) -> Option<Item> {
        fn walk(items: &mut Vec<Item>, id: Uuid) -> Option<Item> {
            if let Some(pos) = items.iter().position(|i| i.id() == id) {
                return Some(items.remove(pos));
            }
            for it in items.iter_mut() {
                if let Item::Folder(f) = it {
                    if let Some(x) = walk(&mut f.items, id) {
                        return Some(x);
                    }
                }
            }
            None
        }
        walk(&mut self.items, id)
    }

    /// Pone `item` justo después del ítem `after`, en la misma carpeta.
    /// Si `after` no existe, lo agrega al final de la raíz.
    pub fn insert_after(&mut self, after: Uuid, item: Item) {
        fn walk(items: &mut Vec<Item>, after: Uuid, item: &mut Option<Item>) {
            if let Some(pos) = items.iter().position(|i| i.id() == after) {
                if let Some(it) = item.take() {
                    items.insert(pos + 1, it);
                }
                return;
            }
            for it in items.iter_mut() {
                if item.is_none() {
                    return;
                }
                if let Item::Folder(f) = it {
                    walk(&mut f.items, after, item);
                }
            }
        }
        let mut slot = Some(item);
        walk(&mut self.items, after, &mut slot);
        if let Some(it) = slot {
            self.items.push(it);
        }
    }

    /// Pone `item` antes o después de `target`, en la carpeta de `target`.
    /// Si `target` no está, devuelve el ítem.
    pub fn insert_next_to(&mut self, target: Uuid, after: bool, item: Item) -> Result<(), Item> {
        fn walk(items: &mut Vec<Item>, target: Uuid, after: bool, item: &mut Option<Item>) {
            if let Some(pos) = items.iter().position(|i| i.id() == target) {
                if let Some(it) = item.take() {
                    items.insert(if after { pos + 1 } else { pos }, it);
                }
                return;
            }
            for it in items.iter_mut() {
                if item.is_none() {
                    return;
                }
                if let Item::Folder(f) = it {
                    walk(&mut f.items, target, after, item);
                }
            }
        }
        let mut slot = Some(item);
        walk(&mut self.items, target, after, &mut slot);
        match slot {
            Some(it) => Err(it),
            None => Ok(()),
        }
    }

    /// Carpetas de la colección en orden, con su profundidad (0 = raíz).
    pub fn folders(&self) -> Vec<(Uuid, String, usize)> {
        fn walk(items: &[Item], depth: usize, out: &mut Vec<(Uuid, String, usize)>) {
            for it in items {
                if let Item::Folder(f) = it {
                    out.push((f.id, f.name.clone(), depth));
                    walk(&f.items, depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, 0, &mut out);
        out
    }

    /// Id de la carpeta que contiene el ítem (`Some(None)` si está en la raíz).
    pub fn parent_of(&self, id: Uuid) -> Option<Option<Uuid>> {
        fn walk(items: &[Item], parent: Option<Uuid>, id: Uuid) -> Option<Option<Uuid>> {
            for it in items {
                if it.id() == id {
                    return Some(parent);
                }
                if let Item::Folder(f) = it {
                    if let Some(p) = walk(&f.items, Some(f.id), id) {
                        return Some(p);
                    }
                }
            }
            None
        }
        walk(&self.items, None, id)
    }

    /// Autenticación que hereda un ítem de sus carpetas y de la colección
    /// (sin contar la del propio ítem).
    pub fn parent_auth(&self, item_id: Uuid) -> Auth {
        fn walk<'a>(items: &'a [Item], id: Uuid, chain: &mut Vec<&'a Auth>) -> bool {
            for it in items {
                if it.id() == id {
                    return true;
                }
                if let Item::Folder(f) = it {
                    chain.push(&f.auth);
                    if walk(&f.items, id, chain) {
                        return true;
                    }
                    chain.pop();
                }
            }
            false
        }
        let mut chain = vec![&self.auth];
        if !walk(&self.items, item_id, &mut chain) {
            return Auth::None;
        }
        chain
            .into_iter()
            .rev()
            .find(|a| !matches!(a, Auth::Inherit))
            .cloned()
            .unwrap_or(Auth::None)
    }

    /// Scripts de la colección y de las carpetas que contienen a un ítem,
    /// de afuera hacia adentro (sin contar los del propio ítem). Se
    /// corren en ese orden antes del script de la petición.
    pub fn parent_scripts(&self, item_id: Uuid) -> Vec<(String, Scripts)> {
        fn walk(items: &[Item], id: Uuid, chain: &mut Vec<(String, Scripts)>) -> bool {
            for it in items {
                if it.id() == id {
                    return true;
                }
                if let Item::Folder(f) = it {
                    chain.push((format!("carpeta «{}»", f.name), f.scripts.clone()));
                    if walk(&f.items, id, chain) {
                        return true;
                    }
                    chain.pop();
                }
            }
            false
        }
        let mut chain = vec![("colección".to_string(), self.scripts.clone())];
        if !walk(&self.items, item_id, &mut chain) {
            return Vec::new();
        }
        chain.retain(|(_, s)| !s.is_empty());
        chain
    }

    /// Autenticación efectiva de una petición guardada en la colección.
    pub fn effective_auth(&self, request_id: Uuid) -> Auth {
        match self.find(request_id) {
            Some(Item::Request(r)) if !matches!(r.auth, Auth::Inherit) => r.auth.clone(),
            Some(_) => self.parent_auth(request_id),
            None => Auth::None,
        }
    }

    /// Todas las peticiones en orden (para ejecutar la colección).
    pub fn requests(&self) -> Vec<(String, &Request)> {
        fn walk<'a>(items: &'a [Item], prefix: &str, out: &mut Vec<(String, &'a Request)>) {
            for it in items {
                match it {
                    Item::Request(r) => out.push((format!("{prefix}{}", r.name), r)),
                    Item::Folder(f) => walk(&f.items, &format!("{prefix}{} / ", f.name), out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, "", &mut out);
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Environment {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<KeyValue>,
}

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            variables: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub at: DateTime<Utc>,
    pub request: Request,
    pub status: Option<u16>,
    pub duration_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub timeout_secs: u64,
    pub follow_redirects: bool,
    pub max_redirects: usize,
    pub verify_tls: bool,
    pub history_limit: usize,
    /// Proxy explícito (http://host:port). Vacío = usar el del sistema.
    pub proxy: String,
    /// Tamaño máximo de cuerpo que se muestra en pantalla (MB).
    pub max_display_mb: usize,
    /// Mostrar la respuesta con formato y colores (si no, tal cual llegó).
    pub pretty_response: bool,
    /// Último lenguaje elegido en «Generar código».
    pub code_lang: String,
    /// Al abrir, consultar si hay una versión nueva publicada.
    pub check_updates: bool,
    /// Certificados de cliente (TLS mutuo) por dominio.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub client_certs: Vec<ClientCert>,
    /// Ver las respuestas JSON como árbol plegable.
    pub json_tree: bool,
    /// La respuesta a la derecha de la petición (si no, debajo).
    pub response_beside: bool,
}

/// Certificado de cliente para un dominio: un par PEM (certificado y clave)
/// o un archivo PFX/P12 con su contraseña.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClientCert {
    pub enabled: bool,
    /// Dominio, con puerto opcional: `api.ejemplo.com`, `*.ejemplo.com`,
    /// `localhost:8443`.
    pub host: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cert_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pfx_path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
}

impl Default for ClientCert {
    fn default() -> Self {
        Self {
            enabled: true,
            host: String::new(),
            cert_path: String::new(),
            key_path: String::new(),
            pfx_path: String::new(),
            passphrase: String::new(),
        }
    }
}

impl ClientCert {
    /// ¿Corresponde a este destino? Sin puerto vale para cualquiera.
    pub fn matches(&self, host: &str, port: u16) -> bool {
        if !self.enabled {
            return false;
        }
        let pat = self.host.trim().trim_start_matches("https://").trim_start_matches("wss://").trim_end_matches('/');
        if pat.is_empty() {
            return false;
        }
        let (pat_host, pat_port) = match pat.rsplit_once(':') {
            Some((h, p)) if !h.contains(']') || h.ends_with(']') => match p.parse::<u16>() {
                Ok(p) => (h, Some(p)),
                Err(_) => (pat, None),
            },
            _ => (pat, None),
        };
        if let Some(p) = pat_port {
            if p != port {
                return false;
            }
        }
        let pat_host = pat_host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        let host = host.trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
        match pat_host.strip_prefix("*.") {
            Some(suffix) => host.len() > suffix.len() && host.ends_with(&format!(".{suffix}")),
            None => host == pat_host,
        }
    }

    /// Primer certificado activo que corresponde al destino.
    pub fn find<'a>(certs: &'a [ClientCert], host: &str, port: u16) -> Option<&'a ClientCert> {
        certs.iter().find(|c| c.matches(host, port))
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            timeout_secs: 30,
            follow_redirects: true,
            max_redirects: 10,
            verify_tls: true,
            history_limit: 200,
            proxy: String::new(),
            max_display_mb: 5,
            pretty_response: true,
            code_lang: "curl".into(),
            check_updates: true,
            client_certs: Vec::new(),
            json_tree: false,
            response_beside: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Workspace {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub active_environment: Option<Uuid>,
    pub globals: Vec<KeyValue>,
    pub history: VecDeque<HistoryEntry>,
    pub settings: Settings,
}

/// Dónde soltar un ítem arrastrado en el árbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    Before(Uuid),
    After(Uuid),
    /// Al final de una carpeta, o de la raíz de la colección con `None`.
    Into(Option<Uuid>),
}

impl Workspace {
    /// Mueve el ítem `id` de la colección `from` a `place` en la colección
    /// `to`. Devuelve falso, sin cambiar nada, si el destino no existe o si
    /// es la misma carpeta que se mueve (o algo dentro de ella).
    pub fn move_item_to(&mut self, from: Uuid, id: Uuid, to: Uuid, place: DropPlace) -> bool {
        let target = match place {
            DropPlace::Before(t) | DropPlace::After(t) => Some(t),
            DropPlace::Into(f) => f,
        };
        if target == Some(id) {
            return false;
        }
        let Some(dest) = self.collection(to) else { return false };
        match place {
            DropPlace::Into(Some(f)) if !matches!(dest.find(f), Some(Item::Folder(_))) => return false,
            DropPlace::Before(t) | DropPlace::After(t) if dest.find(t).is_none() => return false,
            _ => {}
        }
        let Some(moving) = self.collection(from).and_then(|c| c.find(id)) else { return false };
        if let (Item::Folder(f), Some(t)) = (moving, target) {
            if from == to && (Collection { items: f.items.clone(), ..Collection::new("") }).find(t).is_some() {
                return false;
            }
        }
        let Some(item) = self.collection_mut(from).and_then(|c| c.remove(id)) else { return false };
        let c = self.collection_mut(to).expect("destino comprobado");
        match place {
            DropPlace::Before(t) | DropPlace::After(t) => {
                if let Err(item) = c.insert_next_to(t, matches!(place, DropPlace::After(_)), item) {
                    c.items.push(item);
                }
            }
            DropPlace::Into(f) => match c.children_mut(f) {
                Some(list) => list.push(item),
                None => c.items.push(item),
            },
        }
        true
    }

    /// Da un id nuevo a cada colección, carpeta, petición o entorno que
    /// repita uno ya usado (puede pasar con archivos editados a mano o
    /// copiados). Sin esto, la app confunde dos peticiones con el mismo id.
    /// Devuelve cuántos ids cambió.
    pub fn ensure_unique_ids(&mut self) -> usize {
        fn walk(items: &mut [Item], seen: &mut std::collections::HashSet<Uuid>, fixed: &mut usize) {
            for it in items {
                match it {
                    Item::Request(r) => {
                        if !seen.insert(r.id) {
                            r.id = Uuid::new_v4();
                            seen.insert(r.id);
                            *fixed += 1;
                        }
                    }
                    Item::Folder(f) => {
                        if !seen.insert(f.id) {
                            f.id = Uuid::new_v4();
                            seen.insert(f.id);
                            *fixed += 1;
                        }
                        walk(&mut f.items, seen, fixed);
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut fixed = 0;
        for c in &mut self.collections {
            if !seen.insert(c.id) {
                c.id = Uuid::new_v4();
                seen.insert(c.id);
                fixed += 1;
            }
            walk(&mut c.items, &mut seen, &mut fixed);
        }
        let mut env_seen = std::collections::HashSet::new();
        for e in &mut self.environments {
            // el entorno activo sigue siendo el primero con ese id
            if !env_seen.insert(e.id) {
                e.id = Uuid::new_v4();
                env_seen.insert(e.id);
                fixed += 1;
            }
        }
        fixed
    }

    pub fn active_env(&self) -> Option<&Environment> {
        let id = self.active_environment?;
        self.environments.iter().find(|e| e.id == id)
    }

    pub fn collection(&self, id: Uuid) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn collection_mut(&mut self, id: Uuid) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    pub fn push_history(&mut self, entry: HistoryEntry) {
        self.history.push_front(entry);
        let limit = self.settings.history_limit.max(1);
        while self.history.len() > limit {
            self.history.pop_back();
        }
    }
}

/// Busca sin distinguir mayúsculas ni acentos comunes.
pub fn fold_text(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        })
        .collect()
}

/// Si la petición coincide con la búsqueda (ya pasada por `fold_text`):
/// por nombre, dirección o método. Todas las palabras tienen que aparecer.
pub fn request_matches(r: &Request, q: &str) -> bool {
    let hay = fold_text(&format!("{} {} {} {}", r.name, r.url, r.method.as_str(), r.kind.label()));
    q.split_whitespace().all(|w| hay.contains(w))
}

/// Copia del árbol con solo lo que coincide. Una carpeta cuyo nombre
/// coincide se queda entera; si no, se queda con los hijos que coinciden.
pub fn filter_items(items: &[Item], q: &str) -> Vec<Item> {
    let mut out = Vec::new();
    for it in items {
        match it {
            Item::Request(r) => {
                if request_matches(r, q) {
                    out.push(it.clone());
                }
            }
            Item::Folder(f) => {
                let name = fold_text(&f.name);
                if q.split_whitespace().all(|w| name.contains(w)) {
                    out.push(it.clone());
                    continue;
                }
                let kids = filter_items(&f.items, q);
                if !kids.is_empty() {
                    let mut g = f.clone();
                    g.items = kids;
                    out.push(Item::Folder(g));
                }
            }
        }
    }
    out
}

/// Cuántas peticiones hay en el árbol.
pub fn count_requests(items: &[Item]) -> usize {
    items
        .iter()
        .map(|it| match it {
            Item::Request(_) => 1,
            Item::Folder(f) => count_requests(&f.items),
        })
        .sum()
}

#[cfg(test)]
mod kind_tests {
    use super::*;

    #[test]
    fn search_keeps_matching_branches() {
        let mut a = Request::new(Method::Get, "http://x/usuarios");
        a.name = "Listar usuarios".into();
        let mut b = Request::new(Method::Post, "http://x/pedidos");
        b.name = "Crear pedido".into();
        let mut f = Folder::new("Errores");
        f.items.push(Item::Request(b.clone()));
        let items = vec![Item::Request(a.clone()), Item::Folder(f)];
        let q = fold_text("PEDIDO");
        let out = filter_items(&items, &q);
        assert_eq!(out.len(), 1);
        assert_eq!(count_requests(&out), 1);
        // por nombre de carpeta queda entera, y sin acentos
        assert_eq!(count_requests(&filter_items(&items, &fold_text("errores"))), 1);
        assert_eq!(count_requests(&filter_items(&items, &fold_text("post crear"))), 1);
        assert_eq!(count_requests(&filter_items(&items, &fold_text("lístar"))), 1);
        assert!(filter_items(&items, &fold_text("nada")).is_empty());
    }

    #[test]
    fn insert_after_stays_in_folder() {
        let r = Request::new(Method::Get, "http://a");
        let mut f = Folder::new("f");
        let fid = f.id;
        f.items.push(Item::Request(r.clone()));
        let mut c = Collection::new("c");
        c.items.push(Item::Folder(f));
        let copy = Request::new(Method::Get, "http://b");
        let cid = copy.id;
        c.insert_after(r.id, Item::Request(copy));
        assert_eq!(c.parent_of(cid), Some(Some(fid)));
        assert_eq!(c.folders().len(), 1);
        let other = Request::new(Method::Get, "http://c");
        let oid = other.id;
        c.insert_after(Uuid::new_v4(), Item::Request(other));
        assert_eq!(c.parent_of(oid), Some(None));
    }

    #[test]
    fn repeated_ids_are_replaced() {
        let r = Request::new(Method::Get, "http://a");
        let mut f = Folder::new("f");
        f.items.push(Item::Request(r.clone()));
        let mut c = Collection::new("c");
        c.items.push(Item::Request(r.clone()));
        c.items.push(Item::Folder(f));
        c.items.push(Item::Request(r.clone()));
        let mut ws = Workspace { collections: vec![c], ..Default::default() };
        assert_eq!(ws.ensure_unique_ids(), 2);
        let ids: Vec<Uuid> = ws.collections[0].requests().iter().map(|(_, r)| r.id).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], r.id, "el primero conserva su id");
        assert!(ids[1] != ids[0] && ids[2] != ids[0] && ids[1] != ids[2]);
        assert_eq!(ws.ensure_unique_ids(), 0);
    }


    #[test]
    fn realtime_requests_survive_a_save() {
        let mut ws = Request::default();
        ws.kind = RequestKind::WebSocket;
        ws.ws.saved.push("hola".into());
        let mut g = Request::default();
        g.kind = RequestKind::Grpc;
        g.grpc.method = "demo.v1.Saludos/Saludar".into();
        let items = vec![Item::Request(ws), Item::Request(g)];
        let json = serde_json::to_string(&items).unwrap();
        let back: Vec<Item> = serde_json::from_str(&json).unwrap();
        let kinds: Vec<_> = back
            .iter()
            .map(|i| match i {
                Item::Request(r) => r.kind,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(kinds, vec![RequestKind::WebSocket, RequestKind::Grpc]);
    }
}

#[cfg(test)]
mod move_tests {
    use super::*;

    fn names(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::Request(r) => r.name.clone(),
                Item::Folder(f) => format!("{}[{}]", f.name, names(&f.items).join(",")),
            })
            .collect()
    }

    fn req(n: &str) -> Request {
        Request { name: n.into(), ..Default::default() }
    }

    #[test]
    fn mueve_antes_despues_y_dentro() {
        let (a, b, c) = (req("a"), req("b"), req("c"));
        let mut f = Folder::new("F");
        let inner = req("x");
        f.items.push(Item::Request(inner.clone()));
        let mut col = Collection::new("C");
        col.items = vec![Item::Request(a.clone()), Item::Request(b.clone()), Item::Folder(f.clone()), Item::Request(c.clone())];
        let other = Collection::new("D");
        let (cid, did) = (col.id, other.id);
        let mut ws = Workspace { collections: vec![col, other], ..Default::default() };

        assert!(ws.move_item_to(cid, c.id, cid, DropPlace::Before(a.id)));
        assert_eq!(names(&ws.collections[0].items), ["c", "a", "b", "F[x]"]);
        assert!(ws.move_item_to(cid, c.id, cid, DropPlace::After(inner.id)));
        assert_eq!(names(&ws.collections[0].items), ["a", "b", "F[x,c]"]);
        assert!(ws.move_item_to(cid, a.id, cid, DropPlace::Into(Some(f.id))));
        assert_eq!(names(&ws.collections[0].items), ["b", "F[x,c,a]"]);
        // Una carpeta no entra en sí misma.
        assert!(!ws.move_item_to(cid, f.id, cid, DropPlace::After(inner.id)));
        assert!(!ws.move_item_to(cid, f.id, cid, DropPlace::Into(Some(f.id))));
        assert_eq!(names(&ws.collections[0].items), ["b", "F[x,c,a]"]);
        // A otra colección.
        assert!(ws.move_item_to(cid, f.id, did, DropPlace::Into(None)));
        assert_eq!(names(&ws.collections[0].items), ["b"]);
        assert_eq!(names(&ws.collections[1].items), ["F[x,c,a]"]);
        // Destino inexistente: no cambia nada.
        assert!(!ws.move_item_to(cid, b.id, did, DropPlace::Before(Uuid::new_v4())));
        assert_eq!(names(&ws.collections[0].items), ["b"]);
    }

    #[test]
    fn client_cert_matching() {
        let c = |h: &str| ClientCert { host: h.into(), cert_path: "x".into(), ..Default::default() };
        assert!(c("api.x.com").matches("api.x.com", 443));
        assert!(c("api.x.com").matches("API.X.com", 8443));
        assert!(!c("api.x.com:8443").matches("api.x.com", 443));
        assert!(c("api.x.com:8443").matches("api.x.com", 8443));
        assert!(c("*.x.com").matches("a.b.x.com", 443));
        assert!(!c("*.x.com").matches("x.com", 443));
        assert!(c("https://localhost:9443/").matches("localhost", 9443));
        assert!(c("[::1]:9443").matches("::1", 9443));
        assert!(!ClientCert { enabled: false, ..c("a.com") }.matches("a.com", 443));
    }
}
