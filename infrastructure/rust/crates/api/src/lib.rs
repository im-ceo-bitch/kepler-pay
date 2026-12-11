//! Shadow API: health only. Never use this router for customer traffic.
#![forbid(unsafe_code)]

pub mod lab_api;
mod lab_security;
pub mod native_api;

/// Safe build identification: no configuration, network or secrets are read.
pub fn release_identity(binary: &str) -> String {
    format!(
        "{binary} {} synthetic-only real-money=false",
        env!("CARGO_PKG_VERSION")
    )
}

use axum::{
    body::to_bytes,
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use spyderpay_domain::{API_VERSION, REAL_MONEY_ENABLED};
use spyderpay_storage::SchemaProbe;
use std::{net::SocketAddr, time::Duration};

#[derive(Clone)]
struct AppState {
    db: SchemaProbe,
}

/// Explicit opt-in, fixed loopback-only binding. No production mode exists.
pub fn validate_config(mode: &str, address: &str) -> Result<SocketAddr, &'static str> {
    if mode != "test" {
        return Err("rust_shadow_test_mode_required");
    }
    let address: SocketAddr = address.parse().map_err(|_| "invalid_bind")?;
    if !address.ip().is_loopback() || address.port() == 0 {
        return Err("loopback_bind_required");
    }
    Ok(address)
}

pub fn router(db: SchemaProbe) -> Router {
    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(payment_ready))
        .route("/health/db", get(database_ready))
        .route("/health/migration", get(migration_status))
        .fallback(unimplemented)
        .with_state(AppState { db })
        .layer(middleware::from_fn(boundary))
}

#[derive(Serialize)]
struct Live {
    alive: bool,
    real_money: bool,
    api_version: u8,
}

#[derive(Serialize)]
struct DbReady {
    db_ready: bool,
    real_money: bool,
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(ErrorBody { error: code })).into_response()
}

async fn live() -> Json<Live> {
    Json(Live {
        alive: true,
        real_money: REAL_MONEY_ENABLED,
        api_version: API_VERSION,
    })
}

async fn payment_ready() -> Response {
    // Fail closed until parity, durable API/auth and operational acceptance are verified.
    error(StatusCode::SERVICE_UNAVAILABLE, "rust_migration_incomplete")
}

#[derive(Serialize)]
struct MigrationStatus {
    runtime: &'static str,
    customer_traffic: bool,
    real_money: bool,
    cutover_allowed: bool,
}
async fn migration_status() -> Json<MigrationStatus> {
    Json(MigrationStatus {
        runtime: "rust_shadow",
        customer_traffic: false,
        real_money: false,
        cutover_allowed: false,
    })
}

async fn database_ready(State(state): State<AppState>) -> Response {
    let ready = state.db.check().await.is_ok();
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(DbReady {
            db_ready: ready,
            real_money: false,
        }),
    )
        .into_response()
}

async fn unimplemented(uri: Uri) -> Response {
    if uri.path() == "/v3" || uri.path().starts_with("/v3/") {
        error(StatusCode::SERVICE_UNAVAILABLE, "rust_migration_incomplete")
    } else {
        error(StatusCode::NOT_FOUND, "not_found")
    }
}

async fn boundary(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let is_health = matches!(
        path,
        "/health/live" | "/health/db" | "/health/ready" | "/health/migration"
    );
    let mut response = if request.uri().query().is_some()
        || path.len() > 220
        || path.contains("//")
        || path.ends_with('/')
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-'))
    {
        error(StatusCode::BAD_REQUEST, "invalid_request_target")
    } else if is_health && request.method() != Method::GET {
        error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
    } else if is_health {
        // Health checks must not accept bodies. Bound both size and wait time.
        let (parts, body) = request.into_parts();
        match tokio::time::timeout(Duration::from_millis(500), to_bytes(body, 0)).await {
            Ok(Ok(bytes)) if bytes.is_empty() => {
                next.run(Request::from_parts(parts, axum::body::Body::empty()))
                    .await
            }
            _ => error(StatusCode::BAD_REQUEST, "unexpected_body"),
        }
    } else {
        // The only other handler is the fail-closed fallback, never reading a body.
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_test_loopback_config_is_allowed() {
        assert!(validate_config("test", "127.0.0.1:8081").is_ok());
        assert!(validate_config("test", "[::1]:8081").is_ok());
        for mode in ["", "production", "prelicense", "sandbox"] {
            assert!(validate_config(mode, "127.0.0.1:8081").is_err());
        }
        for address in ["0.0.0.0:8081", "[::]:8081", "127.0.0.1:0", "localhost:8081"] {
            assert!(validate_config("test", address).is_err());
        }
    }
}
