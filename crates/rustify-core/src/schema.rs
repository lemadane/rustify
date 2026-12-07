//! Compiled, offline JSON Schema contracts shared by HTTP and injection.
use crate::{Error, Request, Response, Result, RouteInfo, StatusCode};
use jsonschema::{Retrieve, Validator};
use serde_json::{Map, Value};
use std::{collections::BTreeMap, sync::Arc};

struct Offline;
impl Retrieve for Offline {
    fn retrieve(
        &self,
        _uri: &jsonschema::Uri<String>,
    ) -> std::result::Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("External schema retrieval is disabled; embed references in $defs".into())
    }
}

fn schema_error(location: &str) -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "RUSTIFY_SCHEMA_001",
        "Invalid or unresolved JSON Schema",
        "Use a supported JSON Schema draft and self-contained references.",
    )
    .with_context("location", location)
}

fn compile(schema: &Value, location: &str) -> Result<Arc<Validator>> {
    jsonschema::options()
        .with_retriever(Offline)
        .should_validate_formats(true)
        .build(schema)
        .map(Arc::new)
        .map_err(|_| schema_error(location))
}

/// Validate a schema with the same offline compiler used during route registration.
pub fn validate_schema(schema: &Value) -> Result<()> {
    compile(schema, "schema").map(|_| ())
}

#[derive(Debug, Default)]
pub(crate) struct Contracts {
    body: Option<Arc<Validator>>,
    params: Option<Arc<Validator>>,
    query: Option<Arc<Validator>>,
    headers: Option<Arc<Validator>>,
    response: Option<Arc<Validator>>,
    responses: BTreeMap<u16, Arc<Validator>>,
}
impl Contracts {
    pub fn compile(info: &RouteInfo) -> Result<Self> {
        let mut responses = BTreeMap::new();
        for (status, schema) in &info.response_schemas {
            let status_code =
                StatusCode::from_u16(*status).map_err(|_| schema_error("response status"))?;
            if status_code.is_informational() || bodyless(status_code) {
                return Err(
                    schema_error("response status").with_context("status", status.to_string())
                );
            }
            responses.insert(*status, compile(schema, &format!("response.{status}"))?);
        }
        Ok(Self {
            body: info
                .body_schema
                .as_ref()
                .map(|schema| compile(schema, "body"))
                .transpose()?,
            params: info
                .params_schema
                .as_ref()
                .map(|schema| compile(schema, "params"))
                .transpose()?,
            query: info
                .query_schema
                .as_ref()
                .map(|schema| compile(schema, "query"))
                .transpose()?,
            headers: info
                .headers_schema
                .as_ref()
                .map(|schema| compile(schema, "headers"))
                .transpose()?,
            response: info
                .response_schema
                .as_ref()
                .map(|schema| compile(schema, "response"))
                .transpose()?,
            responses,
        })
    }
    pub fn validate_request(&self, request: &mut Request) -> Result<()> {
        if let Some(validator) = &self.params {
            let params = serde_json::to_value(&request.params).expect("string map serializes");
            validate(validator, &params, "params", false)?;
        }
        if let Some(validator) = &self.query {
            let mut query = Map::new();
            for (name, value) in request.query_pairs() {
                add_value(&mut query, name, value);
            }
            validate(validator, &Value::Object(query), "query", false)?;
        }
        if let Some(validator) = &self.headers {
            let mut headers = Map::new();
            for (name, value) in request.headers() {
                let value = value.to_str().map_err(|_| request_error("headers"))?;
                add_value(&mut headers, name.as_str().into(), value.into());
            }
            validate(validator, &Value::Object(headers), "headers", false)?;
        }
        if let Some(validator) = &self.body {
            let value: Value = request.json()?;
            validate(validator, &value, "body", false)?;
            request.validated_body = Some(value);
        }
        Ok(())
    }
    fn response_validator(&self, status: StatusCode) -> Option<&Validator> {
        if bodyless(status) {
            return None;
        }
        self.responses
            .get(&status.as_u16())
            .map(Arc::as_ref)
            .or_else(|| {
                if status.is_success() {
                    self.response.as_deref()
                } else {
                    None
                }
            })
    }
    pub fn validate_output(&self, status: StatusCode, value: &Value) -> Result<()> {
        if let Some(validator) = self.response_validator(status) {
            validate(validator, value, "response", true)?;
        }
        Ok(())
    }
    pub fn has_response(&self, status: StatusCode) -> bool {
        self.response_validator(status).is_some()
    }
    pub fn validate_response(&self, response: &Response) -> Result<()> {
        if let Some(validator) = self.response_validator(response.status()) {
            if crate::body::is_streaming(response) {
                return Err(response_error());
            }
            if !is_json_content_type(response.headers()) {
                return Err(response_error());
            }
            let value: Value =
                serde_json::from_slice(response.body()).map_err(|_| response_error())?;
            validate(validator, &value, "response", true)?;
        }
        Ok(())
    }
}

fn bodyless(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT | StatusCode::NOT_MODIFIED
    )
}

pub(crate) fn is_json_content_type(headers: &http::HeaderMap) -> bool {
    let media_type = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media_type == "application/json"
        || (media_type.starts_with("application/") && media_type.ends_with("+json"))
}
fn add_value(object: &mut Map<String, Value>, name: String, value: String) {
    match object.entry(name) {
        serde_json::map::Entry::Vacant(entry) => {
            entry.insert(Value::String(value));
        }
        serde_json::map::Entry::Occupied(mut entry) => match entry.get_mut() {
            Value::Array(values) => values.push(Value::String(value)),
            previous => {
                let first = std::mem::replace(previous, Value::Null);
                *previous = Value::Array(vec![first, Value::String(value)]);
            }
        },
    }
}
fn request_error(location: &str) -> Error {
    Error::new(
        StatusCode::BAD_REQUEST,
        "RUSTIFY_VALIDATION_001",
        "Request does not match the route schema",
        "Check the declared request contract.",
    )
    .with_context("location", location)
}
fn response_error() -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "RUSTIFY_RESPONSE_001",
        "Response does not match the route schema",
        "Return JSON matching the schema for this status code.",
    )
}
fn validate(validator: &Validator, value: &Value, location: &str, response: bool) -> Result<()> {
    validator.validate(value).map_err(|failure| {
        // Never include submitted values, object keys, or validator display messages.
        let error = if response {
            response_error()
        } else {
            request_error(location)
        };
        error.with_context("schema_path", failure.schema_path.to_string())
    })
}
