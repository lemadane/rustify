use crate::plugin::plugin_error;
use crate::scope::{Scope, State};
use crate::{
    ApplicationContext, ApplicationHook, Config, Error, ErrorHook, Hook, HookContext, HookOutcome,
    Injection, Manifest, Plugin, PluginOptions, Reply, Request, Response, Result, Route, ScopeInfo,
};
use http::{Method, StatusCode};
use std::{
    collections::BTreeMap,
    future::Future,
    panic::AssertUnwindSafe,
    sync::{Arc, atomic::AtomicU64},
};

/// Mutable registration, immutable serving. Share services explicitly with `decorate`.
pub struct Rustify {
    pub(crate) config: Config,
    name: String,
    pub(crate) routers: BTreeMap<String, matchit::Router<usize>>,
    pub(crate) routes: Vec<Route>,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) next_request_id: AtomicU64,
}
impl Default for Rustify {
    fn default() -> Self {
        Self::new()
    }
}
impl Rustify {
    pub fn new() -> Self {
        Self::with_config(Config::default()).expect("default configuration is valid")
    }
    pub fn with_config(config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            name: "Rustify application".into(),
            routers: BTreeMap::new(),
            routes: Vec::new(),
            scopes: vec![Scope::new(None, "root".into(), String::new(), Vec::new())],
            next_request_id: AtomicU64::new(1),
        })
    }
    pub fn name(&mut self, name: impl Into<String>) -> &mut Self {
        self.name = name.into();
        self
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
    /// Register a cloneable typed service. Prefer `Arc<T>` for shared mutable services.
    pub fn decorate<T: Clone + Send + Sync + 'static>(&mut self, value: T) -> &mut Self {
        self.scopes[0].decorate(value);
        self
    }
    /// Replace centralized error rendering. Keep this synchronous callback short and non-panicking.
    pub fn set_error_handler(
        &mut self,
        handler: impl Fn(Error) -> Response + Send + Sync + 'static,
    ) -> &mut Self {
        self.scopes[0].error_handler = Some(Arc::new(handler));
        self
    }
    pub fn route(&mut self, route: Route) -> Result<&mut Self> {
        self.route_in(0, route)
    }
    pub(crate) fn route_in(&mut self, scope: usize, mut route: Route) -> Result<&mut Self> {
        // Validate the local path before prefixing it.
        let path = &route.info.path;
        if !path.starts_with('/')
            || path.contains('?')
            || path.contains('#')
            || path.chars().any(|c| c.is_whitespace() || c.is_control())
            || too_many_parameters(path)
        {
            return Err(Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RUSTIFY_ROUTE_001",
                "Invalid route path",
                "Use an absolute path without query, fragment, whitespace, or control characters, and at most 25 named parameters.",
            )
            .with_context("path", path));
        }
        route.info.path = format!("{}{}", self.scopes[scope].prefix, route.info.path);
        route.scope = scope;
        route.info.scope = scope;
        let path = &route.info.path;
        if !matches!(
            route.method,
            Method::GET
                | Method::POST
                | Method::PUT
                | Method::PATCH
                | Method::DELETE
                | Method::HEAD
                | Method::OPTIONS
        ) {
            return Err(Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RUSTIFY_ROUTE_003",
                "Unsupported HTTP method",
                "Use GET, POST, PUT, PATCH, DELETE, HEAD, or OPTIONS.",
            ));
        }
        if route.info.streaming_body && route.info.body_schema.is_some() {
            return Err(Error::internal(
                "Streaming request bodies cannot declare a buffered JSON body schema",
            ));
        }
        route.contracts = Arc::new(crate::schema::Contracts::compile(&route.info).map_err(
            |error| {
                error
                    .with_context("method", route.method.as_str())
                    .with_context("path", &route.info.path)
            },
        )?);
        self.routers
            .entry(route.method.to_string())
            .or_default()
            .insert(path, self.routes.len())
            .map_err(|error| {
                Error::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "RUSTIFY_ROUTE_002",
                    format!("Route registration failed: {error}"),
                    "Remove duplicate or conflicting route patterns.",
                )
                .with_context("method", route.method.as_str())
                .with_context("path", path)
                .with_context(
                    "source",
                    format!("{}:{}", route.info.source.file, route.info.source.line),
                )
            })?;
        self.routes.push(route);
        Ok(self)
    }
    pub fn manifest(&self) -> Manifest {
        Manifest {
            manifest_version: 4,
            application: self.name.clone(),
            framework_version: env!("CARGO_PKG_VERSION").into(),
            routes: self.routes.iter().map(|route| route.info.clone()).collect(),
            scopes: self
                .scopes
                .iter()
                .enumerate()
                .map(|(id, scope)| ScopeInfo {
                    id,
                    parent: scope.parent,
                    name: scope.name.clone(),
                    prefix: scope.prefix.clone(),
                    dependencies: scope.dependencies.clone(),
                    services: scope.service_names.keys().cloned().collect(),
                    required_services: scope.required.keys().cloned().collect(),
                    hooks: scope.hooks.keys().copied().collect(),
                    on_send: scope.on_send.len(),
                    transport_hooks: scope.transport.len(),
                    error_hooks: scope.observers.keys().copied().collect(),
                    application_hooks: scope.application_hooks.keys().copied().collect(),
                    custom_error_handler: scope.error_handler.is_some(),
                })
                .collect(),
        }
    }
    pub fn export_manifest(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.manifest())
            .map_err(|_| Error::internal("Manifest serialization failed"))?;
        std::fs::write(path, json)?;
        Ok(())
    }
    pub fn inject(&self) -> Injection<'_> {
        Injection::new(self)
    }

    pub fn register(
        &mut self,
        plugin: impl FnOnce(&mut Plugin<'_>) -> Result<()>,
    ) -> Result<&mut Self> {
        let name = std::any::type_name_of_val(&plugin).to_owned();
        self.register_with(PluginOptions::new(name), plugin)
    }
    pub fn register_with(
        &mut self,
        options: PluginOptions,
        plugin: impl FnOnce(&mut Plugin<'_>) -> Result<()>,
    ) -> Result<&mut Self> {
        self.register_in(0, options, plugin)?;
        Ok(self)
    }
    pub(crate) fn register_in(
        &mut self,
        parent: usize,
        options: PluginOptions,
        plugin: impl FnOnce(&mut Plugin<'_>) -> Result<()>,
    ) -> Result<()> {
        if options.name.trim().is_empty()
            || self
                .scopes
                .iter()
                .any(|scope| scope.parent == Some(parent) && scope.name == options.name)
        {
            return Err(plugin_error(
                "Plugin name must be nonempty and unique among siblings",
            ));
        }
        if !options.prefix.is_empty()
            && (!options.prefix.starts_with('/')
                || options.prefix.contains(['?', '#', '{', '}'])
                || options
                    .prefix
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()))
        {
            return Err(plugin_error(
                "Plugin prefix must be a static absolute path without query, fragment, or whitespace",
            ));
        }
        let ancestors = self.scope_chain(parent);
        for dependency in &options.dependencies {
            let exists = self.scopes.iter().enumerate().any(|(id, scope)| {
                scope.name == *dependency
                    && (ancestors.contains(&id)
                        || scope.parent.is_some_and(|owner| ancestors.contains(&owner)))
            });
            if !exists {
                return Err(
                    plugin_error("Plugin dependency is not registered in a visible scope")
                        .with_context("dependency", dependency),
                );
            }
        }
        let old_scopes = self.scopes.clone();
        let old_routes = self.routes.clone();
        let old_routers = self.routers.clone();
        let prefix = format!(
            "{}{}",
            self.scopes[parent].prefix,
            options.prefix.trim_end_matches('/')
        );
        let scope = self.scopes.len();
        self.scopes.push(Scope::new(
            Some(parent),
            options.name.clone(),
            prefix,
            options.dependencies,
        ));
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            plugin(&mut Plugin { app: self, scope })
        }))
        .unwrap_or_else(|_| Err(plugin_error("Plugin registration panicked")));
        if let Err(error) = result {
            self.scopes = old_scopes;
            self.routes = old_routes;
            self.routers = old_routers;
            return Err(error.with_context("plugin", options.name));
        }
        Ok(())
    }
    pub(crate) fn scope_chain(&self, scope: usize) -> Vec<usize> {
        let mut chain = vec![scope];
        let mut current = scope;
        while let Some(parent) = self.scopes[current].parent {
            chain.push(parent);
            current = parent;
        }
        chain.reverse();
        chain
    }
    pub(crate) fn resolved_state(&self, scope: usize) -> Arc<State> {
        Arc::new(State {
            layers: self
                .scope_chain(scope)
                .iter()
                .map(|id| Arc::clone(&self.scopes[*id].state))
                .collect(),
        })
    }
    pub(crate) fn state_in<T: Send + Sync + 'static>(&self, mut scope: usize) -> Option<&T> {
        loop {
            if let Some(value) = self.scopes[scope].state.get::<T>() {
                return Some(value);
            }
            scope = self.scopes[scope].parent?;
        }
    }
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.state_in::<T>(0)
    }
    pub fn require<T: Send + Sync + 'static>(&mut self) -> &mut Self {
        self.scopes[0].require::<T>();
        self
    }
    /// Validate required services after all registration, before serving or injection.
    pub fn validate(&self) -> Result<()> {
        self.config.validate()?;
        for (id, scope) in self.scopes.iter().enumerate() {
            let chain = self.scope_chain(id);
            for (name, required) in &scope.required {
                if !chain
                    .iter()
                    .any(|ancestor| self.scopes[*ancestor].services.contains(required))
                {
                    return Err(Error::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "RUSTIFY_STATE_001",
                        "Required typed service is missing",
                        "Decorate this scope or an ancestor with the required service.",
                    )
                    .with_context("service", name)
                    .with_context("plugin", &scope.name));
                }
            }
        }
        Ok(())
    }
    pub fn add_hook<F, Fut>(&mut self, stage: Hook, hook: F) -> &mut Self
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HookOutcome>> + Send + 'static,
    {
        Plugin {
            app: self,
            scope: 0,
        }
        .add_hook(stage, hook);
        self
    }
    /// Synchronous, panic-contained local transport observation. Keep callbacks short.
    pub fn on_transport(
        &mut self,
        observer: impl Fn(HookContext, crate::TransportEvent) + Send + Sync + 'static,
    ) -> &mut Self {
        self.scopes[0].transport.push(Arc::new(observer));
        self
    }
    pub fn on_send<F, Fut>(&mut self, hook: F) -> &mut Self
    where
        F: Fn(HookContext, Response) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        Plugin {
            app: self,
            scope: 0,
        }
        .on_send(hook);
        self
    }
    pub fn add_error_hook<F, Fut>(&mut self, stage: ErrorHook, hook: F) -> &mut Self
    where
        F: Fn(HookContext, Error) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Plugin {
            app: self,
            scope: 0,
        }
        .add_error_hook(stage, hook);
        self
    }
    pub fn add_application_hook<F, Fut>(&mut self, stage: ApplicationHook, hook: F) -> &mut Self
    where
        F: Fn(ApplicationContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Plugin {
            app: self,
            scope: 0,
        }
        .add_application_hook(stage, hook);
        self
    }
}

macro_rules! route_methods {
    ($target:ty; $($name:ident => $method:ident),* $(,)?) => {
        impl $target { $(
            #[track_caller]
            pub fn $name<Function, FutureResult>(&mut self, path: &str, handler: Function) -> Result<&mut Self>
            where Function: Fn(Request, Reply) -> FutureResult + Send + Sync + 'static,
                  FutureResult: Future<Output = Result<Response>> + Send + 'static,
            { self.route(Route::new(Method::$method, path, handler)) }
        )* }
    };
}
route_methods!(Rustify; get => GET, post => POST, put => PUT, patch => PATCH, delete => DELETE, head => HEAD, options => OPTIONS);
route_methods!(Plugin<'_>; get => GET, post => POST, put => PUT, patch => PATCH, delete => DELETE, head => HEAD, options => OPTIONS);

// Matchit 0.9 normalizes named parameters into a bounded alphabet and panics
// on the 26th. Reject before insertion; doubled opening braces are literals.
fn too_many_parameters(path: &str) -> bool {
    let bytes = path.as_bytes();
    let mut i = 0;
    let mut count = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if bytes.get(i + 1) == Some(&b'{') {
                i += 2;
                continue;
            }
            if bytes.get(i + 1) != Some(&b'*') {
                count += 1;
                if count > 25 {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}
