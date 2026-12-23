//! The request files Ferry reads, turned into the requests they hold and written back. It sends
//! nothing: ferry-core's `api` does that.

pub mod adapters;
pub mod client_parser;
pub mod http_request;
pub mod metadata;
pub mod protocol;
pub mod types;

pub use adapters::{
    BrunoAdapter, BrunoError, CurlAdapter, CurlError, HarAdapter, HarCollection, HarError,
    HarExportEntry, HarImportOptions, OpenApiAdapter, OpenApiCollection, OpenApiError,
    OpenCollection, OpenCollectionAdapter, OpenCollectionError, PostmanAdapter, PostmanCollection,
    PostmanError,
};
pub use http_request::{
    Body, Headers, MultipartPart, PartContent, RequestEntry, Script, Url, UrlSegment,
};
pub use metadata::Metadata;
pub use protocol::{GraphQlOperationType, GraphQlRequest, GrpcRequest, ProtocolRequest};
pub use types::{HttpRequest, TestCase};

/// The assertions of Lua post-scripts (`expect`, `test`, `results`): a script returning a function
/// that makes them, a set for each run.
pub const LUA_ASSERTIONS: &str = include_str!("assert_framework.lua");
