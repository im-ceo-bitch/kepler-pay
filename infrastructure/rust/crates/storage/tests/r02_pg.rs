use spyderpay_domain::{
    banking::{Direction, Instruction, Outcome},
    ledger::{Command, Error, Lab},
};
use spyderpay_storage::lab::{LabError, LabStore};

#[tokio::test]
async fn lab_rejects_shared_and_production_database() {
    for dsn in [
        "postgres://spyder_rust_lab@127.0.0.1/spyderpay_test",
        "postgres://spyder_rust_probe@127.0.0.1/spyderpay_rust_lab",
        "postgres://spyder_rust_lab@192.0.2.1/spyderpay_rust_lab",
        "postgres://spyder_rust_lab@127.0.0.1/spyderpay_rust_lab?sslmode=disable",
    ] {
        assert!(matches!(LabStore::local(dsn), Err(LabError::Config)));
    }
}
#[tokio::test]
#[ignore = "requires a newly provisioned isolated PostgreSQL lab database"]
async fn atomic_replay_duplicate_recovery_and_concurrency() {
    let dsn = std::env::var("SPYDERPAY_RUST_LAB_DSN").expect("dedicated lab DSN required");
    let store = LabStore::local(&dsn).unwrap();
    assert_eq!(
        store.snapshot().await.unwrap(),
        Lab::new().unwrap().snapshot().unwrap()
    );
    let cmd = Command::WalletTransfer {
        actor: "virtual-alice".into(),
        key: "r02-pg-test-001".into(),
        source: "wallet-alice".into(),
        target: "wallet-bob".into(),
        amount: 100_000,
    };
    let mut jobs = Vec::new();
    for _ in 0..8 {
        let s = store.clone();
        let c = cmd.clone();
        jobs.push(tokio::spawn(async move { s.apply(&c).await }));
    }
    for job in jobs {
        assert_eq!(job.await.unwrap(), Ok(Outcome::Settled));
    }
    let i = Instruction {
        tenant: "tenant-rust-lab".into(),
        provider: "sandbox-virtual".into(),
        reference: "sp-00000000-0000-4000-8000-000000000001".into(),
        direction: Direction::Deposit,
        amount: 50_000,
        beneficiary: "virtual-card-alice".into(),
    };
    let bank = Command::Bank {
        instruction: i.clone(),
    };
    assert_eq!(store.apply(&bank).await, Ok(Outcome::Settled));
    drop(store);
    let reopened = LabStore::local(&dsn).unwrap();
    assert_eq!(
        reopened.lookup(&i.reference).await,
        Ok(Some(Outcome::Settled))
    );
    assert_eq!(reopened.apply(&bank).await, Ok(Outcome::Settled));
    let mut reference = Lab::new().unwrap();
    reference.apply(&cmd).unwrap();
    reference.apply(&bank).unwrap();
    let before = reopened.snapshot().await.unwrap();
    assert_eq!(before, reference.snapshot().unwrap());
    let mut changed = i;
    changed.amount += 1;
    assert_eq!(
        reopened
            .apply(&Command::Bank {
                instruction: changed
            })
            .await,
        Err(LabError::Domain(Error::Conflict))
    );
    assert_eq!(reopened.snapshot().await.unwrap(), before);
}
