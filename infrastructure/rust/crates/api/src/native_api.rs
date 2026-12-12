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
    service_runtime::{FinancialAction, NativeRuntime, View},
    Error,
};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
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
    maintenance_cycles: Arc<AtomicU64>,
    deferred_due: Arc<AtomicU64>,
}
impl NativeState {
    pub fn new(runtime: NativeRuntime) -> Self {
        Self {
            runtime,
            stopped: Arc::new(AtomicBool::new(false)),
            slots: Arc::new(Semaphore::new(4)),
            maintenance_cycles: Arc::new(AtomicU64::new(0)),
            deferred_due: Arc::new(AtomicU64::new(0)),
        }
    }
    /// Share admission with HTTP operations; a busy cycle is skipped. Any
    /// failure latches the process closed until an operator reconciles it.
    pub async fn maintenance_once(&self) -> Result<bool, &'static str> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err("reconciliation_required");
        }
        let Ok(_permit) = self.slots.clone().try_acquire_owned() else {
            return Ok(false);
        };
        if self.stopped.load(Ordering::SeqCst) {
            return Err("reconciliation_required");
        }
        match self.runtime.maintenance().await {
            Ok(report) => {
                let Some(due) = report["deferred_due"].as_u64() else {
                    self.stop();
                    return Err("native_maintenance_invalid_report");
                };
                self.deferred_due.store(due, Ordering::Relaxed);
                self.maintenance_cycles.fetch_add(1, Ordering::Relaxed);
                Ok(true)
            }
            Err(_) => {
                self.stop();
                Err("native_maintenance_failed_reconcile_required")
            }
        }
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
    pub async fn maintenance_loop(&self, mut stop: tokio::sync::watch::Receiver<bool>) -> Result<(), &'static str> {
        let mut timer = tokio::time::interval(Duration::from_secs(30));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // Select only before a cycle; never cancel a database commit.
            tokio::select! {
                biased;
                _ = stop.changed() => return Ok(()),
                _ = timer.tick() => {}
            }
            self.maintenance_once().await?;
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
        .route("/native/v1/approvals", post(challenge_transfer))
        .route("/native/v1/approvals/{approval_id}/confirm", post(confirm_transfer))
        .route("/native/v1/transfers", post(transfer))
        .route("/native/v1/p2p/{op}/authorize", post(card_p2p))
        .route("/native/v1/p2p/{op}/execute", post(card_p2p))
        .route("/native/v1/card-challenges/{cid}/confirm", post(card_p2p))
        .route("/native/v1/session/revoke", post(revoke))
        .route("/v3/cards/bank", get(cards))
        .route("/v3/sandbox/movement/activity", get(activity))
        .route("/v3/sandbox/services/catalog", get(services))
        .route("/v3/sandbox/services/accounts", get(service_accounts))
        .route("/v3/cards/bank/challenges/{cid}", get(financial))
        .route("/v3/sandbox/movement/p2p/{op}", get(financial))
        .route("/v3/sandbox/movement/cards/{cid}/balance", get(financial))
        .route("/v3/sandbox/payments/invoices/{iid}/preview", get(financial))
        .route("/v3/sandbox/payments/checkout/{op}", get(financial))
        .route("/v3/sandbox/payments/checkout/{op}/receipt", get(financial))
        .route("/v3/sandbox/autopay/offers/{oid}", get(financial))
        .route("/v3/sandbox/autopay/mandates", get(financial).post(financial))
        .route("/v3/sandbox/autopay/mandates/{mid}", get(financial))
        .route("/v3/sandbox/autopay/mandates/{mid}/history", get(financial))
        .route("/v3/sandbox/services/accounts/{aid}", get(financial))
        .route("/v3/cards/bank/challenges/{cid}/cancel", post(financial))
        .route("/v3/sandbox/movement/p2p/{op}/cancel", post(financial))
        .route("/v3/sandbox/payments/checkout/{op}/cancel", post(financial))
        .route("/v3/sandbox/autopay/mandates/{mid}/pause", post(financial))
        .route("/v3/sandbox/autopay/mandates/{mid}/cancel", post(financial))
        .route("/v3/sandbox/services/accounts/{aid}/template", post(financial))
        .route("/v3/sandbox/movement/p2p", post(financial))
        .route("/v3/sandbox/payments/checkout", post(financial))
        .route("/v3/sandbox/services/accounts/{aid}/invoice", post(financial))
        .fallback(fallback)
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(state, boundary))
}
async fn live() -> Json<Value> {
    Json(json!({"alive":true,"runtime":"rust_native_sandbox","real_money":false}))
}
async fn migration(State(s): State<NativeState>) -> Json<Value> {
    Json(
        json!({"runtime":"rust_native_sandbox","customer_traffic":false,"real_money":false,"cutover_allowed":false,"v3_write_parity":false,"autopay_worker":false,"native_p2p_otp":true,"operator_step_up":true,"oidc_mfa":false,"sandbox_metadata_api":true,"maintenance_cycles":s.maintenance_cycles.load(Ordering::Relaxed),"deferred_due":s.deferred_due.load(Ordering::Relaxed),"reconciliation_required":s.stopped.load(Ordering::SeqCst)}),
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
    if matches!(path, "/v3/accounts" | "/v3/cards/bank" | "/v3/sandbox/movement/activity" | "/v3/sandbox/services/catalog" | "/v3/sandbox/services/accounts") {
        return true;
    }
    let segments: Vec<&str> = path.split('/').collect();
    matches!(segments.as_slice(), ["", "v3", "accounts", id, "activity"] | ["", "v3", "invoices", id, "receipt"] if !id.is_empty())
}
// One exact dispatcher for this explicitly bounded sandbox surface. It never
// accepts an operation selector supplied in JSON or a financial execution route.
fn financial_action<'a>(path: &'a str, method: &Method, saved: bool) -> Option<FinancialAction<'a>> {
    use FinancialAction::*;
    let parts: Vec<&str> = path.split('/').collect();
    let action = if method == Method::GET {
        match parts.as_slice() {
            ["", "v3", "cards", "bank", "challenges", id] => BankChallenge(*id, false),
            ["", "v3", "sandbox", "movement", "p2p", id] => BankOperation(*id, false),
            ["", "v3", "sandbox", "movement", "cards", id, "balance"] => CardBalance(*id),
            ["", "v3", "sandbox", "payments", "invoices", id, "preview"] => Offer(*id, false),
            ["", "v3", "sandbox", "payments", "checkout", id] => PaymentStatus(*id, false),
            ["", "v3", "sandbox", "payments", "checkout", id, "receipt"] => Receipt(*id),
            ["", "v3", "sandbox", "autopay", "offers", id] => Offer(*id, true),
            ["", "v3", "sandbox", "autopay", "mandates"] => Mandates,
            ["", "v3", "sandbox", "autopay", "mandates", id] => PaymentStatus(*id, true),
            ["", "v3", "sandbox", "autopay", "mandates", id, "history"] => History(*id),
            ["", "v3", "sandbox", "services", "accounts", id] => ServiceAccount(*id),
            _ => return None,
        }
    } else if method == Method::POST {
        match parts.as_slice() {
            ["", "v3", "cards", "bank", "challenges", id, "cancel"] => BankChallenge(*id, true),
            ["", "v3", "sandbox", "movement", "p2p", id, "cancel"] => BankOperation(*id, true),
            ["", "v3", "sandbox", "payments", "checkout", id, "cancel"] => Restrict(*id, false, false),
            ["", "v3", "sandbox", "autopay", "mandates", id, "pause"] => Restrict(*id, true, true),
            ["", "v3", "sandbox", "autopay", "mandates", id, "cancel"] => Restrict(*id, true, false),
            ["", "v3", "sandbox", "services", "accounts", id, "template"] => SaveService(*id, saved),
            _ => return None,
        }
    } else { return None; };
    if parts.iter().skip(1).any(|part| part.is_empty()) { return None; }
    Some(action)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Template { saved: bool }
fn preparation_path(path: &str, method: &Method) -> bool {
    if method != Method::POST { return false; }
    if matches!(path, "/v3/sandbox/movement/p2p" | "/v3/sandbox/payments/checkout" | "/v3/sandbox/autopay/mandates") { return true; }
    let parts: Vec<&str> = path.split('/').collect();
    matches!(parts.as_slice(), ["", "v3", "sandbox", "services", "accounts", id, "invoice"] if !id.is_empty())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct P2pPrepare { request_id: String, source_card: String, target_card: String, amount: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckoutPrepare { request_id: String, invoice_id: String, card_id: String, expected_merchant: String, expected_amount: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MandatePrepare { request_id: String, offer_id: String, card_id: String, expected_merchant: String, expected_amount: i64, cadence: String, first_due: i64, ends: i64, max_runs: i32 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceInvoice { request_id: String, amount: i64 }
enum Preparation { P2p(P2pPrepare), Checkout(CheckoutPrepare), Mandate(MandatePrepare), Service(ServiceInvoice) }
impl Preparation {
    fn decode(path: &str, bytes: &[u8]) -> Option<Self> {
        match path {
            "/v3/sandbox/movement/p2p" => serde_json::from_slice(bytes).ok().map(Self::P2p),
            "/v3/sandbox/payments/checkout" => serde_json::from_slice(bytes).ok().map(Self::Checkout),
            "/v3/sandbox/autopay/mandates" => serde_json::from_slice::<MandatePrepare>(bytes).ok().filter(|d| matches!(d.cadence.as_str(), "daily" | "weekly" | "monthly")).map(Self::Mandate),
            _ => serde_json::from_slice(bytes).ok().map(Self::Service),
        }
    }
    fn action<'a>(&'a self, path: &'a str) -> Option<FinancialAction<'a>> {
        Some(match self {
            Self::P2p(d) => FinancialAction::PrepareP2p { request: &d.request_id, source: &d.source_card, target: &d.target_card, amount: d.amount },
            Self::Checkout(d) => FinancialAction::PreparePayment { request: &d.request_id, offer: &d.invoice_id, card: &d.card_id, merchant: &d.expected_merchant, amount: d.expected_amount, cadence: "once", schedule: None },
            Self::Mandate(d) => FinancialAction::PreparePayment { request: &d.request_id, offer: &d.offer_id, card: &d.card_id, merchant: &d.expected_merchant, amount: d.expected_amount, cadence: &d.cadence, schedule: Some((d.first_due, d.ends, d.max_runs)) },
            Self::Service(d) => FinancialAction::ServiceInvoice { id: path.split('/').nth(5)?, request: &d.request_id, amount: d.amount },
        })
    }
}
async fn financial(State(s): State<NativeState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let t = match token(&parts.headers) { Ok(v) => v.to_owned(), Err(r) => return r };
    let path = parts.uri.path().to_owned();
    let method = parts.method;
    let mut saved = false;
    let mut preparation = None;
    if method == Method::POST {
        if single_header(&parts.headers, "content-type") != Some("application/json") {
            return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
        }
        let bytes = match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 4096)).await {
            Ok(Ok(v)) => v,
            _ => return error(StatusCode::BAD_REQUEST, "invalid_body"),
        };
        if preparation_path(&path, &method) {
            preparation = Preparation::decode(&path, &bytes);
            if preparation.is_none() { return error(StatusCode::BAD_REQUEST, "invalid_body"); }
        } else if path.ends_with("/template") {
            match serde_json::from_slice::<Template>(&bytes) {
                Ok(v) => saved = v.saved,
                Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body"),
            }
        } else if !matches!(serde_json::from_slice::<Value>(&bytes), Ok(Value::Object(ref v)) if v.is_empty()) {
            return error(StatusCode::BAD_REQUEST, "invalid_body");
        }
    } else if !matches!(tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 0)).await, Ok(Ok(v)) if v.is_empty()) {
        return error(StatusCode::BAD_REQUEST, "unexpected_body");
    }
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(p) => p, Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let state = s.clone();
    // Some reads expire metadata. Retain the permit through commit even if
    // the client disconnects; unknown commit triggers the reconciliation latch.
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        let action = match &preparation {
            Some(d) => d.action(&path),
            None => financial_action(&path, &method, saved),
        };
        let Some(action) = action else {
            return error(StatusCode::NOT_FOUND, "not_found");
        };
        match state.runtime.financial(&t, action).await {
            Ok(v) => Json(v).into_response(),
            Err(e) => state.bank_fail(e),
        }
    }).await {
        Ok(r) => r,
        Err(_) => {
            s.stopped.store(true, Ordering::SeqCst);
            error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required")
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    source: String,
    target: String,
    amount: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    proof: String,
}
async fn challenge_transfer(State(s): State<NativeState>, request: Request) -> Response {
    authorization(s, request, None, false).await
}
async fn confirm_transfer(State(s): State<NativeState>, Path(id): Path<String>, request: Request) -> Response {
    authorization(s, request, Some(id), false).await
}
async fn transfer(State(s): State<NativeState>, request: Request) -> Response {
    authorization(s, request, None, true).await
}
fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(name);
    let mut values = all.iter();
    let first = values.next()?.to_str().ok()?;
    if values.next().is_none() { Some(first) } else { None }
}
async fn authorization(s: NativeState, request: Request, confirm: Option<String>, execute: bool) -> Response {
    let (parts, body) = request.into_parts();
    let t = match token(&parts.headers) {
        Ok(v) => v.to_owned(),
        Err(r) => return r,
    };
    let approval = if execute {
        match single_header(&parts.headers, "x-spyder-approval") {
            Some(v) => Some(v.to_owned()),
            None => return error(StatusCode::FORBIDDEN, "approval_required"),
        }
    } else { None };
    let key = if confirm.is_none() {
        match single_header(&parts.headers, "idempotency-key") {
            Some(v) => v.to_owned(),
            None => return error(StatusCode::BAD_REQUEST, "idempotency_required"),
        }
    } else { String::new() };
    if single_header(&parts.headers, "content-type") != Some("application/json") {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
    }
    let bytes = match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 4096)).await {
        Ok(Ok(v)) => v,
        _ => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    enum Command { Challenge(Transfer), Confirm(String, Proof), Execute(Transfer, String) }
    let command = if let Some(id) = confirm {
        match serde_json::from_slice::<Proof>(&bytes) {
            Ok(p) => Command::Confirm(id, p),
            Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body"),
        }
    } else {
        let d: Transfer = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body"),
        };
        match approval { Some(id) => Command::Execute(d, id), None => Command::Challenge(d) }
    };
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let state = s.clone();
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        let result = match command {
            Command::Challenge(d) => state.runtime.challenge_transfer(&t, &d.source, &d.target, d.amount, &key).await,
            Command::Confirm(id, p) => state.runtime.confirm_transfer(&t, &id, &p.proof).await,
            Command::Execute(d, id) => state.runtime.authorized_transfer(&t, &d.source, &d.target, d.amount, &key, &id).await,
        };
        match result {
            Ok(mut v) => {
                v["sandbox"] = json!(true);
                v["real_money"] = json!(false);
                Json(v).into_response()
            }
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

// Separate native-only surface; existing v3 MFA contracts stay fail closed.
fn p2p_path(path: &str, method: &Method) -> bool {
    if method != Method::POST { return false; }
    let parts: Vec<&str> = path.split('/').collect();
    matches!(parts.as_slice(), ["", "native", "v1", "p2p", id, "authorize" | "execute"] | ["", "native", "v1", "card-challenges", id, "confirm"] if !id.is_empty())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardAuth { request_id: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardOtp { code: String }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardExecute { challenge_id: String }
async fn card_p2p(State(s): State<NativeState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let t = match token(&parts.headers) { Ok(v) => v.to_owned(), Err(r) => return r };
    if single_header(&parts.headers, "content-type") != Some("application/json") {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required");
    }
    let bytes = match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 4096)).await {
        Ok(Ok(v)) => v,
        _ => return error(StatusCode::BAD_REQUEST, "invalid_body"),
    };
    enum Command { Authorize(CardAuth), Confirm(CardOtp), Execute(CardExecute) }
    let path: Vec<&str> = parts.uri.path().split('/').collect();
    let (id, command) = match path.as_slice() {
        ["", "native", "v1", "p2p", id, "authorize"] => (*id, serde_json::from_slice(&bytes).map(Command::Authorize)),
        ["", "native", "v1", "p2p", id, "execute"] => (*id, serde_json::from_slice(&bytes).map(Command::Execute)),
        ["", "native", "v1", "card-challenges", id, "confirm"] => (*id, serde_json::from_slice(&bytes).map(Command::Confirm)),
        _ => return error(StatusCode::NOT_FOUND, "not_found"),
    };
    let id = id.to_owned();
    let command = match command { Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_body") };
    let permit = match s.slots.clone().try_acquire_owned() {
        Ok(v) => v, Err(_) => return error(StatusCode::TOO_MANY_REQUESTS, "busy"),
    };
    let state = s.clone();
    match tokio::spawn(async move {
        let _permit = permit;
        if state.stopped.load(Ordering::SeqCst) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required");
        }
        let result = match command {
            Command::Authorize(d) => state.runtime.begin_p2p_auth(&t, &id, &d.request_id).await,
            Command::Confirm(d) => state.runtime.confirm_p2p_auth(&t, &id, &d.code).await,
            Command::Execute(d) => state.runtime.execute_p2p(&t, &id, &d.challenge_id).await,
        };
        match result {
            Ok(mut v) => { v["sandbox"] = json!(true); v["real_money"] = json!(false); Json(v).into_response() },
            Err(e) => state.bank_fail(e),
        }
    }).await {
        Ok(r) => r,
        Err(_) => { s.stop(); error(StatusCode::SERVICE_UNAVAILABLE, "reconciliation_required") },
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
    let segments: Vec<&str> = path.split('/').collect();
    let approval = matches!(segments.as_slice(), ["", "native", "v1", "approvals", id, "confirm"] if !id.is_empty());
    let transfer = (matches!(path, "/native/v1/transfers" | "/native/v1/approvals") || approval)
        && request.method() == Method::POST;
    let revoke = path == "/native/v1/session/revoke" && request.method() == Method::POST;
    let recovery = matches!(path, "/v3/transfers/resolution" | "/v3/transfers/cancel")
        && request.method() == Method::POST;
    let financial = financial_action(path, request.method(), false).is_some() || preparation_path(path, request.method());
    let native_p2p = p2p_path(path, request.method());
    // Writes acquire their own permit in a detached task; reads share the
    // same bound. Liveness and static migration status need no database.
    let _read_permit =
        if !transfer && !revoke && !recovery && !financial && !native_p2p && !matches!(path, "/health/live" | "/health/migration") {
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
        && !(recovery || financial || (v3_read_path(path) && request.method() == Method::GET))
    {
        error(StatusCode::SERVICE_UNAVAILABLE, "rust_v3_parity_incomplete")
    } else if transfer || recovery || financial || native_p2p {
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
    #[test]
    fn financial_dispatch_does_not_admit_execution_or_malformed_bodies() {
        assert!(preparation_path("/v3/sandbox/autopay/mandates", &Method::POST));
        assert!(matches!(financial_action("/v3/sandbox/autopay/mandates", &Method::GET, false), Some(FinancialAction::Mandates)));
        for path in ["/v3/sandbox/movement/p2p/a/execute", "/v3/sandbox/autopay/mandates/a/approve", "/v3/sandbox/autopay/mandates/a/resume", "/v3/sandbox/payments/checkout/a/execute", "/v3/transfers"] {
            assert!(financial_action(path, &Method::POST, false).is_none());
            assert!(!preparation_path(path, &Method::POST));
        }
        assert!(financial_action("/v3/sandbox/movement/p2p//cancel", &Method::POST, false).is_none());
        assert!(Preparation::decode("/v3/sandbox/movement/p2p", br#"{"request_id":"a","source_card":"b","target_card":"c","amount":1,"execute":true}"#).is_none());
        assert!(Preparation::decode("/v3/sandbox/movement/p2p", br#"{"request_id":"a","source_card":"b","target_card":"c","amount":1.5}"#).is_none());
    }
    #[tokio::test]
    async fn exhausted_slots_reject_reads_without_database_access() {
        let runtime=NativeRuntime::local("postgresql://spyder_rust_native_ledger:test@127.0.0.1:5432/spyderpay_rust_native_runtime",[42;32]).unwrap();
        let state = NativeState::new(runtime);
        let permit = state.slots.clone().acquire_many_owned(4).await.unwrap();
        assert!(!state.maintenance_once().await.unwrap());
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
