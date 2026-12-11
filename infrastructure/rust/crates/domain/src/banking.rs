//! Deterministic, sandbox-only route policy and evidence matching. No network IO.
use crate::{
    ledger::{identity, Error},
    PaymentAmount,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Deposit,
    Withdrawal,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Settled,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instruction {
    pub tenant: String,
    pub provider: String,
    pub reference: String,
    pub direction: Direction,
    pub amount: i64,
    pub beneficiary: String,
}
fn provider(s: &str) -> bool {
    s.strip_prefix("sandbox-").is_some_and(|x| {
        (2..=40).contains(&x.len())
            && x.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}
fn reference(s: &str) -> bool {
    (3..=96).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
fn intent_reference(s: &str) -> bool {
    let Some(id) = s.strip_prefix("sp-") else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}
impl Instruction {
    pub fn validate(&self) -> Result<(), Error> {
        if !identity(&self.tenant)
            || !provider(&self.provider)
            || !intent_reference(&self.reference)
            || !reference(&self.beneficiary)
        {
            return Err(Error::Invalid);
        }
        PaymentAmount::try_from(self.amount).map_err(|_| Error::Invalid)?;
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct Route {
    pub tenant: String,
    pub provider: String,
    pub capabilities: BTreeSet<Direction>,
    pub priority: u16,
    pub min: i64,
    pub max: i64,
    pub enabled: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    BankOps,
    BankDispatch,
    BankCallback,
    BankStatement,
}
/// Role parameters are internal policy inputs, NOT authenticated principals.
pub struct Gateway {
    routes: Vec<Route>,
}
impl Route {
    fn accepts(&self, direction: Direction, amount: i64) -> bool {
        self.enabled
            && self.capabilities.contains(&direction)
            && (self.min..=self.max).contains(&amount)
    }
}
impl Gateway {
    pub fn new(routes: Vec<Route>) -> Result<Self, Error> {
        let mut providers = BTreeSet::new();
        for r in &routes {
            if !identity(&r.tenant)
                || !provider(&r.provider)
                || r.capabilities.is_empty()
                || r.priority > 10000
                || r.min > r.max
                || !providers.insert(r.provider.clone())
            {
                return Err(Error::Invalid);
            }
            PaymentAmount::try_from(r.min).map_err(|_| Error::Invalid)?;
            PaymentAmount::try_from(r.max).map_err(|_| Error::Invalid)?;
        }
        Ok(Self { routes })
    }
    pub fn select(
        &self,
        role: Role,
        tenant: &str,
        direction: Direction,
        amount: i64,
        pinned: Option<&str>,
    ) -> Result<&str, Error> {
        if role != Role::BankOps {
            return Err(Error::Forbidden);
        }
        if !identity(tenant) || pinned.is_some_and(|p| !provider(p)) {
            return Err(Error::Invalid);
        }
        PaymentAmount::try_from(amount).map_err(|_| Error::Invalid)?;
        self.routes
            .iter()
            .filter(|r| {
                r.tenant == tenant
                    && r.accepts(direction, amount)
                    && pinned.map_or(true, |p| p == r.provider.as_str())
            })
            .min_by(|a, b| {
                a.priority
                    .cmp(&b.priority)
                    .then(a.provider.cmp(&b.provider))
            })
            .map(|r| r.provider.as_str())
            .ok_or(Error::RouteUnavailable)
    }
    pub fn dispatch(&self, role: Role, i: &Instruction) -> Result<&str, Error> {
        if role != Role::BankDispatch {
            return Err(Error::Forbidden);
        }
        i.validate()?;
        self.routes
            .iter()
            .find(|r| {
                r.tenant == i.tenant && r.provider == i.provider && r.accepts(i.direction, i.amount)
            })
            .map(|r| r.provider.as_str())
            .ok_or(Error::RouteUnavailable)
    }
    /// Disabled routes remain available for status recovery; never pick an alternate.
    pub fn recovery(&self, role: Role, i: &Instruction) -> Result<&str, Error> {
        if role != Role::BankDispatch {
            return Err(Error::Forbidden);
        }
        i.validate()?;
        self.routes
            .iter()
            .find(|r| r.tenant == i.tenant && r.provider == i.provider)
            .map(|r| r.provider.as_str())
            .ok_or(Error::RouteUnavailable)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchState {
    Accepted,
    Unknown,
    NotDispatched,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    AwaitEvidence,
    QueryExistingReference,
    RetrySameReference,
    ManualReview,
}
pub fn recovery_action(state: DispatchState, supports_idempotency: bool) -> Recovery {
    match state {
        DispatchState::Accepted => Recovery::AwaitEvidence,
        DispatchState::Unknown => Recovery::QueryExistingReference,
        DispatchState::NotDispatched if supports_idempotency => Recovery::RetrySameReference,
        DispatchState::NotDispatched => Recovery::ManualReview,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Callback,
    Statement,
}
#[derive(Debug, Clone)]
pub struct Evidence {
    pub channel: Channel,
    pub actor: String,
    pub instruction: Instruction,
    pub status: Outcome,
}
/// Inputs must already be verified by independent authenticated channels. This
/// only matches evidence terms; it does not authenticate, sign or settle funds.
pub fn match_evidence(
    i: &Instruction,
    callback: &Evidence,
    statement: &Evidence,
) -> Result<Outcome, Error> {
    i.validate()?;
    if callback.channel != Channel::Callback
        || statement.channel != Channel::Statement
        || !identity(&callback.actor)
        || !identity(&statement.actor)
        || callback.actor == statement.actor
        || &callback.instruction != i
        || &statement.instruction != i
        || callback.status != statement.status
    {
        return Err(Error::EvidenceMismatch);
    }
    Ok(callback.status)
}
