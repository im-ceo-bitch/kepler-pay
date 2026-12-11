use spyderpay_storage::native_ledger::{
    bank::{BankError, BankScope, NativeBank},
    TestCustomer,
};
fn req(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}
async fn link(bank: &NativeBank, scope: &BankScope, fixture: &str, n: u32) -> String {
    let v = bank.begin_link(scope, &req(n), fixture).await.unwrap();
    let id = v["challenge_id"].as_str().unwrap();
    let code = bank.issuer_code(id).await.unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert_eq!(
        bank.confirm(scope, id, wrong).await.unwrap()["attempts_remaining"],
        4
    );
    assert_eq!(
        bank.confirm(scope, id, &code).await.unwrap()["state"],
        "verified"
    );
    assert_eq!(
        bank.confirm(scope, id, &code).await.unwrap()["state"],
        "verified"
    );
    v["card_id"].as_str().unwrap().into()
}
async fn auth(bank: &NativeBank, scope: &BankScope, op: &str, n: u32) -> String {
    let v = bank.begin_auth(scope, &req(n), op).await.unwrap();
    let id = v["challenge_id"].as_str().unwrap();
    let code = bank.issuer_code(id).await.unwrap();
    assert_eq!(
        bank.confirm(scope, id, &code).await.unwrap()["state"],
        "verified"
    );
    id.into()
}
#[tokio::test]
async fn refuses_wrong_database_and_key() {
    assert!(NativeBank::local(
        "postgres://spyder_rust_native_ledger@127.0.0.1/spyderpay_test",
        [42; 32]
    )
    .is_err());
    assert!(NativeBank::local(
        "postgres://spyder_rust_native_ledger@127.0.0.1/spyderpay_rust_native_bank",
        [0; 32]
    )
    .is_err());
}
#[tokio::test]
#[ignore = "requires disposable Python-seeded native bank database"]
async fn native_card_p2p_recovery_and_ledger() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_BANK_DSN").unwrap();
    let bank = NativeBank::local(&dsn, [42; 32]).unwrap();
    let a = BankScope::fixture(TestCustomer::Alice, "alice-session-001").unwrap();
    let a2 = BankScope::fixture(TestCustomer::Alice, "alice-session-002").unwrap();
    let b = BankScope::fixture(TestCustomer::Bob, "bob-session-0001").unwrap();
    assert_eq!(
        NativeBank::local(&dsn, [43; 32])
            .unwrap()
            .directory(&a)
            .await,
        Err(BankError::Forbidden)
    );
    assert_eq!(
        bank.begin_link(&a, &req(1), "bob-humo").await,
        Err(BankError::Missing)
    );
    let c = link(&bank, &a, "alice-uzcard", 2).await;
    let d = link(&bank, &b, "bob-humo", 3).await;
    assert_eq!(bank.balance(&a, &d).await, Err(BankError::Missing));
    assert_eq!(bank.balance(&a, &c).await.unwrap()["balance"], 1_000_000);
    let q = bank.prepare(&a, &req(4), &c, &d, 100_000).await.unwrap();
    assert_eq!(q["fee"], 500);
    assert_eq!(
        bank.prepare(&a, &req(4), &c, &d, 100_001).await,
        Err(BankError::Conflict)
    );
    let id = q["id"].as_str().unwrap();
    let ch = auth(&bank, &a, id, 5).await;
    assert_eq!(bank.execute(&a2, id, &ch).await, Err(BankError::Missing));
    let mut jobs = vec![];
    for _ in 0..4 {
        let bank = bank.clone();
        let a = a.clone();
        let id = id.to_owned();
        let ch = ch.clone();
        jobs.push(tokio::spawn(async move {
            bank.execute(&a, &id, &ch).await.unwrap()
        }));
    }
    let mut result = None;
    for job in jobs {
        let v = job.await.unwrap();
        assert_eq!(v["state"], "settled");
        if let Some(ref previous) = result {
            assert_eq!(previous, &v);
        }
        result = Some(v);
    }
    drop(bank);
    let bank = NativeBank::local(&dsn, [42; 32]).unwrap();
    assert_eq!(bank.execute(&a, id, &ch).await.unwrap(), result.unwrap());
    assert_eq!(bank.balance(&a, &c).await.unwrap()["balance"], 899_500);
    assert_eq!(bank.balance(&b, &d).await.unwrap()["balance"], 200_000);
    let q = bank.prepare(&a, &req(6), &c, &d, 1_000_000).await.unwrap();
    let id = q["id"].as_str().unwrap();
    let ch = auth(&bank, &a, id, 7).await;
    assert_eq!(
        bank.execute(&a, id, &ch).await.unwrap()["reason"],
        "insufficient_funds"
    );
    let out = bank
        .reserve_movement(&a, &c, 30_000, false, "bank-withdraw-001")
        .await
        .unwrap();
    assert_eq!(
        bank.reserve_movement(&a, &c, 30_000, false, "bank-withdraw-001")
            .await
            .unwrap(),
        out
    );
    bank.reserve_movement(&a, &c, 10_000, true, "bank-deposit-0001")
        .await
        .unwrap();
    assert_eq!(bank.balance(&a, &c).await.unwrap()["balance"], 879_500);
    assert_eq!(
        bank.activity(&b).await.unwrap()["operations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    bank.revoke(&a, &c).await.unwrap();
    assert_eq!(bank.balance(&a, &c).await, Err(BankError::Missing));
}
