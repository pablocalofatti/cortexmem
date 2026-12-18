mod auth;
mod routes;

use std::sync::Arc;

use axum::Router;
use axum::middleware::from_fn_with_state;

use crate::mcp::CortexMemServer;

pub use auth::{
    HttpSecurity, HttpToken, TOKEN_FILE_NAME, is_loopback_host, load_or_create_token, token_path,
    validate_bind_host,
};
pub use routes::AppError;

pub type SharedState = Arc<CortexMemServer>;

pub fn build_router(state: SharedState, security: HttpSecurity) -> Router {
    let protected = Router::new()
        .merge(routes::observation_routes())
        .merge(routes::session_routes())
        .merge(routes::search_routes())
        .merge(routes::admin_routes())
        .merge(routes::prompt_routes())
        .route_layer(from_fn_with_state(security.token(), auth::require_bearer));

    let router = Router::new()
        .merge(routes::health_routes())
        .merge(protected)
        .with_state(state);

    match security.cors_layer() {
        Some(cors) => router.layer(cors),
        None => router,
    }
}

pub async fn start_http_server(
    state: SharedState,
    security: HttpSecurity,
    host: &str,
    port: u16,
) -> anyhow::Result<()> {
    let app = build_router(state, security);
    let addr = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("HTTP server listening on {addr}");
    axum::serve(listener, app).await?;
    Ok(())
}
