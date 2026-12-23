use super::*;

const SAMPLE_HAR: &str = include_str!("testdata/har_sample.har");

#[test]
fn import_basic_filters_and_names() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    assert_eq!(col.name, "Chrome DevTools capture");
    // 5 captured entries: xhr GET, xhr POST, xhr GET (dup), script asset, untyped png asset.
    // The script and png entries are dropped by default (resourceType / static-asset heuristic).
    assert_eq!(col.tests.len(), 3);

    assert_eq!(col.tests[0].name, "Demo Session: GET /users");
    assert_eq!(col.tests[1].name, "Demo Session: POST /users");
    assert_eq!(col.tests[2].name, "Demo Session: GET /users (2)");

    assert_eq!(col.warnings.len(), 2);
    assert!(col.warnings[0].contains("kept 3 of 5"));
    assert!(col.warnings[1].contains("redacted 2"));
}

#[test]
fn import_strips_pseudo_and_connection_headers() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    let headers = &col.tests[0].request.as_http().unwrap().headers;
    assert!(!headers.iter().any(|(k, _)| k == ":method"));
    assert!(!headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")));
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Accept" && v == "application/json")
    );
}

#[test]
fn import_redacts_authorization_and_cookie_by_default() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    let get_headers = &col.tests[0].request.as_http().unwrap().headers;
    assert!(
        get_headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "{{authorization}}")
    );

    let post_headers = &col.tests[1].request.as_http().unwrap().headers;
    assert!(
        post_headers
            .iter()
            .any(|(k, v)| k == "Cookie" && v == "{{cookie}}")
    );
    assert!(
        !post_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-length"))
    );
}

#[test]
fn import_keeps_credentials_when_redact_disabled() {
    let opts = HarImportOptions {
        redact_credentials: false,
        ..Default::default()
    };
    let col = HarAdapter::import_with_options(SAMPLE_HAR, opts).unwrap();
    let headers = &col.tests[0].request.as_http().unwrap().headers;
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer abc123")
    );
    assert!(!col.warnings.iter().any(|w| w.contains("redacted")));
}

#[test]
fn import_pretty_prints_json_body() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    let body = col.tests[1]
        .request
        .as_http()
        .unwrap()
        .body
        .as_deref()
        .unwrap();
    assert!(body.contains('\n'));
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(parsed["name"], "Ada");
}

#[test]
fn import_include_static_assets_keeps_everything() {
    let opts = HarImportOptions {
        include_static_assets: true,
        ..Default::default()
    };
    let col = HarAdapter::import_with_options(SAMPLE_HAR, opts).unwrap();
    assert_eq!(col.tests.len(), 5);
    assert!(!col.warnings.iter().any(|w| w.contains("kept")));
}

#[test]
fn import_resource_type_script_is_dropped_by_default() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    assert!(
        !col.tests
            .iter()
            .any(|t| t.request.as_http().unwrap().url.ends_with("app.js"))
    );
}

#[test]
fn import_untyped_image_dropped_by_static_asset_heuristic() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    assert!(
        !col.tests
            .iter()
            .any(|t| t.request.as_http().unwrap().url.ends_with("logo.png"))
    );
}

#[test]
fn import_host_filter_narrows_to_matching_entries() {
    let input = r#"{"log":{"version":"1.2","entries":[
        {"request":{"method":"GET","url":"https://a.example.com/x","headers":[]},"_resourceType":"xhr"},
        {"request":{"method":"GET","url":"https://b.example.com/y","headers":[]},"_resourceType":"xhr"}
    ]}}"#;
    let opts = HarImportOptions {
        host_filter: vec!["a.example.com".to_string()],
        ..Default::default()
    };
    let col = HarAdapter::import_with_options(input, opts).unwrap();
    assert_eq!(col.tests.len(), 1);
    assert_eq!(
        col.tests[0].request.as_http().unwrap().url,
        "https://a.example.com/x"
    );
}

#[test]
fn import_multipart_file_upload_becomes_placeholder_text() {
    let input = r#"{"log":{"version":"1.2","entries":[
        {"request":{"method":"POST","url":"https://api.example.com/upload","headers":[],
            "postData":{"mimeType":"multipart/form-data","params":[
                {"name":"file","fileName":"photo.png"},
                {"name":"caption","value":"hi"}
            ]}},"_resourceType":"xhr"}
    ]}}"#;
    let col = HarAdapter::import(input).unwrap();
    let body = col.tests[0]
        .request
        .as_http()
        .unwrap()
        .body
        .as_deref()
        .unwrap();
    assert!(body.contains("file upload: file (photo.png)"));
    assert!(body.contains("caption=hi"));
}

#[test]
fn import_urlencoded_params_reconstructed_with_content_type() {
    let input = r#"{"log":{"version":"1.2","entries":[
        {"request":{"method":"POST","url":"https://api.example.com/form","headers":[],
            "postData":{"mimeType":"application/x-www-form-urlencoded","params":[
                {"name":"a","value":"1"},
                {"name":"b","value":"2"}
            ]}},"_resourceType":"xhr"}
    ]}}"#;
    let col = HarAdapter::import(input).unwrap();
    let http = col.tests[0].request.as_http().unwrap();
    assert_eq!(http.body.as_deref(), Some("a=1&b=2"));
    assert!(
        http.headers
            .iter()
            .any(|(k, v)| k == "Content-Type" && v == "application/x-www-form-urlencoded")
    );
}

#[test]
fn import_rejects_malformed_json() {
    match HarAdapter::import("not json") {
        Err(HarError::Parse(_)) => {}
        other => panic!(
            "expected HarError::Parse, got {:?}",
            other.map(|c| c.tests.len())
        ),
    }
}

#[test]
fn import_rejects_empty_log() {
    match HarAdapter::import(r#"{"log":{"version":"1.2","entries":[]}}"#) {
        Err(HarError::Empty) => {}
        other => panic!(
            "expected HarError::Empty, got {:?}",
            other.map(|c| c.tests.len())
        ),
    }
}

#[test]
fn export_test_cases_round_trips_method_and_url() {
    let col = HarAdapter::import(SAMPLE_HAR).unwrap();
    let json = HarAdapter::export("Demo Session", &col.tests);
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["log"]["version"], "1.2");
    let entries = parsed["log"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["request"]["method"], "GET");
    assert_eq!(
        entries[0]["request"]["url"],
        "https://api.example.com/users"
    );
    assert_eq!(entries[0]["response"]["status"], 0);
}

#[test]
fn export_entries_carries_response_data() {
    let entries = vec![HarExportEntry {
        started_date_time: "2026-01-01T00:00:00.000Z".to_string(),
        time_ms: 42.0,
        method: "GET".to_string(),
        url: "https://api.example.com/users".to_string(),
        request_headers: vec![("Accept".to_string(), "application/json".to_string())],
        request_body: None,
        status: 200,
        response_headers: vec![("Content-Type".to_string(), "application/json".to_string())],
        response_body: Some("{\"ok\":true}".to_string()),
    }];
    let json = HarAdapter::export_entries("Run", &entries);
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    let entry = &parsed["log"]["entries"][0];
    assert_eq!(entry["response"]["status"], 200);
    assert_eq!(entry["response"]["content"]["text"], "{\"ok\":true}");
    assert_eq!(entry["time"], 42.0);
    assert_eq!(parsed["log"]["pages"][0]["title"], "Run");
}

// -- Regression tests ------------------------------------------------------

fn har_with_request(request: &str) -> String {
    format!(
        r#"{{"log":{{"version":"1.2","creator":{{"name":"t","version":"1"}},"entries":[
        {{"request":{request},"response":{{"status":200,"headers":[],"content":{{"size":0,"mimeType":"application/json"}}}}}}]}}}}"#
    )
}

#[test]
fn import_urlencoded_params_are_encoded_and_content_type_replaced() {
    let json = har_with_request(
        r#"{"method":"POST","url":"https://api.example.com/f","headers":[
            {"name":"Content-Type","value":"multipart/form-data; boundary=xyz"}],
          "postData":{"mimeType":"multipart/form-data","params":[
            {"name":"a b","value":"x&y=z"},{"name":"n","value":"é"}]}}"#,
    );
    let col = HarAdapter::import(&json).unwrap();
    let req = col.tests[0].request.as_http().unwrap();
    assert_eq!(req.body.as_deref(), Some("a%20b=x%26y%3Dz&n=%C3%A9"));
    let cts: Vec<_> = req
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .collect();
    assert_eq!(cts.len(), 1);
    assert_eq!(cts[0].1, "application/x-www-form-urlencoded");
}

#[test]
fn import_strips_utf8_bom() {
    let json = format!(
        "\u{feff}{}",
        har_with_request(r#"{"method":"GET","url":"https://a.io/x","headers":[]}"#)
    );
    assert!(HarAdapter::import(&json).is_ok());
}

#[test]
fn import_redacts_more_credential_headers() {
    let json = har_with_request(
        r#"{"method":"GET","url":"https://a.io/x","headers":[
            {"name":"Proxy-Authorization","value":"Basic abc"},
            {"name":"X-API-Key","value":"k"},
            {"name":"X-Auth-Token","value":"t"},
            {"name":"X-Client-Secret","value":"s"},
            {"name":"Accept","value":"application/json"}]}"#,
    );
    let col = HarAdapter::import(&json).unwrap();
    let h = &col.tests[0].request.as_http().unwrap().headers;
    for (k, v) in h {
        if k == "Accept" {
            assert_eq!(v, "application/json");
        } else {
            assert!(v.starts_with("{{") && v.ends_with("}}"), "{k}: {v}");
            assert!(
                v[2..v.len() - 2]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            );
        }
    }
    assert!(
        col.warnings.iter().any(|w| w.contains("redacted 4")),
        "{:?}",
        col.warnings
    );
}

#[test]
fn import_empty_post_data_text_is_none() {
    let json = har_with_request(
        r#"{"method":"POST","url":"https://a.io/x","headers":[],
          "postData":{"mimeType":"application/json","text":""}}"#,
    );
    let col = HarAdapter::import(&json).unwrap();
    assert_eq!(col.tests[0].request.as_http().unwrap().body, None);
}
