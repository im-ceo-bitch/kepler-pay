use spyderpay_domain::cards_payments::{Scope, Fault, State, recurring_business::{Cadence, Terms, RunResult}};
use spyderpay_storage::runtime::{RuntimeStore, RuntimeError};
const KEY: [u8;32] = [42;32]; // synthetic fixture only
const NOW: i64 = 1_800_000_000;
fn scope(owner: &str) -> Scope { Scope { tenant:"tenant-rust-lab".into(), owner:owner.into(),session:"session-main".into() } }
#[tokio::test]
async fn rejects_wrong_database_role_and_remote_address() {
    for dsn in ["postgres://spyder_rust_runtime@127.0.0.1/spyderpay_test", "postgres://postgres@127.0.0.1/spyderpay_rust_runtime", "postgres://spyder_rust_runtime@192.0.2.1/spyderpay_rust_runtime", "postgres://spyder_rust_runtime@127.0.0.1/spyderpay_rust_runtime?sslmode=disable"] {
        assert!(matches!(RuntimeStore::local(dsn), Err(RuntimeError::Config)));
    }
}
#[tokio::test]
#[ignore = "requires newly provisioned dedicated R06 PostgreSQL database"]
async fn durable_payments_worker_conflict_recovery_and_otp() {
    let dsn = std::env::var("SPYDERPAY_RUST_RUNTIME_DSN").expect("dedicated runtime DSN required");
    let store = RuntimeStore::local(&dsn).unwrap();
    let a = store.initialize(&KEY,NOW).await.unwrap();
    assert_eq!(store.initialize(&KEY,NOW).await,Err(RuntimeError::Stale));
    let alice = scope("virtual-alice"); let shop = scope("virtual-merchant");
    let (b,ch) = store.mutate_lab(&KEY,a,|l| l.begin_link(&alice,"link-r06-test-001","virtual-card-alice")).await.unwrap();
    // Wrong OTP is an expected business result: commit the consumed attempt, not an outer error.
    let (c,wrong) = store.mutate_lab(&KEY,b,|l| {
        let code = l.issuer_code(&ch.id)?;
        let wrong = if code == "000000" { "000001" } else { "000000" };
        Ok(l.confirm(&alice,&ch.id,wrong))
    }).await.unwrap();
    assert_eq!(wrong,Err(Fault::IncorrectCode));
    assert_eq!(store.load(&KEY,c).await.unwrap().challenge(&alice,&ch.id).unwrap().attempts_remaining,4);
    let (d,mandate) = store.mutate_lab(&KEY,c,|l| {
        let code = l.issuer_code(&ch.id)?; let card = l.confirm(&alice,&ch.id,&code)?.card_id;
        let invoice = l.create_invoice(&shop,"invoice-r06-test",150_000,900)?;
        let op = l.prepare_payment(&alice,"pay-r06-test-001",&card,&invoice.id,&invoice.merchant,invoice.amount)?;
        let auth = l.begin_auth(&alice,"auth-r06-test-01",&op.id)?;
        let code = l.issuer_code(&auth.id)?; l.confirm(&alice,&auth.id,&code)?;
        assert_eq!(l.execute(&alice,&op.id,&auth.id)?.state,State::Paid);
        l.refund(&shop,&invoice.id,"refund-r06-test",50_000)?;
        let offer = l.offer(&shop,"offer-r06-test-1",120_000,Cadence::Daily,None)?;
        let terms = Terms{card,offer:offer.id,merchant:offer.merchant,amount:120_000,cadence:Cadence::Daily,first:NOW+120,ends:NOW+200_000,max_runs:2};
        let m = l.prepare_mandate(&alice,"mandate-r06-test",terms)?;
        let auth = l.begin_mandate_auth(&alice,"mandate-auth-r06",&m.id)?;
        let code = l.issuer_code(&auth.id)?; l.confirm(&alice,&auth.id,&code)?;
        l.approve_mandate(&alice,&m.id,&auth.id)
    }).await.unwrap();
    let s1 = store.clone(); let s2 = store.clone();
    let (one,two) = tokio::join!(s1.tick(&KEY,d,NOW+120,|_|true),s2.tick(&KEY,d,NOW+120,|_|true));
    let (e,results) = match (one,two) { (Ok(v),Err(RuntimeError::Stale)) | (Err(RuntimeError::Stale),Ok(v)) => v, _ => panic!("one writer must win") };
    assert_eq!(results,vec![(mandate.id.clone(),RunResult::Paid)]);
    drop(store);
    let reopened = RuntimeStore::local(&dsn).unwrap();
    assert!(matches!(reopened.load(&KEY,d).await,Err(RuntimeError::Stale)));
    assert!(matches!(reopened.load(&[43;32],e).await,Err(RuntimeError::Corrupt)));
    let lab = reopened.load(&KEY,e).await.unwrap();
    assert_eq!(lab.balances().unwrap()["virtual-merchant"],220_000);
    assert_eq!(lab.balances().unwrap()["virtual-alice"],3_280_000);
    assert_eq!(lab.mandate_history(&alice,&mandate.id).unwrap().len(),1);
    let (f,results) = reopened.tick(&KEY,e,NOW+120,|_|true).await.unwrap();
    assert!(results.is_empty());
    assert_eq!(reopened.load(&KEY,f).await.unwrap().balances().unwrap(),lab.balances().unwrap());
}
