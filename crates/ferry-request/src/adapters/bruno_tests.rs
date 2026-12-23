use super::*;
use crate::types::TestCase;

fn tc(name: &str, req: HttpRequest) -> TestCase {
    TestCase {
        name: name.to_string(),
        request: req.into(),
        ..Default::default()
    }
}

#[test]
fn assert_quotes_are_escaped_in_js() {
    let js = assert_to_js("res.body.name: eq \"alice\"\n");
    // Label is a valid JS string literal with escaped inner quotes.
    assert!(
        js.contains(r#"test("assert: res.body.name eq \"alice\"", function()"#),
        "{js}"
    );
    // Value is the unquoted string, path is a literal.
    assert!(js.contains(r#"_bruGet(res, "res.body.name")"#), "{js}");
    assert!(js.contains(r#".to.equal("alice")"#), "{js}");
}

#[test]
fn assert_backslash_and_quote_in_path_are_escaped() {
    let js = assert_to_js("res.body[\"a\\b\"]: eq 1\n");
    assert!(js.contains(r#"_bruGet(res, "res.body[\"a\\b\"]")"#), "{js}");
}

#[test]
fn export_writes_actual_body_mode() {
    let none = tc("n", HttpRequest::get("http://x/"));
    assert!(BrunoAdapter::export(&none).contains("body: none"));

    let json = tc("j", HttpRequest::post("http://x/", "{\"a\":1}"));
    let out = BrunoAdapter::export(&json);
    assert!(out.contains("body: json"), "{out}");
    assert!(!out.contains("body: none"), "{out}");
    assert!(out.contains("body:json {"), "{out}");

    let text = tc("t", HttpRequest::post("http://x/", "hello"));
    let out = BrunoAdapter::export(&text);
    assert!(
        out.contains("body: text") && !out.contains("body: none"),
        "{out}"
    );
}

#[test]
fn bru_braces_inside_strings_are_ignored() {
    let src = "post {\n  url: http://x\n}\n\nbody:json {\n  {\"a\": \"}\", \"b\": \"{\"}\n}\n\nheaders {\n  A: b\n}\n";
    let sections = parse_bru_sections(src);
    let names: Vec<&str> = sections.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["post", "body:json", "headers"], "{sections:?}");
    assert!(sections[1].1.contains(r#""b": "{""#));
}
