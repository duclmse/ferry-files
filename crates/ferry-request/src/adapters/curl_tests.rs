use super::*;

// -- tokenize_shell --------------------------------------------------------

#[test]
fn tokenize_simple() {
    let t = tokenize_shell("curl https://example.com -H 'Auth: Bearer tok'");
    assert_eq!(t, ["curl", "https://example.com", "-H", "Auth: Bearer tok"]);
}

#[test]
fn tokenize_double_quotes() {
    let t = tokenize_shell(r#"curl "https://example.com" -d "{\"key\":\"val\"}""#);
    assert_eq!(t[0], "curl");
    assert_eq!(t[1], "https://example.com");
    assert_eq!(t[3], r#"{"key":"val"}"#);
}

#[test]
fn tokenize_line_continuation() {
    let t = tokenize_shell("curl https://example.com \\\n  -H 'X-Foo: bar'");
    assert_eq!(t, ["curl", "https://example.com", "-H", "X-Foo: bar"]);
}

// -- import ----------------------------------------------------------------

#[test]
fn import_simple_get() {
    let tc = CurlAdapter::import("curl https://api.example.com/users", None).unwrap();
    assert_eq!(tc.request.as_http().unwrap().method, "GET");
    assert_eq!(
        tc.request.as_http().unwrap().url,
        "https://api.example.com/users"
    );
}

#[test]
fn import_post_json() {
    let tc = CurlAdapter::import(
        r#"curl -X POST https://api.example.com/users -d '{"name":"alice"}'"#,
        Some("Create User"),
    )
    .unwrap();
    assert_eq!(tc.request.as_http().unwrap().method, "POST");
    assert_eq!(tc.name, "Create User");
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .body
            .as_deref()
            .unwrap_or("")
            .contains("alice")
    );
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, _)| k == "Content-Type")
    );
}

#[test]
fn import_headers() {
    let tc = CurlAdapter::import(
        "curl https://api.example.com -H 'Authorization: Bearer tok' -H 'Accept: application/json'",
        None,
    )
    .unwrap();
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v == "Bearer tok")
    );
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, v)| k == "Accept" && v == "application/json")
    );
}

#[test]
fn import_basic_auth() {
    let tc = CurlAdapter::import("curl -u alice:password https://api.example.com", None).unwrap();
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, v)| k == "Authorization" && v.starts_with("Basic "))
    );
}

#[test]
fn import_infers_post_from_data() {
    let tc = CurlAdapter::import("curl https://api.example.com -d 'name=alice'", None).unwrap();
    assert_eq!(tc.request.as_http().unwrap().method, "POST");
}

#[test]
fn import_combined_method_flag() {
    let tc = CurlAdapter::import("curl -XDELETE https://api.example.com/items/1", None).unwrap();
    assert_eq!(tc.request.as_http().unwrap().method, "DELETE");
}

#[test]
fn import_ignores_silent_and_location_flags() {
    let tc = CurlAdapter::import("curl -s -L --compressed https://api.example.com", None).unwrap();
    assert_eq!(tc.request.as_http().unwrap().url, "https://api.example.com");
}

#[test]
fn import_data_urlencode_joined() {
    let tc = CurlAdapter::import(
        "curl -X POST https://example.com --data-urlencode 'name=Alice' --data-urlencode 'city=NY'",
        None,
    )
    .unwrap();
    let body = tc
        .request
        .as_http()
        .unwrap()
        .body
        .clone()
        .unwrap_or_default();
    assert!(body.contains("name=Alice"), "body: {body}");
    assert!(body.contains("city=NY"), "body: {body}");
}

#[test]
fn import_http11_flag_does_not_break_parsing() {
    let tc = CurlAdapter::import(
        "curl --http1.1 -X GET https://api.example.com -H 'Accept: application/json'",
        None,
    )
    .unwrap();
    assert_eq!(tc.request.as_http().unwrap().method, "GET");
    assert_eq!(tc.request.as_http().unwrap().url, "https://api.example.com");
    assert!(
        tc.request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, _)| k == "Accept")
    );
}

// -- to_http ---------------------------------------------------------------

#[test]
fn to_http_get() {
    let out = CurlAdapter::to_http("curl https://api.example.com/users", None).unwrap();
    assert!(out.contains("GET https://api.example.com/users"));
    assert!(out.contains("### Curl Request") || out.contains("### users"));
}

#[test]
fn to_http_post_json() {
    let out = CurlAdapter::to_http(
        r#"curl -X POST https://api.example.com/users -d '{"name":"alice"}'"#,
        Some("Create User"),
    )
    .unwrap();
    assert!(out.contains("POST https://api.example.com/users"));
    assert!(out.contains("Content-Type: application/json"));
    assert!(out.contains(r#"{"name":"alice"}"#));
    assert!(out.contains("### Create User"));
}

#[test]
fn to_http_basic_auth() {
    let out = CurlAdapter::to_http("curl -u alice:password https://api.example.com", None).unwrap();
    assert!(out.contains("Authorization: Basic"));
}

// -- export ----------------------------------------------------------------

#[test]
fn export_get() {
    let tc = CurlAdapter::import("curl https://api.example.com/users", None).unwrap();
    let cmd = CurlAdapter::export(&tc);
    assert!(cmd.starts_with("curl"), "cmd: {cmd}");
    assert!(cmd.contains("api.example.com/users"));
    assert!(!cmd.contains("-X"), "GET should not emit -X: {cmd}");
}

#[test]
fn export_post_json() {
    let tc = CurlAdapter::import(
        r#"curl -X POST https://api.example.com -H 'Content-Type: application/json' -d '{"x":1}'"#,
        None,
    )
    .unwrap();
    let cmd = CurlAdapter::export(&tc);
    assert!(cmd.contains("-X 'POST'"));
    assert!(cmd.contains("-H 'Content-Type: application/json'"));
    assert!(cmd.contains(r#"-d '{"x":1}'"#));
}

#[test]
fn export_shell_quote_preserves_special_chars() {
    let cmd = shell_quote("hello's \"world\"");
    assert_eq!(cmd, r#"'hello'\''s "world"'"#);
}

#[test]
fn roundtrip_get() {
    let original = "curl https://api.example.com/users";
    let tc = CurlAdapter::import(original, None).unwrap();
    let cmd = CurlAdapter::export(&tc);
    // Re-import the exported command and verify it produces the same request.
    let tc2 = CurlAdapter::import(&cmd, None).unwrap();
    assert_eq!(
        tc.request.as_http().unwrap().url,
        tc2.request.as_http().unwrap().url
    );
    assert_eq!(
        tc.request.as_http().unwrap().method,
        tc2.request.as_http().unwrap().method
    );
}

#[test]
fn roundtrip_post() {
    let original =
        r#"curl -X POST https://api.example.com -H 'Authorization: Bearer tok' -d 'body'"#;
    let tc = CurlAdapter::import(original, None).unwrap();
    let cmd = CurlAdapter::export(&tc);
    let tc2 = CurlAdapter::import(&cmd, None).unwrap();
    assert_eq!(
        tc.request.as_http().unwrap().method,
        tc2.request.as_http().unwrap().method
    );
    assert_eq!(
        tc.request.as_http().unwrap().url,
        tc2.request.as_http().unwrap().url
    );
    assert_eq!(
        tc.request.as_http().unwrap().body,
        tc2.request.as_http().unwrap().body
    );
}

// -- name_from_url ---------------------------------------------------------

#[test]
fn name_from_url_extracts_path() {
    assert_eq!(
        name_from_url("https://example.com/users/profile"),
        "users/profile"
    );
}

#[test]
fn name_from_url_root_falls_back() {
    assert_eq!(name_from_url("https://example.com/"), "Curl Request");
    assert_eq!(name_from_url("https://example.com"), "Curl Request");
}

#[test]
fn name_from_url_drops_query() {
    assert_eq!(name_from_url("https://example.com/search?q=rust"), "search");
}

// -- Regression: tokenizer / flags / export --------------------------------

#[test]
fn tokenize_ansi_c_quoting() {
    let t = tokenize_shell(r#"curl -d $'a\nb\t\\c\'d\"e' url"#);
    assert_eq!(t[2], "a\nb\t\\c'd\"e");
    assert_eq!(t[3], "url");
}

#[test]
fn tokenize_double_quote_keeps_other_backslashes() {
    let t = tokenize_shell(r#"curl -d "a\nb\$c\\d\`e\"f" url"#);
    assert_eq!(t[2], "a\\nb$c\\d`e\"f");
}

#[test]
fn tokenize_crlf_line_continuation() {
    let t = tokenize_shell("curl https://example.com \\\r\n  -H 'X-Foo: bar'");
    assert_eq!(t, ["curl", "https://example.com", "-H", "X-Foo: bar"]);
}

#[test]
fn tokenize_keeps_empty_quoted_token() {
    let t = tokenize_shell("curl -d '' url");
    assert_eq!(t, ["curl", "-d", "", "url"]);
}

#[test]
fn import_multiple_data_flags_join_with_ampersand() {
    let tc = CurlAdapter::import("curl https://x.io/p -d a=1 -d b=2 --data-raw c=3", None).unwrap();
    assert_eq!(
        tc.request.as_http().unwrap().body.as_deref(),
        Some("a=1&b=2&c=3")
    );
}

#[test]
fn import_value_flags_do_not_become_url() {
    let tc = CurlAdapter::import(
        "curl --max-redirs 5 --connect-timeout 3 -m 10 --retry 2 -o out.txt --proxy http://p:8080 \
         -A agent -e http://ref/ https://real.io/x",
        None,
    )
    .unwrap();
    let r = tc.request.as_http().unwrap();
    assert_eq!(r.url, "https://real.io/x");
    assert!(
        r.headers
            .contains(&("User-Agent".to_string(), "agent".to_string()))
    );
    assert!(
        r.headers
            .contains(&("Referer".to_string(), "http://ref/".to_string()))
    );
}

#[test]
fn export_get_with_body_emits_explicit_method() {
    let tc = TestCase {
        name: "g".into(),
        request: HttpRequest {
            url: "http://x/".into(),
            method: "GET".into(),
            headers: vec![],
            body: Some("q".into()),
        }
        .into(),
        ..Default::default()
    };
    assert!(CurlAdapter::export(&tc).contains("-X 'GET'"));
    let back = CurlAdapter::import(&CurlAdapter::export(&tc), None).unwrap();
    assert_eq!(back.request.as_http().unwrap().method, "GET");
}

// -- Options ---------------------------------------------------------------

fn args(s: &str) -> CurlArgs {
    CurlArgs::parse(&tokenize_shell(s))
}

#[test]
fn options_share_a_dash_and_the_last_takes_the_value() {
    let a = args("-sSLXPUT -kH 'A: b' -vd x http://h/");
    assert_eq!(a.method.as_deref(), Some("PUT"));
    assert_eq!((a.header, a.data), (vec!["A: b".into()], vec!["x".into()]));
    assert_eq!(a.url_positional, ["http://h/"]);
}

#[test]
fn a_value_may_look_like_an_option() {
    let a = args("-d -1 --data --x -H -s http://h/");
    assert_eq!(a.data, ["-1", "--x"]);
    assert_eq!(
        (a.header, a.url_positional),
        (vec!["-s".into()], vec!["http://h/".into()])
    );
}

#[test]
fn options_unknown_or_without_a_part_in_the_request_are_passed_over() {
    let a =
        args("--new-thing --other=1 -# --form-string a=b -K f -w '%{x}' --proxy p http://h/ -d x");
    assert_eq!(a.url_positional, ["http://h/"]);
    assert_eq!(a.data, ["x"]);
}

#[test]
fn options_repeated_ended_or_cut_short() {
    let a = args("-X PUT --request=POST --url http://a/ -- -b");
    assert_eq!(a.method.as_deref(), Some("POST"));
    assert_eq!(a.url_flag.as_deref(), Some("http://a/"));
    assert_eq!(a.url_positional, ["-b"]);
    assert!(a.cookie.is_none());
    assert!(args("http://h/ -d").data.is_empty());
    // The first of the requests `--next` separates.
    assert_eq!(
        args("http://a/ --next -d x http://b/").url_positional,
        ["http://a/"]
    );
}
