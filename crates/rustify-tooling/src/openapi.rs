//! Strict OpenAPI 3.1.1 export of declared contracts, with explicit partial mode.
use rustify_core::{Diagnostic, Manifest, Result, RouteInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct OpenApiOptions {
    pub version: String,
    pub allow_partial: bool,
}
impl Default for OpenApiOptions {
    fn default() -> Self {
        Self {
            version: "0.1.0".into(),
            allow_partial: false,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct OpenApiOutput {
    pub document: Value,
    pub diagnostics: Vec<Diagnostic>,
}
fn unsupported(message: impl Into<String>) -> rustify_core::Error {
    super::error("RUSTIFY_OPENAPI_001", message)
}

pub fn generate(manifest: &Manifest, options: OpenApiOptions) -> Result<OpenApiOutput> {
    super::validate_manifest(manifest)?;
    if manifest.manifest_version < 3 || options.version.trim().is_empty() {
        return Err(unsupported(
            "OpenAPI requires an enforced-contract manifest (version 3 or 4) and a nonempty API version",
        ));
    }
    let mut paths = Map::new();
    let mut schemas = Map::new();
    let mut diagnostics = Vec::new();
    let mut routes: Vec<_> = manifest.routes.iter().collect();
    routes.sort_by_key(|route| (&route.path, &route.method));
    let mut shapes = std::collections::HashMap::new();
    for (index, route) in routes.into_iter().enumerate() {
        let mut local = Map::new();
        let result = operation(route, index, &mut local).and_then(|operation| {
            let shape = path_shape(&route.path)?;
            if shapes.get(&shape).is_some_and(|path| *path != route.path) {
                return Err(unsupported(
                    "OpenAPI cannot represent equivalent paths with different parameter names",
                ));
            }
            shapes.insert(shape, route.path.clone());
            Ok(operation)
        });
        match result {
            Ok(operation) => {
                paths
                    .entry(route.path.clone())
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .expect("path object")
                    .insert(route.method.to_ascii_lowercase(), operation);
                schemas.extend(local);
            }
            Err(error) if options.allow_partial => {
                let mut diagnostic = error
                    .with_context("method", &route.method)
                    .with_context("path", &route.path)
                    .diagnostic()
                    .clone();
                diagnostic.severity = "warning".into();
                diagnostics.push(diagnostic);
            }
            Err(error) => {
                return Err(error
                    .with_context("method", &route.method)
                    .with_context("path", &route.path));
            }
        }
    }
    let mut document = json!({"openapi":"3.1.1", "info":{"title":manifest.application,"version":options.version},
        "jsonSchemaDialect":"https://json-schema.org/draft/2020-12/schema", "paths":paths, "components":{"schemas":schemas},
        "x-rustify-contracts-only":true, "x-rustify-manifest-version":manifest.manifest_version});
    if !diagnostics.is_empty() {
        document["x-rustify-omitted-routes"] = json!(diagnostics);
    }
    Ok(OpenApiOutput {
        document,
        diagnostics,
    })
}
fn path_parameters(path: &str) -> Result<Vec<String>> {
    if path.contains(['*', '?', '#']) || path.contains("{{") || path.contains("}}") {
        return Err(unsupported(
            "Catch-all and escaped-brace paths cannot be mapped to OpenAPI",
        ));
    }
    let mut rest = path;
    let mut names = Vec::new();
    while let Some(start) = rest.find('{') {
        let end = rest[start..]
            .find('}')
            .ok_or_else(|| unsupported("Invalid path template"))?
            + start;
        let name = &rest[start + 1..end];
        if name.is_empty() || names.iter().any(|existing| existing == name) {
            return Err(unsupported("Invalid or repeated path parameter"));
        }
        names.push(name.to_owned());
        rest = &rest[end + 1..];
    }
    Ok(names)
}
fn path_shape(path: &str) -> Result<String> {
    let mut result = path.to_owned();
    for name in path_parameters(path)? {
        result = result.replace(&format!("{{{name}}}"), "{}");
    }
    Ok(result)
}
fn operation(route: &RouteInfo, index: usize, schemas: &mut Map<String, Value>) -> Result<Value> {
    let method = route.method.to_ascii_lowercase();
    if ![
        "get", "put", "post", "delete", "options", "head", "patch", "trace",
    ]
    .contains(&method.as_str())
    {
        return Err(unsupported(
            "HTTP method is not representable in OpenAPI 3.1",
        ));
    }
    if route.streaming_body {
        return Err(unsupported(
            "Streaming input has no declared media type or schema for OpenAPI",
        ));
    }
    let names = path_parameters(&route.path)?;
    let mut operation = json!({"operationId":format!("route_{index}"), "summary":route.name, "x-rustify-scope":route.scope});
    if let Some(description) = &route.description {
        operation["description"] = json!(description);
    }
    let mut parameters = Vec::new();
    for (location, contract) in [
        ("path", &route.params_schema),
        ("query", &route.query_schema),
        ("header", &route.headers_schema),
    ] {
        if let Some(schema) = contract {
            let object = schema.as_object().ok_or_else(|| {
                unsupported("Parameter containers must be explicit object schemas")
            })?;
            if object.get("type") != Some(&json!("object"))
                || object.keys().any(|key| {
                    ![
                        "$schema",
                        "$defs",
                        "definitions",
                        "type",
                        "properties",
                        "required",
                        "additionalProperties",
                        "title",
                        "description",
                    ]
                    .contains(&key.as_str())
                })
            {
                return Err(unsupported(
                    "Parameter container composition/constraints cannot be split into OpenAPI parameters",
                ));
            }
            if object
                .get("additionalProperties")
                .is_some_and(|value| !value.is_boolean())
            {
                return Err(unsupported("Typed additional parameters cannot be mapped"));
            }
            let empty = Map::new();
            let properties = object
                .get("properties")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            if location == "path" && properties.keys().any(|name| !names.contains(name)) {
                return Err(unsupported(
                    "Parameter schema names do not match the route path",
                ));
            }
            let key = format!("r{index}_{location}");
            let reference = store_schema(schema, &key, schemas)?;
            operation[format!("x-rustify-{location}-schema")] = reference;
            let required = object
                .get("required")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if required.iter().any(|name| {
                name.as_str()
                    .is_none_or(|name| !properties.contains_key(name))
            }) {
                return Err(unsupported("Required parameter has no declared property"));
            }
            let mut header_names = HashSet::new();
            for (name, property) in properties {
                if property.get("type") != Some(&json!("string")) {
                    return Err(unsupported(
                        "Only explicit string path/query/header properties map without changing Rustify's no-coercion wire semantics",
                    ));
                }
                if location == "header"
                    && (["authorization", "accept", "content-type"]
                        .contains(&name.to_ascii_lowercase().as_str())
                        || name != &name.to_ascii_lowercase()
                        || !header_names.insert(name.to_ascii_lowercase()))
                {
                    return Err(unsupported(
                        "Headers must use runtime lowercase names; reserved or duplicate headers need explicit security/media metadata",
                    ));
                }
                let mut parameter = json!({"name":name, "in":location, "required": location == "path" || required.contains(&json!(name)),
                    "schema":{"$ref":format!("#/components/schemas/{key}/properties/{}", pointer(name))}});
                if location == "query" {
                    parameter["style"] = json!("form");
                    parameter["explode"] = json!(true);
                }
                parameters.push(parameter);
            }
        }
    }
    for name in names {
        if !parameters
            .iter()
            .any(|parameter| parameter["in"] == "path" && parameter["name"] == name)
        {
            parameters
                .push(json!({"name":name,"in":"path","required":true,"schema":{"type":"string"}}));
        }
    }
    if !parameters.is_empty() {
        operation["parameters"] = json!(parameters);
    }
    if let Some(body) = &route.body_schema {
        operation["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":store_schema(body, &format!("r{index}_body"), schemas)?}}});
    }
    let mut responses = Map::new();
    responses.insert(
        "default".into(),
        json!({"description":"Response without a declared status-specific contract"}),
    );
    if let Some(response) = &route.response_schema {
        let schema = store_schema(response, &format!("r{index}_success"), schemas)?;
        responses.insert("2XX".into(), response_object(schema, method == "head"));
        for status in ["204", "205"] {
            responses.insert(status.into(), json!({"description":"No response body"}));
        }
    }
    for (status, schema) in &route.response_schemas {
        let schema = store_schema(schema, &format!("r{index}_response_{status}"), schemas)?;
        responses.insert(
            status.to_string(),
            response_object(schema, method == "head"),
        );
    }
    operation["responses"] = json!(responses);
    Ok(operation)
}
fn response_object(schema: Value, head: bool) -> Value {
    if head {
        json!({"description":"HEAD response; no body"})
    } else {
        json!({"description":"Declared JSON response contract","content":{"application/json":{"schema":schema}}})
    }
}
fn pointer(text: &str) -> String {
    text.replace('~', "~0").replace('/', "~1")
}
fn store_schema(schema: &Value, name: &str, schemas: &mut Map<String, Value>) -> Result<Value> {
    let mut schema = schema.clone();
    relocate(&mut schema, name)?;
    schemas.insert(name.to_owned(), schema);
    Ok(json!({"$ref":format!("#/components/schemas/{name}")}))
}
/// Walk schema-bearing keywords only: enum/const/examples are application data.
fn relocate(schema: &mut Value, name: &str) -> Result<()> {
    let Some(object) = schema.as_object_mut() else {
        return Ok(());
    };
    if object.contains_key("$id")
        || object.contains_key("$anchor")
        || object.contains_key("$dynamicAnchor")
        || object.contains_key("$dynamicRef")
        || object.contains_key("$recursiveRef")
    {
        return Err(unsupported(
            "Schema identifiers, anchors, and dynamic references cannot be safely relocated",
        ));
    }
    if object
        .get("$schema")
        .is_some_and(|value| value != "https://json-schema.org/draft/2020-12/schema")
    {
        return Err(unsupported(
            "Only JSON Schema 2020-12 can be exported without dialect conversion",
        ));
    }
    if let Some(reference) = object.get_mut("$ref") {
        let value = reference
            .as_str()
            .ok_or_else(|| unsupported("Invalid schema reference"))?;
        if value != "#" && !value.starts_with("#/") {
            return Err(unsupported(
                "Only document-local JSON Pointer references can be relocated",
            ));
        }
        *reference = json!(format!("#/components/schemas/{name}{}", &value[1..]));
    }
    for keyword in [
        "$defs",
        "definitions",
        "properties",
        "patternProperties",
        "dependentSchemas",
    ] {
        if let Some(values) = object.get_mut(keyword).and_then(Value::as_object_mut) {
            for value in values.values_mut() {
                relocate(value, name)?;
            }
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf", "prefixItems"] {
        if let Some(values) = object.get_mut(keyword).and_then(Value::as_array_mut) {
            for value in values {
                relocate(value, name)?;
            }
        }
    }
    for keyword in [
        "items",
        "contains",
        "additionalProperties",
        "unevaluatedProperties",
        "unevaluatedItems",
        "propertyNames",
        "not",
        "if",
        "then",
        "else",
    ] {
        if let Some(value) = object.get_mut(keyword) {
            relocate(value, name)?;
        }
    }
    Ok(())
}
/// Offline findings only: no inferred authentication or runtime health claims.
pub fn diagnose(manifest: &Manifest) -> Result<Value> {
    super::validate_manifest(manifest)?;
    let mut findings = Vec::new();
    for route in &manifest.routes {
        if route.response_schema.is_none() && route.response_schemas.is_empty() {
            findings.push(json!({"code":"RUSTIFY_DIAG_001","severity":"info","method":route.method,"path":route.path,"message":"No JSON response contract declared; output media type and shape are unknown"}));
        }
    }
    if manifest.manifest_version >= 3 {
        findings.extend(
            generate(
                manifest,
                OpenApiOptions {
                    allow_partial: true,
                    ..Default::default()
                },
            )?
            .diagnostics
            .into_iter()
            .map(|value| json!(value)),
        );
    } else {
        findings.push(json!({"code":"RUSTIFY_DIAG_002","severity":"warning","message":"Legacy manifest does not declare runtime-enforced schemas"}));
    }
    Ok(
        json!({"valid":true,"findings":findings,"scope":"Offline manifest structure, contracts, and OpenAPI representability; authentication and live service health are not inferred"}),
    )
}
