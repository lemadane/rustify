use crate::schema::Contracts;
use crate::{Handler, Method};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, panic::Location, sync::Arc};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceLocation {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

/// Metadata from actual registration. Schemas are compiled and enforced at runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteInfo {
    #[serde(default)]
    pub scope: usize,
    pub method: String,
    pub path: String,
    pub name: String,
    pub handler: String,
    pub description: Option<String>,
    pub source: SourceLocation,
    #[serde(default)]
    pub streaming_body: bool,
    pub body_schema: Option<serde_json::Value>,
    pub response_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub params_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub query_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub headers_schema: Option<serde_json::Value>,
    #[serde(default)]
    pub response_schemas: BTreeMap<u16, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest_version: u32,
    pub application: String,
    pub framework_version: String,
    pub routes: Vec<RouteInfo>,
    #[serde(default)]
    pub scopes: Vec<ScopeInfo>,
}

#[derive(Clone)]
pub struct Route {
    pub(crate) scope: usize,
    pub(crate) contracts: Arc<Contracts>,
    pub(crate) method: Method,
    pub(crate) handler: Arc<dyn Handler>,
    pub(crate) info: RouteInfo,
}
impl Route {
    #[track_caller]
    pub fn new<H: Handler>(method: Method, path: impl Into<String>, handler: H) -> Self {
        let source = Location::caller();
        let handler_name = std::any::type_name::<H>().to_owned();
        let info = RouteInfo {
            scope: 0,
            method: method.to_string(),
            path: path.into(),
            name: handler_name.clone(),
            handler: handler_name,
            description: None,
            source: SourceLocation {
                file: source.file().into(),
                line: source.line(),
                column: source.column(),
            },
            streaming_body: false,
            body_schema: None,
            response_schema: None,
            params_schema: None,
            query_schema: None,
            headers_schema: None,
            response_schemas: BTreeMap::new(),
        };
        Self {
            scope: 0,
            contracts: Arc::default(),
            method,
            handler: Arc::new(handler),
            info,
        }
    }
    /// Pass a bounded incoming stream to the handler instead of buffering.
    pub fn stream_body(mut self) -> Self {
        self.info.streaming_body = true;
        self
    }
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.info.name = name.into();
        self
    }
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.info.description = Some(description.into());
        self
    }
    pub fn body<T: JsonSchema>(mut self) -> Self {
        self.info.body_schema = Some(schemars::schema_for!(T).to_value());
        self
    }
    pub fn response<T: JsonSchema>(mut self) -> Self {
        self.info.response_schema = Some(schemars::schema_for!(T).to_value());
        self
    }
    pub fn body_schema(mut self, schema: serde_json::Value) -> Self {
        self.info.body_schema = Some(schema);
        self
    }
    /// Default JSON response contract for success statuses with bodies.
    pub fn response_schema(mut self, schema: serde_json::Value) -> Self {
        self.info.response_schema = Some(schema);
        self
    }
    pub fn params<T: JsonSchema>(self) -> Self {
        self.params_schema(schemars::schema_for!(T).to_value())
    }
    pub fn params_schema(mut self, schema: serde_json::Value) -> Self {
        self.info.params_schema = Some(schema);
        self
    }
    pub fn query<T: JsonSchema>(self) -> Self {
        self.query_schema(schemars::schema_for!(T).to_value())
    }
    pub fn query_schema(mut self, schema: serde_json::Value) -> Self {
        self.info.query_schema = Some(schema);
        self
    }
    pub fn headers<T: JsonSchema>(self) -> Self {
        self.headers_schema(schemars::schema_for!(T).to_value())
    }
    pub fn headers_schema(mut self, schema: serde_json::Value) -> Self {
        self.info.headers_schema = Some(schema);
        self
    }
    pub fn response_for<T: JsonSchema>(self, status: crate::StatusCode) -> Self {
        self.response_schema_for(status, schemars::schema_for!(T).to_value())
    }
    pub fn response_schema_for(
        mut self,
        status: crate::StatusCode,
        schema: serde_json::Value,
    ) -> Self {
        self.info.response_schemas.insert(status.as_u16(), schema);
        self
    }
}

/// Local declarations; follow parent IDs to resolve inherited services and hooks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeInfo {
    pub id: usize,
    pub parent: Option<usize>,
    pub name: String,
    pub prefix: String,
    pub dependencies: Vec<String>,
    pub services: Vec<String>,
    pub required_services: Vec<String>,
    pub hooks: Vec<crate::Hook>,
    pub on_send: usize,
    #[serde(default)]
    pub transport_hooks: usize,
    pub error_hooks: Vec<crate::ErrorHook>,
    pub application_hooks: Vec<crate::ApplicationHook>,
    pub custom_error_handler: bool,
}
