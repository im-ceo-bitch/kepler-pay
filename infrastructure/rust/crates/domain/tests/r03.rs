use serde::Deserialize;
use spyderpay_domain::cards_payments::*;
use std::collections::BTreeMap;

fn scope(owner: &str) -> Scope {
    Scope {
        tenant: "tenant-rust-lab".into(),
        owner: owner.into(),
        session: "session-main".into(),
    }
}
fn alice() -> Scope {
    scope("virtual-alice")
}
fn bob() -> Scope {
    scope("virtual-bob")
}
fn shop() -> Scope {
    scope("virtual-merchant")
}
fn linked(l: &mut CardLab, p: &Scope, fixture: &str, k: &str) -> String {
    let c = l.begin_link(p, k, fixture).unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    l.confirm(p, &c.id, &code).unwrap().card_id
}
fn lab() -> (CardLab, String, String) {
    let mut l = CardLab::new(1_800_000_000).unwrap();
    let a = linked(&mut l, &alice(), "virtual-card-alice", "link-alice-001");
    let b = linked(&mut l, &bob(), "virtual-card-bob", "link-bob-00001");
    (l, a, b)
}
fn auth(l: &mut CardLab, p: &Scope, o: &Operation, k: &str) -> String {
    let c = l.begin_auth(p, k, &o.id).unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    assert_eq!(l.confirm(p, &c.id, &code).unwrap().state, State::Verified);
    c.id
}
fn pay(l: &mut CardLab, a: &str, n: i64, suffix: &str) -> (Invoice, Operation, String) {
    let i = l
        .create_invoice(&shop(), &format!("invoice-{suffix}-001"), n, 900)
        .unwrap();
    let o = l
        .prepare_payment(
            &alice(),
            &format!("checkout-{suffix}-001"),
            a,
            &i.id,
            &i.merchant,
            n,
        )
        .unwrap();
    let c = auth(l, &alice(), &o, &format!("auth-payment-{suffix}"));
    let paid = l.execute(&alice(), &o.id, &c).unwrap();
    (i, paid, c)
}
#[derive(Deserialize)]
struct Transfer {
    amount: i64,
    fee: i64,
    total: i64,
    state: String,
}
#[derive(Deserialize)]
struct Vector {
    transfer: Transfer,
    after_transfer: BTreeMap<String, i64>,
    after_payment: BTreeMap<String, i64>,
    after_partial_refund: BTreeMap<String, i64>,
    after_full_refund: BTreeMap<String, i64>,
    receipt_fiscal: bool,
    refunded_total: i64,
}
fn vector() -> Vector {
    serde_json::from_str(include_str!("fixtures/python_r03.json")).unwrap()
}
#[test]
fn python_transfer_vector() {
    let v = vector();
    let (mut l, a, b) = lab();
    let o = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, v.transfer.amount)
        .unwrap();
    assert_eq!((o.fee, o.total), (v.transfer.fee, v.transfer.total));
    let c = auth(&mut l, &alice(), &o, "transfer-auth-001");
    let done = l.execute(&alice(), &o.id, &c).unwrap();
    assert_eq!(v.transfer.state, "settled");
    assert_eq!(done.state, State::Settled);
    assert_eq!(l.execute(&alice(), &o.id, &c).unwrap(), done);
    assert_eq!(l.balances().unwrap(), v.after_transfer);
}
#[test]
fn python_payment_and_refund_vector() {
    let v = vector();
    let (mut l, a, _) = lab();
    let (i, o, c) = pay(&mut l, &a, 150_000, "one");
    assert_eq!(o.state, State::Paid);
    assert_eq!(l.execute(&alice(), &o.id, &c).unwrap(), o);
    assert_eq!(l.balances().unwrap(), v.after_payment);
    l.refund(&shop(), &i.id, "refund-part-001", 50_000).unwrap();
    assert_eq!(l.balances().unwrap(), v.after_partial_refund);
    l.refund(&shop(), &i.id, "refund-full-001", 100_000)
        .unwrap();
    assert_eq!(l.balances().unwrap(), v.after_full_refund);
    let r = l.receipt(&alice(), &o.id).unwrap();
    assert_eq!(r.fiscal, v.receipt_fiscal);
    assert_eq!(r.invoice.refunded, v.refunded_total);
    assert_eq!(r.invoice.state, State::Refunded);
    assert!(r.sandbox);
}
#[test]
fn fixture_ownership_and_roles() {
    let mut l = CardLab::new(100).unwrap();
    assert_eq!(
        l.begin_link(&alice(), "link-test-0001", "virtual-card-bob"),
        Err(Fault::Missing)
    );
    assert_eq!(
        l.begin_link(&shop(), "link-test-0001", "virtual-card-alice"),
        Err(Fault::Forbidden)
    );
    let mut p = alice();
    p.tenant = "other-tenant".into();
    assert_eq!(l.cards(&p), Err(Fault::Forbidden));
}
#[test]
fn challenge_idempotency_and_session() {
    let mut l = CardLab::new(100).unwrap();
    let c = l
        .begin_link(&alice(), "link-test-0001", "virtual-card-alice")
        .unwrap();
    assert_eq!(
        l.begin_link(&alice(), "link-test-0001", "virtual-card-alice")
            .unwrap(),
        c
    );
    let mut p = alice();
    p.session = "session-other".into();
    assert_eq!(
        l.begin_link(&p, "link-test-0001", "virtual-card-alice"),
        Err(Fault::Conflict)
    );
    assert_eq!(l.challenge(&p, &c.id), Err(Fault::Missing));
}
#[test]
fn otp_lockout() {
    let mut l = CardLab::new(100).unwrap();
    let c = l
        .begin_link(&alice(), "link-test-0001", "virtual-card-alice")
        .unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for _ in 0..4 {
        assert_eq!(l.confirm(&alice(), &c.id, wrong), Err(Fault::IncorrectCode));
    }
    assert_eq!(l.confirm(&alice(), &c.id, wrong), Err(Fault::Locked));
    assert_eq!(l.confirm(&alice(), &c.id, &code), Err(Fault::Locked));
    assert!(l.cards(&alice()).unwrap().is_empty());
}
#[test]
fn otp_expiry_and_monotonic_clock() {
    let mut l = CardLab::new(100).unwrap();
    let c = l
        .begin_link(&alice(), "link-test-0001", "virtual-card-alice")
        .unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    l.advance(280).unwrap();
    assert_eq!(l.confirm(&alice(), &c.id, &code), Err(Fault::Expired));
    assert_eq!(l.advance(279), Err(Fault::Invalid));
}
#[test]
fn revocation_and_relink() {
    let (mut l, a, _) = lab();
    assert!(l.cards(&alice()).unwrap()[0].primary);
    l.revoke(&alice(), &a).unwrap();
    assert!(l.cards(&alice()).unwrap().is_empty());
    let a2 = linked(&mut l, &alice(), "virtual-card-alice", "link-alice-002");
    assert_ne!(a, a2);
    assert!(l.cards(&alice()).unwrap()[0].primary);
}
#[test]
fn transfer_replay_and_conflict() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    assert_eq!(
        l.prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
            .unwrap(),
        q
    );
    assert_eq!(
        l.prepare_transfer(&alice(), "transfer-test-001", &a, &b, 101),
        Err(Fault::Conflict)
    );
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    let done = l.execute(&alice(), &q.id, &c).unwrap();
    let balance = l.balances().unwrap();
    assert_eq!(l.execute(&alice(), &q.id, &c).unwrap(), done);
    assert_eq!(
        l.execute(&alice(), &q.id, "wrong-challenge"),
        Err(Fault::Conflict)
    );
    assert_eq!(l.balances().unwrap(), balance);
}
#[test]
fn wrong_operation_otp_and_other_session() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    let q2 = l
        .prepare_transfer(&alice(), "transfer-test-002", &a, &b, 101)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    assert_eq!(l.execute(&alice(), &q2.id, &c), Err(Fault::Forbidden));
    let mut p = alice();
    p.session = "session-other".into();
    assert_eq!(l.execute(&p, &q.id, &c), Err(Fault::Forbidden));
    assert_eq!(l.execute(&bob(), &q.id, &c), Err(Fault::Missing));
}
#[test]
fn amount_validation_and_rounding() {
    let (mut l, a, b) = lab();
    for n in [0, -1, 1_000_001, i64::MAX] {
        assert_eq!(
            l.prepare_transfer(&alice(), "transfer-test-001", &a, &b, n),
            Err(Fault::Invalid)
        );
    }
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 1)
        .unwrap();
    assert_eq!((q.fee, q.total), (1, 2));
}
#[test]
fn transfer_cancel_and_expiry() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    let before = l.balances().unwrap();
    l.cancel_operation(&alice(), &q.id).unwrap();
    assert_eq!(
        l.execute(&alice(), &q.id, &c).unwrap().state,
        State::Cancelled
    );
    let q = l
        .prepare_transfer(&alice(), "transfer-test-002", &a, &b, 100)
        .unwrap();
    l.advance(1_800_000_300).unwrap();
    assert_eq!(l.operation(&alice(), &q.id).unwrap().state, State::Expired);
    assert_eq!(l.balances().unwrap(), before);
}
#[test]
fn verified_otp_expiry_before_quote() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    l.advance(1_800_000_180).unwrap();
    assert_eq!(l.execute(&alice(), &q.id, &c), Err(Fault::Forbidden));
}
#[test]
fn revoke_source_after_otp() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    l.revoke(&alice(), &a).unwrap();
    assert_eq!(l.execute(&alice(), &q.id, &c), Err(Fault::Missing));
}
#[test]
fn revoke_recipient_after_otp() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    l.revoke(&bob(), &b).unwrap();
    assert_eq!(l.execute(&alice(), &q.id, &c), Err(Fault::Missing));
}
#[test]
fn channel_and_combined_limit() {
    let (mut l, a, b) = lab();
    for (n, k) in [(999_000, "one"), (990_000, "two")] {
        let q = l
            .prepare_transfer(&alice(), &format!("transfer-{k}-001"), &a, &b, n)
            .unwrap();
        let c = auth(&mut l, &alice(), &q, &format!("transfer-auth-{k}"));
        assert_eq!(
            l.execute(&alice(), &q.id, &c).unwrap().state,
            State::Settled
        );
    }
    let q = l
        .prepare_transfer(&alice(), "transfer-three-001", &a, &b, 100_000)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-three");
    assert_eq!(
        l.execute(&alice(), &q.id, &c).unwrap().reason,
        Some(Fault::Limit)
    );
    l.advance(1_800_000_061).unwrap();
    let (_, o, _) = pay(&mut l, &a, 1_000_000, "one");
    assert_eq!(o.state, State::Paid);
    let (_, o, _) = pay(&mut l, &a, 100_000, "two");
    assert_eq!(o.reason, Some(Fault::Limit));
}
#[test]
fn insufficient_funds_is_terminal() {
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&bob(), "transfer-test-001", &b, &a, 1_000_000)
        .unwrap();
    let c = auth(&mut l, &bob(), &q, "transfer-auth-001");
    assert_eq!(l.execute(&bob(), &q.id, &c).unwrap().state, State::Settled);
    let q = l
        .prepare_transfer(&bob(), "transfer-test-002", &b, &a, 600_000)
        .unwrap();
    let c = auth(&mut l, &bob(), &q, "transfer-auth-002");
    let before = l.balances().unwrap();
    let o = l.execute(&bob(), &q.id, &c).unwrap();
    assert_eq!(o.reason, Some(Fault::InsufficientFunds));
    assert_eq!(l.execute(&bob(), &q.id, &c).unwrap(), o);
    assert_eq!(l.balances().unwrap(), before);
}
#[test]
fn invoice_terms_and_role() {
    let (mut l, a, _) = lab();
    assert_eq!(
        l.create_invoice(&alice(), "invoice-test-001", 1, 900),
        Err(Fault::Forbidden)
    );
    let i = l
        .create_invoice(&shop(), "invoice-test-001", 100, 900)
        .unwrap();
    assert_eq!(
        l.create_invoice(&shop(), "invoice-test-001", 101, 900),
        Err(Fault::Conflict)
    );
    assert_eq!(
        l.prepare_payment(&alice(), "checkout-test-001", &a, &i.id, "wrong-shop", 100),
        Err(Fault::Conflict)
    );
    assert_eq!(
        l.prepare_payment(&alice(), "checkout-test-001", &a, &i.id, &i.merchant, 101),
        Err(Fault::Conflict)
    );
}
#[test]
fn two_buyers_one_invoice() {
    let (mut l, a, b) = lab();
    let i = l
        .create_invoice(&shop(), "invoice-test-001", 100, 900)
        .unwrap();
    let q = l
        .prepare_payment(&alice(), "checkout-test-001", &a, &i.id, &i.merchant, 100)
        .unwrap();
    let q2 = l
        .prepare_payment(&bob(), "checkout-test-001", &b, &i.id, &i.merchant, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "checkout-auth-001");
    let c2 = auth(&mut l, &bob(), &q2, "checkout-auth-001");
    assert_eq!(l.execute(&alice(), &q.id, &c).unwrap().state, State::Paid);
    let before = l.balances().unwrap();
    assert_eq!(l.execute(&bob(), &q2.id, &c2), Err(Fault::Conflict));
    assert_eq!(l.balances().unwrap(), before);
}
#[test]
fn refund_boundaries_and_replay() {
    let (mut l, a, _) = lab();
    let (i, o, _) = pay(&mut l, &a, 100, "one");
    assert_eq!(
        l.refund(&alice(), &i.id, "refund-test-001", 1),
        Err(Fault::Forbidden)
    );
    assert_eq!(
        l.refund(&shop(), &i.id, "refund-test-001", 101),
        Err(Fault::Conflict)
    );
    let r = l.refund(&shop(), &i.id, "refund-test-001", 50).unwrap();
    assert_eq!(l.refund(&shop(), &i.id, "refund-test-001", 50).unwrap(), r);
    assert_eq!(
        l.refund(&shop(), &i.id, "refund-test-001", 51),
        Err(Fault::Conflict)
    );
    assert_eq!(
        l.refund(&shop(), &i.id, "refund-test-002", 51),
        Err(Fault::Conflict)
    );
    assert_eq!(l.receipt(&bob(), &o.id), Err(Fault::Missing));
}
#[test]
fn refund_to_original_revoked_card() {
    let (mut l, a, _) = lab();
    let (i, _, _) = pay(&mut l, &a, 100, "one");
    l.revoke(&alice(), &a).unwrap();
    l.refund(&shop(), &i.id, "refund-test-001", 100).unwrap();
    assert_eq!(l.balances().unwrap()["virtual-alice"], 3_500_000);
}
#[test]
fn invoice_expiry_and_cancel() {
    let (mut l, a, _) = lab();
    let i = l
        .create_invoice(&shop(), "invoice-test-001", 100, 60)
        .unwrap();
    let q = l
        .prepare_payment(&alice(), "checkout-test-001", &a, &i.id, &i.merchant, 100)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "checkout-auth-001");
    l.advance(1_800_000_060).unwrap();
    assert_eq!(
        l.execute(&alice(), &q.id, &c).unwrap().state,
        State::Expired
    );
    let i = l
        .create_invoice(&shop(), "invoice-test-002", 100, 60)
        .unwrap();
    assert_eq!(
        l.cancel_invoice(&shop(), &i.id).unwrap().state,
        State::Cancelled
    );
    assert_eq!(
        l.prepare_payment(&alice(), "checkout-test-002", &a, &i.id, &i.merchant, 100),
        Err(Fault::Conflict)
    );
}
#[test]
fn rate_limit_on_challenge_creation() {
    let mut l = CardLab::new(100).unwrap();
    for n in 0..5 {
        let c = l
            .begin_link(&alice(), &format!("link-test-{n:04}"), "virtual-card-alice")
            .unwrap();
        l.cancel_challenge(&alice(), &c.id).unwrap();
    }
    assert_eq!(
        l.begin_link(&alice(), "link-test-9999", "virtual-card-alice"),
        Err(Fault::RateLimit)
    );
}
#[test]
fn scoped_balances_and_activity() {
    let (mut l, a, b) = lab();
    assert_eq!(l.card_balance(&bob(), &a), Err(Fault::Missing));
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100)
        .unwrap();
    assert!(l.activity(&bob()).unwrap().is_empty());
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    l.execute(&alice(), &q.id, &c).unwrap();
    assert!(!l.activity(&alice()).unwrap()[0].incoming);
    assert!(l.activity(&bob()).unwrap()[0].incoming);
    assert_eq!(l.card_balance(&bob(), &b), Ok(1_500_100));
}
#[test]
fn payment_link_is_synthetic_and_merchant_only() {
    let (mut l, _, _) = lab();
    let i = l
        .create_invoice(&shop(), "invoice-test-001", 100, 60)
        .unwrap();
    assert_eq!(
        l.payment_link(&shop(), &i.id).unwrap(),
        format!("spiderpay://sandbox/invoice/{}", i.id)
    );
    assert_eq!(l.payment_link(&alice(), &i.id), Err(Fault::Forbidden));
    l.cancel_invoice(&shop(), &i.id).unwrap();
    assert_eq!(l.payment_link(&shop(), &i.id), Err(Fault::Conflict));
}
#[test]
fn concurrent_replays_with_single_lab_lock() {
    use std::sync::{Arc, Mutex};
    let (mut l, a, b) = lab();
    let q = l
        .prepare_transfer(&alice(), "transfer-test-001", &a, &b, 100_000)
        .unwrap();
    let c = auth(&mut l, &alice(), &q, "transfer-auth-001");
    let lab = Arc::new(Mutex::new(l));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let (lab, id, c) = (lab.clone(), q.id.clone(), c.clone());
        handles.push(std::thread::spawn(move || {
            lab.lock().unwrap().execute(&alice(), &id, &c).unwrap()
        }));
    }
    let results: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(results.iter().all(|r| r == &results[0]));
    assert_eq!(
        lab.lock().unwrap().balances().unwrap()["virtual-alice"],
        3_399_500
    );
}
