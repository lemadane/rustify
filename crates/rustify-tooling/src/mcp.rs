//! Explicit, authorized MCP tools over the official SDK's local stdio transport.
use futures_util::FutureExt;
use jsonschema::{Retrieve, Validator};
pub use rmcp;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, model::*, service::RequestContext};
use rustify_core::Result;
use serde_json::Value;
use std::{
    collections::BTreeMap, future::Future, panic::AssertUnwindSafe, pin::Pin, sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;
type Handler =
    Arc<dyn Fn(Value) -> Pin<Box<dyn Future<Output = Result<Value>> + Send>> + Send + Sync>;
type Authorizer =
    Arc<dyn Fn(Authorization) -> Pin<Box<dyn Future<Output = Result<bool>> + Send>> + Send + Sync>;
#[derive(Clone, Debug)]
pub struct McpOptions {
    pub timeout: Duration,
    pub max_concurrent_calls: usize,
    pub max_json_bytes: usize,
}
impl Default for McpOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_concurrent_calls: 16,
            max_json_bytes: 1024 * 1024,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    List,
    Call,
}
/// Principal is supplied by the application, never taken from clientInfo or arguments.
#[derive(Clone)]
pub struct Authorization {
    pub principal: String,
    pub tool: String,
    pub operation: Operation,
    pub arguments: Option<Value>,
}
struct Entry {
    tool: Tool,
    validator: Validator,
    handler: Handler,
}
#[derive(Clone)]
pub struct McpServer {
    principal: String,
    options: McpOptions,
    tools: BTreeMap<String, Arc<Entry>>,
    authorize: Authorizer,
    calls: Arc<Semaphore>,
}
struct Offline;
impl Retrieve for Offline {
    fn retrieve(
        &self,
        _: &jsonschema::Uri<String>,
    ) -> std::result::Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("MCP schema retrieval is offline".into())
    }
}
impl McpServer {
    pub fn new<F, Fut>(
        principal: impl Into<String>,
        options: McpOptions,
        authorize: F,
    ) -> Result<Self>
    where
        F: Fn(Authorization) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<bool>> + Send + 'static,
    {
        let principal = principal.into();
        if principal.is_empty()
            || options.timeout.is_zero()
            || std::time::Instant::now()
                .checked_add(options.timeout)
                .is_none()
            || options.max_json_bytes == 0
            || options.max_concurrent_calls == 0
            || options.max_concurrent_calls > Semaphore::MAX_PERMITS
        {
            return Err(failure("Invalid MCP principal or limits"));
        }
        let calls = Arc::new(Semaphore::new(options.max_concurrent_calls));
        Ok(Self {
            principal,
            options,
            tools: BTreeMap::new(),
            authorize: Arc::new(move |request| Box::pin(authorize(request))),
            calls,
        })
    }
    /// Explicit registration only. There is no manifest/route-to-tool conversion.
    pub fn tool<F, Fut>(
        &mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: Value,
        handler: F,
    ) -> Result<&mut Self>
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value>> + Send + 'static,
    {
        let name = name.into();
        let description = description.into();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
            || self.tools.contains_key(&name)
            || self.tools.len() >= 128
            || description.len() > 4096
            || input_schema.get("type") != Some(&Value::String("object".into()))
            || input_schema.to_string().len() > self.options.max_json_bytes
        {
            return Err(failure(
                "Invalid, duplicate, or oversized MCP tool declaration",
            ));
        }
        let validator = jsonschema::options()
            .with_retriever(Offline)
            .should_validate_formats(true)
            .build(&input_schema)
            .map_err(|_| failure("Invalid or externally referenced MCP input schema"))?;
        let tool = Tool::new(
            name.clone(),
            description,
            input_schema.as_object().expect("object schema").clone(),
        );
        self.tools.insert(
            name,
            Arc::new(Entry {
                tool,
                validator,
                handler: Arc::new(move |value| Box::pin(handler(value))),
            }),
        );
        Ok(self)
    }
    async fn allowed(
        &self,
        tool: &str,
        operation: Operation,
        arguments: Option<Value>,
    ) -> Result<bool> {
        (self.authorize)(Authorization {
            principal: self.principal.clone(),
            tool: tool.to_owned(),
            operation,
            arguments,
        })
        .await
    }
    /// Run a local subprocess server. Stdout is reserved for MCP messages.
    /// SDK lifecycle/version negotiation and cancellation are retained.
    pub async fn serve_stdio(self) -> Result<()> {
        let service = self
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|_| failure("MCP initialization failed"))?;
        service
            .waiting()
            .await
            .map_err(|_| failure("MCP service failed"))?;
        Ok(())
    }
}
impl ServerHandler for McpServer {
    fn supported_protocol_versions(&self) -> std::borrow::Cow<'static, [ProtocolVersion]> {
        std::borrow::Cow::Owned(vec![ProtocolVersion::V_2025_03_26])
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "rustify-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            // Keep the adapter's tested wire contract across SDK upgrades.
            .with_protocol_version(ProtocolVersion::V_2025_03_26)
    }
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<ListToolsResult, ErrorData> {
        let _permit = self
            .calls
            .try_acquire()
            .map_err(|_| ErrorData::internal_error("MCP capacity reached", None))?;
        if request.is_some_and(|request| request.cursor.is_some()) {
            return Err(ErrorData::invalid_params(
                "Pagination cursor is not supported",
                None,
            ));
        }
        let operation = AssertUnwindSafe(async {
            let mut tools = Vec::new();
            for (name, entry) in &self.tools {
                if self
                    .allowed(name, Operation::List, None)
                    .await
                    .map_err(|_| ErrorData::internal_error("Authorization unavailable", None))?
                {
                    tools.push(entry.tool.clone());
                }
            }
            Ok(ListToolsResult {
                tools,
                ..Default::default()
            })
        })
        .catch_unwind();
        tokio::select! {
            _ = context.ct.cancelled() => Err(ErrorData::internal_error("Request cancelled", None)),
            result = tokio::time::timeout(self.options.timeout, operation) => match result {
                Ok(Ok(result)) => result,
                _ => Err(ErrorData::internal_error("Tool listing failed or timed out", None)),
            }
        }
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, ErrorData> {
        let _permit = self
            .calls
            .try_acquire()
            .map_err(|_| ErrorData::internal_error("MCP capacity reached", None))?;
        let operation = AssertUnwindSafe(async {
            let entry = self
                .tools
                .get(request.name.as_ref())
                .ok_or_else(|| ErrorData::invalid_params("Tool unavailable", None))?;
            let arguments = Value::Object(request.arguments.unwrap_or_default());
            if arguments.to_string().len() > self.options.max_json_bytes {
                return Err(ErrorData::invalid_params(
                    "Tool arguments exceed limit",
                    None,
                ));
            }
            if !self
                .allowed(&request.name, Operation::Call, Some(arguments.clone()))
                .await
                .map_err(|_| ErrorData::internal_error("Authorization unavailable", None))?
            {
                return Err(ErrorData::invalid_params("Tool unavailable", None));
            }
            if !entry.validator.is_valid(&arguments) {
                return Err(ErrorData::invalid_params(
                    "Tool arguments do not match input schema",
                    None,
                ));
            }
            match (entry.handler)(arguments).await {
                Ok(value) => {
                    let text = value.to_string();
                    if text.len() > self.options.max_json_bytes {
                        return Ok(tool_failure());
                    }
                    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
                }
                Err(_) => Ok(tool_failure()),
            }
        })
        .catch_unwind();
        let result = tokio::select! {
            _ = context.ct.cancelled() => Ok(tool_failure()),
            result = tokio::time::timeout(self.options.timeout, operation) => match result { Ok(Ok(result)) => result, _ => Ok(tool_failure()) }
        };
        result.map(Into::into)
    }
}
fn tool_failure() -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(
        "RUSTIFY_MCP_002: tool execution failed, was cancelled, or exceeded its limits",
    )])
}
fn failure(message: &'static str) -> rustify_core::Error {
    super::error("RUSTIFY_MCP_001", message)
}
