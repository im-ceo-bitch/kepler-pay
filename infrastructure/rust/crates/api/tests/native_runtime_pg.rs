//! End-to-end test of the integrated HTTP router and v9 database, synthetic only.
use axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use spyderpay_api::native_api::{router, NativeState};
use spyderpay_storage::native_ledger::{
    security::{FixtureRole, NativeSecurity},
    service_runtime::NativeRuntime,
    TestCustomer,
};
use tower::ServiceExt;
const A: &str = "00000000-0000-4000-8000-000000000011";
const B: &str = "00000000-0000-4000-8000-000000000012";
const TRANSFER_KEY: &str = "wallet-transfer-00000000-0000-4000-8000-000000000001";
const CANCEL_KEY: &str = "wallet-transfer-00000000-0000-4000-8000-000000000002";
async fn call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_with_key(app, token, method, path, body, TRANSFER_KEY).await
}
async fn call_with_key(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    key: &str,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path);
    if !token.is_empty() {
        b = b.header("authorization", format!("Bearer {token}"));
    }
    let body = if let Some(v) = body {
        b = b
            .header("content-type", "application/json")
            .header("idempotency-key", key);
        Body::from(v.to_string())
    } else {
        Body::empty()
    };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let status = r.status();
    assert_eq!(r.headers()["cache-control"], "no-store");
    let bytes = to_bytes(r.into_body(), 1_048_576).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
#[tokio::test]
#[ignore = "requires freshly provisioned isolated native runtime database"]
async fn native_runtime_http_and_shared_ledger() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_RUNTIME_DSN").unwrap();
    let runtime = NativeRuntime::local(&dsn, [42; 32]).unwrap();
    runtime.ready().await.unwrap();
    let alice = runtime
        .issue_customer(TestCustomer::Alice, 3600)
        .await
        .unwrap();
    let bob = runtime
        .issue_customer(TestCustomer::Bob, 3600)
        .await
        .unwrap();
    let security = NativeSecurity::runtime_fixture(&dsn).unwrap();
    let maker = security
        .issue_fixture(FixtureRole::Maker, 3600)
        .await
        .unwrap();
    let reviewer = security
        .issue_fixture(FixtureRole::Reviewer, 3600)
        .await
        .unwrap();
    let app = router(NativeState::new(runtime));
    assert_eq!(
        call(&app, "", "GET", "/v3/accounts", None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, rows) = call(&app, &alice, "GET", "/v3/accounts", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rows["accounts"][0]["id"], A);
    assert_eq!(rows["accounts"][0]["balance"], 1_000_000);
    assert_eq!(
        call(&app, &bob, "GET", "/native/v1/accounts", None).await.1["accounts"][0]["id"],
        B
    );
    assert_eq!(
        call(&app, &alice, "GET", "/native/v1/cards", None).await.1["available"][0]["fixture"],
        "alice-uzcard"
    );
    assert_eq!(
        call(&app, &alice, "GET", "/native/v1/services", None)
            .await
            .1["services"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    assert_eq!(
        call(&app, &alice, "GET", "/native/v1/service-accounts", None)
            .await
            .1["accounts"],
        json!([])
    );
    let activity_path = format!("/v3/accounts/{A}/activity");
    let (status, history) = call(&app, &alice, "GET", &activity_path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["account_id"], A);
    let invoice = history["activity"].as_array().unwrap().iter()
        .find_map(|row| row["invoice_id"].as_str()).unwrap();
    let receipt_path = format!("/v3/invoices/{invoice}/receipt");
    let (status, receipt) = call(&app, &alice, "GET", &receipt_path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["state"], "refunded");
    assert_eq!(receipt["amount"], 4000);
    assert_eq!(receipt["refunded_total"], 4000);
    assert_eq!(receipt["payer_account"], A);
    assert_eq!(call(&app, &bob, "GET", &activity_path, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &bob, "GET", &receipt_path, None).await.0, StatusCode::NOT_FOUND);
    let intent = json!({"source":A,"target":B,"amount":25000,"idempotency":TRANSFER_KEY});
    assert_eq!(call(&app, &alice, "POST", "/v3/transfers/resolution", Some(intent.clone())).await.1["state"], "unresolved");
    let data = json!({"source":A,"target":B,"amount":25000});
    assert_eq!(
        call(
            &app,
            &alice,
            "POST",
            "/native/v1/transfers",
            Some(data.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for (account, suffix) in [(A, "a"), (B, "b")] {
        let review = security
            .record(
                &maker,
                account,
                "verified",
                "clear",
                "standard",
                &format!("runtime-evidence-{suffix}"),
                &format!("runtime-review-{suffix}"),
            )
            .await
            .unwrap();
        security
            .decide(
                &reviewer,
                review["id"].as_str().unwrap(),
                "approved",
                &format!("runtime-decision-{suffix}"),
            )
            .await
            .unwrap();
    }
    assert_eq!(
        call(
            &app,
            &bob,
            "POST",
            "/native/v1/transfers",
            Some(data.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_ne!(
        call(&app, &alice, "POST", "/v3/transfers", Some(data.clone()))
            .await
            .0,
        StatusCode::OK
    );
    let (status, paid) = call(
        &app,
        &alice,
        "POST",
        "/native/v1/transfers",
        Some(data.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(paid["amount"], 25000);
    let cancelled = json!({"source":A,"target":B,"amount":25000,"idempotency":CANCEL_KEY});
    assert_eq!(call(&app, &alice, "POST", "/v3/transfers/cancel", Some(cancelled.clone())).await.1["state"], "cancelled");
    assert_eq!(call_with_key(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), CANCEL_KEY).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, &alice, "POST", "/v3/transfers/resolution", Some(cancelled)).await.1["state"], "cancelled");
    assert_eq!(call(&app, &bob, "POST", "/v3/transfers/resolution", Some(intent.clone())).await.0, StatusCode::NOT_FOUND);
    let mismatch = json!({"source":A,"target":B,"amount":25001,"idempotency":TRANSFER_KEY});
    assert_eq!(call(&app, &alice, "POST", "/v3/transfers/resolution", Some(mismatch)).await.0, StatusCode::CONFLICT);
    let (status, result) = call(&app, &alice, "POST", "/v3/transfers/cancel", Some(intent.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["state"], "committed");
    assert_eq!(result["journal_id"], paid["journal_id"]);

    drop(app);
    let app = router(NativeState::new(
        NativeRuntime::local(&dsn, [42; 32]).unwrap(),
    ));
    assert_eq!(
        call(
            &app,
            &alice,
            "POST",
            "/native/v1/transfers",
            Some(data.clone())
        )
        .await
        .1,
        paid
    );
    let (status, recovered) = call(&app, &alice, "POST", "/v3/transfers/resolution", Some(intent)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recovered["journal_id"], paid["journal_id"]);
    let (_, history) = call(&app, &alice, "GET", &activity_path, None).await;
    assert!(history["activity"].as_array().unwrap().iter().any(|row| row["journal_id"] == paid["journal_id"] && row["amount"] == -25000));
    assert_eq!(
        call(&app, &bob, "GET", "/v3/accounts", None).await.1["accounts"][0]["balance"],
        125000
    );
    assert_eq!(
        call(&app, &alice, "POST", "/native/v1/session/revoke", None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&app, &alice, "POST", "/native/v1/transfers", Some(data))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}
