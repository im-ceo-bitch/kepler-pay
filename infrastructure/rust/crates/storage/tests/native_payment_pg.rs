use serde_json::Value;
use spyderpay_storage::native_ledger::{
    bank::{payment::NativePayment, BankError, BankScope},
    TestCustomer,
};
fn req(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
fn id(v: &Value) -> &str {
    v["id"].as_str().unwrap()
}
const MERCHANT: &str = "payment-fixture-merchant";
async fn link(p: &NativePayment, s: &BankScope, fixture: &str, n: u32) -> String {
    let v = p.bank().begin_link(s, &req(n), fixture).await.unwrap();
    let ch = v["challenge_id"].as_str().unwrap();
    let code = p.bank().issuer_code(ch).await.unwrap();
    p.bank().confirm(s, ch, &code).await.unwrap();
    v["card_id"].as_str().unwrap().into()
}
#[tokio::test]
async fn wrong_db_and_key_are_refused() {
    assert!(NativePayment::local(
        "postgresql://spyder_rust_native_ledger@127.0.0.1/spyderpay_rust_native_bank",
        [42; 32]
    )
    .is_err());
    assert!(NativePayment::local(
        "postgresql://spyder_rust_native_ledger@127.0.0.1/spyderpay_rust_native_payment",
        [0; 32]
    )
    .is_err());
}
#[tokio::test]
#[ignore = "requires freshly seeded native payment DB; waits for real PostgreSQL due time"]
async fn native_payment_refund_and_autopay() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_PAYMENT_DSN").unwrap();
    let p = NativePayment::local(&dsn, [42; 32]).unwrap();
    let a = BankScope::fixture(TestCustomer::Alice, "alice-session-pay").unwrap();
    let b = BankScope::fixture(TestCustomer::Bob, "bob-session-pay-1").unwrap();
    let ca = link(&p, &a, "alice-uzcard", 1).await;
    let cb = link(&p, &b, "bob-humo", 2).await;
    let offer = p.create_offer(&req(3), 150_000, "once", 15).await.unwrap();
    assert_eq!(
        p.create_offer(&req(3), 150_001, "once", 15).await,
        Err(BankError::Conflict)
    );
    assert_eq!(
        p.prepare(
            &a,
            &req(4),
            id(&offer),
            &ca,
            MERCHANT,
            150_001,
            "once",
            None
        )
        .await,
        Err(BankError::Conflict)
    );
    let q = p
        .prepare(
            &a,
            &req(4),
            id(&offer),
            &ca,
            MERCHANT,
            150_000,
            "once",
            None,
        )
        .await
        .unwrap();
    let second = p
        .prepare(
            &b,
            &req(5),
            id(&offer),
            &cb,
            MERCHANT,
            150_000,
            "once",
            None,
        )
        .await
        .unwrap();
    let code = p.issuer_code(id(&q)).await.unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert_eq!(p.confirm(&a, id(&q), wrong).await.unwrap()["attempts"], 1);
    assert_eq!(p.confirm(&b, id(&q), &code).await, Err(BankError::Missing));
    let (first, replay) = tokio::join!(p.confirm(&a, id(&q), &code), p.confirm(&a, id(&q), &code));
    let first = first.unwrap();
    assert_eq!(first["state"], "paid");
    assert_eq!(first, replay.unwrap());
    let code2 = p.issuer_code(id(&second)).await.unwrap();
    assert_eq!(
        p.confirm(&b, id(&second), &code2).await.unwrap()["reason"],
        "offer_unavailable"
    );
    let r = p.refund(id(&offer), &req(6), 50_000).await.unwrap();
    assert_eq!(p.refund(id(&offer), &req(6), 50_000).await.unwrap(), r);
    assert_eq!(
        p.refund(id(&offer), &req(7), 100_001).await,
        Err(BankError::Conflict)
    );
    assert_eq!(
        p.receipt(&a, id(&q)).await.unwrap()["refunded_total"],
        50_000
    );
    p.refund(id(&offer), &req(7), 100_000).await.unwrap();
    assert_eq!(p.refund(id(&offer), &req(6), 50_000).await.unwrap(), r);
    assert_eq!(
        p.receipt(&a, id(&q)).await.unwrap()["invoice_state"],
        "refunded"
    );
    let o = p.create_offer(&req(8), 120_000, "daily", 15).await.unwrap();
    let o2 = p
        .create_offer(&req(9), 200_000, "monthly", 15)
        .await
        .unwrap();
    let due = o2["created"].as_i64().unwrap() + 70;
    let m = p
        .prepare(
            &a,
            &req(10),
            id(&o),
            &ca,
            MERCHANT,
            120_000,
            "daily",
            Some((due, due + 86400, 2)),
        )
        .await
        .unwrap();
    let m2 = p
        .prepare(
            &b,
            &req(11),
            id(&o2),
            &cb,
            MERCHANT,
            200_000,
            "monthly",
            Some((due, due + 86400 * 90, 2)),
        )
        .await
        .unwrap();
    let code = p.issuer_code(id(&m)).await.unwrap();
    assert_eq!(
        p.confirm(&a, id(&m), &code).await.unwrap()["state"],
        "active"
    );
    let code = p.issuer_code(id(&m2)).await.unwrap();
    assert_eq!(
        p.confirm(&b, id(&m2), &code).await.unwrap()["state"],
        "active"
    );
    assert_eq!(
        p.change(&a, id(&m), "pause").await.unwrap()["state"],
        "paused"
    );
    assert_eq!(
        p.change(&a, id(&m), "resume").await.unwrap()["state"],
        "active"
    );
    assert_eq!(p.run_due().await.unwrap()["state"], "idle");
    // Wait for the actual database clock, not an injected client timestamp.
    tokio::time::sleep(std::time::Duration::from_secs(71)).await;
    drop(p);
    let p = NativePayment::local(&dsn, [42; 32]).unwrap();
    let (r1, r2) = tokio::join!(p.run_due(), p.run_due());
    let r1 = r1.unwrap();
    let r2 = r2.unwrap();
    assert!([&r1, &r2].iter().any(|v| v["state"] == "paid"));
    assert!([&r1, &r2]
        .iter()
        .any(|v| v["reason"] == "insufficient_funds"));
    assert!(p.run_cycle(20).await.unwrap().is_empty());
    assert_eq!(
        p.history(&a, id(&m)).await.unwrap()["runs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(p.status(&b, id(&m2)).await.unwrap()["state"], "paused");
    assert_eq!(
        p.change(&a, id(&m), "cancel").await.unwrap()["state"],
        "cancelled"
    );
    assert_eq!(p.bank().balance(&a, &ca).await.unwrap()["balance"], 880_000);
    assert_eq!(p.bank().balance(&b, &cb).await.unwrap()["balance"], 100_000);
}
