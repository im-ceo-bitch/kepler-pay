use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use spyderpay_storage::native_ledger::{
    bank::{
        payment::{business::NativeBusiness, NativePayment},
        BankError, BankScope,
    },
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
async fn intent(p: &NativePayment, s: &BankScope, offer: &Value, card: &str, n: u32) -> Value {
    p.prepare(
        s,
        &req(n),
        id(offer),
        card,
        MERCHANT,
        offer["amount"].as_i64().unwrap(),
        "once",
        None,
    )
    .await
    .unwrap()
}
async fn confirm(p: &NativePayment, s: &BankScope, i: &Value) -> Value {
    let code = p.issuer_code(id(i)).await.unwrap();
    p.confirm(s, id(i), &code).await.unwrap()
}
#[tokio::test]
async fn wrong_db_refused() {
    assert!(NativeBusiness::local(
        "postgresql://spyder_rust_native_ledger@127.0.0.1/spyderpay_rust_native_payment",
        [42; 32]
    )
    .is_err());
}
#[tokio::test]
#[ignore = "requires fresh business fixture PostgreSQL database"]
async fn native_services_business_and_partner_events() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_BUSINESS_DSN").unwrap();
    let b = NativeBusiness::local(&dsn, [42; 32]).unwrap();
    let p = b.payment();
    let alice = BankScope::fixture(TestCustomer::Alice, "alice-session-biz").unwrap();
    let bob = BankScope::fixture(TestCustomer::Bob, "bob-session-biz-1").unwrap();
    let ca = link(p, &alice, "alice-uzcard", 1).await;
    let cb = link(p, &bob, "bob-humo", 2).await;
    assert_eq!(b.catalog()["services"].as_array().unwrap().len(), 7);
    let a = b
        .provision(&req(3), TestCustomer::Alice, "electricity")
        .await
        .unwrap();
    assert_eq!(b.account(&bob, id(&a)).await, Err(BankError::Missing));
    assert_eq!(
        b.bill(id(&a), &req(4), 150_000).await.unwrap()["debt"],
        150_000
    );
    assert_eq!(
        b.bill(id(&a), &req(4), 150_000).await.unwrap()["debt"],
        150_000
    );
    assert_eq!(b.bill(id(&a), &req(4), 100).await, Err(BankError::Conflict));
    assert_eq!(b.save(&alice, id(&a), true).await.unwrap()["saved"], true);
    let o1 = b
        .service_offer(&alice, id(&a), &req(5), 150_000)
        .await
        .unwrap();
    let o2 = b
        .service_offer(&alice, id(&a), &req(6), 150_000)
        .await
        .unwrap();
    assert_eq!(
        p.prepare(&bob, &req(7), id(&o1), &cb, MERCHANT, 150_000, "once", None)
            .await,
        Err(BankError::Missing)
    );
    let i1 = intent(p, &alice, &o1, &ca, 8).await;
    let i2 = intent(p, &alice, &o2, &ca, 9).await;
    let (r1, r2) = tokio::join!(confirm(p, &alice, &i1), confirm(p, &alice, &i2));
    let paid = if r1["state"] == "paid" {
        assert_eq!(r2["reason"], "service_debt_changed");
        &o1
    } else {
        assert_eq!(r2["state"], "paid");
        assert_eq!(r1["reason"], "service_debt_changed");
        &o2
    };
    assert_eq!(b.account(&alice, id(&a)).await.unwrap()["debt"], 0);
    p.refund(id(paid), &req(10), 50_000).await.unwrap();
    assert_eq!(b.account(&alice, id(&a)).await.unwrap()["debt"], 50_000);
    let s = b.store(&req(11), "Магазин").await.unwrap();
    let d = b.desk(id(&s), &req(12), "Касса 1").await.unwrap();
    let d2 = b.desk(id(&s), &req(13), "Касса 2").await.unwrap();
    b.configure_desk(id(&d), true, true).await.unwrap();
    b.configure_desk(id(&d2), true, true).await.unwrap();
    let o = b.order(id(&d), "order-1", &req(14), 60_000).await.unwrap();
    assert_eq!(
        b.order(id(&d), "order-1", &req(14), 60_000).await.unwrap(),
        o
    );
    assert_eq!(
        b.order(id(&d), "order-1", &req(14), 61_000).await,
        Err(BankError::Conflict)
    );
    let i = intent(p, &bob, &o, &cb, 15).await;
    assert_eq!(confirm(p, &bob, &i).await["state"], "paid");
    p.refund(id(&o), &req(16), 20_000).await.unwrap();
    p.refund(id(&o), &req(17), 40_000).await.unwrap();
    p.refund(id(&o), &req(17), 40_000).await.unwrap();
    let token = b.partner_token(id(&d)).unwrap();
    let wrong = b.partner_token(id(&d2)).unwrap();
    assert_eq!(
        b.events(id(&d), &wrong, 0, 100).await,
        Err(BankError::Forbidden)
    );
    assert!(b.events(id(&d2), &wrong, 0, 100).await.unwrap()["events"]
        .as_array()
        .unwrap()
        .is_empty());
    let first = b.events(id(&d), &token, 0, 2).await.unwrap();
    let cursor = first["next_cursor"].as_i64().unwrap();
    let second = b.events(id(&d), &token, cursor, 100).await.unwrap();
    let events = first["events"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second["events"].as_array().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        events
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "invoice.open",
            "invoice.paid",
            "invoice.refund",
            "invoice.refund"
        ]
    );
    assert_eq!(events[3]["state"], "refunded");
    let mut key = Hmac::<Sha256>::new_from_slice(&[42; 32]).unwrap();
    key.update(format!("native-partner-event-v1:{}", id(&d)).as_bytes());
    let key = key.finalize().into_bytes();
    for e in events {
        let data = json!([
            "native-business-event-v1",
            e["desk_id"],
            e["seq"],
            e["order_ref"],
            e["offer_id"],
            e["kind"],
            e["state"],
            e["amount"],
            e["refunded_total"],
            e["created"],
            "UZS",
            true,
            false
        ]);
        let mut h = Hmac::<Sha256>::new_from_slice(&key).unwrap();
        h.update(data.to_string().as_bytes());
        let sig = h
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(e["signature"], sig);
    }
    assert_eq!(b.report(id(&d)).await.unwrap()["net"], 0);
    b.configure_desk(id(&d), false, false).await.unwrap();
    assert_eq!(
        b.events(id(&d), &token, 0, 100).await,
        Err(BankError::Forbidden)
    );
    assert_eq!(
        b.order(id(&d), "order-2", &req(18), 1).await,
        Err(BankError::Forbidden)
    );
    drop(b);
    let b = NativeBusiness::local(&dsn, [42; 32]).unwrap();
    assert_eq!(b.account(&alice, id(&a)).await.unwrap()["debt"], 50_000);
    assert_eq!(
        b.payment().bank().balance(&alice, &ca).await.unwrap()["balance"],
        900_000
    );
    assert_eq!(
        b.payment().bank().balance(&bob, &cb).await.unwrap()["balance"],
        100_000
    );
}
