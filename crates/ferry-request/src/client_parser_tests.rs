use super::*;

// -- Shims: the old nom-era helper names, on top of the new cursor ---------

fn run<'a, T>(
    input: &'a str,
    f: impl FnOnce(&mut Cursor<'a>) -> PResult<T>,
) -> PResult<(&'a str, T)> {
    let mut c = Cursor::new(input);
    let v = f(&mut c)?;
    Ok((&input[c.pos..], v))
}

fn metadata(input: &str) -> PResult<(&str, Metadata<'_>)> {
    run(input, |c| {
        let mut md = Metadata::default();
        while let Some(l) = c.peek() {
            match metadata_text(l) {
                Some(t) => md.add(parse_line_text(t)),
                None if is_metadata_filler(l) => {}
                None => break,
            }
            c.next();
        }
        Ok(md)
    })
}

fn script_of<'a>(
    input: &'a str,
    marker: char,
    want: fn(&Script<'_>) -> bool,
) -> PResult<(&'a str, Script<'a>)> {
    let (rest, s) = run(input, |c| script(c, marker))?;
    if want(&s) {
        Ok((rest, s))
    } else {
        err(1, format!("unexpected script kind {s:?}"))
    }
}

fn parse_inline_script(input: &str) -> PResult<(&str, Script<'_>)> {
    script_of(input, '>', |s| matches!(s, Script::Inline(_)))
}

fn parse_file_script(input: &str) -> PResult<(&str, Script<'_>)> {
    script_of(input, '>', |s| matches!(s, Script::File(_)))
}

fn parse_post_lua_block(input: &str) -> PResult<(&str, Script<'_>)> {
    script_of(input, '>', |s| matches!(s, Script::LuaInline(_)))
}

fn parse_pre_lua_block(input: &str) -> PResult<(&str, Script<'_>)> {
    script_of(input, '<', |s| matches!(s, Script::LuaInline(_)))
}

fn request_entry(input: &str) -> PResult<(&str, RequestEntry<'_>)> {
    let mut entries = request_collection(input)?;
    assert_eq!(entries.len(), 1, "entries: {entries:?}");
    Ok(("", entries.remove(0)))
}

fn headers(input: &str) -> PResult<(&str, Headers<'_>)> {
    run(input, |c| super::headers(c).map(|(h, _)| h))
}

fn body(input: &str) -> PResult<(&str, Option<String>)> {
    run(input, |c| Ok(super::body(c)))
}

fn query_params(input: &str) -> PResult<(&str, Vec<UrlSegment<'_>>)> {
    let mut v = Vec::new();
    push_segments(input, &mut v);
    Ok(("", v))
}

fn method(input: &str) -> PResult<(&str, &str)> {
    run(input, |c| request_line(c).map(|rl| rl.method))
}

fn variable(input: &str) -> PResult<(&str, UrlSegment<'_>)> {
    let (_, v) = query_params(input)?;
    Ok(("", v[0].clone()))
}

fn http_version(input: &str) -> PResult<(&str, Option<&str>)> {
    Ok(("", split_version(input).1))
}

fn parse_err(input: &str) -> ParseError {
    match request_collection(input) {
        Ok(e) => panic!("expected an error for {input:?}, got {e:?}"),
        Err(e) => e,
    }
}

// -- Request line ----------------------------------------------------------

#[test]
fn comment_lines_between_query_continuations_are_skipped() {
    let e = only_entry(
        "GET {{ host }}/something?o=0\n#    &{{ a }}=b\n    &{{ b }}=c HTTP/1.1\nAccept: a\n",
    );
    let rl = &e.request.request_line;
    assert_eq!(
        rl.clone().get_verbatim_endpoint(),
        "{{host}}/something?o=0&{{b}}=c"
    );
    assert_eq!(rl.http_version, Some("HTTP/1.1"));
    assert_eq!(e.request.headers.get("Accept"), Some(&"a"));
}

#[test]
fn test_parse_metadata() {
    let input = "### Get User Profile\n### #auth #json\n### This is a description";
    let (_, metadata) = metadata(input).unwrap();
    println!("{:?}", metadata);
    assert_eq!(metadata.description.first(), Some(&"Get User Profile"));
}

#[test]
fn test_parse_inline_script() {
    let input = "> {%\n  const token = 'abc';\n%}";
    let (_, script) = parse_inline_script(input).unwrap();

    match script {
        Script::Inline(content) => {
            assert_eq!(content, "const token = 'abc';")
        }
        _ => panic!("Expected inline script"),
    }
}

#[test]
fn test_parse_file_script() {
    let input = "> my-script.js\n";
    let (_, script) = parse_file_script(input).unwrap();

    match script {
        Script::File(filename) => assert_eq!(filename, "my-script.js"),
        _ => panic!("Expected file script"),
    }
}

#[test]
fn test_parse_request_entry_with_inline_scripts() {
    let input = r#"### Get User Info #auth Get user information

< {% const token = getToken(); %}

GET /api/{{user}} HTTP/1.1
Host: example.com

> {% console.log(response); %}
"#;

    let (_, entry) = request_entry(input).unwrap();

    assert_eq!(entry.request.request_line.method, "GET");
    assert_eq!(
        entry.request.request_line.get_verbatim_endpoint(),
        "/api/{{user}}"
    );

    match &entry.pre_script {
        Some(Script::Inline(content)) => {
            assert_eq!(content, &"const token = getToken();")
        }
        _ => panic!("Expected inline pre-script"),
    }

    match &entry.post_script {
        Some(Script::Inline(content)) => {
            assert_eq!(content, &"console.log(response);")
        }
        _ => panic!("Expected inline post-script"),
    }
}

#[test]
fn test_parse_request_entry_with_file_scripts() {
    let input = r#"### Get User Info #auth
### Get user information

< setup.js

GET /api/user HTTP/1.1
Host: example.com

> handle-response.js
"#;

    let (_, entry) = request_entry(input).unwrap();

    match &entry.pre_script {
        Some(Script::File(filename)) => assert_eq!(filename, &"setup.js"),
        _ => panic!("Expected file pre-script"),
    }

    match &entry.post_script {
        Some(Script::File(filename)) => {
            assert_eq!(filename, &"handle-response.js")
        }
        _ => panic!("Expected file post-script"),
    }
}

// -- Headers ---------------------------------------------------------------

#[test]
fn parse_single_header() {
    let input = "Authorization: Bearer token123\n\n";
    let (_, h) = headers(input).unwrap();
    assert_eq!(h.get("Authorization"), Some(&"Bearer token123"));
}

#[test]
fn parse_multiple_headers() {
    let input = "Content-Type: application/json\nAccept: */*\n\n";
    let (_, h) = headers(input).unwrap();
    assert_eq!(h.get("Content-Type"), Some(&"application/json"));
    assert_eq!(h.get("Accept"), Some(&"*/*"));
}

#[test]
fn parse_empty_headers() {
    let input = "\n";
    let (_, h) = headers(input).unwrap();
    assert!(h.is_empty());
}

// -- Body ------------------------------------------------------------------

#[test]
fn parse_plain_body() {
    let input = "hello world\n";
    let (_, b) = body(input).unwrap();
    assert_eq!(b.as_deref(), Some("hello world"));
}

#[test]
fn parse_json_body() {
    let input = "{\"key\":\"value\",\"n\":1}\n";
    let (_, b) = body(input).unwrap();
    assert_eq!(b.as_deref(), Some("{\"key\":\"value\",\"n\":1}"));
}

#[test]
fn parse_empty_body_returns_none() {
    let input = "";
    let (_, b) = body(input).unwrap();
    assert!(b.is_none());
}

#[test]
fn parse_body_stops_at_post_script_marker() {
    // Body should stop when it encounters a line starting with ">"
    let input = "some body\n> {% return results(); %}\n";
    let (remaining, b) = body(input).unwrap();
    assert_eq!(b.as_deref(), Some("some body"));
    // The ">" line should be left in remaining
    assert!(remaining.starts_with('>'), "remaining={:?}", remaining);
}

// -- Query params ----------------------------------------------------------

#[test]
fn parse_single_query_param() {
    let input = "?key=value";
    let (_, segments) = query_params(input).unwrap();
    let joined: String = segments
        .iter()
        .map(|s| match s {
            UrlSegment::Text(t) => *t,
            UrlSegment::Variable(_) => "VAR",
        })
        .collect();
    assert!(
        joined.contains("key") && joined.contains("value"),
        "segments={:?}",
        joined
    );
}

#[test]
fn parse_multiple_query_params() {
    let input = "?a=1&b=2";
    let (_, segments) = query_params(input).unwrap();
    assert!(!segments.is_empty());
}

#[test]
fn parse_query_param_with_variable() {
    let input = "?token={{auth_token}}";
    let (_, segments) = query_params(input).unwrap();
    let has_var = segments
        .iter()
        .any(|s| matches!(s, UrlSegment::Variable("auth_token")));
    assert!(has_var, "expected Variable(auth_token) in {:?}", segments);
}

#[test]
fn multiline_url_query_params_joined() {
    let input = "GET https://api.example.com/users\n    ?page=1\n    &limit=20\n\n";
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1);
    let url = match &entries[0].request.request_line.url {
        Url::Segments {
            host,
            path,
            query_params,
        } => {
            let mut s = String::new();
            for seg in host.iter().chain(path.iter()).chain(query_params.iter()) {
                if let UrlSegment::Text(t) = seg {
                    s.push_str(t);
                }
            }
            s
        }
        Url::Raw(r) => r.to_string(),
    };
    assert!(url.contains("?page=1"), "expected ?page=1 in URL: {url}");
    assert!(
        url.contains("&limit=20"),
        "expected &limit=20 in URL: {url}"
    );
    assert!(!url.contains('\n'), "URL should not contain newline: {url}");
}

#[test]
fn multiline_url_does_not_consume_next_header() {
    let input = "GET https://api.example.com/users\n    ?page=1\nAuthorization: Bearer tok\n\n";
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1);
    let has_auth = entries[0] //
        .request
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("Authorization"));
    assert!(
        has_auth,
        "Authorization header should be parsed after multiline URL"
    );
}

// -- HTTP method -----------------------------------------------------------

#[test]
fn parse_get_method() {
    let (_, m) = method("GET /").unwrap();
    assert_eq!(m, "GET");
}

#[test]
fn parse_delete_method() {
    let (_, m) = method("DELETE /").unwrap();
    assert_eq!(m, "DELETE");
}

// -- Full collection -------------------------------------------------------

#[test]
fn parse_collection_multiple_entries() {
    // Without `###`, a post-script is what ends an entry's body, so a new
    // request may follow it directly.
    let input = concat!(
        "GET https://example.com/one HTTP/1.1\n\n",
        "> {% done %}\n\n",
        "POST https://example.com/two HTTP/1.1\n\n",
        "> {% done %}\n\n",
        "DELETE https://example.com/three HTTP/1.1\n\n",
    );
    let entries = request_collection(input).unwrap();
    assert_eq!(
        entries.len(),
        3,
        "expected 3 entries, got {}",
        entries.len()
    );
    assert_eq!(entries[0].request.request_line.method, "GET");
    assert_eq!(entries[1].request.request_line.method, "POST");
    assert_eq!(entries[2].request.request_line.method, "DELETE");
}

#[test]
fn parse_collection_empty_input() {
    let entries = request_collection("").unwrap();
    assert_eq!(entries.len(), 0);
}

#[test]
fn parse_collection_entry_without_scripts() {
    let input = "PUT https://example.com/item HTTP/1.1\nContent-Type: text/plain\n\nupdate\n";
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert!(entry.pre_script.is_none());
    assert!(entry.post_script.is_none());
    assert_eq!(entry.request.body, Some(Body::Raw("update".to_string())));
}

// -- Variable parser -------------------------------------------------------

#[test]
fn parse_variable_simple() {
    let (_, seg) = variable("{{host}}rest").unwrap();
    assert_eq!(seg, UrlSegment::Variable("host"));
}

#[test]
fn parse_variable_with_underscore() {
    let (_, seg) = variable("{{auth_token}}").unwrap();
    assert_eq!(seg, UrlSegment::Variable("auth_token"));
}

#[test]
fn parse_variable_with_spaces_inside_braces() {
    let (_, seg) = variable("{{ host }}").unwrap();
    assert_eq!(seg, UrlSegment::Variable("host"));
}

// -- HTTP version ----------------------------------------------------------

#[test]
fn parse_http_version_1_1() {
    let (_, v) = http_version(" HTTP/1.1").unwrap();
    assert_eq!(v, Some("HTTP/1.1"));
}

#[test]
fn parse_http_version_absent() {
    let (_, v) = http_version("").unwrap();
    assert!(v.is_none());
}

#[test]
fn parse_http_version_2() {
    let (_, v) = http_version(" HTTP/2").unwrap();
    assert_eq!(v, Some("HTTP/2"));
}

// -- Body variants ---------------------------------------------------------

#[test]
fn body_file_reference_single_line() {
    let input = "< ./data.json\n";
    let (_, b) = body(input).unwrap();
    assert_eq!(
        b.map(interpret_body),
        Some(Body::File("./data.json".to_string()))
    );
}

#[test]
fn body_file_reference_no_trailing_space() {
    let input = "<./payload.xml\n";
    let (_, b) = body(input).unwrap();
    assert_eq!(
        b.map(interpret_body),
        Some(Body::File("./payload.xml".to_string()))
    );
}

#[test]
fn body_raw_json_not_misidentified() {
    let input = "{\"key\":\"value\"}\n";
    let (_, b) = body(input).unwrap();
    assert_eq!(
        b.map(interpret_body),
        Some(Body::Raw("{\"key\":\"value\"}".to_string()))
    );
}

#[test]
fn body_multiline_file_stays_raw() {
    // A body with two lines where only the first starts with `<` is Raw.
    let input = "< file1.json\nmore text\n";
    let (_, b) = body(input).unwrap();
    assert!(matches!(b.map(interpret_body), Some(Body::Raw(_))));
}

#[test]
fn multipart_two_text_parts() {
    let raw = "\
--boundary\r\n\
Content-Disposition: form-data; name=\"field1\"\r\n\
\r\n\
value1\r\n\
--boundary\r\n\
Content-Disposition: form-data; name=\"field2\"\r\n\
\r\n\
value2\r\n\
--boundary--";
    let result = parse_multipart_body(raw);
    assert!(result.is_some(), "expected Some, got None");
    let Body::Multipart { boundary, parts } = result.unwrap() else {
        panic!("expected Multipart");
    };
    assert_eq!(boundary, "boundary");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].content, PartContent::Text("value1".to_string()));
    assert_eq!(parts[1].content, PartContent::Text("value2".to_string()));
}

#[test]
fn multipart_part_with_file_reference() {
    let raw = "\
--bound\r\n\
Content-Disposition: form-data; name=\"upload\"; filename=\"f.json\"\r\n\
Content-Type: application/json\r\n\
\r\n\
< ./f.json\r\n\
--bound--";
    let result = parse_multipart_body(raw);
    let Body::Multipart { parts, .. } = result.unwrap() else {
        panic!("expected Multipart");
    };
    assert_eq!(parts[0].content, PartContent::File("./f.json".to_string()));
    assert_eq!(parts[0].headers.len(), 2);
}

#[test]
fn multipart_part_headers_parsed() {
    let raw = "\
--b\r\n\
Content-Disposition: form-data; name=\"x\"\r\n\
\r\n\
hello\r\n\
--b--";
    let Body::Multipart { parts, .. } = parse_multipart_body(raw).unwrap() else {
        panic!();
    };
    let (k, v) = &parts[0].headers[0];
    assert_eq!(k, "Content-Disposition");
    assert_eq!(v, "form-data; name=\"x\"");
}

#[test]
fn full_request_with_file_body() {
    let input = "POST https://example.com/upload HTTP/1.1\nContent-Type: application/json\n\n< ./body.json\n";
    let entries = request_collection(input).unwrap();
    assert_eq!(
        entries[0].request.body,
        Some(Body::File("./body.json".to_string()))
    );
}

#[test]
fn full_request_with_multipart_body() {
    let input = concat!(
        "POST https://example.com/upload HTTP/1.1\n",
        "Content-Type: multipart/form-data; boundary=MyBound\n",
        "\n",
        "--MyBound\n",
        "Content-Disposition: form-data; name=\"title\"\n",
        "\n",
        "Hello\n",
        "--MyBound--\n",
    );
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body, Some(Body::Multipart { boundary, .. }) if boundary == "MyBound"),
        "got {:?}",
        entries[0].request.body
    );
}

// -- [form] shorthand ------------------------------------------------------

#[test]
fn form_block_parses_text_fields() {
    let raw = "[form]\ntitle = Sample Upload\ndescription = A test\n";
    let body = interpret_body(raw.to_string());
    let Body::Form { fields } = body else {
        panic!("expected Body::Form, got {:?}", body);
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "title");
    assert_eq!(
        fields[0].value,
        FormFieldValue::Text("Sample Upload".to_string())
    );
    assert_eq!(fields[1].name, "description");
    assert_eq!(fields[1].value, FormFieldValue::Text("A test".to_string()));
}

#[test]
fn form_block_parses_file_field() {
    let raw = "[form]\nfile = < ./photo.jpg\ncaption = hello\n";
    let body = interpret_body(raw.to_string());
    let Body::Form { fields } = body else {
        panic!("expected Body::Form");
    };
    assert_eq!(fields[0].name, "file");
    assert_eq!(
        fields[0].value,
        FormFieldValue::File("./photo.jpg".to_string())
    );
    assert_eq!(fields[1].value, FormFieldValue::Text("hello".to_string()));
}

#[test]
fn form_block_duplicate_field_names_produce_multiple_parts() {
    // Repeating a field name (e.g. files[]) must produce one FormField per
    // line - the Vec must NOT deduplicate.
    let raw = "[form]\nfiles[] = < ./a.txt; filename=a.txt\nfiles[] = < ./b.txt; filename=b.txt\n";
    let body = interpret_body(raw.to_string());
    let Body::Form { fields } = body else {
        panic!("expected Body::Form, got {:?}", body);
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "files[]");
    assert_eq!(fields[0].value, FormFieldValue::File("./a.txt".to_string()));
    assert_eq!(
        fields[0].attrs,
        vec![("filename".to_string(), "a.txt".to_string())]
    );
    assert_eq!(fields[1].name, "files[]");
    assert_eq!(fields[1].value, FormFieldValue::File("./b.txt".to_string()));
    assert_eq!(
        fields[1].attrs,
        vec![("filename".to_string(), "b.txt".to_string())]
    );
}

#[test]
fn form_block_skips_blank_and_comment_lines() {
    let raw = "[form]\n# a comment\n\nname = Alice\n\n# another\nrole = admin\n";
    let body = interpret_body(raw.to_string());
    let Body::Form { fields } = body else {
        panic!("expected Body::Form");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "name");
    assert_eq!(fields[1].name, "role");
}

#[test]
fn form_block_empty_fields_list() {
    let raw = "[form]\n# just a comment\n";
    let body = interpret_body(raw.to_string());
    assert!(matches!(body, Body::Form { fields } if fields.is_empty()));
}

#[test]
fn full_request_with_form_block() {
    let input =
        "POST https://example.com/upload HTTP/1.1\n\n[form]\ntitle = Hello\nfile = < ./f.txt\n";
    let entries = request_collection(input).unwrap();
    let body = &entries[0].request.body;
    assert!(
        matches!(body, Some(Body::Form { fields }) if fields.len() == 2),
        "got {:?}",
        body
    );
}

// -- [form] field attributes -----------------------------------------------

#[test]
fn form_block_field_with_filename_attr() {
    let raw = "[form]\nfile = < ./photo.jpg; filename=photo.jpg\n";
    let Body::Form { fields } = interpret_body(raw.to_string()) else {
        panic!("expected Body::Form");
    };
    assert_eq!(fields[0].name, "file");
    assert_eq!(
        fields[0].value,
        FormFieldValue::File("./photo.jpg".to_string())
    );
    assert_eq!(
        fields[0].attrs,
        vec![("filename".to_string(), "photo.jpg".to_string())]
    );
}

#[test]
fn form_block_field_with_multiple_attrs() {
    let raw = "[form]\nfile = < ./img.png; filename=img.png; Content-Type=image/png\n";
    let Body::Form { fields } = interpret_body(raw.to_string()) else {
        panic!("expected Body::Form");
    };
    assert_eq!(fields[0].attrs.len(), 2);
    assert_eq!(
        fields[0].attrs[0],
        ("filename".to_string(), "img.png".to_string())
    );
    assert_eq!(
        fields[0].attrs[1],
        ("Content-Type".to_string(), "image/png".to_string())
    );
}

#[test]
fn form_block_text_field_with_content_type_attr() {
    let raw = "[form]\ndata = {\"k\":1}; Content-Type=application/json\n";
    let Body::Form { fields } = interpret_body(raw.to_string()) else {
        panic!("expected Body::Form");
    };
    assert_eq!(
        fields[0].value,
        FormFieldValue::Text("{\"k\":1}".to_string())
    );
    assert_eq!(
        fields[0].attrs,
        vec![("Content-Type".to_string(), "application/json".to_string())]
    );
}

#[test]
fn form_block_field_no_attrs_has_empty_attrs_vec() {
    let raw = "[form]\ntitle = Hello\n";
    let Body::Form { fields } = interpret_body(raw.to_string()) else {
        panic!("expected Body::Form");
    };
    assert!(fields[0].attrs.is_empty());
}

// -- header-based detection ------------------------------------------------

#[test]
fn content_type_multipart_without_boundary_coerces_body_to_form() {
    let input = concat!(
        "POST https://example.com/upload HTTP/1.1\n",
        "Content-Type: multipart/form-data\n",
        "\n",
        "title = Sample Upload\n",
        "description = A test\n",
    );
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body, Some(Body::Form { fields }) if fields.len() == 2),
        "got {:?}",
        entries[0].request.body
    );
}

#[test]
fn content_type_urlencoded_coerces_body_to_form_urlencoded() {
    let input = concat!(
        "POST https://example.com/login HTTP/1.1\n",
        "Content-Type: application/x-www-form-urlencoded\n",
        "\n",
        "username = alice\n",
        "password = s3cr3t\n",
    );
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body,
                Some(Body::FormUrlEncoded { fields }) if fields.len() == 2),
        "got {:?}",
        entries[0].request.body
    );
}

#[test]
fn content_type_multipart_with_boundary_does_not_coerce() {
    // When a boundary is already set, keep raw body.
    let input = concat!(
        "POST https://example.com/upload HTTP/1.1\n",
        "Content-Type: multipart/form-data; boundary=MyBound\n",
        "\n",
        "title = not form fields\n",
    );
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body, Some(Body::Raw(_))),
        "got {:?}",
        entries[0].request.body
    );
}

#[test]
fn body_without_form_fields_not_coerced() {
    // A plain-text body (no " = " pattern) must not be coerced to Body::Form
    // even when Content-Type: multipart/form-data is present.
    let input = concat!(
        "POST https://example.com/ HTTP/1.1\n",
        "Content-Type: multipart/form-data\n",
        "\n",
        "just some raw text with no equals sign\n",
    );
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body, Some(Body::Raw(_))),
        "got {:?}",
        entries[0].request.body
    );
}

// -- YAML-style multipart body ---------------------------------------------

#[test]
fn yaml_multipart_simple_text_field() {
    let raw = "label: batch upload\ncaption: hello world\n";
    let fields = parse_yaml_multipart_body(raw);
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "label");
    assert_eq!(
        fields[0].value,
        FormFieldValue::Text("batch upload".to_string())
    );
    assert_eq!(fields[1].name, "caption");
    assert_eq!(
        fields[1].value,
        FormFieldValue::Text("hello world".to_string())
    );
}

#[test]
fn yaml_multipart_simple_file_field() {
    let raw = "upload: < ./data.json\n";
    let fields = parse_yaml_multipart_body(raw);
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, "upload");
    assert_eq!(
        fields[0].value,
        FormFieldValue::File("./data.json".to_string())
    );
}

#[test]
fn yaml_multipart_array_file_fields_with_attrs() {
    let raw = concat!(
        "files:\n",
        "    - file: < ./file1.txt\n",
        "      filename: file1.txt\n",
        "      Content-Type: text/plain\n",
        "    - file: < ./file2.txt\n",
        "      filename: file2.txt\n",
        "      Content-Type: text/plain\n",
    );
    let fields = parse_yaml_multipart_body(raw);
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "files");
    assert_eq!(
        fields[0].value,
        FormFieldValue::File("./file1.txt".to_string())
    );
    assert_eq!(
        fields[0].attrs,
        vec![
            ("filename".to_string(), "file1.txt".to_string()),
            ("Content-Type".to_string(), "text/plain".to_string()),
        ]
    );
    assert_eq!(
        fields[1].value,
        FormFieldValue::File("./file2.txt".to_string())
    );
}

#[test]
fn yaml_multipart_mixed_simple_and_array_fields() {
    let raw = concat!(
        "label: batch upload\n",
        "files:\n",
        "    - file: < ./a.txt\n",
        "      filename: a.txt\n",
        "      Content-Type: text/plain\n",
    );
    let fields = parse_yaml_multipart_body(raw);
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "label");
    assert_eq!(
        fields[0].value,
        FormFieldValue::Text("batch upload".to_string())
    );
    assert_eq!(fields[1].name, "files");
    assert_eq!(fields[1].value, FormFieldValue::File("./a.txt".to_string()));
}

#[test]
fn content_type_multipart_without_boundary_coerces_yaml_body_to_form() {
    let input = concat!(
        "POST https://example.com/upload HTTP/1.1\n",
        "Content-Type: multipart/form-data\n",
        "\n",
        "label: batch upload\n",
        "files:\n",
        "    - file: < ./file1.txt\n",
        "      filename: file1.txt\n",
        "      Content-Type: text/plain\n",
        "    - file: < ./file2.txt\n",
        "      filename: file2.txt\n",
        "      Content-Type: text/plain\n",
    );
    let entries = request_collection(input).unwrap();
    let body = &entries[0].request.body;
    let Some(Body::Form { fields }) = body else {
        panic!("expected Body::Form, got {:?}", body);
    };
    assert_eq!(fields.len(), 3, "label + 2 file parts");
    assert_eq!(fields[0].name, "label");
    assert_eq!(fields[1].name, "files");
    assert_eq!(
        fields[1].value,
        FormFieldValue::File("./file1.txt".to_string())
    );
    assert_eq!(
        fields[2].value,
        FormFieldValue::File("./file2.txt".to_string())
    );
}

// -- form-urlencoded shorthand Content-Type --------------------------------

#[test]
fn content_type_form_urlencoded_shorthand_coerces_to_form_urlencoded() {
    let input = concat!(
        "POST https://example.com/post HTTP/1.1\n",
        "Content-Type: form-urlencoded\n",
        "\n",
        "username = alice\n",
        "name = Alice\n",
        "role = admin\n",
    );
    let entries = request_collection(input).unwrap();
    let body = &entries[0].request.body;
    assert!(
        matches!(body, Some(Body::FormUrlEncoded { fields }) if fields.len() == 3),
        "got {:?}",
        body
    );
}

// -- [form-urlencoded] shorthand -------------------------------------------

#[test]
fn form_urlencoded_block_parses_fields() {
    let raw = "[form-urlencoded]\nusername = alice\npassword = s3cr3t\n";
    let body = interpret_body(raw.to_string());
    let Body::FormUrlEncoded { fields } = body else {
        panic!("expected Body::FormUrlEncoded, got {:?}", body);
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0], ("username".to_string(), "alice".to_string()));
    assert_eq!(fields[1], ("password".to_string(), "s3cr3t".to_string()));
}

#[test]
fn form_urlencoded_block_skips_blank_and_comment_lines() {
    let raw = "[form-urlencoded]\n# login\n\nuser = bob\n\npass = x\n";
    let body = interpret_body(raw.to_string());
    let Body::FormUrlEncoded { fields } = body else {
        panic!("expected Body::FormUrlEncoded");
    };
    assert_eq!(fields.len(), 2);
}

#[test]
fn full_request_with_form_urlencoded_block() {
    let input = "POST https://example.com/login HTTP/1.1\n\n[form-urlencoded]\nuser = alice\n";
    let entries = request_collection(input).unwrap();
    assert!(
        matches!(&entries[0].request.body, Some(Body::FormUrlEncoded { fields }) if fields.len() == 1),
        "got {:?}",
        entries[0].request.body
    );
}

// -- Lua block `{ ... }` ---------------------------------------------------

#[test]
fn lua_block_single_line() {
    let input = "> { return nil }\n";
    let (rest, script) = parse_post_lua_block(input).unwrap();
    assert!(rest.is_empty() || rest == "\n", "unexpected rest: {rest:?}");
    match script {
        Script::LuaInline(content) => assert_eq!(content, "return nil"),
        _ => panic!("expected LuaInline, got {script:?}"),
    }
}

#[test]
fn lua_block_multiline() {
    let input = "> {\n  expect(response.status):toBe(200)\n  return results()\n}\n";
    let (_, script) = parse_post_lua_block(input).unwrap();
    match script {
        Script::LuaInline(content) => {
            assert!(content.contains("toBe(200)"), "content={content:?}");
            assert!(content.contains("results()"), "content={content:?}");
        }
        _ => panic!("expected LuaInline"),
    }
}

#[test]
fn lua_block_nested_braces() {
    // Nested `{}` (table literal) must not close the block prematurely.
    let input = "> {\n  local t = { a = 1 }\n  return t\n}\n";
    let (_, script) = parse_post_lua_block(input).unwrap();
    match script {
        Script::LuaInline(content) => {
            assert!(content.contains("{ a = 1 }"), "content={content:?}");
            assert!(content.contains("return t"), "content={content:?}");
        }
        _ => panic!("expected LuaInline"),
    }
}

#[test]
fn lua_block_pre_script() {
    let input = "< {\n  return { headers = {} }\n}\n";
    let (_, script) = parse_pre_lua_block(input).unwrap();
    assert!(matches!(script, Script::LuaInline(_)));
}

#[test]
fn js_block_not_confused_with_lua() {
    // `{%` must never be parsed as a Lua block.
    let input = "> {%\n  const x = 1;\n%}\n";
    assert!(parse_post_lua_block(input).is_err());
    // The JS parser must still succeed.
    let (_, script) = parse_inline_script(input).unwrap();
    assert!(matches!(script, Script::Inline(_)));
}

#[test]
fn lua_block_in_full_request_entry() {
    let input = concat!(
        "GET https://example.com/api HTTP/1.1\n",
        "\n",
        "> {\n",
        "  expect(response.status):toBe(200)\n",
        "  return results()\n",
        "}\n",
    );
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(
        matches!(entries[0].post_script, Some(Script::LuaInline(_))),
        "post_script={:?}",
        entries[0].post_script
    );
}

#[test]
fn lua_block_pre_and_post_in_full_entry() {
    let input = concat!(
        "< {\n",
        "  return { headers = { Authorization = 'Bearer tok' } }\n",
        "}\n",
        "\n",
        "GET https://example.com/users HTTP/1.1\n",
        "\n",
        "> {\n",
        "  expect(response.status):toBe(200)\n",
        "  return results()\n",
        "}\n",
    );
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(matches!(entries[0].pre_script, Some(Script::LuaInline(_))));
    assert!(matches!(entries[0].post_script, Some(Script::LuaInline(_))));
}

// -- Regression tests: parser robustness -----------------------------------

fn only_entry(input: &str) -> RequestEntry<'_> {
    let mut entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 1, "entries: {entries:?}");
    entries.remove(0)
}

#[test]
fn metadata_free_text_with_at_and_hash_is_description() {
    let input =
        "### contact a@b.com\n### /@user/posts\n######\n### see issue #12\nGET /x\n\n###\nGET /y\n";
    let entries = request_collection(input).unwrap();
    assert_eq!(entries.len(), 2);
    let d = &entries[0].metadata.description;
    assert!(d.contains(&"contact a@b.com"));
    assert!(d.contains(&"/@user/posts"));
    assert!(d.contains(&"see issue #12"));
    assert!(entries[0].metadata.params.is_empty());
    assert!(entries[0].metadata.hashtags.is_empty());
}

#[test]
fn metadata_directives_still_work() {
    let input = "### desc\n### @param a 1\n### @b two\n### #t1 #t2\nGET /x\n";
    let e = only_entry(input);
    assert_eq!(e.metadata.params.get("a"), Some(&"1"));
    assert_eq!(e.metadata.params.get("b"), Some(&"two"));
    assert!(e.metadata.hashtags.contains("t1") && e.metadata.hashtags.contains("t2"));
}

#[test]
fn header_last_at_eof_without_newline() {
    let e = only_entry("GET /x\nAccept: a");
    assert_eq!(e.request.headers.get("Accept"), Some(&"a"));
    assert_eq!(e.request.body, None);
}

#[test]
fn header_without_space_and_empty_value() {
    let e = only_entry("GET /x\nKey:value\nX-Empty:\nAccept: a\n");
    assert_eq!(e.request.headers.get("Key"), Some(&"value"));
    assert_eq!(e.request.headers.get("X-Empty"), Some(&""));
    assert_eq!(e.request.headers.get("Accept"), Some(&"a"));
    assert_eq!(e.request.body, None);
}

#[test]
fn trailing_whitespace_after_request_line() {
    let e = only_entry("GET /x   \nAccept: a\n");
    assert_eq!(e.request.headers.get("Accept"), Some(&"a"));
    assert_eq!(e.request.body, None);
}

#[test]
fn host_only_url_does_not_swallow_headers() {
    for input in [
        "GET {{base_url}}\nAccept: a\n",
        "GET localhost\nAccept: a\n",
    ] {
        let e = only_entry(input);
        assert_eq!(e.request.headers.get("Accept"), Some(&"a"), "{input}");
        assert_eq!(e.request.body, None);
        let url = e.request.request_line.get_verbatim_endpoint();
        assert!(!url.contains("Accept"), "{url}");
    }
}

#[test]
fn empty_query_value_does_not_stop_parsing() {
    let e = only_entry("GET http://h/p?a=&b=1\nAccept: a\n");
    assert_eq!(
        e.request.request_line.get_verbatim_endpoint(),
        "http://h/p?a=&b=1"
    );
    assert_eq!(e.request.headers.get("Accept"), Some(&"a"));
}

#[test]
fn single_line_markup_body_is_not_file_ref() {
    let e = only_entry("POST /x\nContent-Type: application/xml\n\n<root/>\n");
    assert_eq!(e.request.body, Some(Body::Raw("<root/>".to_string())));
}

#[test]
fn post_script_inline_at_eof_without_newline() {
    let e = only_entry("GET /x\n\n> {% return results(); %}");
    assert!(
        matches!(e.post_script, Some(Script::Inline(_))),
        "{:?}",
        e.post_script
    );
}

#[test]
fn leftover_input_is_an_error() {
    // Garbage that cannot start a request entry must not be silently dropped.
    assert!(request_collection("GET /x\n\n###\n!!! not a request\n").is_err());
}

#[test]
fn url_from_str_does_not_panic() {
    let u: Url = "http://h/p?a=1".into();
    assert!(matches!(u, Url::Segments { .. }));
    let _ = Url::default();
}

#[test]
fn bare_separator_between_entries_keeps_all_requests() {
    let src = "### first\nGET http://a/1\n\n###\n\n### second\nPOST http://a/2\n\nbody\n";
    let entries = request_collection(src).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].metadata.description, vec!["second"]);
}

#[test]
fn leading_comment_lines_are_skipped() {
    let src = "-- lua style\n// slash\n# hash\n\n### @name x\nGET http://a/1\n";
    let entries = request_collection(src).unwrap();
    assert_eq!(entries.len(), 1);
}

#[test]
fn trailing_metadata_only_block_is_allowed() {
    let entries = request_collection("### users/get with auth\n").unwrap();
    assert!(entries.is_empty());
    let entries = request_collection("GET http://a/1\n\n###\n").unwrap();
    assert_eq!(entries.len(), 1);
}

#[test]
fn headers_keep_file_order_and_repeats() {
    let e = only_entry("GET /x\nX-B: 2\nCookie: a=1\nX-A: 1\nCookie: b=2\n");
    assert_eq!(
        e.request.headers.0,
        vec![
            ("X-B", "2"),
            ("Cookie", "a=1"),
            ("X-A", "1"),
            ("Cookie", "b=2")
        ]
    );
    // `get` keeps the old map semantics: last value wins.
    assert_eq!(e.request.headers.get("Cookie"), Some(&"b=2"));
}

// -- Errors with line numbers instead of silent misparses -------------------

#[test]
fn non_header_line_in_header_block_is_an_error() {
    let e = parse_err("### a\nGET http://x/a\nAccept: a\nBad Header Line\n\nbody\n");
    assert_eq!(e.line, 4);
    assert!(
        e.message.contains("invalid header `Bad Header Line`"),
        "{e}"
    );
    assert!(e.to_string().starts_with("line 4: "), "{e}");
}

#[test]
fn bad_request_line_is_an_error() {
    let e = parse_err("GET http://x/a\n\n###\n!!! not a request\n");
    assert_eq!(e.line, 4);
    assert!(e.message.contains("expected a request line"), "{e}");
    assert_eq!(parse_err("GETT\n").line, 1);
    assert!(
        parse_err("GET\n")
            .message
            .contains("expected a request line")
    );
    assert!(parse_err("GET   \n").message.contains("missing URL"));
}

#[test]
fn whitespace_inside_url_is_an_error() {
    let e = parse_err("GET http://x/a b\n");
    assert_eq!(e.line, 1);
    assert!(e.message.contains("`b`"), "{e}");
    let e = parse_err("GET http://x/a\n    ?q=a b\n");
    assert_eq!(e.line, 2);
}

#[test]
fn unclosed_scripts_are_errors() {
    let e = parse_err("GET http://x/a\n\n> {%\n console.log(1)\n");
    assert_eq!(
        (e.line, e.message.contains("missing `%}`")),
        (3, true),
        "{e}"
    );
    let e = parse_err("GET http://x/a\n\n> {\n  x = 1\n");
    assert_eq!(
        (e.line, e.message.contains("missing `}`")),
        (3, true),
        "{e}"
    );
    let e = parse_err("< {% pre()\nGET http://x/a\n");
    assert_eq!(e.line, 1);
}

#[test]
fn text_after_script_end_is_an_error() {
    let e = parse_err("GET http://x/a\n\n> {%\n a\n%} junk\n");
    assert_eq!(e.line, 5);
    assert!(e.message.contains("`junk`"), "{e}");
    // Trailing whitespace is fine.
    let e = only_entry("GET http://x/a\n\n> {% a %}  \n");
    assert_eq!(e.post_script, Some(Script::Inline("a")));
}

#[test]
fn empty_script_marker_is_an_error() {
    assert!(
        parse_err("GET http://x/a\n\n>\n")
            .message
            .contains("missing script")
    );
    assert!(
        parse_err("<  \nGET http://x/a\n")
            .message
            .contains("missing script")
    );
}

#[test]
fn second_post_script_is_an_error() {
    let e = parse_err("GET http://x/a\n\n> a.js\n\n> b.js\n");
    assert_eq!(e.line, 5);
    assert!(
        e.message.contains("at most one post-response script"),
        "{e}"
    );
}

#[test]
fn multiline_script_error_line_after_script() {
    // Line numbers keep counting through multi-line scripts.
    let e = parse_err("< {%\n a\n b\n%}\nGET http://x/a\nbad\n");
    assert_eq!(e.line, 6);
}

// -- Lenient cases the old parser got wrong ---------------------------------

#[test]
fn non_identifier_placeholders_stay_in_the_url() {
    for (src, url) in [
        (
            "GET http://x/{{$uuid}}/b\nAccept: x\n",
            "http://x/{{$uuid}}/b",
        ),
        ("GET http://x/{{a.b}}\nAccept: x\n", "http://x/{{a.b}}"),
        (
            "GET http://x/{{unclosed\nAccept: x\n",
            "http://x/{{unclosed",
        ),
    ] {
        let e = only_entry(src);
        assert_eq!(e.request.request_line.get_verbatim_endpoint(), url);
        assert_eq!(e.request.headers.get("Accept"), Some(&"x"), "{src}");
        assert_eq!(e.request.body, None, "{src}");
    }
    let u: Url = "{{ host }}/a/{{id}}".into();
    let Url::Segments { host, path, .. } = u else {
        panic!()
    };
    assert_eq!(host, vec![UrlSegment::Variable("host")]);
    assert_eq!(
        path,
        vec![UrlSegment::Text("/a/"), UrlSegment::Variable("id")]
    );
}

#[test]
fn comment_lines_in_header_block_are_skipped() {
    let e = only_entry("GET http://x/a\n# comment\nAccept: x\n// another\nX-B: y\n");
    assert_eq!(e.request.headers.0, vec![("Accept", "x"), ("X-B", "y")]);
    assert_eq!(e.request.body, None);
}

#[test]
fn blank_line_after_request_line_starts_the_body() {
    let e = only_entry("POST http://x/a\n\nkey: value\n");
    assert!(e.request.headers.is_empty());
    assert_eq!(e.request.body, Some(Body::Raw("key: value".to_string())));
}

#[test]
fn json_body_directly_after_headers() {
    let e = only_entry("POST http://x/a\nContent-Type: application/json\n{\"a\": 1}\n");
    assert_eq!(e.request.headers.len(), 1);
    assert_eq!(e.request.body, Some(Body::Raw("{\"a\": 1}".to_string())));
}

#[test]
fn crlf_input() {
    let src = "### @name a\r\nGET http://x/a HTTP/1.1\r\nAccept: x\r\n\r\nline1\r\nline2\r\n\r\n> {%\r\n ok()\r\n%}\r\n";
    let e = only_entry(src);
    assert_eq!(e.metadata.params.get("name"), Some(&"a"));
    assert_eq!(e.request.request_line.http_version, Some("HTTP/1.1"));
    assert_eq!(e.request.headers.get("Accept"), Some(&"x"));
    assert_eq!(e.request.body, Some(Body::Raw("line1\nline2".to_string())));
    assert_eq!(e.post_script, Some(Script::Inline("ok()")));
}

#[test]
fn indented_metadata_line_is_metadata() {
    let e = only_entry("  ### indented\nGET http://x\n");
    assert_eq!(e.metadata.description, vec!["indented"]);
}

#[test]
fn spans_cover_line_headers_and_body() {
    let src = "### a\nPOST https://x.test/a\n    ?q=1\nX-A: 1\n\n{\"k\": 1}\n\n> {% return 1; %}\n### b\nGET https://x.test/b\n";
    let got = request_collection_with_spans(src).unwrap();
    assert_eq!(got.len(), 2);
    let s = &got[0].1;
    assert_eq!(&src[s.line.clone()], "POST https://x.test/a\n    ?q=1\n");
    assert_eq!(&src[s.headers.clone()], "X-A: 1\n\n");
    assert_eq!(&src[s.body.clone()], "{\"k\": 1}\n\n");
    let s = &got[1].1;
    assert_eq!(&src[s.line.clone()], "GET https://x.test/b\n");
    assert!(s.headers.is_empty() && s.body.is_empty());
}
