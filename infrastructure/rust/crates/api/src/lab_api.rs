//! T03 loopback-only synthetic API. Not OIDC or a public /v3 replacement.
use crate::lab_security::{AuthError, Sessions};
use axum::{
    body::{to_bytes, Body},
    extract::{rejection::JsonRejection, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use spyderpay_domain::cards_payments::{
    recurring_business::{Cadence, Category, Terms, CATALOG},
    security::Anchor,
    CardLab, Fault, Scope,
};
use spyderpay_storage::runtime::{RuntimeError, RuntimeStore};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Mutex, Semaphore};

#[derive(Clone)]
pub struct LabState {
    store: RuntimeStore,
    key: [u8; 32],
    head: Arc<Mutex<Option<Anchor>>>,
    sessions: Sessions,
    inflight: Arc<Semaphore>,
    mutations: Arc<Semaphore>,
}

pub fn parse_hex(s: &str) -> Result<[u8; 32], &'static str> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid_hex");
    }
    let mut out = [0u8; 32];
    for (i, v) in out.iter_mut().enumerate() {
        *v = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| "invalid_hex")?;
    }
    Ok(out)
}
pub fn now() -> Result<i64, &'static str> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "clock_error")?
        .as_secs()
        .try_into()
        .map_err(|_| "clock_error")
}
pub fn report_anchor(a: Anchor) {
    let hex: String = a
        .digest
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<Vec<_>>()
        .join("");
    // Trusted local operator console only. Never log keys, tokens, bodies or OTP.
    eprintln!("LAB_ANCHOR {} {}", a.generation, hex);
}
impl LabState {
    pub async fn open(
        store: RuntimeStore,
        key: [u8; 32],
        anchor: Anchor,
        tokens: [[u8; 32]; 3],
        expires: i64,
    ) -> Result<Self, &'static str> {
        let sessions = Sessions::new(key, tokens, expires)?;
        store
            .load(&key, anchor)
            .await
            .map_err(|_| "lab_state_unavailable")?;
        Ok(Self {
            store,
            key,
            head: Arc::new(Mutex::new(Some(anchor))),
            sessions,
            inflight: Arc::new(Semaphore::new(8)),
            mutations: Arc::new(Semaphore::new(8)),
        })
    }
    fn authenticate(&self, headers: &HeaderMap) -> Option<Scope> {
        self.sessions.scope(headers)
    }
}

/// Trusted in-process scheduler. No HTTP endpoint or customer-controlled clock.
/// Membership is explicitly synthetic, never a claim of real KYC approval.
pub async fn worker_once(s: &LabState) -> Result<usize, &'static str> {
    let mut guard = s.head.lock().await;
    let a = guard.take().ok_or("lab_stopped")?;
    let t = now()?;
    match s.store.tick(&s.key, a, t, |_| true).await {
        Ok((next, rows)) => {
            if next != a {
                report_anchor(next);
            }
            *guard = Some(next);
            Ok(rows.len())
        }
        Err(_) => Err("worker_stopped_reconcile_required"),
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    Cards,
    Balance { card: String },
    Challenge { id: String },
    Operation { id: String },
    Activity,
    Invoice { id: String },
    PaymentLink { id: String },
    Receipt { id: String },
    Catalog,
    Service { id: String },
    ServiceAccounts,
    SavedServices,
    Offer { id: String },
    Mandate { id: String },
    Mandates,
    MandateHistory { id: String },
    Report { desk: String },
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Write {
    Link {
        request_id: String,
        fixture: String,
    },
    Confirm {
        challenge: String,
        code: String,
    },
    CancelChallenge {
        challenge: String,
    },
    Primary {
        card: String,
    },
    Revoke {
        card: String,
    },
    PrepareTransfer {
        request_id: String,
        source: String,
        target: String,
        amount: i64,
    },
    PreparePayment {
        request_id: String,
        source: String,
        invoice: String,
        merchant: String,
        amount: i64,
    },
    Authenticate {
        request_id: String,
        operation: String,
    },
    Execute {
        operation: String,
        challenge: String,
    },
    CancelOperation {
        operation: String,
    },
    CreateInvoice {
        request_id: String,
        amount: i64,
        ttl: i64,
    },
    CancelInvoice {
        invoice: String,
    },
    Refund {
        invoice: String,
        request_id: String,
        amount: i64,
    },
    ServiceInvoice {
        id: String,
        request_id: String,
        amount: i64,
    },
    SaveService {
        id: String,
        saved: bool,
    },
    ProvisionService {
        owner: String,
        category: Category,
    },
    BillService {
        id: String,
        request_id: String,
        amount: i64,
    },
    Offer {
        request_id: String,
        amount: i64,
        cadence: Cadence,
        service: Option<String>,
    },
    PrepareMandate {
        request_id: String,
        terms: Terms,
    },
    MandateAuth {
        request_id: String,
        id: String,
    },
    ApproveMandate {
        id: String,
        challenge: String,
    },
    PauseMandate {
        id: String,
    },
    ResumeMandate {
        id: String,
    },
    CancelMandate {
        id: String,
    },
    BusinessProfile {
        name: String,
    },
    CreateStore {
        name: String,
    },
    CreateDesk {
        store: String,
        name: String,
    },
    EnableDesk {
        desk: String,
        enabled: bool,
    },
}
// Role permissions are enforced at the boundary as well as in domain methods.
fn read_allowed(p: &Scope, q: &Read) -> bool {
    let merchant = p.owner == "virtual-merchant";
    match q {
        Read::Invoice { .. } | Read::Catalog | Read::Service { .. } | Read::Offer { .. } => true,
        Read::Report { .. } | Read::PaymentLink { .. } => merchant,
        Read::Cards
        | Read::Balance { .. }
        | Read::Challenge { .. }
        | Read::Operation { .. }
        | Read::Activity
        | Read::Receipt { .. }
        | Read::ServiceAccounts
        | Read::SavedServices
        | Read::Mandate { .. }
        | Read::Mandates
        | Read::MandateHistory { .. } => !merchant,
    }
}
fn write_allowed(p: &Scope, q: &Write) -> bool {
    let merchant = p.owner == "virtual-merchant";
    match q {
        Write::CreateInvoice { .. }
        | Write::CancelInvoice { .. }
        | Write::Refund { .. }
        | Write::ProvisionService { .. }
        | Write::BillService { .. }
        | Write::Offer { .. }
        | Write::BusinessProfile { .. }
        | Write::CreateStore { .. }
        | Write::CreateDesk { .. }
        | Write::EnableDesk { .. } => merchant,
        Write::Link { .. }
        | Write::Confirm { .. }
        | Write::CancelChallenge { .. }
        | Write::Primary { .. }
        | Write::Revoke { .. }
        | Write::PrepareTransfer { .. }
        | Write::PreparePayment { .. }
        | Write::Authenticate { .. }
        | Write::Execute { .. }
        | Write::CancelOperation { .. }
        | Write::ServiceInvoice { .. }
        | Write::SaveService { .. }
        | Write::PrepareMandate { .. }
        | Write::MandateAuth { .. }
        | Write::ApproveMandate { .. }
        | Write::PauseMandate { .. }
        | Write::ResumeMandate { .. }
        | Write::CancelMandate { .. } => !merchant,
    }
}
fn value<T: serde::Serialize>(v: T) -> Result<Value, Fault> {
    serde_json::to_value(v).map_err(|_| Fault::Internal)
}
fn read(l: &CardLab, p: &Scope, q: Read) -> Result<Value, Fault> {
    match q {
        Read::Cards => value(l.cards(p)?),
        Read::Balance { card } => value(l.card_balance(p, &card)?),
        Read::Challenge { id } => value(l.challenge(p, &id)?),
        Read::Operation { id } => value(l.operation(p, &id)?),
        Read::Activity => value(l.activity(p)?),
        Read::Invoice { id } => value(l.invoice(p, &id)?),
        Read::PaymentLink { id } => value(l.payment_link(p, &id)?),
        Read::Receipt { id } => value(l.receipt(p, &id)?),
        Read::Service { id } => value(l.service_account(p, &id)?),
        Read::Catalog => value(CATALOG),
        Read::ServiceAccounts => value(l.service_accounts(p)?),
        Read::Offer { id } => value(l.recurring_offer(p, &id)?),
        Read::SavedServices => value(l.saved_services(p)?),
        Read::Mandates => value(l.mandates(p)?),
        Read::Mandate { id } => value(l.mandate(p, &id)?),
        Read::MandateHistory { id } => value(l.mandate_history(p, &id)?),
        Read::Report { desk } => value(l.business_report(p, &desk)?),
    }
}
fn write(l: &mut CardLab, p: &Scope, q: Write) -> Result<Value, Fault> {
    match q {
        Write::Link {
            request_id,
            fixture,
        } => value(l.begin_link(p, &request_id, &fixture)?),
        Write::Confirm { challenge, code } => value(l.confirm(p, &challenge, &code)?),
        Write::CancelChallenge { challenge } => value(l.cancel_challenge(p, &challenge)?),
        Write::Primary { card } => {
            l.primary(p, &card)?;
            Ok(json!({"updated":true}))
        }
        Write::Revoke { card } => {
            l.revoke(p, &card)?;
            Ok(json!({"revoked":true}))
        }
        Write::PrepareTransfer {
            request_id,
            source,
            target,
            amount,
        } => value(l.prepare_transfer(p, &request_id, &source, &target, amount)?),
        Write::PreparePayment {
            request_id,
            source,
            invoice,
            merchant,
            amount,
        } => value(l.prepare_payment(p, &request_id, &source, &invoice, &merchant, amount)?),
        Write::Authenticate {
            request_id,
            operation,
        } => value(l.begin_auth(p, &request_id, &operation)?),
        Write::Execute {
            operation,
            challenge,
        } => value(l.execute(p, &operation, &challenge)?),
        Write::CancelOperation { operation } => value(l.cancel_operation(p, &operation)?),
        Write::CreateInvoice {
            request_id,
            amount,
            ttl,
        } => value(l.create_invoice(p, &request_id, amount, ttl)?),
        Write::CancelInvoice { invoice } => value(l.cancel_invoice(p, &invoice)?),
        Write::Refund {
            invoice,
            request_id,
            amount,
        } => value(l.refund(p, &invoice, &request_id, amount)?),
        Write::ServiceInvoice {
            id,
            request_id,
            amount,
        } => value(l.service_invoice(p, &id, &request_id, amount)?),
        Write::SaveService { id, saved } => value(l.save_service(p, &id, saved)?),
        Write::ProvisionService { owner, category } => {
            value(l.provision_service(p, &owner, category)?)
        }
        Write::BillService {
            id,
            request_id,
            amount,
        } => value(l.bill_service(p, &id, &request_id, amount)?),
        Write::Offer {
            request_id,
            amount,
            cadence,
            service,
        } => value(l.offer(p, &request_id, amount, cadence, service.as_deref())?),
        Write::PrepareMandate { request_id, terms } => {
            value(l.prepare_mandate(p, &request_id, terms)?)
        }
        Write::MandateAuth { request_id, id } => {
            value(l.begin_mandate_auth(p, &request_id, &id)?)
        }
        Write::ApproveMandate { id, challenge } => value(l.approve_mandate(p, &id, &challenge)?),
        Write::PauseMandate { id } => value(l.pause_mandate(p, &id)?),
        Write::ResumeMandate { id } => value(l.resume_mandate(p, &id)?),
        Write::CancelMandate { id } => value(l.cancel_mandate(p, &id)?),
        Write::BusinessProfile { name } => {
            l.business_profile(p, &name)?;
            Ok(json!({"updated":true}))
        }
        Write::CreateStore { name } => value(l.create_store(p, &name)?),
        Write::CreateDesk { store, name } => value(l.create_desk(p, &store, &name)?),
        Write::EnableDesk { desk, enabled } => {
            l.enable_desk(p, &desk, enabled)?;
            Ok(json!({"updated":true}))
        }
    }
}
fn reply(status: StatusCode, v: Value) -> Response {
    (status, Json(v)).into_response()
}
fn error(status: StatusCode, code: &str) -> Response {
    reply(
        status,
        json!({"error":code,"sandbox":true,"real_money":false}),
    )
}
fn fault(e: Fault) -> Response {
    let (status, code) = match e {
        Fault::Invalid => (StatusCode::BAD_REQUEST, "invalid"),
        Fault::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
        Fault::Missing => (StatusCode::NOT_FOUND, "not_found"),
        Fault::Conflict => (StatusCode::CONFLICT, "conflict"),
        Fault::Expired => (StatusCode::GONE, "expired"),
        Fault::Locked => (StatusCode::FORBIDDEN, "locked"),
        Fault::IncorrectCode => (StatusCode::UNPROCESSABLE_ENTITY, "incorrect_code"),
        Fault::RateLimit => (StatusCode::TOO_MANY_REQUESTS, "rate_limit"),
        Fault::InsufficientFunds => (StatusCode::CONFLICT, "insufficient_funds"),
        Fault::Limit => (StatusCode::CONFLICT, "limit"),
        Fault::Capacity | Fault::Internal => (StatusCode::SERVICE_UNAVAILABLE, "lab_unavailable"),
    };
    error(status, code)
}
fn success(v: Value) -> Response {
    reply(
        StatusCode::OK,
        json!({"data":v,"sandbox":true,"real_money":false,"currency":"UZS","ledger":"rust_virtual_bank"}),
    )
}
fn stopped() -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "lab_stopped_reconcile_required",
    )
}
async fn query(
    State(s): State<LabState>,
    headers: HeaderMap,
    body: Result<Json<Read>, JsonRejection>,
) -> Response {
    let Some(p) = s.authenticate(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let Ok(Json(q)) = body else {
        return error(StatusCode::BAD_REQUEST, "invalid_json");
    };
    if !read_allowed(&p, &q) {
        return fault(Fault::Forbidden);
    }
    let mut guard = s.head.lock().await;
    let Some(a) = *guard else { return stopped() };
    if !s.sessions.active() {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let Ok(mut l) = s.store.load(&s.key, a).await else {
        *guard = None;
        return stopped();
    };
    let Ok(t) = now() else { return stopped() };
    if l.advance(t).is_err() {
        *guard = None;
        return stopped();
    }
    match read(&l, &p, q) {
        Ok(v) => success(v),
        Err(e) => fault(e),
    }
}
async fn command(
    State(s): State<LabState>,
    headers: HeaderMap,
    body: Result<Json<Write>, JsonRejection>,
) -> Response {
    let Some(p) = s.authenticate(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    let Ok(Json(q)) = body else {
        return error(StatusCode::BAD_REQUEST, "invalid_json");
    };
    if !write_allowed(&p, &q) {
        return fault(Fault::Forbidden);
    }
    let Ok(permit) = s.mutations.clone().try_acquire_owned() else {
        return error(StatusCode::TOO_MANY_REQUESTS, "busy");
    };
    // Do not abandon an in-flight database commit on client disconnect.
    match tokio::spawn(async move {
        let _permit = permit; // held even if the HTTP caller disconnects
        let mut guard = s.head.lock().await;
        if !s.sessions.active() {
            return error(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        let Some(a) = guard.take() else {
            return stopped();
        };
        let Ok(t) = now() else { return stopped() };
        let is_confirm = matches!(&q, Write::Confirm { .. });
        let is_settlement = matches!(&q, Write::Execute { .. } | Write::Refund { .. });
        let result = s
            .store
            .mutate_lab(&s.key, a, |l| {
                l.advance(t)?;
                match write(l, &p, q) {
                    Ok(v) => Ok(Ok(v)),
                    // Failed OTP attempts must survive. Do not commit unrelated partial errors.
                    Err(e @ (Fault::IncorrectCode | Fault::Locked)) if is_confirm => Ok(Err(e)),
                    // The security gate records a denied settlement before changing balances.
                    Err(Fault::Locked) if is_settlement => Ok(Err(Fault::Locked)),
                    Err(e) => Err(e),
                }
            })
            .await;
        match result {
            Ok((next, r)) => {
                report_anchor(next);
                *guard = Some(next);
                match r {
                    Ok(v) => success(v),
                    Err(e) => fault(e),
                }
            }
            Err(RuntimeError::Domain(e)) if e != Fault::Internal && e != Fault::Capacity => {
                *guard = Some(a);
                fault(e)
            }
            Err(_) => stopped(), // unknown commit, stale anchor, corruption: no blind retry
        }
    })
    .await
    {
        Ok(r) => r,
        Err(_) => stopped(),
    }
}
async fn boundary(State(s): State<LabState>, request: Request, next: Next) -> Response {
    let mut response = if request.uri().query().is_some()
        || !matches!(request.uri().path(), "/lab/v1/query" | "/lab/v1/command")
    {
        error(StatusCode::BAD_REQUEST, "invalid_target")
    } else if request.method() != axum::http::Method::POST {
        error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed")
    } else if s.authenticate(request.headers()).is_none() {
        error(StatusCode::UNAUTHORIZED, "unauthorized")
    } else if request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/json")
    {
        error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "json_required")
    } else {
        match s.sessions.admit(request.headers()) {
            Err(AuthError::Unauthorized) => error(StatusCode::UNAUTHORIZED, "unauthorized"),
            Err(AuthError::Limited) => error(StatusCode::TOO_MANY_REQUESTS, "rate_limit"),
            Err(AuthError::Unavailable) => stopped(),
            Ok(()) => match s.inflight.clone().try_acquire_owned() {
                Err(_) => error(StatusCode::TOO_MANY_REQUESTS, "busy"),
                Ok(_permit) => {
                    let (parts, body) = request.into_parts();
                    match tokio::time::timeout(Duration::from_secs(2), to_bytes(body, 16 * 1024))
                        .await
                    {
                        Ok(Ok(bytes)) => {
                            next.run(Request::from_parts(parts, Body::from(bytes)))
                                .await
                        }
                        _ => error(StatusCode::BAD_REQUEST, "invalid_body"),
                    }
                }
            },
        }
    };
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("referrer-policy", "no-referrer".parse().unwrap());
    h.insert("x-frame-options", "DENY".parse().unwrap());
    response
}
/// Only the dedicated loopback fixture executable may serve this router.
pub fn router(s: LabState) -> Router {
    Router::new()
        .route("/lab/v1/query", post(query))
        .route("/lab/v1/command", post(command))
        .fallback(|| async { error(StatusCode::NOT_FOUND, "not_found") })
        .layer(middleware::from_fn_with_state(s.clone(), boundary))
        .with_state(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_actions_and_no_operator_or_issuer_route() {
        for body in [
            r#"{"action":"issuer_code","id":"x"}"#,
            r#"{"action":"worker_tick"}"#,
            r#"{"action":"cards","owner":"virtual-bob"}"#,
        ] {
            assert!(serde_json::from_str::<Read>(body).is_err());
            assert!(serde_json::from_str::<Write>(body).is_err());
        }
        assert!(serde_json::from_str::<Write>(
            r#"{"action":"link","request_id":"link-test-0001","fixture":"virtual-card-alice"}"#
        )
        .is_ok());
        assert!(
            parse_hex("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_ok()
        );
        assert!(parse_hex("é").is_err());
    }
    #[tokio::test]
    async fn boundary_rejects_before_touching_storage() {
        use tower::ServiceExt;
        let state = LabState {
            store: RuntimeStore::local(
                "postgres://spyder_rust_runtime@127.0.0.1:1/spyderpay_rust_runtime",
            )
            .unwrap(),
            key: [9; 32],
            head: Arc::new(Mutex::new(None)),
            sessions: Sessions::new([9; 32], [[1; 32], [2; 32], [3; 32]], now().unwrap() + 600)
                .unwrap(),
            inflight: Arc::new(Semaphore::new(8)),
            mutations: Arc::new(Semaphore::new(8)),
        };
        let app = router(state);
        let merchant = format!("Bearer {}", "03".repeat(32));
        let token = format!("Bearer {}", "01".repeat(32));
        for (path, method, auth, body, want) in [
            ("/lab/v1/query", "POST", None, "{}", 401),
            ("/lab/v1/query", "POST", Some(token.as_str()), "{", 400),
            (
                "/lab/v1/query",
                "POST",
                Some(token.as_str()),
                r#"{"action":"cards","owner":"virtual-bob"}"#,
                400,
            ),
            (
                "/lab/v1/query",
                "POST",
                Some(token.as_str()),
                r#"{"action":"cards"}"#,
                503,
            ),
            (
                "/lab/v1/query",
                "POST",
                Some(merchant.as_str()),
                r#"{"action":"cards"}"#,
                403,
            ),
            (
                "/lab/v1/command",
                "POST",
                Some(token.as_str()),
                r#"{"action":"create_invoice","request_id":"example-12345","amount":100,"ttl":900}"#,
                403,
            ),
            ("/lab/v1/query?x=1", "POST", Some(token.as_str()), "{}", 400),
            ("/v3/transfers", "POST", Some(token.as_str()), "{}", 400),
            ("/lab/v1/query", "GET", Some(token.as_str()), "{}", 405),
        ] {
            let mut r = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json");
            if let Some(t) = auth {
                r = r.header("authorization", t);
            }
            let result = app
                .clone()
                .oneshot(r.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(result.status().as_u16(), want);
            assert_eq!(result.headers()["cache-control"], "no-store");
        }
    }
    #[test]
    fn discovery_is_customer_scoped() {
        let mut l = CardLab::new(1_800_000_000).unwrap();
        let scope = |owner: &str| Scope {
            tenant: "tenant-rust-lab".into(),
            owner: owner.into(),
            session: "lab-session".into(),
        };
        let alice = scope("virtual-alice");
        let bob = scope("virtual-bob");
        let shop = scope("virtual-merchant");
        let a = l
            .provision_service(&shop, &alice.owner, Category::Internet)
            .unwrap();
        let o = l
            .offer(
                &shop,
                "offer-test-001",
                120_000,
                Cadence::Monthly,
                Some(&a.id),
            )
            .unwrap();
        assert_eq!(
            read(&l, &alice, Read::ServiceAccounts)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(read(&l, &bob, Read::ServiceAccounts).unwrap(), json!([]));
        assert_eq!(
            read(&l, &bob, Read::Offer { id: o.id.clone() }),
            Err(Fault::Missing)
        );
        assert_eq!(
            read(&l, &alice, Read::Offer { id: o.id }).unwrap()["amount"],
            json!(120_000)
        );
        assert_eq!(read(&l, &alice, Read::Mandates).unwrap(), json!([]));
    }
    #[test]
    fn scope_and_payment_dispatch() {
        let mut l = CardLab::new(1_800_000_000).unwrap();
        let scope = |owner: &str| Scope {
            tenant: "tenant-rust-lab".into(),
            owner: owner.into(),
            session: "lab-session".into(),
        };
        let alice = scope("virtual-alice");
        let bob = scope("virtual-bob");
        let shop = scope("virtual-merchant");
        let ch = write(
            &mut l,
            &alice,
            Write::Link {
                request_id: "test-link-0001".into(),
                fixture: "virtual-card-alice".into(),
            },
        )
        .unwrap();
        let id = ch["id"].as_str().unwrap().to_owned();
        let code = l.issuer_code(&id).unwrap();
        let card = ch["card_id"].as_str().unwrap().to_owned();
        assert_eq!(
            write(
                &mut l,
                &bob,
                Write::Confirm {
                    challenge: id.clone(),
                    code: code.clone()
                }
            ),
            Err(Fault::Missing)
        );
        write(
            &mut l,
            &alice,
            Write::Confirm {
                challenge: id,
                code,
            },
        )
        .unwrap();
        assert_eq!(
            read(&l, &alice, Read::Balance { card: card.clone() }).unwrap(),
            json!(3_500_000)
        );
        assert_eq!(
            read(&l, &bob, Read::Balance { card: card.clone() }),
            Err(Fault::Missing)
        );
        let invoice = write(
            &mut l,
            &shop,
            Write::CreateInvoice {
                request_id: "test-invoice-001".into(),
                amount: 150_000,
                ttl: 900,
            },
        )
        .unwrap();
        let invoice = invoice["id"].as_str().unwrap().to_owned();
        let op = write(
            &mut l,
            &alice,
            Write::PreparePayment {
                request_id: "test-payment-001".into(),
                source: card.clone(),
                invoice,
                merchant: "virtual-merchant".into(),
                amount: 150_000,
            },
        )
        .unwrap();
        let op = op["id"].as_str().unwrap().to_owned();
        let auth = write(
            &mut l,
            &alice,
            Write::Authenticate {
                request_id: "test-auth-0001".into(),
                operation: op.clone(),
            },
        )
        .unwrap();
        let auth = auth["id"].as_str().unwrap().to_owned();
        let code = l.issuer_code(&auth).unwrap();
        write(
            &mut l,
            &alice,
            Write::Confirm {
                challenge: auth.clone(),
                code,
            },
        )
        .unwrap();
        for _ in 0..2 {
            assert_eq!(
                write(
                    &mut l,
                    &alice,
                    Write::Execute {
                        operation: op.clone(),
                        challenge: auth.clone()
                    }
                )
                .unwrap()["state"],
                json!("Paid")
            );
        }
        assert_eq!(
            read(&l, &alice, Read::Balance { card }).unwrap(),
            json!(3_350_000)
        );
    }
}
