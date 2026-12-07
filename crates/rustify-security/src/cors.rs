use http::{HeaderValue, header::*};
use rustify_core::{Hook, HookOutcome, Method, Plugin, Reply, Result, StatusCode};
use std::sync::Arc;

/// Exact origins only (no wildcard or reflection). Empty defaults deny cross-origin requests.
#[derive(Clone, Debug)]
pub struct CorsConfig {
    pub origins: Vec<String>,
    pub methods: Vec<Method>,
    pub allowed_headers: Vec<HeaderName>,
    pub exposed_headers: Vec<HeaderName>,
    pub credentials: bool,
    pub max_age_seconds: u32,
    /// Explicit OPTIONS route patterns, relative to the plugin prefix.
    pub preflight_paths: Vec<String>,
}
impl Default for CorsConfig {
    fn default() -> Self {
        Self {
            origins: vec![],
            methods: vec![Method::GET, Method::HEAD],
            allowed_headers: vec![],
            exposed_headers: vec![],
            credentials: false,
            max_age_seconds: 600,
            preflight_paths: vec![],
        }
    }
}
#[derive(Clone)]
struct Installed;
#[derive(Clone)]
struct CorsResponse {
    origin: HeaderValue,
    preflight: bool,
}

/// Install before authentication so valid preflights can terminate without credentials.
/// Install once per ancestry; use sibling scopes for distinct policies.
pub fn cors(plugin: &mut Plugin<'_>, config: CorsConfig) -> Result<()> {
    if plugin.state::<Installed>().is_some() {
        return Err(super::config_error(
            "CORS already installed in this ancestry",
        ));
    }
    for origin in &config.origins {
        let uri: http::Uri = origin
            .parse()
            .map_err(|_| super::config_error("Invalid CORS origin"))?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.authority().is_none()
            || uri.authority().is_some_and(|a| a.as_str().contains('@'))
            || uri
                .path_and_query()
                .is_some_and(|p| p.as_str() != "/" && !p.as_str().is_empty())
            || origin.ends_with('/')
            || HeaderValue::from_str(origin).is_err()
        {
            return Err(super::config_error(
                "CORS origins must be exact HTTP(S) origins without paths",
            ));
        }
    }
    if config.methods.iter().any(|method| method.as_str() == "*")
        || config
            .allowed_headers
            .iter()
            .chain(&config.exposed_headers)
            .any(|header| header.as_str() == "*")
    {
        return Err(super::config_error(
            "CORS requires explicit methods and header names",
        ));
    }
    if config.methods.is_empty() {
        return Err(super::config_error("CORS requires allowed methods"));
    }
    for path in &config.preflight_paths {
        plugin.options(path, async |_, _| {
            Err(super::reject(
                "RUSTIFY_CORS_001",
                StatusCode::BAD_REQUEST,
                "Expected a CORS preflight",
            ))
        })?;
    }
    plugin.decorate(Installed);
    let config = Arc::new(config);
    let input = config.clone();
    plugin.add_hook(Hook::OnRequest, move |request| {
        let config = input.clone();
        async move {
            let mut origins = request.headers().get_all(ORIGIN).iter();
            let Some(origin) = origins.next() else {
                return Ok(request.into());
            };
            let value = origin.to_str().ok();
            if origins.next().is_some()
                || !config
                    .origins
                    .iter()
                    .any(|allowed| Some(allowed.as_str()) == value)
            {
                return Err(super::reject(
                    "RUSTIFY_CORS_001",
                    StatusCode::FORBIDDEN,
                    "Origin not allowed",
                ));
            }
            let preflight = request.method() == Method::OPTIONS
                && request
                    .headers()
                    .contains_key(ACCESS_CONTROL_REQUEST_METHOD);
            if preflight {
                let mut methods = request
                    .headers()
                    .get_all(ACCESS_CONTROL_REQUEST_METHOD)
                    .iter();
                let method = methods
                    .next()
                    .and_then(|value| Method::from_bytes(value.as_bytes()).ok());
                if methods.next().is_some()
                    || !method.is_some_and(|method| config.methods.contains(&method))
                {
                    return Err(super::reject(
                        "RUSTIFY_CORS_001",
                        StatusCode::FORBIDDEN,
                        "Preflight method not allowed",
                    ));
                }
                for value in request.headers().get_all(ACCESS_CONTROL_REQUEST_HEADERS) {
                    let value = value.to_str().map_err(|_| {
                        super::reject(
                            "RUSTIFY_CORS_001",
                            StatusCode::BAD_REQUEST,
                            "Invalid preflight headers",
                        )
                    })?;
                    for name in value.split(',') {
                        let name =
                            HeaderName::from_bytes(name.trim().as_bytes()).map_err(|_| {
                                super::reject(
                                    "RUSTIFY_CORS_001",
                                    StatusCode::BAD_REQUEST,
                                    "Invalid preflight headers",
                                )
                            })?;
                        if !config.allowed_headers.contains(&name) {
                            return Err(super::reject(
                                "RUSTIFY_CORS_001",
                                StatusCode::FORBIDDEN,
                                "Preflight header not allowed",
                            ));
                        }
                    }
                }
            } else if !config.methods.contains(request.method()) {
                return Err(super::reject(
                    "RUSTIFY_CORS_001",
                    StatusCode::FORBIDDEN,
                    "Cross-origin method not allowed",
                ));
            }
            request.context().insert_extension(CorsResponse {
                origin: origin.clone(),
                preflight,
            });
            if preflight {
                return Ok(HookOutcome::Respond(
                    Reply::new().status(StatusCode::NO_CONTENT).bytes("")?,
                ));
            }
            Ok(request.into())
        }
    });
    plugin.on_send(move |context, mut response| {
        let config = config.clone();
        async move {
            // Apply Vary even when Origin is absent or rejected, preventing cache confusion.
            response.headers_mut().append(
                VARY,
                HeaderValue::from_static(
                    "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
                ),
            );
            for name in [
                ACCESS_CONTROL_ALLOW_ORIGIN,
                ACCESS_CONTROL_ALLOW_CREDENTIALS,
                ACCESS_CONTROL_ALLOW_METHODS,
                ACCESS_CONTROL_ALLOW_HEADERS,
                ACCESS_CONTROL_EXPOSE_HEADERS,
                ACCESS_CONTROL_MAX_AGE,
            ] {
                response.headers_mut().remove(name);
            }
            if let Some(cors) = context.extension::<CorsResponse>() {
                let headers = response.headers_mut();
                headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, cors.origin);
                if config.credentials {
                    headers.insert(
                        ACCESS_CONTROL_ALLOW_CREDENTIALS,
                        HeaderValue::from_static("true"),
                    );
                }
                if cors.preflight {
                    headers.insert(
                        ACCESS_CONTROL_ALLOW_METHODS,
                        HeaderValue::from_str(
                            &config
                                .methods
                                .iter()
                                .map(Method::as_str)
                                .collect::<Vec<_>>()
                                .join(", "),
                        )
                        .expect("valid methods"),
                    );
                    if !config.allowed_headers.is_empty() {
                        headers.insert(
                            ACCESS_CONTROL_ALLOW_HEADERS,
                            header_list(&config.allowed_headers),
                        );
                    }
                    headers.insert(ACCESS_CONTROL_MAX_AGE, config.max_age_seconds.into());
                } else if !config.exposed_headers.is_empty() {
                    headers.insert(
                        ACCESS_CONTROL_EXPOSE_HEADERS,
                        header_list(&config.exposed_headers),
                    );
                }
            }
            Ok(response)
        }
    });
    Ok(())
}
fn header_list(headers: &[HeaderName]) -> HeaderValue {
    HeaderValue::from_str(
        &headers
            .iter()
            .map(HeaderName::as_str)
            .collect::<Vec<_>>()
            .join(", "),
    )
    .expect("valid header names")
}
