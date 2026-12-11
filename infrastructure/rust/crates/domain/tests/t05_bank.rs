use spyderpay_domain::{
    banking::{Direction, Instruction, Outcome},
    cards_payments::{CardLab, Fault, Scope, State},
};
const NOW: i64 = 1_800_000_000;
fn i(n: u32, direction: Direction, amount: i64) -> Instruction {
    Instruction {
        tenant: "tenant-rust-lab".into(),
        provider: "sandbox-virtual".into(),
        reference: format!("sp-00000000-0000-4000-8000-{n:012x}"),
        direction,
        amount,
        beneficiary: "virtual-alice".into(),
    }
}
#[test]
fn bank_roundtrip_replay_and_recovery() {
    let mut l = CardLab::new(NOW).unwrap();
    let a = i(1, Direction::Deposit, 50_000);
    let record = l.bank_instruction(&a).unwrap();
    assert_eq!(record.outcome, Outcome::Settled);
    assert_eq!(l.bank_instruction(&a).unwrap(), record);
    assert_eq!(l.bank_status(&a.reference), Some(record.clone()));
    let mut conflict = a.clone();
    conflict.amount += 1;
    assert_eq!(l.bank_instruction(&conflict), Err(Fault::Conflict));
    assert_eq!(l.balances().unwrap()["virtual-alice"], 3_450_000);
    let (bytes, anchor) = l.checkpoint(&[42; 32], None).unwrap();
    let mut l = CardLab::restore(&bytes, &[42; 32], anchor).unwrap();
    assert_eq!(l.bank_instruction(&a).unwrap(), record);
    let b = i(2, Direction::Withdrawal, 25_000);
    assert_eq!(l.bank_instruction(&b).unwrap().outcome, Outcome::Settled);
    assert_eq!(l.balances().unwrap()["virtual-alice"], 3_475_000);
    assert_eq!(l.balances().unwrap()["virtual-reserve"], 10_025_000);
    assert_eq!(l.ledger_projection().unwrap().entries.len(), 5);
}
#[test]
fn blocked_and_foreign_routes_do_not_move_money() {
    let mut l = CardLab::new(NOW).unwrap();
    let start = l.balances().unwrap();
    let mut a = i(1, Direction::Deposit, 1);
    a.provider = "sandbox-other".into();
    assert_eq!(l.bank_instruction(&a), Err(Fault::Forbidden));
    a.provider = "sandbox-virtual".into();
    l.operator_freeze("virtual-alice", true, "review").unwrap();
    assert_eq!(l.bank_instruction(&a), Err(Fault::Locked));
    l.operator_freeze("virtual-alice", false, "review").unwrap();
    l.operator_pause(true, "maintenance").unwrap();
    assert_eq!(l.bank_instruction(&a), Err(Fault::Locked));
    assert_eq!(l.balances().unwrap(), start);
    assert!(l.security_audit().is_ok());
}
#[test]
fn aggregate_limit_includes_bank_debits_and_card_payments() {
    let mut l = CardLab::new(NOW).unwrap();
    let alice = Scope {
        tenant: "tenant-rust-lab".into(),
        owner: "virtual-alice".into(),
        session: "lab-session".into(),
    };
    let shop = Scope {
        owner: "virtual-merchant".into(),
        ..alice.clone()
    };
    let ch = l
        .begin_link(&alice, "link-test-0001", "virtual-card-alice")
        .unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    let card = l.confirm(&alice, &ch.id, &code).unwrap().card_id;
    for n in 1..=3 {
        assert_eq!(
            l.bank_instruction(&i(n, Direction::Deposit, 1_000_000))
                .unwrap()
                .outcome,
            Outcome::Settled
        );
    }
    let a = i(4, Direction::Deposit, 1);
    let failed = l.bank_instruction(&a).unwrap();
    assert_eq!(failed.outcome, Outcome::Failed);
    assert_eq!(l.bank_instruction(&a).unwrap(), failed);
    let inv = l
        .create_invoice(&shop, "invoice-test-0001", 100, 900)
        .unwrap();
    let op = l
        .prepare_payment(
            &alice,
            "payment-test-0001",
            &card,
            &inv.id,
            &inv.merchant,
            100,
        )
        .unwrap();
    let ch = l.begin_auth(&alice, "auth-test-0001", &op.id).unwrap();
    let code = l.issuer_code(&ch.id).unwrap();
    l.confirm(&alice, &ch.id, &code).unwrap();
    let r = l.execute(&alice, &op.id, &ch.id).unwrap();
    assert_eq!(r.state, State::Declined);
    assert_eq!(r.reason, Some(Fault::Limit));
    assert_eq!(l.balances().unwrap()["virtual-alice"], 500_000);
}
#[test]
fn insufficient_reserve_is_terminal() {
    let mut l = CardLab::new(NOW).unwrap();
    for n in 1..=10 {
        assert_eq!(
            l.bank_instruction(&i(n, Direction::Withdrawal, 1_000_000))
                .unwrap()
                .outcome,
            Outcome::Settled
        );
    }
    let a = i(11, Direction::Withdrawal, 1);
    let failed = l.bank_instruction(&a).unwrap();
    assert_eq!(failed.outcome, Outcome::Failed);
    l.bank_instruction(&i(12, Direction::Deposit, 1_000))
        .unwrap();
    assert_eq!(l.bank_instruction(&a).unwrap(), failed);
}
