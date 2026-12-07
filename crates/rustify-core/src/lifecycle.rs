use crate::{
    ApplicationContext, ApplicationHook, Error, ErrorHook, Hook, HookContext, HookOutcome, Reply,
    Request, Response, Result, Rustify,
};
use crate::{reply::default_error_response, request::decode_param};
use bytes::Bytes;
use futures_util::{FutureExt, StreamExt};
use http::{
    Method, StatusCode,
    header::{ALLOW, CONNECTION, CONTENT_LENGTH, TRANSFER_ENCODING},
};
use http_body_util::{BodyExt, Limited};
use hyper::body::Body;
use std::{collections::BTreeMap, panic::AssertUnwindSafe, sync::atomic::Ordering, time::Instant};
use tracing::Instrument;

struct MatchedRoute {
    index: Option<usize>,
    params: Result<BTreeMap<String, String>>,
    allowed: Option<String>,
}

impl Rustify {
    fn match_route(&self, method: &Method, path: &str) -> MatchedRoute {
        let matched = self
            .routers
            .get(method.as_str())
            .and_then(|router| router.at(path).ok())
            .or_else(|| {
                if method == Method::HEAD {
                    self.routers
                        .get("GET")
                        .and_then(|router| router.at(path).ok())
                } else {
                    None
                }
            });
        if let Some(matched) = matched {
            return MatchedRoute {
                index: Some(*matched.value),
                params: matched
                    .params
                    .iter()
                    .map(|(name, value)| Ok((name.to_owned(), decode_param(value)?)))
                    .collect(),
                allowed: None,
            };
        }
        let mut allowed: Vec<&str> = self
            .routers
            .iter()
            .filter(|(_, router)| router.at(path).is_ok())
            .map(|(method, _)| method.as_str())
            .collect();
        if allowed.contains(&"GET") && !allowed.contains(&"HEAD") {
            allowed.push("HEAD");
        }
        allowed.sort_unstable();
        MatchedRoute {
            index: None,
            params: Ok(BTreeMap::new()),
            allowed: (!allowed.is_empty()).then(|| allowed.join(", ")),
        }
    }

    pub(crate) async fn dispatch<B>(&self, request: http::Request<B>) -> Response
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        let network = request
            .extensions()
            .get::<crate::transport::NetworkRequest>()
            .is_some();
        let version = request.version();
        let matched = self.match_route(request.method(), request.uri().path());
        let scope = matched.index.map_or(0, |index| self.routes[index].scope);
        let context = std::sync::Arc::new(HookContext {
            request_id: self.next_request_id.fetch_add(1, Ordering::Relaxed),
            method: request.method().clone(),
            route: matched
                .index
                .map(|index| self.routes[index].info.path.clone()),
            state: self.resolved_state(scope),
            local: Default::default(),
        });
        let contracts = matched
            .index
            .map(|index| self.routes[index].contracts.as_ref());
        let allowed = matched.allowed.clone();
        let chain = self.scope_chain(scope);
        let mut transport = network.then(|| crate::transport::Guard::new(self, &chain, &context));
        let span = tracing::info_span!("rustify.request", request_id = context.request_id, method = %context.method, route = context.route.as_deref().unwrap_or("<unmatched>"));
        async {
            let start = Instant::now();
            let mut send_started = false;
            let mut body_collected = false;
            let processing = async {
                let response = self
                    .process(request, matched, &chain, &context, &mut body_collected)
                    .await?;
                send_started = true;
                self.send_hooks(&chain, &context, response, contracts).await
            };
            let result = bounded(self.config.request_timeout, processing).await;
            let mut response = match result {
                Ok(response) => response,
                Err(error) => {
                    self.observe_error(&chain, &context, &error).await;
                    let mut close = matches!(
                        error.status(),
                        StatusCode::BAD_REQUEST
                            | StatusCode::PAYLOAD_TOO_LARGE
                            | StatusCode::REQUEST_TIMEOUT
                    );
                    let mut response = self.render_error(&chain, error);
                    // Error responses pass through on_send once; failures never recurse.
                    if !send_started {
                        response = match bounded(
                            self.config.request_timeout,
                            self.send_hooks(&chain, &context, response, contracts),
                        )
                        .await
                        {
                            Ok(response) => response,
                            Err(error) => {
                                close |= error.status() == StatusCode::REQUEST_TIMEOUT;
                                self.observe_error(&chain, &context, &error).await;
                                default_error_response(Error::internal(
                                    "Error response contract or send hook failed",
                                ))
                            }
                        };
                    } else if let Some(contracts) = contracts
                        && let Err(error) = contracts.validate_response(&response)
                    {
                        self.observe_error(&chain, &context, &error).await;
                        response = default_error_response(Error::internal(
                            "Error response contract failed",
                        ));
                    }
                    if close {
                        response
                            .headers_mut()
                            .insert(CONNECTION, http::HeaderValue::from_static("close"));
                    }
                    response
                }
            };
            if response.status() == StatusCode::METHOD_NOT_ALLOWED
                && let Some(allowed) = allowed
            {
                response
                    .headers_mut()
                    .insert(ALLOW, allowed.parse().expect("HTTP methods"));
            }
            if !body_collected {
                response
                    .headers_mut()
                    .insert(CONNECTION, http::HeaderValue::from_static("close"));
            }
            normalize(&mut response, context.method == Method::HEAD);
            if version == http::Version::HTTP_2 {
                for name in [
                    "connection",
                    "keep-alive",
                    "proxy-connection",
                    "transfer-encoding",
                    "upgrade",
                ] {
                    response.headers_mut().remove(name);
                }
            }
            if let Some(guard) = transport.take() {
                crate::transport::attach(&mut response, guard);
            }
            tracing::info!(
                status = response.status().as_u16(),
                elapsed_us = start.elapsed().as_micros() as u64,
                "request completed"
            );
            response
        }
        .instrument(span)
        .await
    }

    async fn process<B>(
        &self,
        incoming: http::Request<B>,
        matched: MatchedRoute,
        chain: &[usize],
        context: &std::sync::Arc<HookContext>,
        body_collected: &mut bool,
    ) -> Result<Response>
    where
        B: Body<Data = Bytes> + Send + 'static,
        B::Error: std::error::Error + Send + Sync + 'static,
    {
        let (parts, body) = incoming.into_parts();
        let mut request = Request {
            parts,
            body: Bytes::new(),
            stream: None,
            validated_body: None,
            params: matched.params?,
            context: context.clone(),
        };
        for stage in [Hook::OnRequest, Hook::PreParsing] {
            request = match self.request_hooks(chain, stage, request).await? {
                HookOutcome::Continue(request) => request,
                HookOutcome::Respond(mut response) => {
                    // The unread input cannot safely be reused as another request.
                    response
                        .headers_mut()
                        .insert(CONNECTION, http::HeaderValue::from_static("close"));
                    return Ok(response);
                }
            };
        }
        if body.size_hint().lower() > self.config.body_limit as u64 {
            return Err(Error::body_limit());
        }
        if matched
            .index
            .is_some_and(|index| self.routes[index].info.streaming_body)
        {
            let stream = Limited::new(body, self.config.body_limit)
                .into_data_stream()
                .map(|result| {
                    result.map_err(|error| {
                        if error.is::<http_body_util::LengthLimitError>() {
                            Error::body_limit()
                        } else {
                            Error::bad_request("Could not read request stream")
                        }
                    })
                });
            request.stream = Some(Box::pin(stream));
            // Conservative HTTP/1 close: a handler may leave input unread.
        } else {
            request.body = Limited::new(body, self.config.body_limit)
                .collect()
                .await
                .map_err(|error| {
                    if error.is::<http_body_util::LengthLimitError>() {
                        Error::body_limit()
                    } else {
                        Error::bad_request("Could not read request body")
                    }
                })?
                .to_bytes();
            *body_collected = true;
        }
        let Some(index) = matched.index else {
            return Err(if matched.allowed.is_some() {
                Error::new(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "RUSTIFY_METHOD_001",
                    "Method not allowed",
                    "Use a method listed in the Allow header.",
                )
            } else {
                Error::new(
                    StatusCode::NOT_FOUND,
                    "RUSTIFY_NOT_FOUND_001",
                    "Route not found",
                    "Check the request method and path.",
                )
            });
        };
        for stage in [Hook::PreValidation, Hook::PreHandler] {
            if stage == Hook::PreHandler {
                self.routes[index]
                    .contracts
                    .validate_request(&mut request)?;
            }
            request = match self.request_hooks(chain, stage, request).await? {
                HookOutcome::Continue(request) => request,
                HookOutcome::Respond(response) => return Ok(response),
            };
        }
        self.routes[index]
            .handler
            .call(
                request,
                Reply::with_contracts(self.routes[index].contracts.clone()),
            )
            .await
    }

    async fn request_hooks(
        &self,
        chain: &[usize],
        stage: Hook,
        mut request: Request,
    ) -> Result<HookOutcome> {
        for scope in chain {
            if let Some(hooks) = self.scopes[*scope].hooks.get(&stage) {
                for hook in hooks {
                    request = match hook(request).await? {
                        HookOutcome::Continue(request) => request,
                        response @ HookOutcome::Respond(_) => return Ok(response),
                    };
                }
            }
        }
        Ok(HookOutcome::Continue(request))
    }

    async fn send_hooks(
        &self,
        chain: &[usize],
        context: &HookContext,
        mut response: Response,
        contracts: Option<&crate::schema::Contracts>,
    ) -> Result<Response> {
        // Hooks run after serialization and before framing normalization.
        for scope in chain {
            for hook in &self.scopes[*scope].on_send {
                response = hook(context.clone(), response).await?;
            }
        }
        if response.status().is_informational() && !crate::websocket_allowed(&response) {
            return Err(Error::internal("Invalid final response status"));
        }
        if let Some(contracts) = contracts {
            contracts.validate_response(&response)?;
        }
        Ok(response)
    }

    fn render_error(&self, chain: &[usize], error: Error) -> Response {
        tracing::warn!(code = %error.diagnostic().code, status = error.status().as_u16(), "request failed");
        let handler = chain
            .iter()
            .rev()
            .find_map(|scope| self.scopes[*scope].error_handler.as_ref());
        match handler {
            Some(handler) => std::panic::catch_unwind(AssertUnwindSafe(|| handler(error)))
                .unwrap_or_else(|_| {
                    default_error_response(Error::internal("Error handler panicked"))
                }),
            None => default_error_response(error),
        }
    }

    async fn observe_error(&self, chain: &[usize], context: &HookContext, error: &Error) {
        let observers = async {
            let stages: &[ErrorHook] = if error.diagnostic().code == "RUSTIFY_TIMEOUT_001" {
                &[ErrorHook::OnTimeout, ErrorHook::OnError]
            } else {
                &[ErrorHook::OnError]
            };
            for stage in stages {
                for scope in chain {
                    if let Some(hooks) = self.scopes[*scope].observers.get(stage) {
                        for hook in hooks {
                            let observed = AssertUnwindSafe(async {
                                hook(context.clone(), error.clone()).await
                            })
                            .catch_unwind()
                            .await;
                            if observed.is_err() {
                                tracing::warn!("error observer panicked");
                            }
                        }
                    }
                }
            }
        };
        if tokio::time::timeout(self.config.request_timeout, observers)
            .await
            .is_err()
        {
            tracing::warn!("error observer deadline exceeded");
        }
    }

    pub(crate) async fn close_hooks(&self, address: Option<std::net::SocketAddr>) -> Result<()> {
        match tokio::time::timeout(
            self.config.shutdown_timeout,
            self.application_hooks(ApplicationHook::OnClose, address),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(Error::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "RUSTIFY_HOOK_001",
                "Close hook deadline exceeded",
                "Ensure close hooks complete within shutdown_timeout.",
            )),
        }
    }

    pub(crate) async fn application_hooks(
        &self,
        stage: ApplicationHook,
        address: Option<std::net::SocketAddr>,
    ) -> Result<()> {
        let mut scopes: Vec<usize> = (0..self.scopes.len()).collect();
        if stage == ApplicationHook::OnClose {
            scopes.reverse();
        }
        let mut first_error = None;
        for scope in scopes {
            if let Some(hooks) = self.scopes[scope].application_hooks.get(&stage) {
                let context = ApplicationContext {
                    scope,
                    address,
                    state: self.resolved_state(scope),
                };
                for hook in hooks {
                    let result = bounded(self.config.request_timeout, async {
                        hook(context.clone()).await
                    })
                    .await;
                    if let Err(error) = result {
                        if stage != ApplicationHook::OnClose {
                            return Err(error);
                        }
                        if first_error.is_none() {
                            first_error = Some(error);
                        }
                    }
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

async fn bounded<T>(
    timeout: std::time::Duration,
    future: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    match tokio::time::timeout(timeout, AssertUnwindSafe(future).catch_unwind()).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(Error::internal("Request or lifecycle callback panicked")),
        Err(_) => Err(Error::timeout()),
    }
}

fn normalize(response: &mut Response, head: bool) {
    if response.status().is_informational() && !crate::websocket_allowed(response) {
        *response = default_error_response(Error::internal("Invalid final response status"));
    }
    if crate::websocket_allowed(response) {
        return;
    }
    let streaming = crate::body::is_streaming(response);
    response.headers_mut().remove(TRANSFER_ENCODING);
    response.headers_mut().remove(CONTENT_LENGTH);
    if matches!(
        response.status(),
        StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
    ) {
        *response.body_mut() = Bytes::new();
        crate::body::discard(response);
    } else {
        if response.status() == StatusCode::RESET_CONTENT {
            *response.body_mut() = Bytes::new();
            crate::body::discard(response);
        }
        if !streaming || response.status() == StatusCode::RESET_CONTENT {
            let length = response.body().len();
            response.headers_mut().insert(CONTENT_LENGTH, length.into());
        }
    }
    if head {
        crate::body::discard(response);
        *response.body_mut() = Bytes::new();
    }
}
