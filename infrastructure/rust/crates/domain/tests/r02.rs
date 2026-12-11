use serde::Deserialize;
use spyderpay_domain::{
    banking::*,
    ledger::{Command, Error, Kind, Lab, Ledger},
};
use std::collections::{BTreeMap, BTreeSet};

fn instruction(n: u64, direction: Direction, amount: i64) -> Instruction {
    Instruction {
        tenant: "tenant-rust-lab".into(),
        provider: "sandbox-virtual".into(),
        reference: format!("sp-00000000-0000-4000-8000-{n:012}"),
        direction,
        amount,
        beneficiary: "virtual-card-alice".into(),
    }
}
fn wallet(amount: i64) -> Command {
    Command::WalletTransfer {
        actor: "virtual-alice".into(),
        key: "wallet-test-001".into(),
        source: "wallet-alice".into(),
        target: "wallet-bob".into(),
        amount,
    }
}
fn route(
    provider: &str,
    tenant: &str,
    priority: u16,
    capabilities: &[Direction],
    max: i64,
    enabled: bool,
) -> Route {
    Route {
        tenant: tenant.into(),
        provider: provider.into(),
        priority,
        capabilities: capabilities.iter().copied().collect::<BTreeSet<_>>(),
        min: 1,
        max,
        enabled,
    }
}

#[derive(Deserialize)]
struct Vector {
    operations: Vec<Step>,
    wallet: BTreeMap<String, i64>,
    bank: BTreeMap<String, i64>,
}
#[derive(Deserialize)]
struct Step {
    command: Command,
    expected: Outcome,
}
#[test]
fn python_reference_vector() {
    let vector: Vector = serde_json::from_str(include_str!("fixtures/python_r02.json")).unwrap();
    let mut lab = Lab::new().unwrap();
    for step in vector.operations {
        assert_eq!(lab.apply(&step.command), Ok(step.expected));
    }
    let snap = lab.snapshot().unwrap();
    assert_eq!(snap.wallet, vector.wallet);
    assert_eq!(snap.bank, vector.bank);
    assert_eq!(
        (
            snap.wallet_requests,
            snap.bank_requests,
            snap.wallet_journals,
            snap.bank_journals
        ),
        (2, 3, 4, 5)
    );
}
#[test]
fn wallet_idempotency_and_conflict() {
    let mut lab = Lab::new().unwrap();
    let cmd = wallet(100_000);
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Settled));
    let snap = lab.snapshot().unwrap();
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Settled));
    assert_eq!(lab.snapshot().unwrap(), snap);
    assert_eq!(lab.apply(&wallet(100_001)), Err(Error::Conflict));
    assert_eq!(lab.snapshot().unwrap(), snap);
}
#[test]
fn insufficient_wallet_funds_do_not_mutate() {
    let mut lab = Lab::new().unwrap();
    let before = lab.snapshot().unwrap();
    assert_eq!(lab.apply(&wallet(4_000_000)), Err(Error::InsufficientFunds));
    assert_eq!(lab.snapshot().unwrap(), before);
}
#[test]
fn wallet_auth_and_amount_checks() {
    let mut lab = Lab::new().unwrap();
    let before = lab.snapshot().unwrap();
    let Command::WalletTransfer {
        actor: _,
        key,
        source,
        target,
        amount,
    } = wallet(1)
    else {
        unreachable!()
    };
    assert_eq!(
        lab.apply(&Command::WalletTransfer {
            actor: "virtual-bob".into(),
            key,
            source,
            target,
            amount
        }),
        Err(Error::Forbidden)
    );
    for n in [0, -1, 100_000_001, i64::MAX] {
        assert_eq!(lab.apply(&wallet(n)), Err(Error::Invalid));
    }
    assert_eq!(lab.snapshot().unwrap(), before);
}
#[test]
fn ledger_accounts_and_same_account() {
    let mut ledger = Ledger::default();
    ledger.open("acc-one", "alice", Kind::Customer).unwrap();
    assert_eq!(
        ledger.open("acc-one", "other", Kind::Customer),
        Err(Error::Conflict)
    );
    assert_eq!(
        ledger.transfer("alice", "acc-one", "acc-one", 1),
        Err(Error::SameAccount)
    );
    assert_eq!(
        ledger.transfer("alice", "acc-one", "missing", 1),
        Err(Error::Missing)
    );
    assert_eq!(ledger.balance("acc-one"), Ok(0));
    assert_eq!(ledger.audit(), Ok(()));
}
#[test]
fn bank_duplicate_conflict_and_lookup() {
    let mut lab = Lab::new().unwrap();
    let i = instruction(1, Direction::Deposit, 50_000);
    assert_eq!(lab.lookup(&i.reference), None);
    let cmd = Command::Bank {
        instruction: i.clone(),
    };
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Settled));
    let snap = lab.snapshot().unwrap();
    assert_eq!(lab.lookup(&i.reference), Some(Outcome::Settled));
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Settled));
    let mut changed = i;
    changed.amount += 1;
    assert_eq!(
        lab.apply(&Command::Bank {
            instruction: changed
        }),
        Err(Error::Conflict)
    );
    assert_eq!(lab.snapshot().unwrap(), snap);
}
#[test]
fn bank_failure_is_durable_and_reserve_cannot_overdraw() {
    let mut lab = Lab::new().unwrap();
    let i = instruction(1, Direction::Withdrawal, 11_000_000);
    let before = lab.snapshot().unwrap();
    let cmd = Command::Bank {
        instruction: i.clone(),
    };
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Failed));
    assert_eq!(lab.lookup(&i.reference), Some(Outcome::Failed));
    let after = lab.snapshot().unwrap();
    assert_eq!(after.bank, before.bank);
    assert_eq!(after.bank_journals, before.bank_journals);
    assert_eq!(lab.apply(&cmd), Ok(Outcome::Failed));
    assert_eq!(lab.snapshot().unwrap(), after);
}
#[test]
fn bank_tenant_provider_and_invalid_reference() {
    let mut lab = Lab::new().unwrap();
    let before = lab.snapshot().unwrap();
    let mut i = instruction(1, Direction::Deposit, 100);
    i.tenant = "tenant-other".into();
    assert_eq!(
        lab.apply(&Command::Bank {
            instruction: i.clone()
        }),
        Err(Error::Forbidden)
    );
    i.tenant = "tenant-rust-lab".into();
    i.provider = "sandbox-other".into();
    assert_eq!(
        lab.apply(&Command::Bank {
            instruction: i.clone()
        }),
        Err(Error::Forbidden)
    );
    i.provider = "sandbox-virtual".into();
    i.reference = "sp-invalid".into();
    assert_eq!(
        lab.apply(&Command::Bank { instruction: i }),
        Err(Error::Invalid)
    );
    assert_eq!(lab.snapshot().unwrap(), before);
}
#[test]
fn deterministic_routes_and_role_scope() {
    let g = Gateway::new(vec![
        route(
            "sandbox-virtual",
            "tenant-rust-lab",
            20,
            &[Direction::Deposit, Direction::Withdrawal],
            100_000,
            true,
        ),
        route(
            "sandbox-other",
            "tenant-rust-lab",
            10,
            &[Direction::Deposit],
            1000,
            true,
        ),
        route(
            "sandbox-tenant-b",
            "tenant-other",
            1,
            &[Direction::Deposit],
            1000,
            true,
        ),
    ])
    .unwrap();
    assert_eq!(
        g.select(
            Role::BankOps,
            "tenant-rust-lab",
            Direction::Deposit,
            500,
            None
        ),
        Ok("sandbox-other")
    );
    assert_eq!(
        g.select(
            Role::BankOps,
            "tenant-rust-lab",
            Direction::Deposit,
            1001,
            None
        ),
        Ok("sandbox-virtual")
    );
    assert_eq!(
        g.select(
            Role::BankOps,
            "tenant-rust-lab",
            Direction::Withdrawal,
            500,
            None
        ),
        Ok("sandbox-virtual")
    );
    assert_eq!(
        g.select(
            Role::BankOps,
            "tenant-rust-lab",
            Direction::Deposit,
            500,
            Some("sandbox-tenant-b")
        ),
        Err(Error::RouteUnavailable)
    );
    assert_eq!(
        g.select(
            Role::BankDispatch,
            "tenant-rust-lab",
            Direction::Deposit,
            500,
            None
        ),
        Err(Error::Forbidden)
    );
}
#[test]
fn disabled_pinned_route_never_fails_over() {
    let g = Gateway::new(vec![
        route(
            "sandbox-virtual",
            "tenant-rust-lab",
            20,
            &[Direction::Deposit],
            1000,
            false,
        ),
        route(
            "sandbox-other",
            "tenant-rust-lab",
            1,
            &[Direction::Deposit],
            1000,
            true,
        ),
    ])
    .unwrap();
    let i = instruction(1, Direction::Deposit, 100);
    assert_eq!(
        g.select(Role::BankOps, &i.tenant, i.direction, i.amount, None),
        Ok("sandbox-other")
    );
    assert_eq!(
        g.dispatch(Role::BankDispatch, &i),
        Err(Error::RouteUnavailable)
    );
    assert_eq!(g.recovery(Role::BankDispatch, &i), Ok("sandbox-virtual"));
    assert_eq!(g.recovery(Role::BankOps, &i), Err(Error::Forbidden));
}
#[test]
fn invalid_route_and_tie_break() {
    let a = route(
        "sandbox-virtual",
        "tenant-rust-lab",
        20,
        &[Direction::Deposit],
        1000,
        true,
    );
    assert!(matches!(
        Gateway::new(vec![a.clone(), a.clone()]),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        Gateway::new(vec![route(
            "live-bank",
            "tenant-rust-lab",
            1,
            &[Direction::Deposit],
            1000,
            true
        )]),
        Err(Error::Invalid)
    ));
    let b = route(
        "sandbox-other",
        "tenant-rust-lab",
        20,
        &[Direction::Deposit],
        1000,
        true,
    );
    assert_eq!(
        Gateway::new(vec![a, b]).unwrap().select(
            Role::BankOps,
            "tenant-rust-lab",
            Direction::Deposit,
            100,
            None
        ),
        Ok("sandbox-other")
    );
}
#[test]
fn ambiguous_response_policy() {
    assert_eq!(
        recovery_action(DispatchState::Unknown, true),
        Recovery::QueryExistingReference
    );
    assert_eq!(
        recovery_action(DispatchState::Unknown, false),
        Recovery::QueryExistingReference
    );
    assert_eq!(
        recovery_action(DispatchState::Accepted, true),
        Recovery::AwaitEvidence
    );
    assert_eq!(
        recovery_action(DispatchState::NotDispatched, false),
        Recovery::ManualReview
    );
    assert_eq!(
        recovery_action(DispatchState::NotDispatched, true),
        Recovery::RetrySameReference
    );
}
#[test]
fn independent_matching_evidence_required() {
    let i = instruction(1, Direction::Deposit, 100);
    let callback = Evidence {
        channel: Channel::Callback,
        actor: "actor-callback".into(),
        instruction: i.clone(),
        status: Outcome::Settled,
    };
    let mut statement = Evidence {
        channel: Channel::Statement,
        actor: "actor-statement".into(),
        instruction: i.clone(),
        status: Outcome::Settled,
    };
    assert_eq!(
        match_evidence(&i, &callback, &statement),
        Ok(Outcome::Settled)
    );
    statement.actor = callback.actor.clone();
    assert_eq!(
        match_evidence(&i, &callback, &statement),
        Err(Error::EvidenceMismatch)
    );
    statement.actor = "actor-statement".into();
    statement.instruction.amount += 1;
    assert_eq!(
        match_evidence(&i, &callback, &statement),
        Err(Error::EvidenceMismatch)
    );
    statement.instruction = i.clone();
    statement.status = Outcome::Failed;
    assert_eq!(
        match_evidence(&i, &callback, &statement),
        Err(Error::EvidenceMismatch)
    );
}
