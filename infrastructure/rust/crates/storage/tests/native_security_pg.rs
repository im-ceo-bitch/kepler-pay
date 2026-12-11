use spyderpay_storage::native_ledger::{
    security::{FixtureRole, NativeSecurity},
    Error,
};
const A: &str = "00000000-0000-4000-8000-000000000001";
const B: &str = "00000000-0000-4000-8000-000000000002";
const A2: &str = "00000000-0000-4000-8000-000000000005";
#[tokio::test]
async fn rejects_wrong_database() {
    assert!(NativeSecurity::local(
        "postgresql://spyder_rust_native_ledger@127.0.0.1/spyderpay_rust_native_ledger"
    )
    .is_err());
}
#[tokio::test]
#[ignore = "requires fresh security fixture PostgreSQL database"]
async fn native_security_session_compliance_and_velocity() {
    let dsn = std::env::var("SPYDERPAY_RUST_NATIVE_SECURITY_DSN").unwrap();
    let s = NativeSecurity::local(&dsn).unwrap();
    let alice = s.issue_fixture(FixtureRole::Alice, 3600).await.unwrap();
    let alice2 = s.issue_fixture(FixtureRole::Alice, 3600).await.unwrap();
    let maker = s.issue_fixture(FixtureRole::Maker, 3600).await.unwrap();
    let reviewer = s.issue_fixture(FixtureRole::Reviewer, 3600).await.unwrap();
    assert_eq!(
        s.transfer(&alice, A, B, 10_000, "secure-transfer-00").await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.transfer(&maker, A, B, 10_000, "secure-transfer-00").await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.transfer(&"0".repeat(64), A, B, 10_000, "secure-transfer-00")
            .await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.record(
            &alice,
            A,
            "verified",
            "clear",
            "standard",
            "secure-evidence-a",
            "secure-review-a"
        )
        .await,
        Err(Error::Forbidden)
    );
    for (account, suffix) in [(A, "a"), (A2, "c"), (B, "b")] {
        let evidence = format!("secure-evidence-{suffix}");
        let key = format!("secure-review-{suffix}");
        let r = s
            .record(
                &maker, account, "verified", "clear", "standard", &evidence, &key,
            )
            .await
            .unwrap();
        assert_eq!(
            s.record(&maker, account, "verified", "clear", "standard", &evidence, &key)
                .await
                .unwrap(),
            r
        );
        let id = r["id"].as_str().unwrap();
        let decision_key = format!("secure-decision-{suffix}");
        assert_eq!(
            s.decide(&maker, id, "approved", &decision_key).await,
            Err(Error::Forbidden)
        );
        s.decide(&reviewer, id, "approved", &decision_key)
            .await
            .unwrap();
    }
    assert_eq!(
        s.transfer(&alice, B, A, 10_000, "secure-wrong-owner").await,
        Err(Error::Forbidden)
    );
    let paid = s
        .transfer(&alice, A, B, 10_000, "secure-transfer-00")
        .await
        .unwrap();
    assert_eq!(
        s.transfer(&alice, A, B, 10_000, "secure-transfer-00")
            .await
            .unwrap(),
        paid
    );
    assert_eq!(
        s.transfer(&alice, A, B, 10_001, "secure-transfer-00").await,
        Err(Error::Conflict)
    );
    for n in 1..9 {
        s.transfer(&alice, A, B, 10_000, &format!("secure-transfer-{n:02}"))
            .await
            .unwrap();
    }
    let (first, second) = tokio::join!(
        s.transfer(&alice, A, B, 10_000, "secure-transfer-09a"),
        s.transfer(&alice2, A2, B, 10_000, "secure-transfer-09b")
    );
    assert_eq!((first.is_ok() as usize) + (second.is_ok() as usize), 1);
    assert!(first == Err(Error::Limit) || second == Err(Error::Limit));
    let r = s
        .record(
            &maker,
            A,
            "pending",
            "pending",
            "standard",
            "secure-new-review-a",
            "secure-review-new-a",
        )
        .await
        .unwrap();
    assert_eq!(
        s.decide(
            &reviewer,
            r["id"].as_str().unwrap(),
            "approved",
            "secure-decide-new-a"
        )
        .await,
        Err(Error::Forbidden)
    );
    assert_eq!(
        s.transfer(&alice, A, B, 1, "secure-new-transfer").await,
        Err(Error::Forbidden)
    );
    // A committed result may be read via identical retry, but a revoked session cannot use it.
    assert_eq!(
        s.transfer(&alice, A, B, 10_000, "secure-transfer-00")
            .await
            .unwrap(),
        paid
    );
    s.revoke_self(&alice).await.unwrap();
    drop(s);
    let s = NativeSecurity::local(&dsn).unwrap();
    assert_eq!(
        s.transfer(&alice, A, B, 10_000, "secure-transfer-00").await,
        Err(Error::Forbidden)
    );
    let short = s.issue_fixture(FixtureRole::Bob, 1).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert_eq!(
        s.transfer(&short, B, A2, 1, "secure-expired-test").await,
        Err(Error::Forbidden)
    );
}
