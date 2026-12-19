//! Data model: requests, collections, environments, history and settings.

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

/// Key/value row that can be turned on or off (params, headers, variables...).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct KeyValue {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Secret variable: the value is hidden on screen, kept encrypted on
    /// this computer and never written to a synced repo.
    #[serde(default, skip_serializing_if = "is_false")]
    pub secret: bool,
    /// On disk, the value of a secret variable, encrypted with the vault's
    /// key. In memory it is only kept while it could not be opened.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sealed: String,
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
            sealed: String::new(),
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
    /// Inherits the authentication of the folder or collection that holds it.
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

/// How the OAuth 2.0 token is obtained.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuth2Grant {
    /// The browser opens to sign in (with PKCE).
    #[default]
    AuthorizationCode,
    /// Only with the client id and secret (server to server).
    ClientCredentials,
    /// Username and password of the account owner.
    Password,
}

impl OAuth2Grant {
    pub const ALL: [OAuth2Grant; 3] = [OAuth2Grant::AuthorizationCode, OAuth2Grant::ClientCredentials, OAuth2Grant::Password];
    pub fn label(self) -> &'static str {
        match self {
            OAuth2Grant::AuthorizationCode => crate::t!("Authorization code"),
            OAuth2Grant::ClientCredentials => crate::t!("Client credentials"),
            OAuth2Grant::Password => crate::t!("Username and password"),
        }
    }
    /// The token can be requested without the user stepping in.
    pub fn is_automatic(self) -> bool {
        !matches!(self, OAuth2Grant::AuthorizationCode)
    }
}

/// Where the client id and secret go when requesting the token.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OAuth2ClientAuth {
    /// Authorization header: Basic.
    #[default]
    Header,
    /// client_id and client_secret fields in the body.
    Body,
}

/// OAuth 2.0 settings and the last token obtained.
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
    /// Prefix of the Authorization header (almost always "Bearer").
    pub header_prefix: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Token expiry in Unix seconds.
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

    /// The saved token is still good (with a 30 s margin).
    pub fn token_valid(&self, now: i64) -> bool {
        !self.access_token.trim().is_empty() && self.expires_at.is_none_or(|t| t > now + 30)
    }
}

/// Editable text fields for each authentication type: (id, label).
/// Labels are translation keys: show them through `i18n::tr`.
pub const AUTH_FIELD_LABELS: &[(&str, &str)] = &[
    ("token", crate::tk!("Token")),
    ("username", crate::tk!("Username")),
    ("password", crate::tk!("Password")),
    ("key", crate::tk!("Name")),
    ("value", crate::tk!("Value")),
    ("auth_url", crate::tk!("Authorization URL")),
    ("token_url", crate::tk!("Token URL")),
    ("client_id", crate::tk!("Client ID")),
    ("client_secret", crate::tk!("Client secret")),
    ("scope", crate::tk!("Scope")),
    ("redirect_uri", crate::tk!("Redirect URL")),
    ("header_prefix", crate::tk!("Header prefix")),
    ("access_token", crate::tk!("Access token")),
    ("refresh_token", crate::tk!("Refresh token")),
    ("access_key", crate::tk!("Access key")),
    ("secret_key", crate::tk!("Secret key")),
    ("region", crate::tk!("Region")),
    ("service", crate::tk!("Service")),
    ("session_token", crate::tk!("Session token")),
];

impl Auth {
    pub fn label(&self) -> &'static str {
        match self {
            Auth::Inherit => crate::t!("Inherit from parent"),
            Auth::None => crate::t!("No auth"),
            Auth::Bearer { .. } => "Bearer Token",
            Auth::Basic { .. } => "Basic Auth",
            Auth::ApiKey { .. } => "API Key",
            Auth::OAuth2(_) => "OAuth 2.0",
            Auth::Digest { .. } => "Digest Auth",
            Auth::AwsSigV4 { .. } => "AWS Signature",
        }
    }

    /// The text fields of this type, with their id (see `AUTH_FIELD_LABELS`).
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

    /// The text field with that id, if this type has it.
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

    /// Language for the editor syntax highlighting.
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
    /// Text, or the file path if `kind == File`.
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

/// Request body. The data of every mode is kept so nothing is lost
/// when switching between them.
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

impl Body {
    /// The body has something to send in its current type.
    pub fn has_content(&self) -> bool {
        match self.mode {
            BodyMode::None => false,
            BodyMode::Raw => !self.raw.trim().is_empty(),
            BodyMode::UrlEncoded => self.urlencoded.iter().any(|k| k.enabled && !k.key.trim().is_empty()),
            BodyMode::FormData => self.form_data.iter().any(|f| f.enabled && !f.key.trim().is_empty()),
            BodyMode::Binary => !self.binary_path.trim().is_empty(),
            BodyMode::GraphQl => !self.graphql_query.trim().is_empty(),
        }
    }

    /// The raw text as it is sent: a JSON body loses its comments.
    pub fn raw_to_send(&self) -> std::borrow::Cow<'_, str> {
        if self.raw_lang == RawLang::Json {
            std::borrow::Cow::Owned(crate::formatting::strip_json_comments(&self.raw))
        } else {
            std::borrow::Cow::Borrowed(&self.raw)
        }
    }
}

/// Request type: classic HTTP, WebSocket, gRPC, server-sent events (SSE),
/// Socket.IO or MQTT.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    #[default]
    Http,
    WebSocket,
    Grpc,
    /// Server-sent events: an HTTP request that stays open.
    Sse,
    /// Socket.IO (Engine.IO 4 over WebSocket).
    SocketIo,
    /// MQTT 3.1.1 over TCP or TLS.
    Mqtt,
}

impl RequestKind {
    pub fn label(self) -> &'static str {
        match self {
            RequestKind::Http => "HTTP",
            RequestKind::WebSocket => "WebSocket",
            RequestKind::Grpc => "gRPC",
            RequestKind::Sse => "SSE",
            RequestKind::SocketIo => "Socket.IO",
            RequestKind::Mqtt => "MQTT",
        }
    }

    /// Kinds that keep a connection open and show a message log.
    pub fn is_stream(&self) -> bool {
        matches!(self, RequestKind::WebSocket | RequestKind::Sse | RequestKind::SocketIo | RequestKind::Mqtt)
    }

    pub fn is_http(&self) -> bool {
        matches!(self, RequestKind::Http)
    }
}

/// Data specific to a WebSocket request.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct WsConfig {
    /// Message being written to send.
    pub message: String,
    /// Saved messages to resend with one click.
    pub saved: Vec<String>,
    /// Socket.IO: event to emit. MQTT: topic to publish to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub event: String,
    /// Socket.IO: ask the server to acknowledge each emit.
    #[serde(skip_serializing_if = "is_false")]
    pub ack: bool,
    /// Socket.IO: server path (empty means `/socket.io/`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// Socket.IO: JSON sent as `auth` when joining the namespace.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub auth_payload: String,
    /// MQTT: topics to subscribe to; the value is the QoS (0, 1 or 2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<KeyValue>,
    /// MQTT: QoS for publishing.
    #[serde(skip_serializing_if = "is_zero")]
    pub qos: u8,
    /// MQTT: keep the published message on the broker.
    #[serde(skip_serializing_if = "is_false")]
    pub retain: bool,
    /// MQTT: client identifier (empty means a random one).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_id: String,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl WsConfig {
    pub fn is_empty(&self) -> bool {
        *self == WsConfig::default()
    }
}

/// Data specific to a gRPC request.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GrpcConfig {
    /// Full method: `package.Service/Method`.
    pub method: String,
    /// Ask the server for the schema (server reflection). When `false` the
    /// .proto files are used.
    pub use_reflection: bool,
    pub proto_files: Vec<String>,
    pub import_paths: Vec<String>,
    /// Message in JSON. For client streaming methods a JSON array can be
    /// passed: each element is one message.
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
    /// Values of the path variables (`/users/:id`), in the order they
    /// appear in the URL.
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
    /// Stored as "protocol" because "kind" is already used by `Item`.
    #[serde(default, rename = "protocol", skip_serializing_if = "RequestKind::is_http")]
    pub kind: RequestKind,
    #[serde(default, skip_serializing_if = "WsConfig::is_empty")]
    pub ws: WsConfig,
    #[serde(default, skip_serializing_if = "GrpcConfig::is_default")]
    pub grpc: GrpcConfig,
    /// JavaScript scripts with the `rq` API.
    #[serde(default, skip_serializing_if = "Scripts::is_empty")]
    pub scripts: Scripts,
    /// Responses saved as examples.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
    /// Automatic headers the user turned off, by name (see
    /// [`crate::auto_headers`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_headers_off: Vec<String>,
    /// Settings that change how this request is sent. Each one left empty
    /// takes the app's value.
    #[serde(default, skip_serializing_if = "RequestSettings::is_default")]
    pub settings: RequestSettings,
}

/// HTTP version a request uses.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum HttpVersion {
    /// Whatever the server agrees to.
    #[default]
    Auto,
    Http1,
    Http2,
}

impl HttpVersion {
    pub const ALL: [HttpVersion; 3] = [HttpVersion::Auto, HttpVersion::Http1, HttpVersion::Http2];

    pub fn label(self) -> &'static str {
        match self {
            HttpVersion::Auto => "Auto",
            HttpVersion::Http1 => "HTTP/1.1",
            HttpVersion::Http2 => "HTTP/2",
        }
    }
}

/// How one request is sent, when it differs from the app's settings.
/// `None` means "like the app".
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RequestSettings {
    /// Total time limit in seconds (0 = no limit).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_redirects: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_tls: Option<bool>,
    /// Send saved cookies and save the ones that come back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cookies: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_version: Option<HttpVersion>,
    /// Empty text = no proxy, otherwise the proxy's URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
}

impl RequestSettings {
    pub fn is_default(&self) -> bool {
        *self == RequestSettings::default()
    }

    /// Whether anything besides cookies differs (a new client is needed).
    pub fn needs_client(&self) -> bool {
        RequestSettings { cookies: None, ..self.clone() } != RequestSettings::default()
    }

    /// How many settings differ from the app.
    pub fn count(&self) -> usize {
        [
            self.timeout_secs.is_some(),
            self.follow_redirects.is_some() || self.max_redirects.is_some(),
            self.verify_tls.is_some(),
            self.cookies.is_some(),
            self.http_version.is_some(),
            self.proxy.is_some(),
        ]
        .iter()
        .filter(|b| **b)
        .count()
    }

    /// Short lines for what differs, to show with the sent request.
    pub fn summary(&self) -> Vec<(String, String)> {
        let on = |b: bool| if b { crate::t!("On") } else { crate::t!("Off") }.to_string();
        let mut out = Vec::new();
        if let Some(t) = self.timeout_secs {
            let v = if t == 0 { crate::t!("No limit").to_string() } else { format!("{t} s") };
            out.push((crate::t!("Timeout").to_string(), v));
        }
        if self.follow_redirects == Some(false) {
            out.push((crate::t!("Follow redirects").to_string(), on(false)));
        } else if self.follow_redirects.is_some() || self.max_redirects.is_some() {
            let mut v = on(true);
            if let Some(m) = self.max_redirects {
                v = crate::t!("On, up to {n}", n = m).to_string();
            }
            out.push((crate::t!("Follow redirects").to_string(), v));
        }
        if let Some(b) = self.verify_tls {
            out.push((crate::t!("Verify TLS certificates").to_string(), on(b)));
        }
        if let Some(b) = self.cookies {
            out.push((crate::t!("Cookies").to_string(), on(b)));
        }
        if let Some(v) = self.http_version {
            out.push((crate::t!("HTTP version").to_string(), v.label().to_string()));
        }
        if let Some(p) = &self.proxy {
            let v = if p.trim().is_empty() { crate::t!("None").to_string() } else { p.trim().to_string() };
            out.push((crate::t!("Proxy").to_string(), v));
        }
        out
    }
}

/// Response saved as an example of a request.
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

/// Standard text for an HTTP status code ("OK", "Not Found"...).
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

/// Scripts of a request: the pre-request one runs before sending it and the
/// tests one after the response arrives.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scripts {
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "script_text")]
    pub pre_request: String,
    #[serde(default, skip_serializing_if = "String::is_empty", deserialize_with = "script_text")]
    pub tests: String,
}

fn script_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let code = String::deserialize(d)?;
    Ok(legacy_api(&code))
}

/// Scripts written for other clients call the API object `pm`; Reqster
/// calls it `rq`. Rewrites `pm.` and `pm[` at word starts so imported
/// scripts run as they are. Saved collections from before the rename go
/// through it too when they are read.
pub(crate) fn legacy_api(code: &str) -> String {
    const OLD: &str = "pm";
    let b = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0;
    while i < b.len() {
        let word_start = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'$' || b[i - 1] == b'.');
        if word_start && code[i..].starts_with(OLD) && matches!(b.get(i + 2), Some(b'.') | Some(b'[')) {
            out.push_str("rq");
            i += 2;
            continue;
        }
        let ch = code[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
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
            name: crate::t!("New request").into(),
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
            auto_headers_off: Vec::new(),
            settings: RequestSettings::default(),
        }
    }
}

impl Request {
    /// The automatic header `name` is sent (the user did not turn it off).
    pub fn auto_header_on(&self, name: &str) -> bool {
        !self.auto_headers_off.iter().any(|h| h.eq_ignore_ascii_case(name))
    }

    /// Turns an automatic header on or off.
    pub fn set_auto_header(&mut self, name: &str, on: bool) {
        self.auto_headers_off.retain(|h| !h.eq_ignore_ascii_case(name));
        if !on {
            self.auto_headers_off.push(name.to_string());
        }
    }

    pub fn new(method: Method, url: impl Into<String>) -> Self {
        let mut r = Request {
            method,
            url: url.into(),
            ..Default::default()
        };
        r.sync_params_from_url();
        r
    }

    /// Names of the `{{...}}` variables the request uses, in the order they
    /// appear (without repeats and without dynamic ones like `$guid`).
    pub fn variable_names(&self) -> Vec<String> {
        let raw = self.body.raw_to_send();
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
            BodyMode::Raw => texts.push(&raw),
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

    /// Rebuilds the params table from the URL. Disabled params are kept
    /// at the end.
    pub fn sync_params_from_url(&mut self) {
        let (_, parsed) = crate::urlparts::split_query(&self.url);
        let disabled: Vec<KeyValue> = self.params.iter().filter(|p| !p.enabled).cloned().collect();
        let mut new: Vec<KeyValue> = parsed;
        // keep descriptions of params that still exist
        for p in &mut new {
            if let Some(old) = self.params.iter().find(|o| o.enabled && o.key == p.key) {
                p.description = old.description.clone();
            }
        }
        new.extend(disabled);
        self.params = new;
    }

    /// Leaves one path variable for each `/:name` in the URL, keeping the
    /// values and descriptions they already had. Returns whether the list
    /// of names changed.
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

    /// URL with the path variables filled in (the `{{variables}}` are still
    /// unresolved).
    pub fn url_with_path_vars(&self) -> String {
        crate::urlparts::apply_path_vars(&self.url, &self.path_vars)
    }

    /// Rewrites the URL query from the enabled params.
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
    /// Variables for the requests inside the folder. They win over every
    /// other place: the inner folder first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<KeyValue>,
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
            variables: Vec::new(),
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
    /// Scripts that run before and after each request in the collection.
    #[serde(default, skip_serializing_if = "Scripts::is_empty")]
    pub scripts: Scripts,
    /// Keeps the cookies that responses set and sends them back on the
    /// next requests (see `cookies`). On unless turned off.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub keep_cookies: bool,
}

fn is_true(b: &bool) -> bool {
    *b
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
            keep_cookies: true,
        }
    }

    /// Finds an item by id in the whole tree.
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

    /// List of children of a folder (or of the root when `parent` is `None`).
    pub fn children_mut(&mut self, parent: Option<Uuid>) -> Option<&mut Vec<Item>> {
        match parent {
            None => Some(&mut self.items),
            Some(pid) => match self.find_mut(pid) {
                Some(Item::Folder(f)) => Some(&mut f.items),
                _ => None,
            },
        }
    }

    /// Removes an item from the tree and returns it.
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

    /// Puts `item` right after the item `after`, in the same folder.
    /// If `after` does not exist, adds it at the end of the root.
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

    /// Puts `item` before or after `target`, in the folder of `target`.
    /// If `target` is not there, returns the item.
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

    /// Folders of the collection in order, with their depth (0 = root).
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

    /// Id of the folder that holds the item (`Some(None)` if it is at the root).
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

    /// Folders that hold an item, from the outside in.
    pub fn folder_chain(&self, item_id: Uuid) -> Vec<&Folder> {
        fn walk<'a>(items: &'a [Item], id: Uuid, chain: &mut Vec<&'a Folder>) -> bool {
            for it in items {
                if it.id() == id {
                    return true;
                }
                if let Item::Folder(f) = it {
                    chain.push(f);
                    if walk(&f.items, id, chain) {
                        return true;
                    }
                    chain.pop();
                }
            }
            false
        }
        let mut chain = Vec::new();
        if !walk(&self.items, item_id, &mut chain) {
            chain.clear();
        }
        chain
    }

    /// Variables of the folders that hold an item, from the outside in, so
    /// the inner folder wins when they are layered in this order.
    pub fn folder_variables(&self, item_id: Uuid) -> Vec<KeyValue> {
        self.folder_chain(item_id).into_iter().flat_map(|f| f.variables.iter().cloned()).collect()
    }

    /// A folder by id, to change it.
    pub fn folder_mut(&mut self, folder_id: Uuid) -> Option<&mut Folder> {
        match self.find_mut(folder_id) {
            Some(Item::Folder(f)) => Some(f),
            _ => None,
        }
    }

    /// Authentication an item inherits from its folders and the collection
    /// (not counting the item's own).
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

    /// Scripts of the collection and of the folders that hold an item, from
    /// the outside in (not counting the item's own). They run in that order
    /// before the request script.
    pub fn parent_scripts(&self, item_id: Uuid) -> Vec<(String, Scripts)> {
        fn walk(items: &[Item], id: Uuid, chain: &mut Vec<(String, Scripts)>) -> bool {
            for it in items {
                if it.id() == id {
                    return true;
                }
                if let Item::Folder(f) = it {
                    chain.push((crate::t!("folder '{name}'", name = f.name), f.scripts.clone()));
                    if walk(&f.items, id, chain) {
                        return true;
                    }
                    chain.pop();
                }
            }
            false
        }
        let mut chain = vec![(crate::t!("collection").to_string(), self.scripts.clone())];
        if !walk(&self.items, item_id, &mut chain) {
            return Vec::new();
        }
        chain.retain(|(_, s)| !s.is_empty());
        chain
    }

    /// Effective authentication of a request saved in the collection.
    pub fn effective_auth(&self, request_id: Uuid) -> Auth {
        match self.find(request_id) {
            Some(Item::Request(r)) if !matches!(r.auth, Auth::Inherit) => r.auth.clone(),
            Some(_) => self.parent_auth(request_id),
            None => Auth::None,
        }
    }

    /// All requests in order (to run the collection).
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
    /// Variables every collection sees with this environment.
    #[serde(default)]
    pub variables: Vec<KeyValue>,
    /// Variables of this environment for one collection alone. They win
    /// over the shared ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collections: Vec<EnvSection>,
    /// Color that marks the environment (one of [`Environment::COLORS`]),
    /// so a production one can stand out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Environment {
    /// Names of the colors an environment can take.
    pub const COLORS: [&'static str; 7] = ["red", "amber", "green", "teal", "blue", "purple", "pink"];

    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            variables: Vec::new(),
            collections: Vec::new(),
            color: None,
        }
    }

    /// Variables of this environment for one collection, if it has any.
    pub fn section(&self, collection: Uuid) -> Option<&Vec<KeyValue>> {
        self.collections.iter().find(|s| s.collection == collection).map(|s| &s.variables)
    }

    /// Variables of this environment for one collection, made if missing.
    pub fn section_mut(&mut self, collection: Uuid) -> &mut Vec<KeyValue> {
        let ix = match self.collections.iter().position(|s| s.collection == collection) {
            Some(ix) => ix,
            None => {
                self.collections.push(EnvSection { collection, variables: Vec::new() });
                self.collections.len() - 1
            }
        };
        &mut self.collections[ix].variables
    }

    /// Drops the sections that are empty or whose collection is gone.
    pub fn tidy_sections(&mut self, collections: &[Uuid]) {
        self.collections
            .retain(|s| collections.contains(&s.collection) && s.variables.iter().any(|k| !k.is_blank()));
    }

    /// The enabled value of `key` for a collection: its section first, then
    /// the shared variables.
    pub fn value_for(&self, collection: Option<Uuid>, key: &str) -> Option<&KeyValue> {
        collection
            .and_then(|c| self.section(c))
            .and_then(|l| l.iter().rev().find(|k| k.enabled && k.key == key))
            .or_else(|| self.variables.iter().rev().find(|k| k.enabled && k.key == key))
    }

    /// Sets or removes `key` the way a script does: where it already is
    /// (the collection's section first), otherwise in the collection's
    /// section, or in the shared ones when there is no collection.
    pub fn set_for(&mut self, collection: Option<Uuid>, key: &str, value: Option<&str>) {
        let in_section = collection.is_some_and(|c| self.section(c).is_some_and(|l| l.iter().any(|k| k.key == key)));
        let in_shared = self.variables.iter().any(|k| k.key == key);
        let list = match collection {
            Some(c) if in_section || !in_shared => self.section_mut(c),
            _ => &mut self.variables,
        };
        set_kv(list, key, value);
    }
}

/// Variables of an environment for one collection.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvSection {
    pub collection: Uuid,
    #[serde(default)]
    pub variables: Vec<KeyValue>,
}

/// Sets `key` in a list (the existing entry, or a new one at the end), or
/// removes it with `None`.
pub fn set_kv(list: &mut Vec<KeyValue>, key: &str, value: Option<&str>) {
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

/// Which list of variables, with a key that stays the same between saves:
/// `g` (globals), `e:<id>` (environment, shared), `e:<id>:<collection>`,
/// `c:<id>` (collection) and `f:<id>` (folder).
pub fn var_lists_mut(ws: &mut Workspace, f: &mut dyn FnMut(String, &mut Vec<KeyValue>)) {
    f("g".into(), &mut ws.globals);
    for e in &mut ws.environments {
        f(format!("e:{}", e.id), &mut e.variables);
        for s in &mut e.collections {
            f(format!("e:{}:{}", e.id, s.collection), &mut s.variables);
        }
    }
    for c in &mut ws.collections {
        collection_var_lists_mut(c, f);
    }
}

/// Like [`var_lists_mut`], to read.
pub fn var_lists(ws: &Workspace, f: &mut dyn FnMut(String, &[KeyValue])) {
    fn items(list: &[Item], f: &mut dyn FnMut(String, &[KeyValue])) {
        for it in list {
            if let Item::Folder(fo) = it {
                f(format!("f:{}", fo.id), &fo.variables);
                items(&fo.items, f);
            }
        }
    }
    f("g".into(), &ws.globals);
    for e in &ws.environments {
        f(format!("e:{}", e.id), &e.variables);
        for s in &e.collections {
            f(format!("e:{}:{}", e.id, s.collection), &s.variables);
        }
    }
    for c in &ws.collections {
        f(format!("c:{}", c.id), &c.variables);
        items(&c.items, f);
    }
}

/// The lists of variables of a collection and its folders, as
/// [`var_lists_mut`] names them.
pub fn collection_var_lists_mut(c: &mut Collection, f: &mut dyn FnMut(String, &mut Vec<KeyValue>)) {
    fn items(list: &mut [Item], f: &mut dyn FnMut(String, &mut Vec<KeyValue>)) {
        for it in list {
            if let Item::Folder(fo) = it {
                f(format!("f:{}", fo.id), &mut fo.variables);
                items(&mut fo.items, f);
            }
        }
    }
    f(format!("c:{}", c.id), &mut c.variables);
    items(&mut c.items, f);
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
    /// Explicit proxy (http://host:port). Empty = use the system one.
    pub proxy: String,
    /// Maximum body size shown on screen (MB).
    pub max_display_mb: usize,
    /// Show the response formatted and colored (otherwise as it came).
    pub pretty_response: bool,
    /// Last language chosen in "Generate code".
    pub code_lang: String,
    /// On start, check whether a new version has been published.
    pub check_updates: bool,
    /// Client certificates (mutual TLS) by domain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub client_certs: Vec<ClientCert>,
    /// Show JSON responses as a collapsible tree.
    pub json_tree: bool,
    /// Response to the right of the request (otherwise below).
    pub response_beside: bool,
    /// Show web pages in the response as a preview.
    pub html_preview: bool,
    /// Before sending, warn about variables or vault secrets with no value.
    pub warn_missing_vars: bool,
    /// Never use a proxy, not even the system one. Only set by a request's
    /// own settings.
    #[serde(skip)]
    pub no_proxy: bool,
    /// Only set by a request's own settings.
    #[serde(skip)]
    pub http_version: HttpVersion,
}

/// Client certificate for a domain: a PEM pair (certificate and key)
/// or a PFX/P12 file with its password.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClientCert {
    pub enabled: bool,
    /// Domain, with an optional port: `api.example.com`, `*.example.com`,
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
    /// Does it apply to this target? Without a port it matches any.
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

    /// First enabled certificate that matches the target.
    pub fn find<'a>(certs: &'a [ClientCert], host: &str, port: u16) -> Option<&'a ClientCert> {
        certs.iter().find(|c| c.matches(host, port))
    }
}

impl Settings {
    /// These settings with the ones a request changes.
    pub fn with_request(&self, rs: &RequestSettings) -> Settings {
        let mut s = self.clone();
        if let Some(t) = rs.timeout_secs {
            s.timeout_secs = t;
        }
        if let Some(b) = rs.follow_redirects {
            s.follow_redirects = b;
        }
        if let Some(m) = rs.max_redirects {
            s.max_redirects = m;
        }
        if let Some(b) = rs.verify_tls {
            s.verify_tls = b;
        }
        if let Some(v) = rs.http_version {
            s.http_version = v;
        }
        if let Some(p) = &rs.proxy {
            s.proxy = p.trim().to_string();
            s.no_proxy = s.proxy.is_empty();
        }
        s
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
            html_preview: false,
            warn_missing_vars: true,
            no_proxy: false,
            http_version: HttpVersion::Auto,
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
    /// The old local vault's secrets were already added as secret global
    /// variables (see [`crate::vault::fold_into`]).
    #[serde(skip_serializing_if = "is_false")]
    pub vault_folded: bool,
}

/// Where to drop an item dragged in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    Before(Uuid),
    After(Uuid),
    /// At the end of a folder, or of the collection root with `None`.
    Into(Option<Uuid>),
}

impl Workspace {
    /// Moves item `id` from collection `from` to `place` in collection
    /// `to`. Returns false, changing nothing, if the target does not exist
    /// or if it is the same folder being moved (or something inside it).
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
        let c = self.collection_mut(to).expect("target checked above");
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

    /// Gives a new id to each collection, folder, request or environment
    /// that repeats one already in use (can happen with hand edited or
    /// copied files). Without this, the app mixes up two requests with the
    /// same id. Returns how many ids it changed.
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
            // the active environment is still the first one with that id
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

/// Searches ignoring case and common accents.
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

/// Whether the request matches the search (already passed through
/// `fold_text`): by name, address or method. Every word has to appear.
pub fn request_matches(r: &Request, q: &str) -> bool {
    let haystack = fold_text(&format!("{} {} {} {}", r.name, r.url, r.method.as_str(), r.kind.label()));
    q.split_whitespace().all(|w| haystack.contains(w))
}

/// Copy of the tree with only what matches. A folder whose name matches
/// stays whole; otherwise it keeps the children that match.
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

/// How many requests there are in the tree.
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
        let mut a = Request::new(Method::Get, "http://x/users");
        a.name = "List users".into();
        let mut b = Request::new(Method::Post, "http://x/orders");
        b.name = "Create order".into();
        let mut f = Folder::new("Errors");
        f.items.push(Item::Request(b.clone()));
        let items = vec![Item::Request(a.clone()), Item::Folder(f)];
        let q = fold_text("ORDER");
        let out = filter_items(&items, &q);
        assert_eq!(out.len(), 1);
        assert_eq!(count_requests(&out), 1);
        // a folder matched by name stays whole, and accents are ignored
        assert_eq!(count_requests(&filter_items(&items, &fold_text("errors"))), 1);
        assert_eq!(count_requests(&filter_items(&items, &fold_text("post create"))), 1);
        assert_eq!(count_requests(&filter_items(&items, &fold_text("líst"))), 1);
        assert!(filter_items(&items, &fold_text("nothing")).is_empty());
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
        assert_eq!(ids[0], r.id, "the first one keeps its id");
        assert!(ids[1] != ids[0] && ids[2] != ids[0] && ids[1] != ids[2]);
        assert_eq!(ws.ensure_unique_ids(), 0);
    }


    #[test]
    fn realtime_requests_survive_a_save() {
        let mut ws = Request::default();
        ws.kind = RequestKind::WebSocket;
        ws.ws.saved.push("hello".into());
        let mut g = Request::default();
        g.kind = RequestKind::Grpc;
        g.grpc.method = "demo.v1.Greeter/SayHello".into();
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
    fn moves_before_after_and_inside() {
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
        // A folder does not go into itself.
        assert!(!ws.move_item_to(cid, f.id, cid, DropPlace::After(inner.id)));
        assert!(!ws.move_item_to(cid, f.id, cid, DropPlace::Into(Some(f.id))));
        assert_eq!(names(&ws.collections[0].items), ["b", "F[x,c,a]"]);
        // To another collection.
        assert!(ws.move_item_to(cid, f.id, did, DropPlace::Into(None)));
        assert_eq!(names(&ws.collections[0].items), ["b"]);
        assert_eq!(names(&ws.collections[1].items), ["F[x,c,a]"]);
        // Missing target: nothing changes.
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
