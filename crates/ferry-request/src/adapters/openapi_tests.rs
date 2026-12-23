use super::*;

const OPENAPI3: &str = r#"
openapi: "3.0.0"
info:
  title: Test API
  version: "1.0.0"
servers:
  - url: https://api.example.com
paths:
  /users:
    get:
      operationId: listUsers
      summary: List users
      responses:
        "200":
          description: OK
    post:
      operationId: createUser
      summary: Create user
      requestBody:
        required: true
        content:
          application/json:
            schema:
              type: object
              example:
                name: Alice
      responses:
        "201":
          description: Created
  /users/{id}:
    get:
      operationId: getUser
      summary: Get user by ID
      responses:
        "200":
          description: OK
"#;

const SWAGGER2: &str = r#"
swagger: "2.0"
info:
  title: Swagger API
host: api.example.com
basePath: /v1
schemes:
  - https
paths:
  /items:
    get:
      operationId: listItems
      summary: List items
      responses:
        200:
          description: OK
    post:
      operationId: createItem
      parameters:
        - in: body
          name: body
          schema:
            type: object
            example:
              title: My Item
      responses:
        201:
          description: Created
"#;

#[test]
fn import_openapi3_basic() {
    let col = OpenApiAdapter::import(OPENAPI3).unwrap();
    assert_eq!(col.name, "Test API");
    assert_eq!(col.tests.len(), 3);

    let list = col.tests.iter().find(|t| t.name == "listUsers").unwrap();
    assert_eq!(list.request.as_http().unwrap().method, "GET");
    assert_eq!(
        list.request.as_http().unwrap().url,
        "https://api.example.com/users"
    );
    assert!(list.request.as_http().unwrap().body.is_none());

    let create = col.tests.iter().find(|t| t.name == "createUser").unwrap();
    assert_eq!(create.request.as_http().unwrap().method, "POST");
    assert!(
        create
            .request
            .as_http()
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .contains("Alice")
    );
    assert!(
        create
            .request
            .as_http()
            .unwrap()
            .headers
            .iter()
            .any(|(k, _)| k == "Content-Type")
    );
}

#[test]
fn import_openapi3_path_param_converted() {
    let col = OpenApiAdapter::import(OPENAPI3).unwrap();
    let get_user = col.tests.iter().find(|t| t.name == "getUser").unwrap();
    assert!(
        get_user.request.as_http().unwrap().url.contains("{{id}}"),
        "url: {}",
        get_user.request.as_http().unwrap().url
    );
}

#[test]
fn import_swagger2_basic() {
    let col = OpenApiAdapter::import(SWAGGER2).unwrap();
    assert_eq!(col.name, "Swagger API");
    assert_eq!(col.tests.len(), 2);

    let list = col.tests.iter().find(|t| t.name == "listItems").unwrap();
    assert_eq!(
        list.request.as_http().unwrap().url,
        "https://api.example.com/v1/items"
    );

    let create = col.tests.iter().find(|t| t.name == "createItem").unwrap();
    assert!(
        create
            .request
            .as_http()
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .contains("My Item")
    );
}

#[test]
fn import_rejects_non_openapi() {
    let yaml = "name: not openapi\nrequests: []\n";
    assert!(matches!(
        OpenApiAdapter::import(yaml),
        Err(OpenApiError::NotOpenApi)
    ));
}

#[test]
fn export_produces_valid_yaml() {
    let col = OpenApiAdapter::import(OPENAPI3).unwrap();
    let yaml = OpenApiAdapter::export(&col.name, &col.tests);
    // Must be valid YAML
    let parsed: Value = serde_yaml::from_str(&yaml).expect("export is valid YAML");
    assert_eq!(parsed.get("openapi").and_then(Value::as_str), Some("3.0.0"));
    assert!(parsed.get("paths").is_some());
}

#[test]
fn slugify_basic() {
    assert_eq!(slugify("Get User by ID"), "GetUserByID");
    assert_eq!(slugify("list-items"), "listItems");
    assert_eq!(slugify("simple"), "simple");
}
