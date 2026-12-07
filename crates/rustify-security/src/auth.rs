use rustify_core::{Hook, HookOutcome, Plugin, Reply, Result, StatusCode};
use std::future::Future;

/// Application-defined identity produced by a successful verifier.
#[derive(Clone)]
pub struct Principal<T>(pub T);

/// Install a bearer-token verifier at OnRequest. Missing/invalid credentials return 401.
/// The verifier owns token validation, expiration, revocation, and identity lookup.
pub fn bearer_auth<P, F, Fut>(plugin: &mut Plugin<'_>, verify: F)
where
    P: Clone + Send + Sync + 'static,
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<P>>> + Send + 'static,
{
    let verify = std::sync::Arc::new(verify);
    plugin.add_hook(Hook::OnRequest, move |request| {
        let verify = verify.clone();
        async move {
            let mut headers = request.headers().get_all(http::header::AUTHORIZATION).iter();
            let token = headers.next().and_then(|value| value.to_str().ok())
                .and_then(|value| value.split_once(' '))
                .filter(|(scheme, token)| scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty()
                    && !token.trim_end_matches('=').is_empty() && token.trim_end_matches('=').bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b)))
                .map(|(_, token)| token.to_owned());
            let principal = if headers.next().is_none() {
                match token { Some(token) => verify(token).await?, None => None }
            } else { None };
            if let Some(principal) = principal {
                request.context().insert_extension(Principal(principal));
                Ok(request.into())
            } else {
                Ok(HookOutcome::Respond(Reply::new().status(StatusCode::UNAUTHORIZED)
                    .header("www-authenticate", "Bearer")?
                    .header("cache-control", "no-store")?
                    .json(rustify_core::json!({"code":"RUSTIFY_AUTH_001", "message":"Authentication required"}))?))
            }
        }
    });
}

/// Require an authenticated principal and an application-defined synchronous policy.
pub fn authorize<P, F>(plugin: &mut Plugin<'_>, policy: F)
where
    P: Clone + Send + Sync + 'static,
    F: Fn(&P) -> bool + Send + Sync + 'static,
{
    let policy = std::sync::Arc::new(policy);
    plugin.add_hook(Hook::PreHandler, move |request| {
        let policy = policy.clone();
        async move {
            let principal = request
                .context()
                .extension::<Principal<P>>()
                .ok_or_else(|| {
                    super::reject(
                        "RUSTIFY_AUTH_001",
                        StatusCode::UNAUTHORIZED,
                        "Authentication required",
                    )
                })?;
            if !policy(&principal.0) {
                return Err(super::reject(
                    "RUSTIFY_AUTH_002",
                    StatusCode::FORBIDDEN,
                    "Access denied",
                ));
            }
            Ok(request.into())
        }
    });
}
