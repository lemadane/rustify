//! Owned async hook arguments avoid boxed futures or borrowed-future lifetime annotations.
use crate::scope::State;
use crate::{Error, Method, Request, Response, Result};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

pub(crate) type HookFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// Request stages. Parsing here means body collection; declared schemas validate JSON before PreHandler.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Hook {
    OnRequest,
    PreParsing,
    PreValidation,
    PreHandler,
}

/// A hook either passes ownership onward or short-circuits to a response.
pub enum HookOutcome {
    Continue(Request),
    Respond(Response),
}
impl From<Request> for HookOutcome {
    fn from(request: Request) -> Self {
        Self::Continue(request)
    }
}

/// Safe request metadata and scoped services, without raw URLs, headers, or bodies.
#[derive(Clone, Debug)]
pub struct HookContext {
    pub request_id: u64,
    pub method: Method,
    pub route: Option<String>,
    pub(crate) state: Arc<State>,
    pub(crate) local: Arc<Mutex<http::Extensions>>,
}
impl HookContext {
    /// Clone a request-local value shared with request, send, and error hooks.
    pub fn extension<T: Clone + Send + Sync + 'static>(&self) -> Option<T> {
        self.local
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get::<T>()
            .cloned()
    }
    /// Store request-local state. Debug output never displays extension values.
    pub fn insert_extension<T: Clone + Send + Sync + 'static>(&self, value: T) {
        self.local
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(value);
    }
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.state.get::<T>()
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ErrorHook {
    OnError,
    OnTimeout,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationHook {
    OnReady,
    OnListen,
    OnClose,
}

/// Application hooks run once per serve invocation. Injection does not boot the server.
#[derive(Clone, Debug)]
pub struct ApplicationContext {
    pub scope: usize,
    pub address: Option<std::net::SocketAddr>,
    pub(crate) state: Arc<State>,
}
impl ApplicationContext {
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.state.get::<T>()
    }
}

pub(crate) type RequestHook = Arc<dyn Fn(Request) -> HookFuture<Result<HookOutcome>> + Send + Sync>;
pub(crate) type SendHook =
    Arc<dyn Fn(HookContext, Response) -> HookFuture<Result<Response>> + Send + Sync>;
pub(crate) type ErrorObserver = Arc<dyn Fn(HookContext, Error) -> HookFuture<()> + Send + Sync>;
pub(crate) type AppHook = Arc<dyn Fn(ApplicationContext) -> HookFuture<Result<()>> + Send + Sync>;
pub(crate) type ErrorHandler = Arc<dyn Fn(Error) -> Response + Send + Sync>;
