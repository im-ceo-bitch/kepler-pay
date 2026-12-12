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
const CARD_A: &str = "00000000-0000-4000-8000-000000000021";
const CARD_B: &str = "00000000-0000-4000-8000-000000000022";
const SERVICE: &str = "00000000-0000-4000-8000-000000000031";
const OFFER: &str = "00000000-0000-4000-8000-000000000041";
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
    call_with_approval(app, token, method, path, body, key, None).await
}
async fn call_with_approval(
    app: &Router, token: &str, method: &str, path: &str,
    body: Option<Value>, key: &str, approval: Option<&str>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(path);
    if let Some(id) = approval {
        b = b.header("x-spyder-approval", id);
    }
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
    let report = runtime.maintenance().await.unwrap();
    assert_eq!(report["deferred_due"], 0);
    assert_eq!(report["real_money"], false);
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
    let state = NativeState::new(runtime.clone());
    assert!(state.maintenance_once().await.unwrap());
    let app = router(state);
    let (status, health) = call(&app, "", "GET", "/health/migration", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health["maintenance_cycles"], 1);
    assert_eq!(health["deferred_due"], 0);
    assert_eq!(health["cutover_allowed"], false);
    assert_eq!(health["autopay_worker"], false);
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
        call(&app, &alice, "GET", "/native/v1/cards", None).await.1["cards"][0]["id"],
        CARD_A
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
            .1["accounts"][0]["id"],
        SERVICE
    );
    // v46: real synthetic reads/preparations, with all debit routes closed.
    assert_eq!(call(&app, &alice, "GET", "/v3/cards/bank", None).await.1["cards"][0]["id"], CARD_A);
    let balance = format!("/v3/sandbox/movement/cards/{CARD_A}/balance");
    assert_eq!(call(&app, &alice, "GET", &balance, None).await.1["balance"], 1_000_000);
    assert_eq!(call(&app, &bob, "GET", &balance, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, "", "GET", &balance, None).await.0, StatusCode::UNAUTHORIZED);
    let quote = json!({"request_id":"00000000-0000-4000-8000-000000000051","source_card":CARD_A,"target_card":CARD_B,"amount":10000});
    let (status, p2p) = call(&app, &alice, "POST", "/v3/sandbox/movement/p2p", Some(quote.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p2p["state"], "pending");
    assert_eq!(p2p["fee"], 50);
    assert_eq!(call(&app, &alice, "POST", "/v3/sandbox/movement/p2p", Some(quote)).await.1["id"], p2p["id"]);
    let p2p_path = format!("/v3/sandbox/movement/p2p/{}", p2p["id"].as_str().unwrap());
    assert_eq!(call(&app, &bob, "GET", &p2p_path, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "GET", &p2p_path, None).await.1["state"], "pending");
    assert_eq!(call(&app, &alice, "POST", &format!("{p2p_path}/execute"), Some(json!({"challenge_id":CARD_A}))).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(call(&app, &alice, "POST", &format!("{p2p_path}/cancel"), Some(json!({"amount":1}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, &alice, "POST", &format!("{p2p_path}/cancel"), Some(json!({}))).await.1["state"], "cancelled");
    let service = format!("/v3/sandbox/services/accounts/{SERVICE}");
    assert_eq!(call(&app, &alice, "GET", &service, None).await.1["debt"], 50000);
    assert_eq!(call(&app, &bob, "GET", &service, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &bob, "POST", &format!("{service}/template"), Some(json!({"saved":true}))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "POST", &format!("{service}/template"), Some(json!({"saved":"true"}))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(call(&app, &alice, "POST", &format!("{service}/template"), Some(json!({"saved":true}))).await.1["saved"], true);
    let bill = json!({"request_id":"00000000-0000-4000-8000-000000000052","amount":50000});
    let (status, offer) = call(&app, &alice, "POST", &format!("{service}/invoice"), Some(bill)).await;
    assert_eq!(status, StatusCode::OK);
    let preview = format!("/v3/sandbox/payments/invoices/{}/preview", offer["id"].as_str().unwrap());
    assert_eq!(call(&app, &bob, "GET", &preview, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "GET", &preview, None).await.1["amount"], 50000);
    let checkout = json!({"request_id":"00000000-0000-4000-8000-000000000053","invoice_id":offer["id"],"card_id":CARD_A,"expected_merchant":"payment-fixture-merchant","expected_amount":50000});
    let mut stolen = checkout.clone();
    stolen["card_id"] = json!(CARD_B);
    assert_eq!(call(&app, &bob, "POST", "/v3/sandbox/payments/checkout", Some(stolen)).await.0, StatusCode::NOT_FOUND);
    let (status, payment) = call(&app, &alice, "POST", "/v3/sandbox/payments/checkout", Some(checkout)).await;
    assert_eq!(status, StatusCode::OK);
    let pay_path = format!("/v3/sandbox/payments/checkout/{}", payment["id"].as_str().unwrap());
    assert_eq!(call(&app, &alice, "GET", &pay_path, None).await.1["state"], "pending");
    assert_eq!(call(&app, &alice, "GET", &format!("{pay_path}/receipt"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "POST", &format!("{pay_path}/execute"), Some(json!({"challenge_id":CARD_A}))).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(call(&app, &alice, "POST", &format!("{pay_path}/cancel"), Some(json!({}))).await.1["state"], "cancelled");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let mandate = json!({"request_id":"00000000-0000-4000-8000-000000000054","offer_id":OFFER,"card_id":CARD_A,"expected_merchant":"payment-fixture-merchant","expected_amount":1000,"cadence":"daily","first_due":now+600,"ends":now+86400,"max_runs":1});
    let (status, recurring) = call(&app, &alice, "POST", "/v3/sandbox/autopay/mandates", Some(mandate)).await;
    assert_eq!(status, StatusCode::OK);
    let mid = recurring["id"].as_str().unwrap();
    let mandate_path = format!("/v3/sandbox/autopay/mandates/{mid}");
    assert_eq!(call(&app, &alice, "GET", "/v3/sandbox/autopay/mandates", None).await.1["mandates"][0]["id"], mid);
    assert_eq!(call(&app, &bob, "GET", &mandate_path, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "GET", &format!("/v3/sandbox/payments/checkout/{mid}"), None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "GET", &format!("{mandate_path}/history"), None).await.1["runs"], json!([]));
    for command in ["approve", "resume"] {
        assert_eq!(call(&app, &alice, "POST", &format!("{mandate_path}/{command}"), Some(json!({}))).await.0, StatusCode::SERVICE_UNAVAILABLE);
    }
    assert_eq!(call(&app, &alice, "POST", &format!("{mandate_path}/pause"), Some(json!({}))).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&app, &alice, "POST", &format!("{mandate_path}/cancel"), Some(json!({}))).await.1["state"], "cancelled");
    assert_eq!(call(&app, &alice, "GET", &balance, None).await.1["balance"], 1_000_000);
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
    assert_eq!(call(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone())).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, &bob, "POST", "/native/v1/approvals", Some(data.clone())).await.0, StatusCode::FORBIDDEN);
    let (status, challenge) = call(&app, &alice, "POST", "/native/v1/approvals", Some(data.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(challenge["state"], "operator_proof_required");
    assert_eq!(challenge["details"]["amount"], 25000);
    let id = challenge["approval_id"].as_str().unwrap();
    let confirm_path = format!("/native/v1/approvals/{id}/confirm");
    assert_eq!(call(&app, &alice, "POST", "/native/v1/approvals", Some(data.clone())).await.1["approval_id"], id);
    assert_eq!(call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), TRANSFER_KEY, Some(id)).await.0, StatusCode::FORBIDDEN);
    assert!(runtime.issue_transfer_proof(id, A, B, 25001, TRANSFER_KEY).await.is_err());
    let proof = runtime.issue_transfer_proof(id, A, B, 25000, TRANSFER_KEY).await.unwrap();
    assert!(runtime.issue_transfer_proof(id, A, B, 25000, TRANSFER_KEY).await.is_err());
    let proof_body = json!({"proof":proof});
    assert_eq!(call(&app, &alice, "POST", &confirm_path, Some(json!({"proof":"0".repeat(64)}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, &bob, "POST", &confirm_path, Some(proof_body.clone())).await.0, StatusCode::FORBIDDEN);
    let other_alice = runtime.issue_customer(TestCustomer::Alice, 3600).await.unwrap();
    assert_eq!(call(&app, &other_alice, "POST", &confirm_path, Some(proof_body.clone())).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, &alice, "POST", &confirm_path, Some(proof_body.clone())).await.1["state"], "confirmed");
    assert_eq!(call(&app, &alice, "POST", &confirm_path, Some(proof_body)).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(json!({"source":A,"target":B,"amount":25001})), TRANSFER_KEY, Some(id)).await.0, StatusCode::FORBIDDEN);
    let (one, two) = tokio::join!(
        call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), TRANSFER_KEY, Some(id)),
        call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), TRANSFER_KEY, Some(id))
    );
    let paid = if one.0 == StatusCode::OK { assert_eq!(two.0, StatusCode::FORBIDDEN); one.1 } else { assert_eq!(one.0, StatusCode::FORBIDDEN); assert_eq!(two.0, StatusCode::OK); two.1 };
    assert_eq!(paid["amount"], 25000);
    let (_, cancel_challenge) = call_with_key(&app, &alice, "POST", "/native/v1/approvals", Some(data.clone()), CANCEL_KEY).await;
    let cancel_id = cancel_challenge["approval_id"].as_str().unwrap();
    let proof = runtime.issue_transfer_proof(cancel_id, A, B, 25000, CANCEL_KEY).await.unwrap();
    let path = format!("/native/v1/approvals/{cancel_id}/confirm");
    assert_eq!(call(&app, &alice, "POST", &path, Some(json!({"proof":proof}))).await.0, StatusCode::OK);
    let cancelled = json!({"source":A,"target":B,"amount":25000,"idempotency":CANCEL_KEY});
    assert_eq!(call(&app, &alice, "POST", "/v3/transfers/cancel", Some(cancelled.clone())).await.1["state"], "cancelled");
    assert_eq!(call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), CANCEL_KEY, Some(cancel_id)).await.0, StatusCode::CONFLICT);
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
    assert_eq!(call_with_approval(&app, &alice, "POST", "/native/v1/transfers", Some(data.clone()), TRANSFER_KEY, Some(id)).await.0, StatusCode::FORBIDDEN);
    let (status, recovered) = call(&app, &alice, "POST", "/v3/transfers/resolution", Some(intent)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recovered["journal_id"], paid["journal_id"]);
    let (_, history) = call(&app, &alice, "GET", &activity_path, None).await;
    assert!(history["activity"].as_array().unwrap().iter().any(|row| row["journal_id"] == paid["journal_id"] && row["amount"] == -25000));
    assert_eq!(
        call(&app, &bob, "GET", "/v3/accounts", None).await.1["accounts"][0]["balance"],
        125000
    );
    // v48: a synthetic card transfer needs an operator-reviewed OTP and
    // transaction-local session/KYC checks. A replay never posts twice.
    let quote = json!({"request_id":"00000000-0000-4000-8000-000000000061","source_card":CARD_A,"target_card":CARD_B,"amount":10000});
    let (status, op) = call(&app, &alice, "POST", "/v3/sandbox/movement/p2p", Some(quote)).await;
    assert_eq!(status, StatusCode::OK);
    let op_id = op["id"].as_str().unwrap();
    let auth_path = format!("/native/v1/p2p/{op_id}/authorize");
    let exec_path = format!("/native/v1/p2p/{op_id}/execute");
    let auth = json!({"request_id":"00000000-0000-4000-8000-000000000062"});
    assert_eq!(call(&app, &bob, "POST", &auth_path, Some(auth.clone())).await.0, StatusCode::NOT_FOUND);
    let (status, otp) = call(&app, &alice, "POST", &auth_path, Some(auth.clone())).await;
    assert_eq!(status, StatusCode::OK);
    let cid = otp["challenge_id"].as_str().unwrap();
    assert_eq!(otp["amount"], 10050);
    assert_eq!(call(&app, &alice, "POST", &auth_path, Some(auth)).await.1["challenge_id"], cid);
    let execute = json!({"challenge_id":cid});
    assert_eq!(call(&app, &alice, "POST", &exec_path, Some(execute.clone())).await.0, StatusCode::FORBIDDEN);
    assert!(runtime.issue_p2p_code(cid, CARD_A, CARD_B, 10000).await.is_err());
    assert!(runtime.issue_p2p_code(cid, CARD_B, CARD_A, 10050).await.is_err());
    let code = runtime.issue_p2p_code(cid, CARD_A, CARD_B, 10050).await.unwrap();
    let confirm = format!("/native/v1/card-challenges/{cid}/confirm");
    let wrong = if code == "000000" { "000001" } else { "000000" };
    assert_eq!(call(&app, &alice, "POST", &confirm, Some(json!({"code":wrong}))).await.1["attempts_remaining"], 4);
    assert_eq!(call(&app, &bob, "POST", &confirm, Some(json!({"code":code}))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, &alice, "POST", &confirm, Some(json!({"code":code}))).await.1["state"], "verified");
    assert_eq!(call(&app, &other_alice, "POST", &exec_path, Some(execute.clone())).await.0, StatusCode::NOT_FOUND);
    let (first, second) = tokio::join!(
        call(&app, &alice, "POST", &exec_path, Some(execute.clone())),
        call(&app, &alice, "POST", &exec_path, Some(execute.clone()))
    );
    for (status, result) in [first, second] {
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["state"], "settled");
        assert_eq!(result["total"], 10050);
    }
    let restarted = router(NativeState::new(NativeRuntime::local(&dsn, [42; 32]).unwrap()));
    assert_eq!(call(&restarted, &alice, "POST", &exec_path, Some(execute)).await.1["state"], "settled");
    assert_eq!(call(&restarted, &alice, "GET", &balance, None).await.1["balance"], 964950);
    assert_eq!(call(&restarted, &bob, "GET", "/v3/accounts", None).await.1["accounts"][0]["balance"], 135000);
    runtime.maintenance().await.unwrap();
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
