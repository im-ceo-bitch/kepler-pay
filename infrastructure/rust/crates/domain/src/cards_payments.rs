//! R03 private, in-memory reference rail. No HTTP exposure, persistence or real card data.
//! Scope and time come from the trusted lab harness, NOT an authenticated API.
use crate::ledger::{identity, key, Error, Kind, Lab, Ledger};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::BTreeMap;
pub mod bank_ops;
pub mod security;
use security::Security;

pub mod recurring_business;
use recurring_business::Extension;

type Hmac256 = Hmac<Sha256>;

// Snapshot fields use canonical static fixture values, not borrowed JSON slices.
// The alias prevents Serde derive from inferring a `'de: 'static` bound.
// Each persisted field MUST retain its validating deserialize_with adapter.
pub type FixtureText = &'static str;
const TTL: i64 = 180;
const MAX_AMOUNT: i64 = 1_000_000;
const DAILY: i64 = 2_000_000;
const COMBINED: i64 = 3_000_000;
const CAPACITY: usize = 10_000;
const TENANT: &str = "tenant-rust-lab";
const MERCHANT: &str = "virtual-merchant";
const FEES: &str = "virtual-p2p-fees";

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Scope {
    pub tenant: String,
    pub owner: String,
    pub session: String,
}
impl Scope {
    fn valid(&self) -> Result<(), Fault> {
        if self.tenant != TENANT
            || !identity(&self.session)
            || !matches!(
                self.owner.as_str(),
                "virtual-alice" | "virtual-bob" | MERCHANT
            )
        {
            return Err(Fault::Forbidden);
        }
        Ok(())
    }
    fn customer(&self) -> Result<(), Fault> {
        self.valid()?;
        if self.owner == MERCHANT {
            Err(Fault::Forbidden)
        } else {
            Ok(())
        }
    }
    fn merchant(&self) -> Result<(), Fault> {
        self.valid()?;
        if self.owner != MERCHANT {
            Err(Fault::Forbidden)
        } else {
            Ok(())
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    Invalid,
    Forbidden,
    Missing,
    Conflict,
    Expired,
    Locked,
    IncorrectCode,
    RateLimit,
    InsufficientFunds,
    Limit,
    Capacity,
    Internal,
}
impl From<Error> for Fault {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid | Error::SameAccount => Self::Invalid,
            Error::Forbidden => Self::Forbidden,
            Error::Missing => Self::Missing,
            Error::Conflict => Self::Conflict,
            Error::InsufficientFunds => Self::InsufficientFunds,
            Error::Capacity => Self::Capacity,
            _ => Self::Internal,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Pending,
    Verified,
    Locked,
    Expired,
    Cancelled,
    Settled,
    Paid,
    Declined,
    Refunded,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Brand {
    Uzcard,
    Humo,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub brand: Brand,
    #[serde(deserialize_with = "security::last4")]
    pub last4: FixtureText,
    pub primary: bool,
    pub revoked: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Linked {
    public: Card,
    owner: String,
    #[serde(deserialize_with = "security::account")]
    account: FixtureText,
    token: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Purpose {
    Link {
        #[serde(deserialize_with = "security::account")]
        account: FixtureText,
    },
    Authenticate {
        card: String,
        operation: String,
        total: i64,
    },
    Mandate {
        card: String,
        id: String,
        total: i64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub id: String,
    pub card_id: String,
    pub state: State,
    pub expires: i64,
    pub attempts_remaining: u8,
}
#[derive(Clone, Serialize, Deserialize)]
struct ChallengeRow {
    public: Challenge,
    scope: Scope,
    purpose: Purpose,
    created: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Card(String),
    Invoice(String),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub source: String,
    pub target: Target,
    pub amount: i64,
    pub fee: i64,
    pub total: i64,
    pub state: State,
    pub expires: i64,
    pub reason: Option<Fault>,
}
#[derive(Clone, Serialize, Deserialize)]
struct OpRow {
    public: Operation,
    scope: Scope,
    #[serde(deserialize_with = "security::account")]
    source_account: FixtureText,
    #[serde(deserialize_with = "security::account")]
    target_account: FixtureText,
    created: i64,
    finalized: Option<i64>,
    challenge: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invoice {
    pub id: String,
    pub merchant: String,
    pub amount: i64,
    pub expires: i64,
    pub state: State,
    pub refunded: i64,
}
#[derive(Clone, Serialize, Deserialize)]
struct InvoiceRow {
    public: Invoice,
    ttl: i64,
    paid_by: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub operation: Operation,
    pub incoming: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub operation: Operation,
    pub invoice: Invoice,
    pub fiscal: bool,
    pub sandbox: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refund {
    pub id: String,
    pub invoice: String,
    pub amount: i64,
    pub sandbox: bool,
}

#[derive(Clone)]
pub struct CardLab {
    extension: Extension,
    bank_records: BTreeMap<String, bank_ops::BankRecord>,
    security: Security,
    bank: Ledger,
    secret: [u8; 32],
    now: i64,
    cards: BTreeMap<String, Linked>,
    challenges: BTreeMap<String, ChallengeRow>,
    challenge_keys: BTreeMap<(String, String), String>,
    ops: BTreeMap<String, OpRow>,
    op_keys: BTreeMap<(String, String), String>,
    invoices: BTreeMap<String, InvoiceRow>,
    invoice_keys: BTreeMap<String, String>,
    refunds: BTreeMap<(String, String), Refund>,
}
fn random_id() -> Result<String, Fault> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|_| Fault::Internal)?;
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    let s: String = b
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<Vec<_>>()
        .join("");
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..]
    ))
}
fn amount(n: i64) -> Result<(), Fault> {
    if (1..=MAX_AMOUNT).contains(&n) {
        Ok(())
    } else {
        Err(Fault::Invalid)
    }
}
fn fixture(owner: &str, name: &str) -> Result<&'static str, Fault> {
    match (owner, name) {
        ("virtual-alice", "virtual-card-alice") => Ok("virtual-alice"),
        ("virtual-bob", "virtual-card-bob") => Ok("virtual-bob"),
        _ => Err(Fault::Missing),
    }
}
fn request(k: &str) -> Result<(), Fault> {
    if key(k) {
        Ok(())
    } else {
        Err(Fault::Invalid)
    }
}
fn capacity(n: usize) -> Result<(), Fault> {
    if n < CAPACITY {
        Ok(())
    } else {
        Err(Fault::Capacity)
    }
}
fn live(s: State) -> bool {
    s == State::Pending
}

impl CardLab {
    pub fn new(now: i64) -> Result<Self, Fault> {
        if !(0..=i64::MAX - 100_000).contains(&now) {
            return Err(Fault::Invalid);
        }
        let mut bank = Lab::new()?.into_bank();
        bank.open(MERCHANT, MERCHANT, Kind::Merchant)?;
        bank.open(FEES, "lab-system", Kind::Merchant)?;
        let mut secret = [0; 32];
        getrandom::getrandom(&mut secret).map_err(|_| Fault::Internal)?;
        Ok(Self {
            bank_records: BTreeMap::new(),
            extension: Extension::default(),
            security: Security::default(),
            bank,
            secret,
            now,
            cards: BTreeMap::new(),
            challenges: BTreeMap::new(),
            challenge_keys: BTreeMap::new(),
            ops: BTreeMap::new(),
            op_keys: BTreeMap::new(),
            invoices: BTreeMap::new(),
            invoice_keys: BTreeMap::new(),
            refunds: BTreeMap::new(),
        })
    }
    /// Only a trusted fixture clock may advance time. No client clock input.
    pub fn advance(&mut self, now: i64) -> Result<(), Fault> {
        if now < self.now || now > i64::MAX - 100_000 {
            return Err(Fault::Invalid);
        }
        self.now = now;
        for c in self.challenges.values_mut() {
            if live(c.public.state) && c.public.expires <= now {
                c.public.state = State::Expired;
            }
        }
        for o in self.ops.values_mut() {
            if live(o.public.state) && o.public.expires <= now {
                o.public.state = State::Expired;
            }
        }
        for i in self.invoices.values_mut() {
            if live(i.public.state) && i.public.expires <= now {
                i.public.state = State::Expired;
            }
        }
        Ok(())
    }
    fn card(&self, p: &Scope, id: &str) -> Result<&Linked, Fault> {
        p.customer()?;
        self.cards
            .get(id)
            .filter(|c| c.owner == p.owner && !c.public.revoked && c.token.is_some())
            .ok_or(Fault::Missing)
    }
    pub fn cards(&self, p: &Scope) -> Result<Vec<Card>, Fault> {
        p.customer()?;
        Ok(self
            .cards
            .values()
            .filter(|c| c.owner == p.owner && !c.public.revoked)
            .map(|c| c.public.clone())
            .collect())
    }
    pub fn card_balance(&self, p: &Scope, id: &str) -> Result<i64, Fault> {
        Ok(self.bank.balance(self.card(p, id)?.account)?)
    }
    pub fn primary(&mut self, p: &Scope, id: &str) -> Result<(), Fault> {
        self.card(p, id)?;
        for c in self.cards.values_mut().filter(|c| c.owner == p.owner) {
            c.public.primary = c.public.id == id;
        }
        Ok(())
    }
    pub fn revoke(&mut self, p: &Scope, id: &str) -> Result<(), Fault> {
        self.card(p, id)?;
        let c = self.cards.get_mut(id).ok_or(Fault::Internal)?;
        c.public.revoked = true;
        c.public.primary = false;
        c.token = None;
        for ch in self
            .challenges
            .values_mut()
            .filter(|c| c.public.card_id == id && live(c.public.state))
        {
            ch.public.state = State::Cancelled;
        }
        if !self
            .cards
            .values()
            .any(|c| c.owner == p.owner && c.public.primary)
        {
            if let Some(next) = self
                .cards
                .values_mut()
                .find(|c| c.owner == p.owner && !c.public.revoked)
            {
                next.public.primary = true;
            }
        }
        Ok(())
    }
    pub fn begin_link(&mut self, p: &Scope, k: &str, name: &str) -> Result<Challenge, Fault> {
        p.customer()?;
        let account = fixture(&p.owner, name)?;
        self.begin(p, k, Purpose::Link { account })
    }
    pub fn begin_auth(&mut self, p: &Scope, k: &str, operation: &str) -> Result<Challenge, Fault> {
        let o = self.operation_row(p, operation)?;
        if o.scope != *p {
            return Err(Fault::Forbidden);
        }
        let purpose = Purpose::Authenticate {
            card: o.public.source.clone(),
            operation: operation.into(),
            total: o.public.total,
        };
        // Existing requests remain queryable; creating new authority requires a pending operation.
        if !self
            .challenge_keys
            .contains_key(&(p.owner.clone(), k.into()))
            && !live(o.public.state)
        {
            return Err(Fault::Conflict);
        }
        self.begin(p, k, purpose)
    }
    fn begin(&mut self, p: &Scope, k: &str, purpose: Purpose) -> Result<Challenge, Fault> {
        p.customer()?;
        request(k)?;
        let slot = (p.owner.clone(), k.into());
        if let Some(id) = self.challenge_keys.get(&slot) {
            let old = &self.challenges[id];
            return if old.scope == *p && old.purpose == purpose {
                Ok(old.public.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        capacity(self.challenges.len())?;
        if self
            .challenges
            .values()
            .filter(|c| c.scope.owner == p.owner && c.created > self.now - 60)
            .count()
            >= 5
        {
            return Err(Fault::RateLimit);
        }
        let card_id = match &purpose {
            Purpose::Link { account } => {
                if self
                    .cards
                    .values()
                    .any(|c| c.account == *account && !c.public.revoked)
                {
                    return Err(Fault::Conflict);
                }
                random_id()?
            }
            Purpose::Authenticate { card, .. } | Purpose::Mandate { card, .. } => {
                self.card(p, card)?;
                card.clone()
            }
        };
        if self.challenges.values().any(|c| {
            live(c.public.state)
                && c.scope.owner == p.owner
                && match (&c.purpose, &purpose) {
                    (Purpose::Link { account: a }, Purpose::Link { account: b }) => a == b,
                    (
                        Purpose::Authenticate { card: a, .. } | Purpose::Mandate { card: a, .. },
                        Purpose::Authenticate { card: b, .. } | Purpose::Mandate { card: b, .. },
                    ) => a == b,
                    _ => false,
                }
        }) {
            return Err(Fault::Conflict);
        }
        let id = random_id()?;
        if self.challenges.contains_key(&id)
            || self.cards.contains_key(&card_id) && matches!(&purpose, Purpose::Link { .. })
        {
            return Err(Fault::Internal);
        }
        let public = Challenge {
            id: id.clone(),
            card_id,
            state: State::Pending,
            expires: self.now + TTL,
            attempts_remaining: 5,
        };
        self.challenges.insert(
            id.clone(),
            ChallengeRow {
                public: public.clone(),
                scope: p.clone(),
                purpose,
                created: self.now,
            },
        );
        self.challenge_keys.insert(slot, id);
        Ok(public)
    }
    fn code(&self, id: &str) -> Result<String, Fault> {
        let mut mac = Hmac256::new_from_slice(&self.secret).map_err(|_| Fault::Internal)?;
        mac.update(b"r03-otp-v1:");
        mac.update(id.as_bytes());
        let out = mac.finalize().into_bytes();
        let n = u32::from_be_bytes([out[0], out[1], out[2], out[3]]) % 1_000_000;
        Ok(format!("{n:06}"))
    }
    /// Local issuer fixture only. Never expose through an API or log the result.
    pub fn issuer_code(&self, id: &str) -> Result<String, Fault> {
        if self
            .challenges
            .get(id)
            .is_some_and(|c| live(c.public.state))
        {
            self.code(id)
        } else {
            Err(Fault::Missing)
        }
    }
    pub fn challenge(&self, p: &Scope, id: &str) -> Result<Challenge, Fault> {
        p.customer()?;
        self.challenges
            .get(id)
            .filter(|c| c.scope == *p)
            .map(|c| c.public.clone())
            .ok_or(Fault::Missing)
    }
    pub fn confirm(&mut self, p: &Scope, id: &str, code: &str) -> Result<Challenge, Fault> {
        let old = self.challenge(p, id)?;
        match old.state {
            State::Verified => return Ok(old),
            State::Expired => return Err(Fault::Expired),
            State::Locked => return Err(Fault::Locked),
            State::Pending => {}
            _ => return Err(Fault::Conflict),
        }
        let expected = self.code(id)?;
        // Compare fixed-size OTP bytes using HMAC verification, not ordinary equality.
        let mut a = Hmac256::new_from_slice(&self.secret).map_err(|_| Fault::Internal)?;
        a.update(b"r03-otp-compare:");
        a.update(expected.as_bytes());
        let tag = a.finalize().into_bytes();
        let mut b = Hmac256::new_from_slice(&self.secret).map_err(|_| Fault::Internal)?;
        b.update(b"r03-otp-compare:");
        if code.len() == 6 {
            b.update(code.as_bytes());
        }
        if code.len() != 6
            || !code.bytes().all(|v| v.is_ascii_digit())
            || b.verify_slice(&tag).is_err()
        {
            let c = self.challenges.get_mut(id).ok_or(Fault::Internal)?;
            c.public.attempts_remaining -= 1;
            if c.public.attempts_remaining == 0 {
                c.public.state = State::Locked;
                return Err(Fault::Locked);
            }
            return Err(Fault::IncorrectCode);
        }
        match self.challenges[id].purpose.clone() {
            Purpose::Link { account } => {
                if self
                    .cards
                    .values()
                    .any(|c| c.account == account && !c.public.revoked)
                {
                    return Err(Fault::Conflict);
                }
                capacity(self.cards.len())?;
                let token = random_id()?;
                if self
                    .cards
                    .values()
                    .any(|c| c.token.as_deref() == Some(token.as_str()))
                    || self.cards.contains_key(&old.card_id)
                {
                    return Err(Fault::Internal);
                }
                let (brand, last4) = if account == "virtual-alice" {
                    (Brand::Uzcard, "0001")
                } else {
                    (Brand::Humo, "0002")
                };
                let primary = !self
                    .cards
                    .values()
                    .any(|c| c.owner == p.owner && c.public.primary);
                self.cards.insert(
                    old.card_id.clone(),
                    Linked {
                        public: Card {
                            id: old.card_id,
                            brand,
                            last4,
                            primary,
                            revoked: false,
                        },
                        owner: p.owner.clone(),
                        account,
                        token: Some(token),
                    },
                );
            }
            Purpose::Authenticate { card, .. } | Purpose::Mandate { card, .. } => {
                self.card(p, &card)?;
            }
        }
        let c = self.challenges.get_mut(id).ok_or(Fault::Internal)?;
        c.public.state = State::Verified;
        Ok(c.public.clone())
    }
    pub fn cancel_challenge(&mut self, p: &Scope, id: &str) -> Result<Challenge, Fault> {
        self.challenge(p, id)?;
        let c = self.challenges.get_mut(id).ok_or(Fault::Internal)?;
        if live(c.public.state) {
            c.public.state = State::Cancelled;
        }
        Ok(c.public.clone())
    }
    pub fn create_invoice(
        &mut self,
        p: &Scope,
        k: &str,
        total: i64,
        ttl: i64,
    ) -> Result<Invoice, Fault> {
        p.merchant()?;
        request(k)?;
        amount(total)?;
        if !(60..=3600).contains(&ttl) {
            return Err(Fault::Invalid);
        }
        if let Some(id) = self.invoice_keys.get(k) {
            let r = &self.invoices[id];
            return if r.public.amount == total && r.ttl == ttl {
                Ok(r.public.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        capacity(self.invoices.len())?;
        let id = random_id()?;
        if self.invoices.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let public = Invoice {
            id: id.clone(),
            merchant: p.owner.clone(),
            amount: total,
            expires: self.now + ttl,
            state: State::Pending,
            refunded: 0,
        };
        self.invoices.insert(
            id.clone(),
            InvoiceRow {
                public: public.clone(),
                ttl,
                paid_by: None,
            },
        );
        self.invoice_keys.insert(k.into(), id);
        Ok(public)
    }
    pub fn invoice(&self, p: &Scope, id: &str) -> Result<Invoice, Fault> {
        p.valid()?;
        self.service_invoice_scope(p, id)?;
        self.invoices
            .get(id)
            .map(|i| i.public.clone())
            .ok_or(Fault::Missing)
    }
    pub fn payment_link(&self, p: &Scope, id: &str) -> Result<String, Fault> {
        p.merchant()?;
        let i = self.invoice(p, id)?;
        if i.merchant != p.owner || !live(i.state) {
            return Err(Fault::Conflict);
        }
        Ok(format!("spiderpay://sandbox/invoice/{}", i.id))
    }
    pub fn cancel_invoice(&mut self, p: &Scope, id: &str) -> Result<Invoice, Fault> {
        p.merchant()?;
        let r = self.invoices.get_mut(id).ok_or(Fault::Missing)?;
        if live(r.public.state) {
            r.public.state = State::Cancelled;
        } else if r.public.state != State::Cancelled {
            return Err(Fault::Conflict);
        }
        Ok(r.public.clone())
    }
    pub fn prepare_transfer(
        &mut self,
        p: &Scope,
        k: &str,
        source: &str,
        target: &str,
        n: i64,
    ) -> Result<Operation, Fault> {
        self.prepare(p, k, source, Target::Card(target.into()), n)
    }
    pub fn prepare_payment(
        &mut self,
        p: &Scope,
        k: &str,
        source: &str,
        invoice: &str,
        merchant: &str,
        n: i64,
    ) -> Result<Operation, Fault> {
        p.customer()?;
        let i = self.invoice(p, invoice)?;
        if i.merchant != merchant || i.amount != n {
            return Err(Fault::Conflict);
        }
        self.prepare(p, k, source, Target::Invoice(invoice.into()), n)
    }
    fn prepare(
        &mut self,
        p: &Scope,
        k: &str,
        source: &str,
        target: Target,
        n: i64,
    ) -> Result<Operation, Fault> {
        p.customer()?;
        request(k)?;
        amount(n)?;
        let slot = (p.owner.clone(), k.into());
        if let Some(id) = self.op_keys.get(&slot) {
            let old = &self.ops[id];
            return if old.scope == *p
                && old.public.source == source
                && old.public.target == target
                && old.public.amount == n
            {
                Ok(old.public.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        capacity(self.ops.len())?;
        let src = self.card(p, source)?.account;
        if self
            .ops
            .values()
            .filter(|o| o.scope.owner == p.owner && o.created > self.now - 60)
            .count()
            >= 5
        {
            return Err(Fault::RateLimit);
        }
        let (dst, fee, expires) = match &target {
            Target::Card(id) => {
                let c = self
                    .cards
                    .get(id)
                    .filter(|c| c.owner != p.owner && !c.public.revoked && c.token.is_some())
                    .ok_or(Fault::Missing)?;
                (c.account, (n * 50 + 9999) / 10000, self.now + 300)
            }
            Target::Invoice(id) => {
                let i = self.invoice(p, id)?;
                if !live(i.state) {
                    return Err(Fault::Conflict);
                }
                (MERCHANT, 0, (self.now + 300).min(i.expires))
            }
        };
        let id = random_id()?;
        if self.ops.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let public = Operation {
            id: id.clone(),
            source: source.into(),
            target,
            amount: n,
            fee,
            total: n + fee,
            state: State::Pending,
            expires,
            reason: None,
        };
        self.ops.insert(
            id.clone(),
            OpRow {
                public: public.clone(),
                scope: p.clone(),
                source_account: src,
                target_account: dst,
                created: self.now,
                finalized: None,
                challenge: None,
            },
        );
        self.op_keys.insert(slot, id);
        Ok(public)
    }
    fn operation_row(&self, p: &Scope, id: &str) -> Result<&OpRow, Fault> {
        p.customer()?;
        self.ops
            .get(id)
            .filter(|o| o.scope.owner == p.owner)
            .ok_or(Fault::Missing)
    }
    pub fn operation(&self, p: &Scope, id: &str) -> Result<Operation, Fault> {
        Ok(self.operation_row(p, id)?.public.clone())
    }
    pub fn activity(&self, p: &Scope) -> Result<Vec<Activity>, Fault> {
        p.customer()?;
        let mut rows: Vec<_> = self
            .ops
            .values()
            .filter(|o| {
                o.scope.owner == p.owner
                    || (o.target_account == p.owner
                        && o.public.state == State::Settled
                        && matches!(&o.public.target, Target::Card(_)))
            })
            .collect();
        rows.sort_by(|a, b| {
            b.created
                .cmp(&a.created)
                .then(b.public.id.cmp(&a.public.id))
        });
        Ok(rows
            .into_iter()
            .take(50)
            .map(|o| Activity {
                operation: o.public.clone(),
                incoming: o.scope.owner != p.owner,
            })
            .collect())
    }
    pub fn cancel_operation(&mut self, p: &Scope, id: &str) -> Result<Operation, Fault> {
        self.operation_row(p, id)?;
        let o = self.ops.get_mut(id).ok_or(Fault::Internal)?;
        if live(o.public.state) {
            o.public.state = State::Cancelled;
        }
        Ok(o.public.clone())
    }
    pub fn execute(&mut self, p: &Scope, id: &str, challenge: &str) -> Result<Operation, Fault> {
        let o = self.operation_row(p, id)?.clone();
        if o.scope != *p {
            return Err(Fault::Forbidden);
        }
        if !live(o.public.state) {
            if o.challenge.is_none() && o.public.state == State::Paid {
                return Err(Fault::Forbidden);
            }
            return if o.challenge.as_deref().is_some_and(|c| c != challenge) {
                Err(Fault::Conflict)
            } else {
                Ok(o.public)
            };
        }
        if self.card(p, &o.public.source)?.account != o.source_account {
            return Err(Fault::Conflict);
        }
        let ch = self
            .challenges
            .get(challenge)
            .filter(|c| c.scope == *p)
            .ok_or(Fault::Forbidden)?;
        if ch.public.state != State::Verified
            || ch.public.expires <= self.now
            || ch.created < o.created
            || ch.purpose
                != (Purpose::Authenticate {
                    card: o.public.source.clone(),
                    operation: id.into(),
                    total: o.public.total,
                })
            || self
                .ops
                .values()
                .any(|x| x.challenge.as_deref() == Some(challenge))
        {
            return Err(Fault::Forbidden);
        }
        self.settle(o, Some(challenge.into()))
    }
    fn settle(&mut self, o: OpRow, challenge: Option<String>) -> Result<Operation, Fault> {
        let p = &o.scope;
        let id = o.public.id.clone();
        self.security_gate(o.source_account, "settlement", &id, o.public.total)?;
        match &o.public.target {
            Target::Card(cid) => {
                if !self.cards.get(cid).is_some_and(|c| {
                    !c.public.revoked
                        && c.token.is_some()
                        && c.account == o.target_account
                        && c.owner != p.owner
                }) {
                    return Err(Fault::Missing);
                }
            }
            Target::Invoice(iid) => {
                if !live(self.invoice(p, iid)?.state) {
                    return Err(Fault::Conflict);
                }
                self.check_service_debt(p, iid, o.public.amount)?;
            }
        }
        let settled = self.ops.values().filter(|x| {
            x.source_account == o.source_account
                && matches!(x.public.state, State::Paid | State::Settled)
                && x.finalized.is_some_and(|t| t > self.now - 86400)
        });
        let (mut total, mut count) = self.recent_bank_debits(o.source_account);
        let mut channel = 0i64;
        for x in settled {
            total += x.public.total;
            count += 1;
            if matches!(&x.public.target, Target::Card(_))
                == matches!(&o.public.target, Target::Card(_))
            {
                channel += x.public.total;
            }
        }
        let reason =
            if channel + o.public.total > DAILY || total + o.public.total > COMBINED || count >= 20
            {
                Some(Fault::Limit)
            } else if self.bank.balance(o.source_account)? < o.public.total {
                Some(Fault::InsufficientFunds)
            } else {
                None
            };
        if reason.is_none() {
            // Stage both principal and fee postings on a copy; publish only after audit.
            let mut next = self.bank.clone();
            next.post(o.source_account, o.target_account, o.public.amount)?;
            if o.public.fee > 0 {
                next.post(o.source_account, FEES, o.public.fee)?;
            }
            next.audit()?;
            if let Target::Invoice(iid) = &o.public.target {
                let inv = self.invoices.get_mut(iid).ok_or(Fault::Internal)?;
                inv.public.state = State::Paid;
                inv.paid_by = Some(id.clone());
            }
            self.bank = next;
        }
        let row = self.ops.get_mut(&id).ok_or(Fault::Internal)?;
        row.public.state = if reason.is_some() {
            State::Declined
        } else if matches!(&o.public.target, Target::Invoice(_)) {
            State::Paid
        } else {
            State::Settled
        };
        row.public.reason = reason;
        row.finalized = Some(self.now);
        row.challenge = challenge;
        Ok(row.public.clone())
    }
    pub fn receipt(&self, p: &Scope, id: &str) -> Result<Receipt, Fault> {
        let o = self.operation(p, id)?;
        if o.state != State::Paid {
            return Err(Fault::Missing);
        }
        let Target::Invoice(iid) = &o.target else {
            return Err(Fault::Missing);
        };
        let invoice = self.invoice(p, iid)?;
        Ok(Receipt {
            operation: o,
            invoice,
            fiscal: false,
            sandbox: true,
        })
    }
    pub fn refund(&mut self, p: &Scope, iid: &str, k: &str, n: i64) -> Result<Refund, Fault> {
        p.merchant()?;
        request(k)?;
        amount(n)?;
        let slot = (iid.into(), k.into());
        if let Some(old) = self.refunds.get(&slot) {
            return if old.amount == n {
                Ok(old.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        self.security_gate(MERCHANT, "refund", iid, n)?;
        capacity(self.refunds.len())?;
        let inv = self.invoices.get(iid).ok_or(Fault::Missing)?;
        if inv.public.state != State::Paid || inv.public.refunded + n > inv.public.amount {
            return Err(Fault::Conflict);
        }
        let op = self
            .ops
            .get(inv.paid_by.as_ref().ok_or(Fault::Internal)?)
            .ok_or(Fault::Internal)?;
        if op.public.state != State::Paid {
            return Err(Fault::Internal);
        }
        let mut next = self.bank.clone();
        next.post(MERCHANT, op.source_account, n)?;
        next.audit()?;
        let id = random_id()?;
        if self.refunds.values().any(|r| r.id == id) {
            return Err(Fault::Internal);
        }
        let r = Refund {
            id,
            invoice: iid.into(),
            amount: n,
            sandbox: true,
        };
        let inv = self.invoices.get_mut(iid).ok_or(Fault::Internal)?;
        inv.public.refunded += n;
        if inv.public.refunded == inv.public.amount {
            inv.public.state = State::Refunded;
        }
        self.bank = next;
        self.refunds.insert(slot, r.clone());
        Ok(r)
    }
    /// Includes the offset account; only for trusted storage reconciliation.
    pub fn ledger_projection(&self) -> Result<crate::ledger::LedgerProjection, Fault> {
        self.balances()?;
        Ok(self.bank.projection()?)
    }
    pub fn balances(&self) -> Result<BTreeMap<String, i64>, Fault> {
        self.bank.audit()?;
        let mut b = self.bank.balances();
        if b.remove("bank-opening") != Some(-15_000_000)
            || b.values().map(|v| i128::from(*v)).sum::<i128>() != 15_000_000
        {
            return Err(Fault::Internal);
        }
        Ok(b)
    }
}
