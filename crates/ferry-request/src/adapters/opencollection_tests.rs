use super::*;

const SAMPLE_JSON: &str = include_str!("testdata/opencollection_sample.json");

#[test]
fn import_json_basic() {
    let col = OpenCollectionAdapter::import(SAMPLE_JSON).unwrap();
    assert_eq!(col.name, "Test Collection");
    assert_eq!(
        col.env.get("base_url").map(String::as_str),
        Some("https://httpbin.org")
    );
    assert_eq!(col.tests.len(), 2);

    let get = &col.tests[0];
    assert_eq!(get.name, "get anything");
    assert_eq!(get.request.as_http().unwrap().method, "GET");
    assert_eq!(get.request.as_http().unwrap().url, "{{base_url}}/anything");
    assert!(get.pre_script.is_none());
    assert!(get.post_script.is_none());

    let post = &col.tests[1];
    assert_eq!(
        post.request.as_http().unwrap().body.as_deref(),
        Some("{\"name\": \"Alice\"}")
    );
    let ps = post.post_script.as_ref().unwrap();
    assert!(ps.contains(POST_PREAMBLE));
    assert!(ps.contains("return results();"));
}

#[test]
fn import_folder_flattening() {
    let input = r#"{
  "opencollection": "1.0.0",
  "info": { "name": "Col" },
  "items": [{
"info": { "name": "users" },
"items": [{
  "info": { "name": "get user" },
  "http": { "method": "GET", "url": "https://api.example.com/users/1" }
}]
  }]
}"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    assert_eq!(col.tests.len(), 1);
    assert_eq!(col.tests[0].name, "users/get user");
}

#[test]
fn import_bearer_auth() {
    let input = r#"{
  "opencollection": "1.0.0",
  "info": { "name": "Auth" },
  "items": [{
"info": { "name": "protected" },
"http": { "method": "GET", "url": "https://api.example.com/me" },
"auth": { "type": "bearer", "bearer": { "token": "tok123" } }
  }]
}"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    let headers = &col.tests[0].request.as_http().unwrap().headers;
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer tok123")
    );
}

#[test]
fn import_assertions_become_js() {
    let input = r#"{
  "opencollection": "1.0.0",
  "info": { "name": "Assertions" },
  "items": [{
"info": { "name": "check" },
"http": { "method": "GET", "url": "https://api.example.com/data" },
"runtime": {
  "assertions": [
    { "expression": "status", "operator": "equals", "value": 200 },
    { "expression": "body.name", "operator": "contains", "value": "Alice" }
  ]
}
  }]
}"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    let ps = col.tests[0].post_script.as_ref().unwrap();
    assert!(ps.contains("pm.response.code"));
    assert!(ps.contains("pm.response.json()?.name"));
    assert!(ps.contains("to.include"));
}

#[test]
fn import_form_urlencoded() {
    let input = r#"{
  "opencollection": "1.0.0",
  "info": { "name": "Form" },
  "items": [{
"info": { "name": "login" },
"http": {
  "method": "POST",
  "url": "https://api.example.com/login",
  "body": {
    "type": "formUrlEncoded",
    "form": [
      { "name": "username", "value": "alice" },
      { "name": "password", "value": "s3cr3t" }
    ]
  }
}
  }]
}"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    let tc = &col.tests[0];
    let body = tc.request.as_http().unwrap().body.as_deref().unwrap();
    assert!(body.contains("username=alice"));
    assert!(body.contains("password=s3cr3t"));
    let ct = tc //
        .request
        .as_http()
        .unwrap()
        .headers
        .iter()
        .find(|(k, _)| k == "Content-Type")
        .map(|(_, v)| v.as_str());
    assert_eq!(ct, Some("application/x-www-form-urlencoded"));
}

#[test]
fn export_roundtrip() {
    let col = OpenCollectionAdapter::import(SAMPLE_JSON).unwrap();
    let json = OpenCollectionAdapter::export(&col.name, &col.tests, &col.env);
    // Must be valid JSON
    assert!(serde_json::from_str::<serde_json::Value>(&json).is_ok());
    let col2 = OpenCollectionAdapter::import(&json).unwrap();
    assert_eq!(col2.name, col.name);
    assert_eq!(col2.tests.len(), col.tests.len());
    assert_eq!(col2.tests[0].name, col.tests[0].name);
    assert_eq!(
        col2.tests[1].request.as_http().unwrap().body,
        col.tests[1].request.as_http().unwrap().body
    );
}

#[test]
fn import_missing_name_defaults() {
    let input = r#"{ "opencollection": "1.0.0", "items": [] }"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    assert_eq!(col.name, "Unnamed Collection");
}

#[test]
fn import_variant_selected() {
    let input = r#"{
  "opencollection": "1.0.0",
  "info": { "name": "Variants" },
  "config": {
"environments": [{
  "name": "default",
  "selected": true,
  "variables": [{
    "name": "env",
    "value": "prod",
    "variants": [
      { "value": "staging", "selected": false },
      { "value": "prod", "selected": true }
    ]
  }]
}]
  },
  "items": []
}"#;
    let col = OpenCollectionAdapter::import(input).unwrap();
    assert_eq!(col.env.get("env").map(String::as_str), Some("prod"));
}

#[test]
fn js_literal_uses_valid_js_string_escapes() {
    let lit = js_literal(&serde_json::json!(
        "caf\u{e9} \u{1F600} \u{7f} \"q\" \\ \n\t"
    ));
    assert!(!lit.contains("\\u{"), "{lit}");
    assert!(lit.starts_with('"') && lit.ends_with('"'));
    let round: String = serde_json::from_str(&lit).unwrap();
    assert_eq!(round, "caf\u{e9} \u{1F600} \u{7f} \"q\" \\ \n\t");
    assert_eq!(js_literal(&serde_json::json!(5)), "5");
}
