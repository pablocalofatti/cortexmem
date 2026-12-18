use std::fmt;
use std::io::{ErrorKind, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub const TOKEN_FILE_NAME: &str = "http.token";

const BEARER_SCHEME: &str = "bearer";
const LOCALHOST: &str = "localhost";
const TOKEN_FILE_MODE: u32 = 0o600;

#[derive(Clone)]
pub struct HttpToken(String);

impl HttpToken {
    pub fn new(value: String) -> Result<Self> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            bail!("HTTP token must not be empty");
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn matches(&self, candidate: &str) -> bool {
        let expected = self.0.as_bytes();
        let actual = candidate.as_bytes();
        if expected.len() != actual.len() {
            return false;
        }
        expected
            .iter()
            .zip(actual)
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
    }
}

impl fmt::Debug for HttpToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HttpToken(***)")
    }
}

#[derive(Clone, Debug)]
pub struct HttpSecurity {
    token: HttpToken,
    allowed_origins: Vec<HeaderValue>,
}

impl HttpSecurity {
    pub fn new(token: HttpToken, origins: &[String]) -> Result<Self> {
        let allowed_origins = origins
            .iter()
            .map(|o| parse_origin(o))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            token,
            allowed_origins,
        })
    }

    pub(crate) fn token(&self) -> Arc<HttpToken> {
        Arc::new(self.token.clone())
    }

    pub(crate) fn cors_layer(&self) -> Option<CorsLayer> {
        if self.allowed_origins.is_empty() {
            return None;
        }
        Some(
            CorsLayer::new()
                .allow_origin(AllowOrigin::list(self.allowed_origins.clone()))
                .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE])
                .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE]),
        )
    }
}

fn parse_origin(origin: &str) -> Result<HeaderValue> {
    let origin = origin.trim().trim_end_matches('/');
    if !(origin.starts_with("http://") || origin.starts_with("https://")) {
        bail!("Invalid CORS origin '{origin}': expected an http:// or https:// origin");
    }
    HeaderValue::from_str(origin).with_context(|| format!("Invalid CORS origin '{origin}'"))
}

pub(crate) async fn require_bearer(
    State(token): State<Arc<HttpToken>>,
    request: Request,
    next: Next,
) -> Response {
    let authorized = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(bearer_credentials)
        .is_some_and(|candidate| token.matches(candidate.trim()));
    if !authorized {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            axum::Json(serde_json::json!({"error": "missing or invalid bearer token"})),
        )
            .into_response();
    }
    next.run(request).await
}

fn bearer_credentials(header_value: &str) -> Option<&str> {
    let (scheme, credentials) = header_value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case(BEARER_SCHEME)
        .then_some(credentials)
}

pub fn token_path(dir: &Path) -> PathBuf {
    dir.join(TOKEN_FILE_NAME)
}

pub fn load_or_create_token(dir: &Path) -> Result<HttpToken> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Failed to create data dir {}", dir.display()))?;
    let path = token_path(dir);
    match create_token_file(&path) {
        Ok(token) => Ok(token),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => read_token_file(&path),
        Err(err) => {
            Err(err).with_context(|| format!("Failed to create token file {}", path.display()))
        }
    }
}

fn generate_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn create_token_file(path: &Path) -> std::io::Result<HttpToken> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(TOKEN_FILE_MODE);
    }
    let mut file = options.open(path)?;
    let value = generate_token();
    file.write_all(value.as_bytes())?;
    file.sync_all()?;
    Ok(HttpToken(value))
}

fn read_token_file(path: &Path) -> Result<HttpToken> {
    restrict_permissions(path)?;
    let contents = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read token file {}", path.display()))?;
    HttpToken::new(contents).with_context(|| {
        format!(
            "Token file {} is empty; delete it to generate a new token",
            path.display()
        )
    })
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(TOKEN_FILE_MODE))
        .with_context(|| format!("Failed to set permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    if host.eq_ignore_ascii_case(LOCALHOST) {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

pub fn validate_bind_host(host: &str, allow_remote: bool) -> Result<()> {
    if is_loopback_host(host) || allow_remote {
        return Ok(());
    }
    bail!(
        "Refusing to bind HTTP server to non-loopback host '{host}'. \
         Pass --allow-remote to expose cortexmem beyond this machine."
    )
}
