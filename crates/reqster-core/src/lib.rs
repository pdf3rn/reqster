//! Núcleo de Reqster: modelo, variables, cliente HTTP, importación de
//! colecciones JSON y cURL, WebSocket, gRPC y guardado. Lo usan tanto la app de escritorio como la CLI.

pub mod actualizacion;
pub mod arbol_json;
pub mod bloque;
pub mod buscar;
pub mod codegen;
pub mod curl;
pub mod docs;
pub mod errores;
pub mod espacios;
pub mod firmas;
pub mod formato;
pub mod gitsync;
pub mod graphql;
pub mod grpc;
pub mod http;
pub mod model;
pub mod net;
pub mod oauth2;
pub mod openapi;
pub mod intercambio;
pub mod script;
pub mod sse;
pub mod store;
pub mod tiempos;
pub mod tls;
pub mod urlparts;
pub mod vars;
pub mod ws;

pub use http::{HttpClient, HttpError, ResponseData};
pub use model::*;
pub use vars::VarScope;
