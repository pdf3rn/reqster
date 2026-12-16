//! Reqster core: data model, variables, HTTP client, import of JSON
//! collections and cURL, WebSocket, gRPC and storage. Used by both the desktop app and the CLI.

pub mod cookies;
pub mod update_check;
pub mod json_tree;
pub mod binary;
pub mod bulk;
pub mod search;
pub mod session;
pub mod codegen;
pub mod curl;
pub mod docs;
pub mod errors;
pub mod spaces;
pub mod signing;
pub mod socketio;
pub mod formatting;
pub mod gitsync;
pub mod repo_changes;
pub mod repo_files;
pub mod graphql;
pub mod auto_headers;
pub mod header_hints;
pub mod grpc;
pub mod http;
pub mod i18n;
pub mod mock;
pub mod model;
pub mod mqtt;
pub mod net;
pub mod oauth2;
pub mod openapi;
pub mod interchange;
pub mod script;
pub mod sse;
pub mod store;
pub mod timing;
pub mod tls;
pub mod urlparts;
pub mod vars;
pub mod vault;
pub mod credentials;
pub mod ws;

pub use http::{HttpClient, HttpError, ResponseData};
pub use model::*;
pub use vars::VarScope;
