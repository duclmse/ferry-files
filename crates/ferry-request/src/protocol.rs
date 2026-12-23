//! Protocol-agnostic request and response envelopes.
//!
//! This crate is network-free; these types carry the data needed to execute a
//! request but do not import tonic, prost, or any GraphQL crate.  Protocol-
//! specific transcoding (JSON <-> proto bytes, query building) happens in the
//! crate that owns the runner.

use serde::{Deserialize, Serialize};

use crate::types::HttpRequest;

// -- GraphQL ------------------------------------------------------------------

/// Which kind of GraphQL operation this request represents.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphQlOperationType {
    #[default]
    Query,
    Mutation,
    Subscription,
}

/// A GraphQL request sent over HTTP (queries/mutations) or WebSocket
/// (subscriptions).
///
/// The `message_json` payload is a JSON string (`{"query":"…","variables":{…}}`),
/// assembled from `query` + `variables` + `operation_name` at run-time.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GraphQlRequest {
    /// Full HTTP URL of the GraphQL endpoint, e.g. `http://localhost:4000/graphql`.
    pub endpoint: String,

    /// The GraphQL query/mutation/subscription document.
    pub query: String,

    /// Optional operation name when the document contains multiple operations.
    pub operation_name: Option<String>,

    /// JSON-encoded variables object (`"{}"` when empty).
    pub variables_json: String,

    pub operation_type: GraphQlOperationType,
}

// -- gRPC ---------------------------------------------------------------------

/// A gRPC unary request.
///
/// The request message is stored as a JSON string so that this crate stays
/// free of prost/tonic.  The runner transcodes JSON → proto bytes before
/// sending and proto bytes → JSON after receiving.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GrpcRequest {
    /// Full gRPC endpoint, e.g. `grpc://localhost:50051` (scheme optional --
    /// defaults to `http` for plain-text, `https` for TLS).
    pub endpoint: String,
    /// Fully-qualified service name, e.g. `helloworld.Greeter`.
    /// May be empty when parsed from the URL (`grpc://host/Service/Method`).
    pub service: String,
    /// Bare method name, e.g. `SayHello`.
    pub method: String,
    /// The request message serialised as a JSON object string, e.g. `{"name":"World"}`.
    pub message_json: String,
    /// gRPC metadata headers (equivalent of HTTP headers).
    pub metadata: Vec<(String, String)>,
    /// Path to the `.proto` file describing the service (resolved at run-time
    /// relative to the `.http` file's directory).
    pub proto_file: Option<String>,
}

// -- ProtocolRequest ----------------------------------------------------------

/// The request payload for a single test case, covering all supported protocols.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase")]
pub enum ProtocolRequest {
    Http(HttpRequest),
    Grpc(GrpcRequest),
    GraphQl(GraphQlRequest),
}

impl ProtocolRequest {
    /// Return the inner `HttpRequest`, or `None` for gRPC / GraphQL requests.
    pub fn as_http(&self) -> Option<&HttpRequest> {
        if let Self::Http(r) = self {
            Some(r)
        } else {
            None
        }
    }

    /// Return a mutable reference to the inner `HttpRequest`.
    pub fn as_http_mut(&mut self) -> Option<&mut HttpRequest> {
        if let Self::Http(r) = self {
            Some(r)
        } else {
            None
        }
    }

    /// Convenience: the URL / endpoint string regardless of protocol.
    pub fn endpoint(&self) -> &str {
        match self {
            Self::Http(r) => &r.url,
            Self::Grpc(r) => &r.endpoint,
            Self::GraphQl(r) => &r.endpoint,
        }
    }

    /// Convenience: the method / operation label regardless of protocol.
    pub fn label(&self) -> &str {
        match self {
            Self::Http(r) => &r.method,
            Self::Grpc(r) => &r.method,
            Self::GraphQl(r) => match r.operation_type {
                GraphQlOperationType::Query => "QUERY",
                GraphQlOperationType::Mutation => "MUTATION",
                GraphQlOperationType::Subscription => "SUBSCRIPTION",
            },
        }
    }
}

impl Default for ProtocolRequest {
    fn default() -> Self {
        Self::Http(HttpRequest::default())
    }
}

impl From<HttpRequest> for ProtocolRequest {
    fn from(r: HttpRequest) -> Self {
        Self::Http(r)
    }
}

impl From<GrpcRequest> for ProtocolRequest {
    fn from(r: GrpcRequest) -> Self {
        Self::Grpc(r)
    }
}

impl From<GraphQlRequest> for ProtocolRequest {
    fn from(r: GraphQlRequest) -> Self {
        Self::GraphQl(r)
    }
}

// -- Tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::HttpRequest;

    fn make_http() -> HttpRequest {
        HttpRequest::get("http://example.com/path")
    }

    fn make_grpc() -> GrpcRequest {
        GrpcRequest {
            endpoint: "grpc://localhost:50051".to_string(),
            service: "helloworld.Greeter".to_string(),
            method: "SayHello".to_string(),
            message_json: r#"{"name":"World"}"#.to_string(),
            metadata: vec![("x-request-id".to_string(), "abc".to_string())],
            proto_file: None,
        }
    }

    fn make_graphql(op: GraphQlOperationType) -> GraphQlRequest {
        GraphQlRequest {
            endpoint: "http://localhost:4000/graphql".to_string(),
            query: "query { users { id } }".to_string(),
            operation_name: None,
            variables_json: "{}".to_string(),
            operation_type: op,
        }
    }

    // -- as_http / as_http_mut ------------------------------------------------

    #[test]
    fn as_http_returns_some_for_http_variant() {
        let r = ProtocolRequest::Http(make_http());
        assert!(r.as_http().is_some());
    }

    #[test]
    fn as_http_returns_none_for_grpc_variant() {
        let r = ProtocolRequest::Grpc(make_grpc());
        assert!(r.as_http().is_none());
    }

    #[test]
    fn as_http_returns_none_for_graphql_variant() {
        let r = ProtocolRequest::GraphQl(make_graphql(GraphQlOperationType::Query));
        assert!(r.as_http().is_none());
    }

    #[test]
    fn as_http_mut_allows_mutation() {
        let mut r = ProtocolRequest::Http(make_http());
        {
            let inner = r.as_http_mut().expect("should be Some for Http");
            inner.method = "POST".to_string();
        }
        assert_eq!(r.as_http().unwrap().method, "POST");
    }

    #[test]
    fn as_http_mut_returns_none_for_grpc() {
        let mut r = ProtocolRequest::Grpc(make_grpc());
        assert!(r.as_http_mut().is_none());
    }

    // -- endpoint -------------------------------------------------------------

    #[test]
    fn endpoint_returns_url_for_http() {
        let r = ProtocolRequest::Http(make_http());
        assert_eq!(r.endpoint(), "http://example.com/path");
    }

    #[test]
    fn endpoint_returns_endpoint_for_grpc() {
        let r = ProtocolRequest::Grpc(make_grpc());
        assert_eq!(r.endpoint(), "grpc://localhost:50051");
    }

    #[test]
    fn endpoint_returns_endpoint_for_graphql() {
        let r = ProtocolRequest::GraphQl(make_graphql(GraphQlOperationType::Mutation));
        assert_eq!(r.endpoint(), "http://localhost:4000/graphql");
    }

    // -- label ----------------------------------------------------------------

    #[test]
    fn label_returns_method_for_http() {
        let mut req = make_http();
        req.method = "DELETE".to_string();
        let r = ProtocolRequest::Http(req);
        assert_eq!(r.label(), "DELETE");
    }

    #[test]
    fn label_returns_method_for_grpc() {
        let r = ProtocolRequest::Grpc(make_grpc());
        assert_eq!(r.label(), "SayHello");
    }

    #[test]
    fn label_returns_query_for_graphql_query() {
        let r = ProtocolRequest::GraphQl(make_graphql(GraphQlOperationType::Query));
        assert_eq!(r.label(), "QUERY");
    }

    #[test]
    fn label_returns_mutation_for_graphql_mutation() {
        let r = ProtocolRequest::GraphQl(make_graphql(GraphQlOperationType::Mutation));
        assert_eq!(r.label(), "MUTATION");
    }

    #[test]
    fn label_returns_subscription_for_graphql_subscription() {
        let r = ProtocolRequest::GraphQl(make_graphql(GraphQlOperationType::Subscription));
        assert_eq!(r.label(), "SUBSCRIPTION");
    }

    // -- From impls -----------------------------------------------------------

    #[test]
    fn from_http_request_wraps_in_http_variant() {
        let req = make_http();
        let pr: ProtocolRequest = req.into();
        assert!(matches!(pr, ProtocolRequest::Http(_)));
    }

    #[test]
    fn from_grpc_request_wraps_in_grpc_variant() {
        let req = make_grpc();
        let pr: ProtocolRequest = req.into();
        assert!(matches!(pr, ProtocolRequest::Grpc(_)));
    }

    #[test]
    fn from_graphql_request_wraps_in_graphql_variant() {
        let req = make_graphql(GraphQlOperationType::Query);
        let pr: ProtocolRequest = req.into();
        assert!(matches!(pr, ProtocolRequest::GraphQl(_)));
    }

    // -- Default impls --------------------------------------------------------

    #[test]
    fn protocol_request_default_is_http_with_empty_url() {
        let pr = ProtocolRequest::default();
        match &pr {
            ProtocolRequest::Http(r) => assert_eq!(r.url, ""),
            other => panic!("expected Http variant, got {:?}", other),
        }
    }

    #[test]
    fn graphql_operation_type_default_is_query() {
        assert_eq!(GraphQlOperationType::default(), GraphQlOperationType::Query);
    }

    // -- GrpcRequest defaults -------------------------------------------------

    #[test]
    fn grpc_request_default_fields() {
        let r = GrpcRequest::default();
        assert_eq!(r.endpoint, "");
        assert_eq!(r.service, "");
        assert_eq!(r.method, "");
        assert_eq!(r.message_json, "");
        assert!(r.metadata.is_empty());
        assert!(r.proto_file.is_none());
    }

    // -- GraphQlRequest defaults ----------------------------------------------

    #[test]
    fn graphql_request_default_fields() {
        let r = GraphQlRequest::default();
        assert_eq!(r.endpoint, "");
        assert_eq!(r.query, "");
        assert!(r.operation_name.is_none());
        assert_eq!(r.variables_json, "");
        assert_eq!(r.operation_type, GraphQlOperationType::Query);
    }

    // -- Serde round-trips ----------------------------------------------------

    #[test]
    fn graphql_operation_type_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&GraphQlOperationType::Query).unwrap(),
            "\"query\""
        );
        assert_eq!(
            serde_json::to_string(&GraphQlOperationType::Mutation).unwrap(),
            "\"mutation\""
        );
        assert_eq!(
            serde_json::to_string(&GraphQlOperationType::Subscription).unwrap(),
            "\"subscription\""
        );
    }

    #[test]
    fn graphql_operation_type_round_trips() {
        for op in [
            GraphQlOperationType::Query,
            GraphQlOperationType::Mutation,
            GraphQlOperationType::Subscription,
        ] {
            let json = serde_json::to_string(&op).unwrap();
            let decoded: GraphQlOperationType = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, op);
        }
    }
}
