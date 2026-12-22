use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::protocol::ProtocolRequest;

/// A single HTTP request specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: "GET".into(),
            headers: vec![],
            body: None,
        }
    }

    pub fn post(url: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: "POST".into(),
            headers: vec![],
            body: Some(body.into()),
        }
    }
}

impl Default for HttpRequest {
    fn default() -> Self {
        Self::get("")
    }
}

/// One test case: a protocol request with optional pre/post scripts and per-run
/// capability overrides.
#[derive(Default, Clone)]
pub struct TestCase {
    pub name: String,
    pub request: ProtocolRequest,
    pub pre_script: Option<String>,
    pub post_script: Option<String>,
    pub modules: Vec<(String, String)>,
    pub tags: HashMap<String, String>,
    pub timeout_override: Option<Duration>,
    pub kv_key_prefix: Option<String>,
    pub http_allowed_prefixes: Option<Vec<String>>,
    pub output_file: Option<String>,
    pub response_file: Option<String>,
}

// -- Tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ProtocolRequest;

    // -- HttpRequest constructors ----------------------------------------------

    #[test]
    fn http_request_get_sets_correct_fields() {
        let r = HttpRequest::get("http://example.com");
        assert_eq!(r.url, "http://example.com");
        assert_eq!(r.method, "GET");
        assert!(r.headers.is_empty());
        assert!(r.body.is_none());
    }

    #[test]
    fn http_request_post_sets_correct_fields() {
        let r = HttpRequest::post("http://example.com", "body");
        assert_eq!(r.url, "http://example.com");
        assert_eq!(r.method, "POST");
        assert!(r.headers.is_empty());
        assert_eq!(r.body.as_deref(), Some("body"));
    }

    #[test]
    fn http_request_default_is_get_with_empty_url() {
        let r = HttpRequest::default();
        assert_eq!(r.url, "");
        assert_eq!(r.method, "GET");
        assert!(r.headers.is_empty());
        assert!(r.body.is_none());
    }

    // -- TestCase defaults ----------------------------------------------------

    #[test]
    fn test_case_default_has_empty_name() {
        let tc = TestCase::default();
        assert_eq!(tc.name, "");
    }

    #[test]
    fn test_case_default_request_is_protocol_request_default() {
        let tc = TestCase::default();
        // ProtocolRequest::default() is Http(HttpRequest::default())
        match &tc.request {
            ProtocolRequest::Http(r) => assert_eq!(r.url, ""),
            other => panic!("expected Http variant, got {:?}", other),
        }
    }

    #[test]
    fn test_case_default_all_options_are_none() {
        let tc = TestCase::default();
        assert!(tc.pre_script.is_none());
        assert!(tc.post_script.is_none());
        assert!(tc.timeout_override.is_none());
        assert!(tc.kv_key_prefix.is_none());
        assert!(tc.http_allowed_prefixes.is_none());
        assert!(tc.output_file.is_none());
        assert!(tc.response_file.is_none());
    }

    // -- HttpRequest serde round-trip -----------------------------------------

    #[test]
    fn http_request_serde_round_trip_no_body() {
        let original = HttpRequest {
            url: "https://api.example.com/users".to_string(),
            method: "GET".to_string(),
            headers: vec![("Authorization".to_string(), "Bearer tok".to_string())],
            body: None,
        };
        let json = serde_json::to_string(&original).unwrap();
        let decoded: HttpRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.url, original.url);
        assert_eq!(decoded.method, original.method);
        assert_eq!(decoded.headers, original.headers);
        assert!(decoded.body.is_none());
    }

    #[test]
    fn http_request_serde_round_trip_with_body() {
        let original = HttpRequest::post("https://api.example.com/items", r#"{"name":"test"}"#);
        let json = serde_json::to_string(&original).unwrap();
        let decoded: HttpRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.url, original.url);
        assert_eq!(decoded.method, "POST");
        assert_eq!(decoded.body, original.body);
    }
}
