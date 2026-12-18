use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use cortexmem::db::Database;
use cortexmem::http::{
    HttpSecurity, HttpToken, TOKEN_FILE_NAME, load_or_create_token, validate_bind_host,
};
use cortexmem::mcp::CortexMemServer;
use tower::ServiceExt;

const TEST_TOKEN: &str = "test-token-FAKEfakeFAKEfake0000000000000000";
const ALLOWED_ORIGIN: &str = "http://localhost:5173";
const EVIL_ORIGIN: &str = "https://evil.example";

fn app_with_origins(origins: &[String]) -> axum::Router {
    let db = Database::open_in_memory().unwrap();
    let server = Arc::new(CortexMemServer::new(db, None));
    let security =
        HttpSecurity::new(HttpToken::new(TEST_TOKEN.to_string()).unwrap(), origins).unwrap();
    cortexmem::http::build_router(server, security)
}

fn app() -> axum::Router {
    app_with_origins(&[])
}

fn preflight(origin: &str) -> Request<Body> {
    Request::options("/stats")
        .header("origin", origin)
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization")
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn should_return_401_when_authorization_header_is_missing() {
    let app = app();

    let resp = app
        .oneshot(Request::get("/stats").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn should_return_401_when_bearer_token_is_wrong() {
    let app = app();

    let resp = app
        .oneshot(
            Request::get("/stats")
                .header("authorization", "Bearer wrong-FAKE-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn should_return_401_when_scheme_is_not_bearer() {
    let app = app();

    let resp = app
        .oneshot(
            Request::get("/stats")
                .header("authorization", format!("Basic {TEST_TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn should_reject_write_without_token() {
    let app = app();

    let resp = app
        .oneshot(
            Request::post("/observations")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"project":"p","title":"t","content":"c","type":"decision"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn should_allow_request_with_valid_bearer_token() {
    let app = app();

    let resp = app
        .oneshot(
            Request::get("/stats")
                .header("authorization", format!("Bearer {TEST_TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn should_accept_bearer_scheme_in_any_case() {
    let app = app();

    let resp = app
        .oneshot(
            Request::get("/stats")
                .header("authorization", format!("bearer {TEST_TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn should_keep_health_reachable_without_token() {
    let app = app();

    let resp = app
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn should_not_allow_cors_preflight_from_any_origin_by_default() {
    let app = app();

    let resp = app.oneshot(preflight(EVIL_ORIGIN)).await.unwrap();

    assert!(resp.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn should_reject_cors_preflight_from_origin_outside_allowlist() {
    let app = app_with_origins(&[ALLOWED_ORIGIN.to_string()]);

    let resp = app.oneshot(preflight(EVIL_ORIGIN)).await.unwrap();

    assert!(resp.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn should_allow_cors_preflight_from_allowlisted_origin() {
    let app = app_with_origins(&[ALLOWED_ORIGIN.to_string()]);

    let resp = app.oneshot(preflight(ALLOWED_ORIGIN)).await.unwrap();

    assert_eq!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(ALLOWED_ORIGIN)
    );
}

#[test]
fn should_reject_wildcard_cors_origin() {
    let token = HttpToken::new(TEST_TOKEN.to_string()).unwrap();

    let result = HttpSecurity::new(token, &["*".to_string()]);

    assert!(result.is_err());
}

#[test]
fn should_reject_empty_token() {
    let result = HttpToken::new(String::new());

    assert!(result.is_err());
}

#[test]
fn should_refuse_non_loopback_host_without_allow_remote() {
    let result = validate_bind_host("0.0.0.0", false);

    assert!(result.is_err());
}

#[test]
fn should_accept_non_loopback_host_with_allow_remote() {
    let result = validate_bind_host("0.0.0.0", true);

    assert!(result.is_ok());
}

#[test]
fn should_accept_loopback_hosts_without_allow_remote() {
    for host in ["127.0.0.1", "::1", "localhost", "127.0.0.2"] {
        assert!(validate_bind_host(host, false).is_ok(), "{host}");
    }
}

#[test]
fn should_refuse_hostname_that_is_not_localhost_without_allow_remote() {
    let result = validate_bind_host("example.com", false);

    assert!(result.is_err());
}

#[test]
fn should_create_token_file_on_first_load_and_reuse_it() {
    let dir = tempfile::tempdir().unwrap();

    let first = load_or_create_token(dir.path()).unwrap();
    let second = load_or_create_token(dir.path()).unwrap();

    let path = dir.path().join(TOKEN_FILE_NAME);
    assert!(path.exists());
    assert_eq!(first.as_str(), second.as_str());
    assert!(first.as_str().len() >= 32);
}

#[test]
fn should_generate_distinct_tokens_for_distinct_dirs() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();

    let ta = load_or_create_token(a.path()).unwrap();
    let tb = load_or_create_token(b.path()).unwrap();

    assert_ne!(ta.as_str(), tb.as_str());
}

#[cfg(unix)]
#[test]
fn should_store_token_file_with_owner_only_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();

    load_or_create_token(dir.path()).unwrap();

    let mode = std::fs::metadata(dir.path().join(TOKEN_FILE_NAME))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn should_tighten_permissions_of_existing_token_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(TOKEN_FILE_NAME);
    std::fs::write(&path, TEST_TOKEN).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    let token = load_or_create_token(dir.path()).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(token.as_str(), TEST_TOKEN);
}

#[test]
fn should_refuse_serve_on_all_interfaces_without_allow_remote_flag() {
    let dir = tempfile::tempdir().unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cortexmem"))
        .args(["serve", "--host", "0.0.0.0", "--port", "0"])
        .env("CORTEXMEM_DB", dir.path().join("cortexmem.db"))
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--allow-remote"));
    assert!(!dir.path().join(TOKEN_FILE_NAME).exists());
    assert!(!dir.path().join("cortexmem.db").exists());
}
