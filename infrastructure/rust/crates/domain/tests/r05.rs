use spyderpay_domain::cards_payments::recurring_business::*;
use spyderpay_domain::cards_payments::*;
const NOW: i64 = 1_800_000_000;
const KEY: [u8; 32] = [42; 32]; // fixture only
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
fn shop() -> Scope {
    scope("virtual-merchant")
}
fn link(l: &mut CardLab, k: &str) -> String {
    let c = l.begin_link(&alice(), k, "virtual-card-alice").unwrap();
    let code = l.issuer_code(&c.id).unwrap();
    l.confirm(&alice(), &c.id, &code).unwrap().card_id
}
fn pending(l: &mut CardLab, c: &str) -> (Invoice, Operation, Challenge) {
    let i = l
        .create_invoice(&shop(), "invoice-001-test", 100, 900)
        .unwrap();
    let o = l
        .prepare_payment(&alice(), "payment-001-test", c, &i.id, &i.merchant, 100)
        .unwrap();
    let ch = l.begin_auth(&alice(), "auth-001-test", &o.id).unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    (i, o, ch)
}
fn mandate(l: &mut CardLab, c: &str) -> Mandate {
    let o = l
        .offer(&shop(), "offer-001-test", 100, Cadence::Daily, None)
        .unwrap();
    let t = Terms {
        card: c.into(),
        offer: o.id,
        merchant: o.merchant,
        amount: 100,
        cadence: Cadence::Daily,
        first: NOW + 120,
        ends: NOW + 200_000,
        max_runs: 2,
    };
    let m = l.prepare_mandate(&alice(), "mandate-001-test", t).unwrap();
    let ch = l
        .begin_mandate_auth(&alice(), "mandate-auth-test", &m.id)
        .unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice(), &ch.id, &code).unwrap();
    l.approve_mandate(&alice(), &m.id, &ch.id).unwrap()
}
#[test]
fn pause_blocks_existing_authorization_and_refund() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    let (i, o, ch) = pending(&mut l, &c);
    let b = l.balances().unwrap();
    l.operator_pause(true, "maintenance").unwrap();
    assert_eq!(l.execute(&alice(), &o.id, &ch.id), Err(Fault::Locked));
    assert_eq!(l.balances().unwrap(), b);
    l.operator_pause(false, "reviewed").unwrap();
    assert_eq!(
        l.execute(&alice(), &o.id, &ch.id).unwrap().state,
        State::Paid
    );
    l.operator_pause(true, "incident").unwrap();
    assert_eq!(
        l.refund(&shop(), &i.id, "refund-001-test", 100),
        Err(Fault::Locked)
    );
    assert_eq!(l.balances().unwrap()["virtual-merchant"], 100);
}
#[test]
fn freeze_survives_relink() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    l.operator_freeze("virtual-alice", true, "risk-review")
        .unwrap();
    l.revoke(&alice(), &c).unwrap();
    let c = link(&mut l, "link-002-test");
    let (_, o, ch) = pending(&mut l, &c);
    assert_eq!(l.execute(&alice(), &o.id, &ch.id), Err(Fault::Locked));
    assert_eq!(l.balances().unwrap()["virtual-alice"], 3_500_000);
}
#[test]
fn worker_pauses_when_frozen() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    let m = mandate(&mut l, &c);
    l.operator_freeze("virtual-alice", true, "risk-review")
        .unwrap();
    assert_eq!(
        l.worker_tick(NOW + 120, |_| true).unwrap(),
        vec![(m.id.clone(), RunResult::Paused)]
    );
    assert_eq!(
        l.mandate(&alice(), &m.id).unwrap().reason,
        Some("card_frozen")
    );
    assert_eq!(l.balances().unwrap()["virtual-merchant"], 0);
}
#[test]
fn worker_membership_fails_closed() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    let m = mandate(&mut l, &c);
    assert_eq!(
        l.worker_tick(NOW + 120, |_| false).unwrap(),
        vec![(m.id, RunResult::Paused)]
    );
    assert_eq!(l.balances().unwrap()["virtual-merchant"], 0);
}
#[test]
fn audit_chain_and_policy() {
    let mut l = CardLab::new(NOW).unwrap();
    l.operator_pause(true, "test-stop").unwrap();
    l.operator_freeze("virtual-bob", true, "test-freeze")
        .unwrap();
    l.operator_pause(false, "test-resume").unwrap();
    let a = l.security_audit().unwrap();
    assert_eq!(a.len(), 3);
    assert_eq!(a[1].previous, a[0].tag);
    assert_eq!(a[2].previous, a[1].tag);
    assert_eq!(l.security_status(), (false, vec!["virtual-bob".into()]));
}
#[test]
fn checkpoint_restores_card_payment_and_idempotency() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    let (i, o, ch) = pending(&mut l, &c);
    let paid = l.execute(&alice(), &o.id, &ch.id).unwrap();
    l.refund(&shop(), &i.id, "refund-001-test", 20).unwrap();
    l.operator_pause(true, "test-stop").unwrap();
    let (bytes, a) = l.checkpoint(&KEY, None).unwrap();
    let mut restored = CardLab::restore(&bytes, &KEY, a).unwrap();
    assert_eq!(restored.balances().unwrap(), l.balances().unwrap());
    assert_eq!(restored.security_status(), l.security_status());
    assert_eq!(
        restored.security_audit().unwrap(),
        l.security_audit().unwrap()
    );
    assert_eq!(restored.execute(&alice(), &o.id, &ch.id).unwrap(), paid);
    assert_eq!(restored.invoice(&alice(), &i.id).unwrap().refunded, 20);
}
#[test]
fn restore_active_mandate_and_no_double_run() {
    let mut l = CardLab::new(NOW).unwrap();
    let c = link(&mut l, "link-001-test");
    let m = mandate(&mut l, &c);
    let (bytes, a) = l.checkpoint(&KEY, None).unwrap();
    let mut l = CardLab::restore(&bytes, &KEY, a).unwrap();
    assert_eq!(
        l.worker_tick(NOW + 120, |_| true).unwrap(),
        vec![(m.id.clone(), RunResult::Paid)]
    );
    let (bytes, b) = l.checkpoint(&KEY, Some(a)).unwrap();
    let mut l = CardLab::restore(&bytes, &KEY, b).unwrap();
    assert!(l.worker_tick(NOW + 120, |_| true).unwrap().is_empty());
    assert_eq!(l.balances().unwrap()["virtual-merchant"], 100);
    assert_eq!(l.mandate_history(&alice(), &m.id).unwrap().len(), 1);
}
#[test]
fn checkpoint_rejects_tamper_wrong_key_rollback() {
    let mut l = CardLab::new(NOW).unwrap();
    let (mut bytes, a) = l.checkpoint(&KEY, None).unwrap();
    l.operator_pause(true, "test-stop").unwrap();
    let (new, b) = l.checkpoint(&KEY, Some(a)).unwrap();
    assert!(CardLab::restore(&bytes, &KEY, b).is_err());
    assert!(CardLab::restore(&new, &[43; 32], b).is_err());
    assert!(CardLab::restore(&new, &KEY, a).is_err());
    bytes[0] ^= 1;
    assert!(CardLab::restore(&bytes, &KEY, a).is_err());
    assert!(l.checkpoint(&[0; 32], None).is_err());
}
#[test]
fn business_and_services_checkpoint() {
    let mut l = CardLab::new(NOW).unwrap();
    let a = l
        .provision_service(&shop(), "virtual-alice", Category::Internet)
        .unwrap();
    l.bill_service(&shop(), &a.id, "charge-001-test", 200)
        .unwrap();
    l.save_service(&alice(), &a.id, true).unwrap();
    l.business_profile(&shop(), "Test Business").unwrap();
    let s = l.create_store(&shop(), "Test site").unwrap();
    let d = l.create_desk(&shop(), &s.id, "Web desk").unwrap();
    let p = Partner {
        tenant: "tenant-rust-lab".into(),
        id: "demo-partner".into(),
    };
    l.grant_partner(&shop(), &d.id, &p, Some([7; 32])).unwrap();
    let o = l.partner_order(&p, &d.id, "order-001-test", 100).unwrap();
    let (bytes, b) = l.checkpoint(&KEY, None).unwrap();
    let mut restored = CardLab::restore(&bytes, &KEY, b).unwrap();
    assert_eq!(restored.service_account(&alice(), &a.id).unwrap().debt, 200);
    assert_eq!(restored.saved_services(&alice()).unwrap().len(), 1);
    assert_eq!(
        restored
            .partner_order(&p, &d.id, "order-001-test", 100)
            .unwrap(),
        o
    );
    assert_eq!(
        restored.partner_events(&p, &d.id).unwrap(),
        l.partner_events(&p, &d.id).unwrap()
    );
}
