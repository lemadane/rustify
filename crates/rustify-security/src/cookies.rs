use cookie::{Cookie, CookieJar, Key, SameSite};
use http::{
    HeaderValue,
    header::{COOKIE, SET_COOKIE},
};
use rustify_core::{Hook, Plugin, Request, Result, StatusCode};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

/// Host-only cookies by default: Secure, HttpOnly, SameSite=Lax, Path=/.
#[derive(Clone, Debug)]
pub struct CookieOptions {
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: SameSite,
    pub max_age_seconds: Option<u32>,
}
impl Default for CookieOptions {
    fn default() -> Self {
        Self {
            path: "/".into(),
            secure: true,
            http_only: true,
            same_site: SameSite::Lax,
            max_age_seconds: None,
        }
    }
}
impl CookieOptions {
    pub(crate) fn build(&self, name: &str, value: &str) -> Result<Cookie<'static>> {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || !self.path.starts_with('/')
            || self
                .path
                .bytes()
                .any(|b| !(0x20..0x7f).contains(&b) || b == b';')
            || (self.same_site == SameSite::None && !self.secure)
            || (name.starts_with("__Secure-") && !self.secure)
            || (name.starts_with("__Host-") && (!self.secure || self.path != "/"))
        {
            return Err(super::config_error(
                "Invalid cookie name, path, prefix, or SameSite policy",
            ));
        }
        let mut cookie = Cookie::build((name.to_owned(), value.to_owned()))
            .path(self.path.clone())
            .secure(self.secure)
            .http_only(self.http_only)
            .same_site(self.same_site)
            .build();
        if let Some(seconds) = self.max_age_seconds {
            cookie.set_max_age(cookie::time::Duration::seconds(seconds.into()));
        }
        Ok(cookie)
    }
}
#[derive(Clone)]
pub(crate) struct Installed;

/// Request-local jar shared with the send hook. Values and keys are never Debug-printed.
#[derive(Clone)]
pub struct Cookies {
    jar: Arc<Mutex<CookieJar>>,
    key: Option<Arc<Key>>,
}
impl Cookies {
    pub fn from_request(request: &Request) -> Result<Self> {
        request
            .context()
            .extension::<Self>()
            .ok_or_else(|| super::config_error("Install cookies before using the jar"))
    }
    pub fn get(&self, name: &str) -> Option<String> {
        super::lock(&self.jar)
            .get(name)
            .map(|cookie| cookie.value().to_owned())
    }
    /// A missing or tampered signature returns None. Signed values are not encrypted.
    pub fn get_signed(&self, name: &str) -> Result<Option<String>> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| super::config_error("Signed cookies require a key"))?;
        Ok(super::lock(&self.jar)
            .signed(key)
            .get(name)
            .map(|cookie| cookie.value().to_owned()))
    }
    pub fn set(&self, name: &str, value: &str, options: &CookieOptions) -> Result<()> {
        let cookie = options.build(name, value)?;
        check_size(&cookie)?;
        super::lock(&self.jar).add(cookie);
        Ok(())
    }
    pub fn set_signed(&self, name: &str, value: &str, options: &CookieOptions) -> Result<()> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| super::config_error("Signed cookies require a key"))?;
        let mut temporary = CookieJar::new();
        temporary.signed_mut(key).add(options.build(name, value)?);
        let signed = temporary.get(name).expect("cookie was added").clone();
        check_size(&signed)?;
        super::lock(&self.jar).add(signed);
        Ok(())
    }
    /// Uses the same path/security attributes as creation; always emits an expiry cookie.
    pub fn remove(&self, name: &str, options: &CookieOptions) -> Result<()> {
        let mut cookie = options.build(name, "")?;
        cookie.make_removal();
        super::lock(&self.jar).add(cookie);
        Ok(())
    }
}
fn check_size(cookie: &Cookie<'_>) -> Result<()> {
    if cookie.encoded().to_string().len() > 4096 {
        return Err(super::config_error("Cookie exceeds 4096 bytes"));
    }
    Ok(())
}

/// Install once per ancestry. Duplicate input names are rejected to avoid ambiguous identity.
pub fn cookies(plugin: &mut Plugin<'_>, key: Option<Key>) -> Result<()> {
    if plugin.state::<Installed>().is_some() {
        return Err(super::config_error(
            "Cookies already installed in this ancestry",
        ));
    }
    plugin.decorate(Installed);
    let key = key.map(Arc::new);
    plugin.add_hook(Hook::OnRequest, move |request| {
        let key = key.clone();
        async move {
            let mut jar = CookieJar::new();
            let mut names = HashSet::new();
            let mut size = 0;
            for header in request.headers().get_all(COOKIE) {
                size += header.as_bytes().len();
                if size > 16384 {
                    return Err(super::reject(
                        "RUSTIFY_COOKIE_001",
                        StatusCode::BAD_REQUEST,
                        "Cookie headers too large",
                    ));
                }
                let header = header.to_str().map_err(|_| invalid())?;
                for pair in header.split(';') {
                    let pair = pair.trim();
                    if pair.is_empty() {
                        continue;
                    }
                    let cookie = Cookie::parse_encoded(pair.to_owned())
                        .map_err(|_| invalid())?
                        .into_owned();
                    if cookie.name().is_empty()
                        || !names.insert(cookie.name().to_owned())
                        || names.len() > 128
                    {
                        return Err(invalid());
                    }
                    jar.add_original(cookie);
                }
            }
            request.context().insert_extension(Cookies {
                jar: Arc::new(Mutex::new(jar)),
                key,
            });
            Ok(request.into())
        }
    });
    plugin.on_send(async |context, mut response| {
        if let Some(cookies) = context.extension::<Cookies>() {
            for cookie in super::lock(&cookies.jar).delta() {
                let header = HeaderValue::from_str(&cookie.encoded().to_string())
                    .map_err(|_| super::config_error("Invalid output cookie"))?;
                response.headers_mut().append(SET_COOKIE, header);
            }
        }
        Ok(response)
    });
    Ok(())
}
fn invalid() -> rustify_core::Error {
    super::reject(
        "RUSTIFY_COOKIE_001",
        StatusCode::BAD_REQUEST,
        "Invalid or duplicate cookies",
    )
}
