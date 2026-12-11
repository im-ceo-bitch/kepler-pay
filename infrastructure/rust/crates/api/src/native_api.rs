//! Explicit loopback-only native sandbox. v3 money movement stays fail closed.
use axum::{
    body::{to_bytes, Body},
    extract::{Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use spyderpay_storage::native_ledger::{
    bank::BankError,
    service_runtime::{NativeRuntime, View},
    Error,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::Semaphore;
#[derive(Clone)]
pub struct NativeState {
    runtime: NativeRuntime,
    stopped: Arc<AtomicBool>,
    slots: Arc<Semaphore>,
}
impl NativeState {
    pub fn new(runtime: NativeRuntime) -> Self {
        Self {
            runtime,
            stopped: Arc::new(AtomicBool::new(false)),
            slots: Arc::new(Semaphore::new(4)),
        }
    }
    pub async fn drain(&self) -> Result<(), &'static str> {
        let _permit = self
            .slots
            .clone()
            .acquire_many_owned(4)
            .await
            .map_err(|_| "native_drain_failed")?;
        Ok(())
    }
    fn fail(&self, e: Error) -> Response {
        let (status, code) = match e {
            Error::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            Error::Missing => (StatusCode::NOT_FOUND, "not_found"),
            Error::Conflict | Error::Cancelled => (StatusCode::CONFLICT, "conflict"),
            Error::Frozen | Error::Insufficient => (StatusCode::CONFLICT, "operation_declined"),
            Error::Limit => (StatusCode::TOO_MANY_REQUESTS, "limit"),
            Error::Paused => (StatusCode::SERVICE_UNAVAILABLE, "paused"),
            Error::CommitUnknown | Error::Corrupt => {
                self.stopped.store(true, Ordering::SeqCst);
                (StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
            }
            Error::Config | Error::Storage => {
                (StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable")
            }
            _ => (StatusCode::BAD_REQUEST, "invalid_request"),
        };
        error(status, code)
    }
    fn bank_fail(&self, e: BankError) -> Response {
        match e {
            BankError::Ledger(e) => self.fail(e),
            BankError::Invalid => error(StatusCode::BAD_REQUEST, "invalid_request"),
            BankError::Missing => error(StatusCode::NOT_FOUND, "not_found"),
            BankError::Conflict => error(StatusCode::CONFLICT, "conflict"),
            BankError::Forbidden => error(StatusCode::FORBIDDEN, "forbidden"),
            BankError::RateLimit => error(StatusCode::TOO_MANY_REQUESTS, "limit"),
            BankError::Paused => error(StatusCode::SERVICE_UNAVAILABLE, "paused"),
        }
    }
}
fn error(status: StatusCode, code: &str) -> Response {
    (
        status,
        Json(json!({"error":code,"sandbox":true,"real_money":false})),
    )
        .into_response()
}
fn token(headers: &HeaderMap) -> Result<&str, Response> {
    let count = headers.get_all(header::AUTHORIZATION).iter().count();
    let t = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    match t {
        Some(s)
            if count == 1
                && s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            Ok(s)
        }
        _ => Err(error(StatusCode::UNAUTHORIZED, "authentication_required")),
    }
}
pub fn router(state: NativeState) -> Router {
    Router::new()
        .route("/health/live", get(live))
        .route("/health/ready", get(ready))
        .route("/health/migration", get(migration))
        .route("/v3/accounts", get(accounts))
        .route("/v3/accounts/{account_id}/activity", get(customer_activity))
        .route("/v3/invoices/{invoice_id}/receipt", get(customer_receipt))
        .route("/v3/transfers/resolution", post(resolve_transfer))
        .route("/v3/transfers/cancel", post(cancel_transfer))
        .route("/native/v1/accounts", get(accounts))
        .route("/native/v1/cards", get(cards))
        .route("/native/v1/services", get(services))
        .route("/native/v1/service-accounts", get(service_accounts))
        .route("/native/v1/bank-activity", get(activity))
        .route("/native/v1/transfers", post(transfer))
        .route("/native/v1/session/revoke", post(revoke))
        .fallback(fallback)
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(state, boundary))
}
async fn live() -> Json<Value> {
    Json(json!({"alive":true,"runtime":"rust_native_sandbox","real_money":false}))
}
async fn migration() -> Json<Value> {
    Json(
        json!({"runtime":"rust_native_sandbox","customer_traffic":false,"real_money":false,"cutover_allowed":false,"v3_write_parity":false,"autopay_worker":false}),
    )
}
async fn ready(State(s): State<NativeState>) -> Response {
    if s.stopped.load(Ordering::SeqCst) {
        return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
    }
    match s.runtime.ready().await {
        Ok(()) => {
            Json(json!({"sandbox_ready":true,"ready":false,"real_money":false})).into_response()
        }
        Err(e) => s.bank_fail(e),
    }
}
async fn accounts(State(s): State<NativeState>, h: HeaderMap) -> Response {
    let t = match token(&h) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match s.runtime.accounts(t).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => s.fail(e),
    }
}
async fn read(s: NativeState, h: HeaderMap, v: View) -> Response {
    let t = match token(&h) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match s.runtime.view(t, v).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => s.bank_fail(e),
    }
}
async fn cards(State(s): State<NativeState>, h: HeaderMap) -> Response {
    read(s, h, View::Cards).await
}
async fn services(State(s): State<NativeState>, h: HeaderMap) -> Response {
    read(s, h, View::Services).await
}
async fn service_accounts(State(s): State<NativeState>, h: HeaderMap) -> Response {
    read(s, h, View::ServiceAccounts).await
}
async fn activity(State(s): State<NativeState>, h: HeaderMap) -> Response {
    read(s, h, View::BankActivity).await
}
async fn customer_activity(
    State(s): State<NativeState>,
    Path(account): Path<String>,
    h: HeaderMap,
) -> Response {
    let t = match token(&h) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match s.runtime.customer_activity(t, &account).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => s.fail(e),
    }
}
async fn customer_receipt(
    State(s): State<NativeState>,
    Path(invoice): Path<String>,
    h: HeaderMap,
) -> Response {
    let t = match token(&h) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match s.runtime.customer_receipt(t, &invoice).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => s.fail(e),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    source: String,
    target: String,
    amount: i64,
    idempotency: String,
}
async fn resolve_transfer(State(s): State<NativeState>, request: Request) -> Response {
    recovery(s, request, false).await
}
async fn cancel_transfer(State(s): State<NativeState>, request: Request) -> Response {
    recovery(s, request, true).await
}
async fn recovery(s: NativeState, request: Request, cancel: bool) -> Response {
    let (parts, body) = request.into_parts();
    let t = match token(&parts.headers) {
        Ok(v) => v.to_owned(),
        Err(r) => return r,
    };
    if parts.headers.get_all(header::CONTENT_TYPE).iter().count() != 1
        || parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok())
            != Some("application/json")
    {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
    }
    let bytes = match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 4096)).await {
        Ok(Ok(v)) => v,
        _ => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    let d: Recovery = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let state = s.clone();
    // Keep the slot even if the caller disconnects during cancellation commit.
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        match state.runtime.resolve_transfer(&t, &d.source, &d.target, d.amount, &d.idempotency, cancel).await {
            Ok(v) => Json(v).into_response(),
            Err(e) => state.fail(e),
        }
    }).await {
        Ok(r) => r,
        Err(_) => {
            s.stopped.store(true, Ordering::SeqCst);
            error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
        }
    }
}

// Only exact route shapes are admitted. Other v3 paths remain fail closed.
fn v3_read_path(path: &str) -> bool {
    if path == "/v3/accounts" {
        return true;
    }
    let segments: Vec<&str> = path.split('/').collect();
    matches!(segments.as_slice(), ["", "v3", "accounts", id, "activity"] | ["", "v3", "invoices", id, "receipt"] if !id.is_empty())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    source: String,
    target: String,
    amount: i64,
}
async fn transfer(State(s): State<NativeState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let t = match token(&parts.headers) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let all_keys = parts.headers.get_all("idempotency-key");
    let mut keys = all_keys.iter();
    let key = match keys.next().and_then(|v| v.to_str().ok()) {
        Some(k) if keys.next().is_none() => k,
        _ => return error(StatusCode::BAD_REQUEST, "idempotency_required"),
    };
    if parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/json")
    {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
    }
    let bytes = match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 4096)).await {
        Ok(Ok(v)) => v,
        _ => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    let d: Transfer = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    // Once admitted, a detached task keeps its resource slot even on disconnect.
    // All other write paths are intentionally blocked, including /v3/transfers.
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let t = t.to_owned();
    let key = key.to_owned();
    let state = s.clone();
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        match state
            .runtime
            .transfer(&t, &d.source, &d.target, d.amount, &key)
            .await
        {
            Ok(mut v) => {
                v["sandbox"] = json!(true);
                v["real_money"] = json!(false);
                Json(v).into_response()
            }
            Err(e) => state.fail(e),
        }
    })
    .await
    {
        Ok(r) => r,
        Err(_) => {
            s.stopped.store(true, Ordering::SeqCst);
            error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
        }
    }
}
async fn revoke(State(s): State<NativeState>, h: HeaderMap) -> Response {
    let t = match token(&h) {
        Ok(v) => v.to_owned(),
        Err(r) => return r,
    };
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let state = s.clone();
    // A session revocation is also a database write. Keep its slot until
    // the transaction finishes, even if the HTTP client disconnects.
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        match state.runtime.revoke(&t).await {
            Ok(()) => {
                Json(json!({"revoked":true,"sandbox":true,"real_money":false})).into_response()
            }
            Err(e) => state.fail(e),
        }
    })
    .await
    {
        Ok(r) => r,
        Err(_) => {
            s.stopped.store(true, Ordering::SeqCst);
            error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
        }
    }
}
async fn fallback(request: Request) -> Response {
    let p = request.uri().path();
    if p == "/v3" || p.starts_with("/v3/") {
        error(StatusCode::SERVICE_UNAVAILABLE, "rust_v3_parity_incomplete")
    } else {
        error(StatusCode::NOT_FOUND, "not_found")
    }
}
async fn boundary(State(s): State<NativeState>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let transfer = path == "/native/v1/transfers" && request.method() == Method::POST;
    let revoke = path == "/native/v1/session/revoke" && request.method() == Method::POST;
    let recovery = matches!(path, "/v3/transfers/resolution" | "/v3/transfers/cancel")
        && request.method() == Method::POST;
    // Writes acquire their own permit in a detached task; reads share the
    // same bound. Liveness and static migration status need no database.
    let _read_permit =
        if !transfer && !revoke && !recovery && !matches!(path, "/health/live" | "/health/migration") {
            match s.slots.clone().try_acquire_owned() {
                Ok(p) => Some(p),
                Err(_) => {
                    let mut r = error(StatusCode::TOO_MANY_REQUESTS, "busy");
                    r.headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    r.headers_mut().insert(
                        "x-content-type-options",
                        HeaderValue::from_static("nosniff"),
                    );
                    return r;
                }
            }
        } else {
            None
        };
    let invalid = request.uri().query().is_some()
        || path.len() > 160
        || path.contains("//")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_-".contains(&b));
    let mut r = if invalid {
        error(StatusCode::BAD_REQUEST, "invalid_target")
    } else if s.stopped.load(Ordering::SeqCst)
        && !matches!(path, "/health/live" | "/health/migration")
    {
        error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
    } else if path.starts_with("/v3/")
        && !(recovery || (v3_read_path(path) && request.method() == Method::GET))
    {
        error(StatusCode::SERVICE_UNAVAILABLE, "rust_v3_parity_incomplete")
    } else if transfer || recovery {
        next.run(request).await
    } else {
        let (parts, body) = request.into_parts();
        match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 0)).await {
            Ok(Ok(v)) if v.is_empty() => next.run(Request::from_parts(parts, Body::empty())).await,
            _ => error(StatusCode::BAD_REQUEST, "unexpected_body"),
        }
    };
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    r
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    use tower::ServiceExt;
    #[tokio::test]
    async fn exhausted_slots_reject_reads_without_database_access() {
        let runtime=NativeRuntime::local("postgresql://spyder_rust_native_ledger:test@127.0.0.1:5432/spyderpay_rust_native_runtime",[42;32]).unwrap();
        let state = NativeState::new(runtime);
        let permit = state.slots.clone().acquire_many_owned(4).await.unwrap();
        let app = router(state);
        for path in ["/health/ready", "/native/v1/accounts", "/native/v1/cards"] {
            let r = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
        }
        let r = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/health/live")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        drop(permit);
        let r = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/native/v1/accounts")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    }
}
