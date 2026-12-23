use super::*;

#[test]
fn dynamic_var_regex_has_no_extra_backslash() {
    let js = build_dynamic_var_script("http://h/{{$guid}}", &[], &None).unwrap();
    assert!(js.contains(r"/\{\{\$guid\}\}/g"), "{js}");
    assert!(!js.contains(r"\\$guid"), "{js}");

    let js = build_dynamic_var_script("http://h/{{$randomAlphaNumeric}}", &[], &None).unwrap();
    assert!(js.contains(r"/\{\{\$randomAlphaNumeric\}\}/g"), "{js}");
}

#[test]
fn urlencoded_preserves_variable_placeholders() {
    assert_eq!(urlencodestr("{{token}}"), "{{token}}");
    assert_eq!(urlencodestr("a b{{x}}&"), "a%20b{{x}}%26");
    assert_eq!(urlencodestr("\u{e9}"), "%C3%A9");
    assert_eq!(
        append_apikey_query("http://h/p", "k", "{{key}}"),
        "http://h/p?k={{key}}"
    );
}

#[test]
fn urlencoded_body_keeps_placeholders() {
    let json = r#"{"info":{"name":"c","schema":"s"},"item":[{"name":"r","request":{
        "method":"POST","url":"http://h/",
        "body":{"mode":"urlencoded","urlencoded":[{"key":"t","value":"{{token}}"},{"key":"a b","value":"c d"}]}}}]}"#;
    let col = PostmanAdapter::import(json).unwrap();
    let body = col.tests[0].request.as_http().unwrap().body.clone();
    assert_eq!(body.as_deref(), Some("t={{token}}&a%20b=c%20d"));
}

#[test]
fn folder_level_auth_is_inherited() {
    let json = r#"{"info":{"name":"c","schema":"s"},"item":[
      {"name":"F","auth":{"type":"bearer","bearer":[{"key":"token","value":"tok"}]},
       "item":[
         {"name":"inherit","request":{"method":"GET","url":"http://h/a"}},
         {"name":"own","request":{"method":"GET","url":"http://h/b",
            "auth":{"type":"bearer","bearer":[{"key":"token","value":"mine"}]}}}
       ]}]}"#;
    let col = PostmanAdapter::import(json).unwrap();
    let auth = |i: usize| {
        col.tests[i]
            .request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.clone())
    };
    assert_eq!(auth(0).as_deref(), Some("Bearer tok"));
    assert_eq!(auth(1).as_deref(), Some("Bearer mine"));
}

#[test]
fn export_does_not_split_request_names_with_slashes() {
    let mk = |n: &str| TestCase {
        name: n.to_string(),
        request: HttpRequest::get("http://h/x").into(),
        ..Default::default()
    };
    let out = PostmanAdapter::export(
        "c",
        &[mk("GET /users/1"), mk("/health"), mk("Users/Get All")],
        &HashMap::new(),
    );
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let items = v["item"].as_array().unwrap();
    assert_eq!(items[0]["name"], "GET /users/1");
    assert!(items[0]["request"].is_object());
    assert_eq!(items[1]["name"], "/health");
    // Import-style `Folder/Name` still round-trips into a folder.
    assert_eq!(items[2]["name"], "Users");
    assert_eq!(items[2]["item"][0]["name"], "Get All");
}
