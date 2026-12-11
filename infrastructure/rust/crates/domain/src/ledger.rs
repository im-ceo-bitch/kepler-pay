//! R02 isolated reference ledger. No customer API or production credentials.
use crate::{PaymentAmount, MAX_AMOUNT_UZS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    Invalid,
    Forbidden,
    Missing,
    SameAccount,
    InsufficientFunds,
    Conflict,
    Invariant,
    RouteUnavailable,
    EvidenceMismatch,
    Capacity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Customer,
    Merchant,
    System,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Account {
    owner: String,
    kind: Kind,
    balance: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Journal {
    source: String,
    target: String,
    amount: i64,
}

/// Read-only financial projection for the private PostgreSQL runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerProjection {
    pub balances: BTreeMap<String, i64>,
    pub entries: Vec<(String, String, i64)>,
}

/// A journal represents exactly two equal and opposite postings. Only this module
/// can mutate balances. All validations precede mutation, including overflow.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ledger {
    accounts: BTreeMap<String, Account>,
    journals: Vec<Journal>,
}
impl Ledger {
    pub fn open(&mut self, id: &str, owner: &str, kind: Kind) -> Result<(), Error> {
        if !identity(id) || !identity(owner) {
            return Err(Error::Invalid);
        }
        if self.accounts.contains_key(id) {
            return Err(Error::Conflict);
        }
        self.accounts.insert(
            id.into(),
            Account {
                owner: owner.into(),
                kind,
                balance: 0,
            },
        );
        Ok(())
    }
    pub fn balance(&self, id: &str) -> Result<i64, Error> {
        self.accounts
            .get(id)
            .map(|a| a.balance)
            .ok_or(Error::Missing)
    }
    pub fn balances(&self) -> BTreeMap<String, i64> {
        self.accounts
            .iter()
            .map(|(id, a)| (id.clone(), a.balance))
            .collect()
    }
    pub fn projection(&self) -> Result<LedgerProjection, Error> {
        self.audit()?;
        Ok(LedgerProjection {
            balances: self.balances(),
            entries: self
                .journals
                .iter()
                .map(|j| (j.source.clone(), j.target.clone(), j.amount))
                .collect(),
        })
    }
    pub fn journal_count(&self) -> usize {
        self.journals.len()
    }
    pub(crate) fn post(&mut self, source: &str, target: &str, amount: i64) -> Result<(), Error> {
        PaymentAmount::try_from(amount).map_err(|_| Error::Invalid)?;
        if source == target {
            return Err(Error::SameAccount);
        }
        let src = self.accounts.get(source).ok_or(Error::Missing)?;
        let dst = self.accounts.get(target).ok_or(Error::Missing)?;
        let debit = src.balance.checked_sub(amount).ok_or(Error::Invariant)?;
        let credit = dst.balance.checked_add(amount).ok_or(Error::Invariant)?;
        if src.kind != Kind::System && debit < 0 {
            return Err(Error::InsufficientFunds);
        }
        if debit.unsigned_abs() > 900_000_000_000_000_000
            || credit.unsigned_abs() > 900_000_000_000_000_000
        {
            return Err(Error::Invariant);
        }
        self.accounts
            .get_mut(source)
            .ok_or(Error::Invariant)?
            .balance = debit;
        self.accounts
            .get_mut(target)
            .ok_or(Error::Invariant)?
            .balance = credit;
        self.journals.push(Journal {
            source: source.into(),
            target: target.into(),
            amount,
        });
        Ok(())
    }
    pub fn transfer(
        &mut self,
        actor: &str,
        source: &str,
        target: &str,
        amount: i64,
    ) -> Result<(), Error> {
        let src = self.accounts.get(source).ok_or(Error::Missing)?;
        let dst = self.accounts.get(target).ok_or(Error::Missing)?;
        if src.owner != actor || src.kind != Kind::Customer || dst.kind != Kind::Customer {
            return Err(Error::Forbidden);
        }
        self.post(source, target, amount)
    }
    /// Independent replay from zero balances and immutable journal entries.
    pub fn audit(&self) -> Result<(), Error> {
        let mut replay = self.accounts.clone();
        for a in replay.values_mut() {
            a.balance = 0;
        }
        for j in &self.journals {
            if j.source == j.target || !(1..=MAX_AMOUNT_UZS).contains(&j.amount) {
                return Err(Error::Invariant);
            }
            let src = replay.get_mut(&j.source).ok_or(Error::Invariant)?;
            src.balance = src.balance.checked_sub(j.amount).ok_or(Error::Invariant)?;
            if src.kind != Kind::System && src.balance < 0 {
                return Err(Error::Invariant);
            }
            let dst = replay.get_mut(&j.target).ok_or(Error::Invariant)?;
            dst.balance = dst.balance.checked_add(j.amount).ok_or(Error::Invariant)?;
        }
        if replay != self.accounts
            || replay.values().map(|a| i128::from(a.balance)).sum::<i128>() != 0
        {
            return Err(Error::Invariant);
        }
        Ok(())
    }
}

pub(crate) fn identity(s: &str) -> bool {
    (3..=96).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:@-".contains(&b))
}
pub(crate) fn key(s: &str) -> bool {
    (12..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

use crate::banking::{Direction, Instruction, Outcome};

/// Fixed synthetic fixture, independent of Python's ledger and bank databases.
/// The clearing accounts are offset accounts, not spendable customer balances.
#[derive(Debug, Clone)]
pub struct Lab {
    wallet: Ledger,
    bank: Ledger,
    wallet_requests: BTreeMap<(String, String), (Command, Outcome)>,
    bank_requests: BTreeMap<String, (Command, Outcome)>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    WalletTransfer {
        actor: String,
        key: String,
        source: String,
        target: String,
        amount: i64,
    },
    Bank {
        instruction: Instruction,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub wallet: BTreeMap<String, i64>,
    pub bank: BTreeMap<String, i64>,
    pub wallet_journals: usize,
    pub bank_journals: usize,
    pub wallet_requests: usize,
    pub bank_requests: usize,
}
impl Lab {
    pub fn new() -> Result<Self, Error> {
        let mut wallet = Ledger::default();
        for (id, owner, kind) in [
            ("wallet-clearing", "lab-system", Kind::System),
            ("wallet-alice", "virtual-alice", Kind::Customer),
            ("wallet-bob", "virtual-bob", Kind::Customer),
            ("wallet-merchant", "virtual-merchant", Kind::Merchant),
        ] {
            wallet.open(id, owner, kind)?;
        }
        wallet.post("wallet-clearing", "wallet-alice", 3_500_000)?;
        wallet.post("wallet-clearing", "wallet-bob", 1_500_000)?;
        let mut bank = Ledger::default();
        for (id, owner, kind) in [
            ("bank-opening", "lab-system", Kind::System),
            ("virtual-alice", "virtual-alice", Kind::Customer),
            ("virtual-bob", "virtual-bob", Kind::Customer),
            ("virtual-reserve", "lab-reserve", Kind::Merchant),
        ] {
            bank.open(id, owner, kind)?;
        }
        for (id, amount) in [
            ("virtual-alice", 3_500_000),
            ("virtual-bob", 1_500_000),
            ("virtual-reserve", 10_000_000),
        ] {
            bank.post("bank-opening", id, amount)?;
        }
        Ok(Self {
            wallet,
            bank,
            wallet_requests: BTreeMap::new(),
            bank_requests: BTreeMap::new(),
        })
    }
    /// A duplicate returns the original outcome. Failed bank instructions are
    /// terminal; a failed wallet transfer is rolled back and may be retried.
    pub fn apply(&mut self, command: &Command) -> Result<Outcome, Error> {
        match command {
            Command::WalletTransfer {
                actor,
                key: k,
                source,
                target,
                amount,
            } => {
                if !identity(actor) || !key(k) {
                    return Err(Error::Invalid);
                }
                let slot = (actor.clone(), k.clone());
                if let Some((old, out)) = self.wallet_requests.get(&slot) {
                    return if old == command {
                        Ok(*out)
                    } else {
                        Err(Error::Conflict)
                    };
                }
                self.wallet.transfer(actor, source, target, *amount)?;
                self.wallet_requests
                    .insert(slot, (command.clone(), Outcome::Settled));
                Ok(Outcome::Settled)
            }
            Command::Bank { instruction: i } => {
                i.validate()?;
                if i.provider != "sandbox-virtual" || i.tenant != "tenant-rust-lab" {
                    return Err(Error::Forbidden);
                }
                if let Some((old, out)) = self.bank_requests.get(&i.reference) {
                    return if old == command {
                        Ok(*out)
                    } else {
                        Err(Error::Conflict)
                    };
                }
                let beneficiary = match i.beneficiary.as_str() {
                    "virtual-alice" | "virtual-card-alice" => Some("virtual-alice"),
                    "virtual-bob" | "virtual-card-bob" => Some("virtual-bob"),
                    _ => None,
                };
                let outcome = match beneficiary {
                    None => Outcome::Failed,
                    Some(customer) => {
                        let (src, dst) = match i.direction {
                            Direction::Deposit => (customer, "virtual-reserve"),
                            Direction::Withdrawal => ("virtual-reserve", customer),
                        };
                        match self.bank.post(src, dst, i.amount) {
                            Ok(()) => Outcome::Settled,
                            Err(Error::InsufficientFunds) => Outcome::Failed,
                            Err(e) => return Err(e),
                        }
                    }
                };
                self.bank_requests
                    .insert(i.reference.clone(), (command.clone(), outcome));
                Ok(outcome)
            }
        }
    }
    pub fn lookup(&self, reference: &str) -> Option<Outcome> {
        self.bank_requests.get(reference).map(|(_, o)| *o)
    }
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        self.wallet.audit()?;
        self.bank.audit()?;
        let mut bank = self.bank.balances();
        if bank.remove("bank-opening") != Some(-15_000_000)
            || bank.values().map(|v| i128::from(*v)).sum::<i128>() != 15_000_000
        {
            return Err(Error::Invariant);
        }
        Ok(Snapshot {
            wallet: self.wallet.balances(),
            bank,
            wallet_journals: self.wallet.journal_count(),
            bank_journals: self.bank.journal_count(),
            wallet_requests: self.wallet_requests.len(),
            bank_requests: self.bank_requests.len(),
        })
    }
    pub(crate) fn into_bank(self) -> Ledger {
        self.bank
    }
    pub fn command_count(&self) -> usize {
        self.wallet_requests.len() + self.bank_requests.len()
    }
}
