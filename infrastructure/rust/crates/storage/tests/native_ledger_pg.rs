use serde_json::json;
use spyderpay_storage::native_ledger::{Error, NativeLedger, TestCustomer};
const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";
const FROZEN: &str = "00000000-0000-4000-8000-000000000003";
const FOREIGN: &str = "00000000-0000-4000-8000-000000000004";
#[tokio::test]
async fn refuses_shared_or_remote_db() {
    for dsn in [
        "postgres://spyder_rust_native_ledger@127.0.0.1/spyderpay_test",
        "postgres://spyder_rust_native_ledger@192.0.2.1/spyderpay_rust_native_ledger",
        "postgres://postgres@127.0.0.1/spyderpay_rust_native_ledger",
    ] {
        assert!(matches!(NativeLedger::local(dsn), Err(Error::Config)));
    }
}
#[tokio::test]
#[ignore = "requires Python-seeded disposable schema v9"]
async fn python_rust_shared_schema_transfer_parity() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_LEDGER_DSN").expect("dedicated DSN");
    let s = NativeLedger::local(&dsn).unwrap();
    let a = TestCustomer::Alice;
    let original = s
        .transfer(a, A, B, 100_000, "native-python-transfer")
        .await
        .unwrap();
    assert_eq!(original["amount"], 100_000);
    assert_eq!(
        s.transfer(a, A, B, 100_001, "native-python-transfer").await,
        Err(Error::Conflict)
    );
    assert_eq!(
        s.transfer(TestCustomer::Bob, A, B, 1, "native-wrong-owner")
            .await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.transfer(a, A, FOREIGN, 1, "native-other-tenant").await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.transfer(a, A, FROZEN, 1, "native-frozen-target").await,
        Err(Error::Frozen)
    );
    assert_eq!(
        s.transfer(a, A, A, 1, "native-same-account").await,
        Err(Error::SameAccount)
    );
    assert_eq!(
        s.transfer(a, A, B, 900_001, "native-insufficient").await,
        Err(Error::Insufficient)
    );
    let mut jobs = vec![];
    for _ in 0..4 {
        let s = s.clone();
        jobs.push(tokio::spawn(async move {
            s.transfer(a, A, B, 150_000, "native-rust-transfer").await
        }));
    }
    let mut first = None;
    for job in jobs {
        let result = job.await.unwrap().unwrap();
        if let Some(ref previous) = first {
            assert_eq!(previous, &result);
        }
        first = Some(result);
    }
    drop(s);
    let s = NativeLedger::local(&dsn).unwrap();
    assert_eq!(
        s.transfer(a, A, B, 150_000, "native-rust-transfer")
            .await
            .unwrap(),
        first.unwrap()
    );
    assert_eq!(s.account(a, A).await.unwrap()["balance"], 750_000);
    assert_eq!(
        s.account(TestCustomer::Bob, B).await.unwrap()["balance"],
        250_000
    );
    assert_eq!(s.account(a, B).await, Err(Error::Missing));
    let created = s
        .create_account("native-charlie", "customer", "native-create-account")
        .await
        .unwrap();
    let id = created["id"].as_str().unwrap();
    assert_eq!(
        s.create_account("native-charlie", "customer", "native-create-account")
            .await
            .unwrap(),
        created
    );
    let funded = s
        .sandbox_credit(id, 25_000, "native-fund-account")
        .await
        .unwrap();
    assert_eq!(
        s.sandbox_credit(id, 25_000, "native-fund-account")
            .await
            .unwrap(),
        funded
    );
    assert_eq!(
        s.freeze(id, "test fixture frozen", "native-freeze-account")
            .await
            .unwrap()["status"],
        "frozen"
    );
    assert_eq!(
        s.sandbox_credit(id, 1, "native-frozen-credit").await,
        Err(Error::Frozen)
    );
    assert_eq!(
        s.reconcile().await.unwrap(),
        json!({"ok":true,"unbalanced":0,"balance_mismatch":0,"negative_external":0})
    );
}
