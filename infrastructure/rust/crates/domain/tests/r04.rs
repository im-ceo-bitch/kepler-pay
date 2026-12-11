use serde_json::{json, Value};
use spyderpay_domain::cards_payments::recurring_business::*;
use spyderpay_domain::cards_payments::*;
const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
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
fn link(l: &mut CardLab, p: &Scope, name: &str, k: &str) -> String {
    let c = l.begin_link(p, k, name).unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    l.confirm(p, &c.id, &code).unwrap().card_id
}
fn lab() -> (CardLab, String) {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, &alice(), "virtual-card-alice", "link-alice-001");
    (l, c)
}
fn v() -> Value {
    serde_json::from_str(include_str!("fixtures/python_r04.json")).unwrap()
}
fn terms(
    l: &mut CardLab,
    card: &str,
    n: i64,
    c: Cadence,
    s: Option<&str>,
    first: i64,
    runs: u8,
) -> Terms {
    let o = l.offer(&shop(), "recurring-offer-001", n, c, s).unwrap();
    Terms {
        card: card.into(),
        offer: o.id,
        merchant: o.merchant,
        amount: n,
        cadence: c,
        first,
        ends: first + 60 * DAY,
        max_runs: runs,
    }
}
fn approve(l: &mut CardLab, t: Terms) -> Mandate {
    let m = l
        .prepare_mandate(&alice(), "prepare-mandate-001", t)
        .unwrap();
    let c = l
        .begin_mandate_auth(&alice(), "mandate-auth-001", &m.id)
        .unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    l.confirm(&alice(), &c.id, &code).unwrap();
    l.approve_mandate(&alice(), &m.id, &c.id).unwrap()
}
fn pay(l: &mut CardLab, c: &str, i: &Invoice, s: &str) -> Operation {
    let o = l
        .prepare_payment(
            &alice(),
            &format!("prepare-payment-{s}"),
            c,
            &i.id,
            &i.merchant,
            i.amount,
        )
        .unwrap();
    let ch = l
        .begin_auth(&alice(), &format!("payment-auth-{s}"), &o.id)
        .unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    l.execute(&alice(), &o.id, &ch.id).unwrap()
}
fn setup_business(l: &mut CardLab) -> (Desk, Partner) {
    l.business_profile(&shop(), "Test Business").unwrap();
    let s = l.create_store(&shop(), "Test site").unwrap();
    let d = l.create_desk(&shop(), &s.id, "Web desk").unwrap();
    let p = Partner {
        tenant: "tenant-rust-lab".into(),
        id: "demo-partner".into(),
    };
    l.grant_partner(&shop(), &d.id, &p, Some([7; 32])).unwrap();
    (d, p)
}
#[test]
fn python_autopay_vector() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 120_000, Cadence::Weekly, None, NOW + 120, 3);
    let first = t.first;
    let m = approve(&mut l, t);
    for i in 0..3 {
        l.advance(first + i * 7 * DAY).unwrap();
        assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Paid));
        assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::NotDue));
        assert_eq!(
            json!(l.balances().unwrap()),
            v()["autopay"]["balances"][i as usize]
        );
    }
    let m = l.mandate(&alice(), &m.id).unwrap();
    assert_eq!(m.state, MandateState::Completed);
    assert_eq!(json!(m.paid_runs), v()["autopay"]["paid_runs"]);
    assert_eq!(l.mandate_history(&alice(), &m.id).unwrap().len(), 3);
}
#[test]
fn python_service_vector() {
    let (mut l, c) = lab();
    let a = l
        .provision_service(&shop(), "virtual-alice", Category::Internet)
        .unwrap();
    l.bill_service(&shop(), &a.id, "bill-service-001", 200_000)
        .unwrap();
    l.save_service(&alice(), &a.id, true).unwrap();
    let mut debts = vec![l.service_account(&alice(), &a.id).unwrap().debt];
    let i = l
        .service_invoice(&alice(), &a.id, "service-payment-001", 100_000)
        .unwrap();
    assert_eq!(pay(&mut l, &c, &i, "service-one").state, State::Paid);
    debts.push(l.service_account(&alice(), &a.id).unwrap().debt);
    l.refund(&shop(), &i.id, "service-refund-001", 20_000)
        .unwrap();
    debts.push(l.service_account(&alice(), &a.id).unwrap().debt);
    let t = terms(
        &mut l,
        &c,
        120_000,
        Cadence::Daily,
        Some(&a.id),
        NOW + 120,
        2,
    );
    let m = approve(&mut l, t);
    l.advance(NOW + 120).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Paid));
    l.advance(NOW + 120 + DAY).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Paused));
    debts.push(l.service_account(&alice(), &a.id).unwrap().debt);
    assert_eq!(json!(debts), v()["services"]["debts"]);
    assert_eq!(json!(l.balances().unwrap()), v()["services"]["balances"]);
    assert_eq!(
        json!(l.mandate(&alice(), &m.id).unwrap().reason),
        v()["services"]["reason"]
    );
}
#[test]
fn python_business_vector() {
    let (mut l, c) = lab();
    let (d, p) = setup_business(&mut l);
    let o = l
        .partner_order(&p, &d.id, "demo-order-001", 250_000)
        .unwrap();
    assert_eq!(
        l.partner_order(&p, &d.id, "demo-order-001", 250_000)
            .unwrap(),
        o
    );
    let i = l.invoice(&alice(), &o.invoice).unwrap();
    assert_eq!(pay(&mut l, &c, &i, "partner-one").state, State::Paid);
    l.refund(&shop(), &i.id, "business-refund-001", 50_000)
        .unwrap();
    let r = l.business_report(&shop(), &d.id).unwrap();
    assert_eq!(
        json!({"gross":r.gross,"refunded":r.refunded,"net":r.net}),
        v()["business"]["report"]
    );
    assert_eq!(json!(l.balances().unwrap()), v()["business"]["balances"]);
    let e = l.partner_events(&p, &d.id).unwrap();
    assert_eq!(
        json!(e.iter().map(|x| x.kind).collect::<Vec<_>>()),
        v()["business"]["event_types"]
    );
    assert_eq!(l.partner_events(&p, &d.id).unwrap(), e);
}
#[test]
fn unapproved_and_wrong_session() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = l
        .prepare_mandate(&alice(), "prepare-mandate-001", t)
        .unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::NotDue));
    let mut p = alice();
    p.session = "other-session".into();
    assert_eq!(
        l.begin_mandate_auth(&p, "mandate-auth-001", &m.id),
        Err(Fault::Forbidden)
    );
    assert_eq!(l.mandate(&bob(), &m.id), Err(Fault::Missing));
}
#[test]
fn tampered_terms_and_idempotency() {
    let (mut l, c) = lab();
    let mut t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    t.amount = 101;
    assert_eq!(
        l.prepare_mandate(&alice(), "prepare-mandate-001", t.clone()),
        Err(Fault::Conflict)
    );
    t.amount = 100;
    let m = l
        .prepare_mandate(&alice(), "prepare-mandate-001", t.clone())
        .unwrap();
    assert_eq!(
        l.prepare_mandate(&alice(), "prepare-mandate-001", t.clone())
            .unwrap(),
        m
    );
    t.max_runs = 3;
    assert_eq!(
        l.prepare_mandate(&alice(), "prepare-mandate-001", t),
        Err(Fault::Conflict)
    );
}
#[test]
fn revoked_card_blocks_autopay() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = approve(&mut l, t);
    let b = l.balances().unwrap();
    l.revoke(&alice(), &c).unwrap();
    l.advance(NOW + 120).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Paused));
    assert_eq!(l.balances().unwrap(), b);
}
#[test]
fn denied_membership_and_resume_skip() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = approve(&mut l, t);
    l.advance(NOW + 120).unwrap();
    assert_eq!(l.run_mandate(&m.id, false), Ok(RunResult::Paused));
    let m = l.resume_mandate(&alice(), &m.id).unwrap();
    assert_eq!(m.next_due, NOW + 120 + DAY);
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::NotDue));
}
#[test]
fn cancel_and_missed_due() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = approve(&mut l, t);
    l.advance(NOW + 120 + DAY).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Paused));
    l.cancel_mandate(&alice(), &m.id).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::NotDue));
    assert_eq!(l.resume_mandate(&alice(), &m.id), Err(Fault::Forbidden));
}
#[test]
fn service_isolation_and_duplicate_debt() {
    let (mut l, c) = lab();
    let a = l
        .provision_service(&shop(), "virtual-alice", Category::Water)
        .unwrap();
    l.bill_service(&shop(), &a.id, "bill-service-001", 100)
        .unwrap();
    assert_eq!(
        l.bill_service(&shop(), &a.id, "bill-service-001", 100)
            .unwrap()
            .debt,
        100
    );
    assert_eq!(
        l.bill_service(&shop(), &a.id, "bill-service-001", 101),
        Err(Fault::Conflict)
    );
    assert_eq!(l.service_account(&bob(), &a.id), Err(Fault::Missing));
    let i = l
        .service_invoice(&alice(), &a.id, "service-payment-001", 100)
        .unwrap();
    let i2 = l
        .service_invoice(&alice(), &a.id, "service-payment-002", 100)
        .unwrap();
    assert_eq!(l.invoice(&bob(), &i.id), Err(Fault::Missing));
    assert_eq!(pay(&mut l, &c, &i, "one").state, State::Paid);
    let o = l
        .prepare_payment(
            &alice(),
            "checkout-second-001",
            &c,
            &i2.id,
            &i2.merchant,
            100,
        )
        .unwrap();
    let ch = l.begin_auth(&alice(), "auth-second-001", &o.id).unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    assert_eq!(l.execute(&alice(), &o.id, &ch.id), Err(Fault::Conflict));
    assert_eq!(l.service_account(&alice(), &a.id).unwrap().debt, 0);
}
#[test]
fn partner_permissions_and_conflict() {
    let (mut l, _) = lab();
    let (d, p) = setup_business(&mut l);
    let mut other = p.clone();
    other.tenant = "another-tenant".into();
    assert_eq!(
        l.partner_order(&other, &d.id, "partner-order-001", 100),
        Err(Fault::Forbidden)
    );
    l.partner_order(&p, &d.id, "partner-order-001", 100)
        .unwrap();
    assert_eq!(
        l.partner_order(&p, &d.id, "partner-order-001", 101),
        Err(Fault::Conflict)
    );
    l.enable_desk(&shop(), &d.id, false).unwrap();
    assert_eq!(
        l.partner_order(&p, &d.id, "partner-order-002", 100),
        Err(Fault::Conflict)
    );
    l.grant_partner(&shop(), &d.id, &p, None).unwrap();
    assert_eq!(l.partner_events(&p, &d.id), Err(Fault::Forbidden));
    assert_eq!(l.business_report(&alice(), &d.id), Err(Fault::Forbidden));
}
#[test]
fn combined_manual_and_recurring_limit() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 1_000_000, Cadence::Daily, None, NOW + 120, 2);
    let m = approve(&mut l, t);
    for s in ["one", "two"] {
        let i = l
            .create_invoice(&shop(), &format!("manual-invoice-{s}"), 1_000_000, 900)
            .unwrap();
        assert_eq!(pay(&mut l, &c, &i, s).state, State::Paid);
    }
    l.advance(NOW + 120).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Declined));
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::NotDue));
    l.advance(NOW + 3720).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Declined));
    l.advance(NOW + 7320).unwrap();
    assert_eq!(l.run_mandate(&m.id, true), Ok(RunResult::Declined));
    assert_eq!(
        l.mandate(&alice(), &m.id).unwrap().state,
        MandateState::Paused
    );
    assert_eq!(l.balances().unwrap()["virtual-merchant"], 2_000_000);
}
#[test]
fn concurrent_scheduler_single_writer() {
    use std::sync::{Arc, Mutex};
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = approve(&mut l, t);
    l.advance(NOW + 120).unwrap();
    let l = Arc::new(Mutex::new(l));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let (l, id) = (l.clone(), m.id.clone());
        threads.push(std::thread::spawn(move || {
            l.lock().unwrap().run_mandate(&id, true).unwrap()
        }));
    }
    let paid = threads
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|r| *r == RunResult::Paid)
        .count();
    assert_eq!(paid, 1);
    assert_eq!(
        l.lock().unwrap().balances().unwrap()["virtual-merchant"],
        100
    );
}
#[test]
fn mandate_otp_cannot_authorize_manual_payment() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = l
        .prepare_mandate(&alice(), "prepare-mandate-001", t)
        .unwrap();
    let ch = l
        .begin_mandate_auth(&alice(), "mandate-auth-001", &m.id)
        .unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    let i = l
        .create_invoice(&shop(), "invoice-manual-001", 100, 900)
        .unwrap();
    let o = l
        .prepare_payment(&alice(), "prepare-manual-001", &c, &i.id, &i.merchant, 100)
        .unwrap();
    assert_eq!(l.execute(&alice(), &o.id, &ch.id), Err(Fault::Forbidden));
    assert_eq!(
        l.approve_mandate(&alice(), &m.id, &ch.id).unwrap().state,
        MandateState::Active
    );
}
#[test]
fn expiry_prevents_approval() {
    let (mut l, c) = lab();
    let t = terms(&mut l, &c, 100, Cadence::Daily, None, NOW + 120, 2);
    let m = l
        .prepare_mandate(&alice(), "prepare-mandate-001", t)
        .unwrap();
    let ch = l
        .begin_mandate_auth(&alice(), "mandate-auth-001", &m.id)
        .unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    l.advance(NOW + 120).unwrap();
    assert_eq!(
        l.approve_mandate(&alice(), &m.id, &ch.id),
        Err(Fault::Conflict)
    );
    assert_eq!(
        l.mandate(&alice(), &m.id).unwrap().state,
        MandateState::Expired
    );
}
