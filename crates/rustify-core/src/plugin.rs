use crate::{
    ApplicationContext, ApplicationHook, Error, ErrorHook, Hook, HookContext, HookOutcome, Request,
    Response, Result, Route, Rustify, StatusCode,
};
use std::{future::Future, sync::Arc};

/// Registration options. Dependencies must already be registered in a visible scope.
#[derive(Debug, Clone)]
pub struct PluginOptions {
    pub name: String,
    pub prefix: String,
    pub dependencies: Vec<String>,
}
impl PluginOptions {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            prefix: String::new(),
            dependencies: Vec::new(),
        }
    }
    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
    pub fn depends_on(mut self, name: impl Into<String>) -> Self {
        self.dependencies.push(name.into());
        self
    }
}

/// A capability restricted to one registration scope, not the root application.
pub struct Plugin<'app> {
    pub(crate) app: &'app mut Rustify,
    pub(crate) scope: usize,
}
impl Plugin<'_> {
    pub fn route(&mut self, route: Route) -> Result<&mut Self> {
        self.app.route_in(self.scope, route)?;
        Ok(self)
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
        self.app.register_in(self.scope, options, plugin)?;
        Ok(self)
    }
    pub fn decorate<T: Clone + Send + Sync + 'static>(&mut self, value: T) -> &mut Self {
        self.app.scopes[self.scope].decorate(value);
        self
    }
    pub fn require<T: Send + Sync + 'static>(&mut self) -> &mut Self {
        self.app.scopes[self.scope].require::<T>();
        self
    }
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.app.state_in::<T>(self.scope)
    }
    pub fn set_error_handler(
        &mut self,
        handler: impl Fn(Error) -> Response + Send + Sync + 'static,
    ) -> &mut Self {
        self.app.scopes[self.scope].error_handler = Some(Arc::new(handler));
        self
    }
    pub fn add_hook<F, Fut>(&mut self, stage: Hook, hook: F) -> &mut Self
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HookOutcome>> + Send + 'static,
    {
        self.app.scopes[self.scope]
            .hooks
            .entry(stage)
            .or_default()
            .push(Arc::new(move |request| Box::pin(hook(request))));
        self
    }
    /// Synchronous, panic-contained local transport observation. Keep callbacks short.
    pub fn on_transport(
        &mut self,
        observer: impl Fn(HookContext, crate::TransportEvent) + Send + Sync + 'static,
    ) -> &mut Self {
        self.app.scopes[self.scope]
            .transport
            .push(Arc::new(observer));
        self
    }
    pub fn on_send<F, Fut>(&mut self, hook: F) -> &mut Self
    where
        F: Fn(HookContext, Response) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response>> + Send + 'static,
    {
        self.app.scopes[self.scope]
            .on_send
            .push(Arc::new(move |context, response| {
                Box::pin(hook(context, response))
            }));
        self
    }
    pub fn add_error_hook<F, Fut>(&mut self, stage: ErrorHook, hook: F) -> &mut Self
    where
        F: Fn(HookContext, Error) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.app.scopes[self.scope]
            .observers
            .entry(stage)
            .or_default()
            .push(Arc::new(move |context, error| {
                Box::pin(hook(context, error))
            }));
        self
    }
    pub fn add_application_hook<F, Fut>(&mut self, stage: ApplicationHook, hook: F) -> &mut Self
    where
        F: Fn(ApplicationContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.app.scopes[self.scope]
            .application_hooks
            .entry(stage)
            .or_default()
            .push(Arc::new(move |context| Box::pin(hook(context))));
        self
    }
}

pub(crate) fn plugin_error(message: impl Into<String>) -> Error {
    Error::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "RUSTIFY_PLUGIN_001",
        message,
        "Register dependencies first and use a unique plugin name within the parent scope.",
    )
}
