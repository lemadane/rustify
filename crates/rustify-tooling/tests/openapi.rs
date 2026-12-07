#![cfg(feature = "openapi")]
use rustify_core::*;
use rustify_tooling::openapi::*;
use serde_json::Value;
async fn handler(_: Request, reply: Reply) -> Result<Response> {
    reply.json(json!({}))
}
fn validate_document(document: &Value) {
    let schema: Value =
        serde_json::from_str(include_str!("fixtures/openapi-3.1-schema.json")).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<_> = validator
        .iter_errors(document)
        .map(|error| error.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}
#[test]
fn generated_document_validates_and_preserves_local_schema_references() {
    let mut app = Rustify::new();
    app.route(Route::new(Method::POST, "/items/{id}", handler).name("create_item")
        .params_schema(json!({"type":"object","properties":{"id":{"type":"string","pattern":"^[a-z]+$"}},"required":["id"],"additionalProperties":false}))
        .query_schema(json!({"type":"object","properties":{"mode":{"type":"string","enum":["fast","slow"]}}}))
        .body_schema(json!({"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"child":{"$ref":"#/$defs/Child"}},"required":["child"],"$defs":{"Child":{"type":"string"}}}))
        .response_schema(json!({"type":"object","properties":{"literal":{"const":{"$ref":"do-not-rewrite-data"}}}}))
        .response_schema_for(StatusCode::CREATED,json!({"type":"string"}))).unwrap();
    let output = generate(&app.manifest(), OpenApiOptions::default()).unwrap();
    assert!(output.diagnostics.is_empty());
    validate_document(&output.document);
    let document = output.document;
    assert_eq!(
        document["components"]["schemas"]["r0_body"]["properties"]["child"]["$ref"],
        "#/components/schemas/r0_body/$defs/Child"
    );
    assert_eq!(
        document["components"]["schemas"]["r0_success"]["properties"]["literal"]["const"]["$ref"],
        "do-not-rewrite-data"
    );
    assert!(
        document["paths"]["/items/{id}"]["post"]["responses"]["204"]
            .get("content")
            .is_none()
    );
    let mut validation_root = document.clone();
    validation_root["$ref"] = json!("#/components/schemas/r0_body");
    let validator = jsonschema::validator_for(&validation_root).unwrap();
    assert!(validator.is_valid(&json!({"child":"ok"})));
    assert!(!validator.is_valid(&json!({"child":123})));
    assert!(document.get("security").is_none());
}
#[test]
fn unsupported_routes_fail_strictly_and_partial_export_marks_omissions() {
    let mut app = Rustify::new();
    app.get("/ok", handler).unwrap();
    app.get("/files/{*path}", handler).unwrap();
    app.route(Route::new(Method::POST, "/stream", handler).stream_body())
        .unwrap();
    app.route(
        Route::new(Method::GET, "/numbers", handler)
            .query_schema(json!({"type":"object","properties":{"count":{"type":"integer"}}})),
    )
    .unwrap();
    assert_eq!(
        generate(&app.manifest(), OpenApiOptions::default())
            .unwrap_err()
            .diagnostic()
            .code,
        "RUSTIFY_OPENAPI_001"
    );
    let output = generate(
        &app.manifest(),
        OpenApiOptions {
            allow_partial: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(output.diagnostics.len(), 3);
    assert_eq!(output.document["paths"].as_object().unwrap().len(), 1);
    assert_eq!(
        output.document["x-rustify-omitted-routes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    validate_document(&output.document);
    assert!(
        !diagnose(&app.manifest()).unwrap()["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn dialects_anchors_and_equivalent_paths_are_not_silently_reinterpreted() {
    for schema in [
        json!({"$schema":"http://json-schema.org/draft-07/schema#","type":"string"}),
        json!({"$id":"urn:example:one","type":"string"}),
    ] {
        let mut app = Rustify::new();
        app.route(Route::new(Method::POST, "/", handler).body_schema(schema))
            .unwrap();
        assert!(generate(&app.manifest(), OpenApiOptions::default()).is_err());
    }
    let mut app = Rustify::new();
    app.get("/items/{id}", handler).unwrap();
    app.post("/items/{name}", handler).unwrap();
    assert!(generate(&app.manifest(), OpenApiOptions::default()).is_err());
    let mut legacy = app.manifest();
    legacy.manifest_version = 2;
    assert!(generate(&legacy, OpenApiOptions::default()).is_err());
}
#[test]
fn explicit_head_has_no_body_contract_and_root_reference_resolves() {
    let mut app = Rustify::new();
    app.route(
        Route::new(Method::HEAD, "/tree", handler)
            .response_schema(json!({"type":"object","properties":{"child":{"$ref":"#"}}})),
    )
    .unwrap();
    let output = generate(&app.manifest(), OpenApiOptions::default()).unwrap();
    assert!(
        output.document["paths"]["/tree"]["head"]["responses"]["2XX"]
            .get("content")
            .is_none()
    );
    validate_document(&output.document);
}

#[test]
fn headers_must_match_runtime_names_and_reserved_headers_are_not_misrepresented() {
    for name in ["X-Custom", "authorization", "content-type", "accept"] {
        let mut properties = serde_json::Map::new();
        properties.insert(name.into(), json!({"type":"string"}));
        let mut app = Rustify::new();
        app.route(
            Route::new(Method::GET, "/", handler)
                .headers_schema(json!({"type":"object","properties":properties})),
        )
        .unwrap();
        assert!(generate(&app.manifest(), OpenApiOptions::default()).is_err());
    }
}
