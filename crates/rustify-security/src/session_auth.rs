//! Explicit cookie-session authentication compatible with PrimalJS Auth.
//! Install after cookies/sessions; register endpoints and protected scopes explicitly.
use crate::{Principal, Session, StoreFuture};
use http::{HeaderName, header};
use rustify_core::{Error, Hook, Method, Plugin, Reply, Request, Response, Result, json};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{future::Future, sync::Arc};
use subtle::ConstantTimeEq;

const SUBJECT: &str = "rustify.auth.subject";
const CSRF: &str = "rustify.auth.csrf";

/// Owned credentials passed only to the application's verifier. No Debug/Serialize implementation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginCredentials {
    pub username: String,
    pub password: String,
}
/// Explicit public-profile allowlist. Never put credentials into these fields.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUser {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub roles: Vec<String>,
}
impl AuthUser {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            username: None,
            name: None,
            email: None,
            avatar_url: None,
            roles: Vec::new(),
        }
    }
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}
/// Explicit browser-origin policy; never inferred from Host or forwarded headers.
#[derive(Clone)]
pub struct SessionAuthConfig {
    pub allowed_origins: Vec<String>,
    /// Require an allowed Origin on unsafe methods. Defaults to true.
    /// Setting false permits origin-less native clients, but never skips CSRF validation.
    pub require_origin: bool,
    pub csrf_header: HeaderName,
    /// Additional handler-level login body limit; the core body limit still applies first.
    pub max_login_bytes: usize,
}
impl SessionAuthConfig {
    pub fn new(origin: impl Into<String>) -> Self {
        Self {
            allowed_origins: vec![origin.into()],
            require_origin: true,
            csrf_header: HeaderName::from_static("x-csrf-token"),
            max_login_bytes: 8192,
        }
    }
}
type Verify = dyn Fn(LoginCredentials) -> StoreFuture<'static, Option<String>> + Send + Sync;
type Lookup = dyn Fn(String) -> StoreFuture<'static, Option<AuthUser>> + Send + Sync;
#[derive(Clone)]
struct AuthService {
    config: SessionAuthConfig,
    verify: Arc<Verify>,
    lookup: Arc<Lookup>,
}
#[derive(Clone)]
struct Checked;

/// Install scoped CSRF validation and identity loading, without registering any endpoints.
/// Verify returns a stable subject ID; lookup returns its current public profile/roles,
/// or None for disabled/deleted users. Callback errors fail closed with redacted diagnostics.
/// No callbacks, network requests, or tasks run during registration.
pub fn session_auth<V, VF, L, LF>(
    plugin: &mut Plugin<'_>,
    config: SessionAuthConfig,
    verify: V,
    lookup: L,
) -> Result<()>
where
    V: Fn(LoginCredentials) -> VF + Send + Sync + 'static,
    VF: Future<Output = Result<Option<String>>> + Send + 'static,
    L: Fn(String) -> LF + Send + Sync + 'static,
    LF: Future<Output = Result<Option<AuthUser>>> + Send + 'static,
{
    if plugin.state::<AuthService>().is_some()
        || plugin.state::<crate::session::Installed>().is_none()
    {
        return Err(config_error());
    }
    if config.allowed_origins.is_empty()
        || config.max_login_bytes == 0
        || !config.csrf_header.as_str().starts_with("x-")
        || config.csrf_header.as_str().starts_with("x-forwarded-")
    {
        return Err(config_error());
    }
    for origin in &config.allowed_origins {
        let uri: http::Uri = origin.parse().map_err(|_| config_error())?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri
                .authority()
                .is_none_or(|a| a.as_str().contains('@') || a.as_str().contains('*'))
            || uri
                .path_and_query()
                .is_some_and(|p| p.as_str() != "/" && !p.as_str().is_empty())
            || origin.ends_with('/')
            || http::HeaderValue::from_str(origin).is_err()
        {
            return Err(config_error());
        }
    }
    let service = AuthService {
        config,
        verify: Arc::new(move |credentials| Box::pin(verify(credentials))),
        lookup: Arc::new(move |id| Box::pin(lookup(id))),
    };
    plugin.decorate(service.clone());
    plugin.add_hook(Hook::OnRequest, move |request| {
        let service = service.clone();
        async move {
            let unsafe_method = !matches!(
                *request.method(),
                Method::GET | Method::HEAD | Method::OPTIONS
            );
            let origin = single_header(&request, &header::ORIGIN)?;
            if origin.is_some_and(|value| {
                !service
                    .config
                    .allowed_origins
                    .iter()
                    .any(|allowed| allowed == value)
            }) || (unsafe_method && service.config.require_origin && origin.is_none())
            {
                return Err(csrf_error());
            }
            let session = Session::from_request(&request)?;
            if unsafe_method {
                let supplied =
                    single_header(&request, &service.config.csrf_header)?.ok_or_else(csrf_error)?;
                let expected = session.get(CSRF).await;
                let expected = expected
                    .as_ref()
                    .and_then(Value::as_str)
                    .ok_or_else(csrf_error)?;
                if !valid_token(supplied)
                    || !valid_token(expected)
                    || !bool::from(supplied.as_bytes().ct_eq(expected.as_bytes()))
                {
                    return Err(csrf_error());
                }
            }
            if let Some(subject) = session.get(SUBJECT).await {
                let subject = subject
                    .as_str()
                    .filter(|id| valid_id(id))
                    .ok_or_else(backend_error)?;
                if let Some(user) = lookup_user(&service, subject).await? {
                    request.context().insert_extension(Principal(user));
                }
            }
            request.context().insert_extension(Checked);
            Ok(request.into())
        }
    });
    Ok(())
}
/// Register the four contract routes relative to this scope (usually prefixed `/api/auth`).
/// Propagate errors through `register_with` so route conflicts roll back transactionally.
/// Applications may instead register the public handler functions at custom paths.
pub fn auth_routes(plugin: &mut Plugin<'_>) -> Result<()> {
    if plugin.state::<AuthService>().is_none() {
        return Err(config_error());
    }
    plugin.get("/csrf", csrf)?;
    plugin.post("/login", login)?;
    plugin.get("/session", session)?;
    plugin.post("/logout", logout)?;
    Ok(())
}
/// Issue/retrieve a synchronizer token. Anonymous clients receive a server-side pre-session.
pub async fn csrf(request: Request, reply: Reply) -> Result<Response> {
    checked(&request, Method::GET)?;
    let session = Session::from_request(&request)?;
    let token = match session.get(CSRF).await {
        Some(Value::String(token)) if valid_token(&token) => token,
        Some(_) => return Err(backend_error()),
        None => {
            let token = new_token()?;
            session
                .insert(CSRF, Value::String(token.clone()))
                .await
                .map_err(|_| backend_error())?;
            token
        }
    };
    reply.json(json!({"csrfToken": token}))
}
/// Verify credentials, invalidate the old ID, then create a fresh ID and CSRF token.
pub async fn login(request: Request, reply: Reply) -> Result<Response> {
    checked(&request, Method::POST)?;
    let service = request.state::<AuthService>().ok_or_else(config_error)?;
    if request.body().len() > service.config.max_login_bytes {
        return Err(failure(
            "RUSTIFY_SESSION_AUTH_004",
            413,
            "Login body exceeds configured limit",
        ));
    }
    let content_type = single_header(&request, &header::CONTENT_TYPE)?;
    if !content_type.is_some_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Err(failure(
            "RUSTIFY_SESSION_AUTH_004",
            415,
            "Login requires JSON",
        ));
    }
    let credentials: LoginCredentials = serde_json::from_slice(request.body())
        .map_err(|_| failure("RUSTIFY_SESSION_AUTH_004", 400, "Invalid login request"))?;
    if credentials.username.is_empty()
        || credentials.username.len() > 256
        || credentials.password.is_empty()
        || credentials.password.len() > 4096
    {
        return Err(failure(
            "RUSTIFY_SESSION_AUTH_004",
            400,
            "Invalid login request",
        ));
    }
    let subject = (service.verify)(credentials)
        .await
        .map_err(|_| backend_error())?
        .ok_or_else(unauthenticated)?;
    if !valid_id(&subject) {
        return Err(backend_error());
    }
    let user = lookup_user(service, &subject)
        .await?
        .ok_or_else(unauthenticated)?;
    let mut data = Map::new();
    data.insert(SUBJECT.into(), Value::String(subject));
    data.insert(CSRF.into(), Value::String(new_token()?));
    Session::from_request(&request)?
        .regenerate_with(data)
        .await
        .map_err(|_| backend_error())?;
    reply.json(json!({"authenticated": true, "user": user}))
}
/// Return only the current public profile; missing/disabled/expired identities receive 401.
pub async fn session(request: Request, reply: Reply) -> Result<Response> {
    checked(&request, Method::GET)?;
    let user = request
        .context()
        .extension::<Principal<AuthUser>>()
        .ok_or_else(unauthenticated)?;
    reply.json(json!({"authenticated": true, "user": user.0}))
}
/// Invalidate server-side state before returning 204. Storage failure is never successful logout.
pub async fn logout(request: Request, reply: Reply) -> Result<Response> {
    checked(&request, Method::POST)?;
    Session::from_request(&request)?
        .destroy()
        .await
        .map_err(|_| backend_error())?;
    reply.status(rustify_core::StatusCode::NO_CONTENT).bytes("")
}
/// Protect this scope and descendants using the loaded public identity.
/// Compose `authorize::<AuthUser, _>` for application-specific or role policies.
pub fn require_auth(plugin: &mut Plugin<'_>) -> Result<()> {
    if plugin.state::<AuthService>().is_none() {
        return Err(config_error());
    }
    crate::authorize::<AuthUser, _>(plugin, |_| true);
    Ok(())
}
fn checked(request: &Request, method: Method) -> Result<()> {
    if request.method() != method {
        return Err(failure(
            "RUSTIFY_SESSION_AUTH_004",
            405,
            "Authentication endpoint method rejected",
        ));
    }
    request
        .context()
        .extension::<Checked>()
        .map(|_| ())
        .ok_or_else(config_error)
}
async fn lookup_user(service: &AuthService, subject: &str) -> Result<Option<AuthUser>> {
    let user = (service.lookup)(subject.to_owned())
        .await
        .map_err(|_| backend_error())?;
    if let Some(user) = &user
        && (user.id != subject
            || user.roles.len() > 64
            || user.roles.iter().any(|r| r.is_empty() || r.len() > 128)
            || [&user.username, &user.name, &user.email, &user.avatar_url]
                .iter()
                .any(|v| v.as_ref().is_some_and(|s| s.len() > 2048))
            || serde_json::to_vec(user).map_err(|_| backend_error())?.len() > 8192)
    {
        return Err(backend_error());
    }
    Ok(user)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}
fn valid_token(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}
fn new_token() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| backend_error())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn single_header<'a>(request: &'a Request, name: &HeaderName) -> Result<Option<&'a str>> {
    let mut values = request.headers().get_all(name).iter();
    let value = values
        .next()
        .map(|v| v.to_str().map_err(|_| csrf_error()))
        .transpose()?;
    if values.next().is_some() {
        return Err(csrf_error());
    }
    Ok(value)
}
fn failure(code: &str, status: u16, message: &str) -> Error {
    Error::new(
        rustify_core::StatusCode::from_u16(status).expect("static status"),
        code,
        message,
        "Check session authentication configuration, credentials, and storage availability.",
    )
}
fn config_error() -> Error {
    failure(
        "RUSTIFY_SESSION_AUTH_001",
        500,
        "Install sessions first and configure session authentication once per ancestry",
    )
}
fn unauthenticated() -> Error {
    failure("RUSTIFY_SESSION_AUTH_002", 401, "Authentication required")
}
fn csrf_error() -> Error {
    failure(
        "RUSTIFY_SESSION_AUTH_003",
        403,
        "Request origin or CSRF token rejected",
    )
}
fn backend_error() -> Error {
    failure(
        "RUSTIFY_SESSION_AUTH_005",
        503,
        "Authentication service unavailable",
    )
}
