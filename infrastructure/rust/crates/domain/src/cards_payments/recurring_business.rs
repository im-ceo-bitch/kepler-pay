//! R04 private, single-writer sandbox. No HTTP, live rails, durable scheduler or auth provider.
use super::*;
use serde::{Deserialize, Serialize};
const DAY: i64 = 86_400;
const LAST_TIME: i64 = 253_402_214_400; // 9999-12-01; room for the following calendar month.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cadence {
    Daily,
    Weekly,
    Monthly,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MandateState {
    Pending,
    Active,
    Paused,
    Cancelled,
    Completed,
    Expired,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terms {
    pub card: String,
    pub offer: String,
    pub merchant: String,
    pub amount: i64,
    pub cadence: Cadence,
    pub first: i64,
    pub ends: i64,
    pub max_runs: u8,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    pub merchant: String,
    pub amount: i64,
    pub cadence: Cadence,
    pub service: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mandate {
    pub id: String,
    pub terms: Terms,
    pub state: MandateState,
    pub next_due: i64,
    pub paid_runs: u8,
    pub attempts: u8,
    pub retry_at: i64,
    #[serde(deserialize_with = "security::mandate_reason")]
    pub reason: Option<FixtureText>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub due: i64,
    pub attempt: u8,
    pub amount: i64,
    pub paid: bool,
    pub invoice: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunResult {
    NotDue,
    Paid,
    Declined,
    Paused,
    Expired,
}
#[derive(Clone, Serialize, Deserialize)]
struct Consent {
    public: Mandate,
    scope: Scope,
    created: i64,
    approval: Option<(String, [u8; 32])>,
    history: Vec<Run>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Category {
    Mobile,
    Internet,
    Electricity,
    Gas,
    Water,
    Government,
    Education,
}
pub const CATALOG: [Category; 7] = [
    Category::Mobile,
    Category::Internet,
    Category::Electricity,
    Category::Gas,
    Category::Water,
    Category::Government,
    Category::Education,
];
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceAccount {
    pub id: String,
    pub owner: String,
    pub category: Category,
    pub debt: i64,
    pub favorite: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct Service {
    owner: String,
    category: Category,
    charges: BTreeMap<String, i64>,
    favorite: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Store {
    pub id: String,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Desk {
    pub id: String,
    pub store: String,
    pub name: String,
    pub enabled: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partner {
    pub tenant: String,
    pub id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub desk: String,
    pub reference: String,
    pub invoice: String,
    pub amount: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub gross: i64,
    pub refunded: i64,
    pub net: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub kind: &'static str,
    pub invoice: String,
    pub amount: i64,
    pub signature: [u8; 32],
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Extension {
    offers: BTreeMap<String, Offer>,
    offer_keys: BTreeMap<String, String>,
    mandates: BTreeMap<String, Consent>,
    #[serde(with = "security::pairs")]
    mandate_keys: BTreeMap<(String, String), String>,
    services: BTreeMap<String, Service>,
    service_invoices: BTreeMap<String, String>,
    #[serde(with = "security::pairs")]
    service_keys: BTreeMap<(String, String), String>,
    profile: Option<String>,
    stores: BTreeMap<String, Store>,
    desks: BTreeMap<String, Desk>,
    #[serde(with = "security::pairs")]
    grants: BTreeMap<(String, String), [u8; 32]>,
    #[serde(with = "security::pairs")]
    orders: BTreeMap<(String, String), Order>,
}
fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
fn split(t: i64) -> (i64, i64, i64, i64) {
    let mut days = t / DAY;
    let mut y = 1970;
    loop {
        let year_days = if month_days(y, 2) == 29 { 366 } else { 365 };
        if days < year_days {
            break;
        }
        days -= year_days;
        y += 1;
    }
    let mut m = 1;
    while days >= month_days(y, m) {
        days -= month_days(y, m);
        m += 1;
    }
    (y, m, days + 1, t % DAY)
}
fn next_date(first: i64, due: i64, c: Cadence) -> i64 {
    match c {
        Cadence::Daily => due + DAY,
        Cadence::Weekly => due + 7 * DAY,
        Cadence::Monthly => {
            let (y, m, _, _) = split(due);
            let (_, _, d, sec) = split(first);
            let (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            let days: i64 = (1970..y)
                .map(|v| if month_days(v, 2) == 29 { 366 } else { 365 })
                .sum::<i64>()
                + (1..m).map(|v| month_days(y, v)).sum::<i64>()
                + d.min(month_days(y, m))
                - 1;
            days * DAY + sec
        }
    }
}
fn tag(secret: &[u8; 32], domain: &[u8], parts: &[&str]) -> Result<[u8; 32], Fault> {
    let mut mac = Hmac256::new_from_slice(secret).map_err(|_| Fault::Internal)?;
    mac.update(domain);
    for p in parts {
        mac.update(&(p.len() as u64).to_be_bytes());
        mac.update(p.as_bytes());
    }
    let bytes = mac.finalize().into_bytes();
    let mut out = [0; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}
fn label(s: &str) -> Result<(), Fault> {
    if !s.trim().is_empty() && s.len() <= 96 && !s.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(Fault::Invalid)
    }
}
impl CardLab {
    fn service_owner(&self, p: &Scope, id: &str) -> Result<(), Fault> {
        p.valid()?;
        let s = self.extension.services.get(id).ok_or(Fault::Missing)?;
        if p.owner == s.owner || p.owner == MERCHANT {
            Ok(())
        } else {
            Err(Fault::Missing)
        }
    }
    pub(super) fn service_invoice_scope(&self, p: &Scope, id: &str) -> Result<(), Fault> {
        if let Some(a) = self.extension.service_invoices.get(id) {
            self.service_owner(p, a)?;
        }
        Ok(())
    }
    pub(super) fn check_service_debt(&self, p: &Scope, id: &str, n: i64) -> Result<(), Fault> {
        if let Some(a) = self.extension.service_invoices.get(id) {
            if self.service_account(p, a)?.debt < n {
                return Err(Fault::Conflict);
            }
        }
        Ok(())
    }
    pub fn provision_service(
        &mut self,
        p: &Scope,
        owner: &str,
        category: Category,
    ) -> Result<ServiceAccount, Fault> {
        p.merchant()?;
        if !matches!(owner, "virtual-alice" | "virtual-bob") {
            return Err(Fault::Invalid);
        }
        capacity(self.extension.services.len())?;
        let id = random_id()?;
        if self.extension.services.contains_key(&id) {
            return Err(Fault::Internal);
        }
        self.extension.services.insert(
            id.clone(),
            Service {
                owner: owner.into(),
                category,
                charges: BTreeMap::new(),
                favorite: false,
            },
        );
        self.service_account(p, &id)
    }
    pub fn bill_service(
        &mut self,
        p: &Scope,
        id: &str,
        k: &str,
        n: i64,
    ) -> Result<ServiceAccount, Fault> {
        p.merchant()?;
        request(k)?;
        amount(n)?;
        let s = self.extension.services.get_mut(id).ok_or(Fault::Missing)?;
        if let Some(old) = s.charges.get(k) {
            if *old != n {
                return Err(Fault::Conflict);
            }
        } else {
            capacity(s.charges.len())?;
            s.charges.insert(k.into(), n);
        }
        self.service_account(p, id)
    }
    pub fn service_account(&self, p: &Scope, id: &str) -> Result<ServiceAccount, Fault> {
        self.service_owner(p, id)?;
        let s = &self.extension.services[id];
        let charges: i64 = s.charges.values().sum();
        let paid: i64 = self
            .extension
            .service_invoices
            .iter()
            .filter(|(_, a)| a.as_str() == id)
            .map(|(i, _)| {
                let v = &self.invoices[i].public;
                if matches!(v.state, State::Paid | State::Refunded) {
                    v.amount - v.refunded
                } else {
                    0
                }
            })
            .sum();
        let debt = charges
            .checked_sub(paid)
            .filter(|v| *v >= 0)
            .ok_or(Fault::Internal)?;
        Ok(ServiceAccount {
            id: id.into(),
            owner: s.owner.clone(),
            category: s.category,
            debt,
            favorite: s.favorite,
        })
    }
    pub fn save_service(
        &mut self,
        p: &Scope,
        id: &str,
        favorite: bool,
    ) -> Result<ServiceAccount, Fault> {
        p.customer()?;
        self.service_owner(p, id)?;
        self.extension
            .services
            .get_mut(id)
            .ok_or(Fault::Missing)?
            .favorite = favorite;
        self.service_account(p, id)
    }
    /// Customer-only discovery; never returns another customer's service accounts.
    pub fn service_accounts(&self, p: &Scope) -> Result<Vec<ServiceAccount>, Fault> {
        p.customer()?;
        self.extension
            .services
            .iter()
            .filter(|(_, s)| s.owner == p.owner)
            .map(|(id, _)| self.service_account(p, id))
            .collect()
    }
    pub fn recurring_offer(&self, p: &Scope, id: &str) -> Result<Offer, Fault> {
        p.valid()?;
        let o = self.extension.offers.get(id).ok_or(Fault::Missing)?;
        if let Some(a) = &o.service {
            self.service_owner(p, a)?;
        }
        Ok(o.clone())
    }
    pub fn mandates(&self, p: &Scope) -> Result<Vec<Mandate>, Fault> {
        p.customer()?;
        self.extension
            .mandates
            .iter()
            .filter(|(_, r)| r.scope.owner == p.owner)
            .map(|(id, _)| self.mandate(p, id))
            .collect()
    }
    pub fn saved_services(&self, p: &Scope) -> Result<Vec<ServiceAccount>, Fault> {
        p.customer()?;
        self.extension
            .services
            .iter()
            .filter(|(_, s)| s.owner == p.owner && s.favorite)
            .map(|(id, _)| self.service_account(p, id))
            .collect()
    }
    pub fn service_invoice(
        &mut self,
        p: &Scope,
        id: &str,
        k: &str,
        n: i64,
    ) -> Result<Invoice, Fault> {
        p.customer()?;
        request(k)?;
        amount(n)?;
        self.service_owner(p, id)?;
        let slot = (p.owner.clone(), k.into());
        if let Some(i) = self.extension.service_keys.get(&slot) {
            let v = self.invoice(p, i)?;
            return if v.amount == n
                && self
                    .extension
                    .service_invoices
                    .get(i)
                    .is_some_and(|a| a == id)
            {
                Ok(v)
            } else {
                Err(Fault::Conflict)
            };
        }
        if self.service_account(p, id)?.debt < n {
            return Err(Fault::Conflict);
        }
        capacity(self.extension.service_keys.len())?;
        let shop = Scope {
            owner: MERCHANT.into(),
            ..p.clone()
        };
        let i = self.create_invoice(&shop, &random_id()?, n, 900)?;
        self.extension
            .service_invoices
            .insert(i.id.clone(), id.into());
        self.extension.service_keys.insert(slot, i.id.clone());
        Ok(i)
    }
    pub fn offer(
        &mut self,
        p: &Scope,
        k: &str,
        n: i64,
        cadence: Cadence,
        service: Option<&str>,
    ) -> Result<Offer, Fault> {
        p.merchant()?;
        request(k)?;
        amount(n)?;
        if let Some(id) = service {
            self.service_owner(p, id)?;
        }
        if let Some(id) = self.extension.offer_keys.get(k) {
            let o = &self.extension.offers[id];
            return if o.amount == n && o.cadence == cadence && o.service.as_deref() == service {
                Ok(o.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        capacity(self.extension.offers.len())?;
        let id = random_id()?;
        if self.extension.offers.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let o = Offer {
            id: id.clone(),
            merchant: p.owner.clone(),
            amount: n,
            cadence,
            service: service.map(str::to_owned),
        };
        self.extension.offers.insert(id.clone(), o.clone());
        self.extension.offer_keys.insert(k.into(), id);
        Ok(o)
    }
    pub fn prepare_mandate(&mut self, p: &Scope, k: &str, t: Terms) -> Result<Mandate, Fault> {
        p.customer()?;
        request(k)?;
        amount(t.amount)?;
        let o = self.extension.offers.get(&t.offer).ok_or(Fault::Missing)?;
        if o.merchant != t.merchant || o.amount != t.amount || o.cadence != t.cadence {
            return Err(Fault::Conflict);
        }
        if let Some(a) = &o.service {
            self.service_owner(p, a)?;
        }
        let slot = (p.owner.clone(), k.into());
        if let Some(id) = self.extension.mandate_keys.get(&slot) {
            let old = &self.extension.mandates[id];
            return if old.scope == *p && old.public.terms == t {
                Ok(old.public.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        self.card(p, &t.card)?;
        if self.now > LAST_TIME - 366 * DAY
            || t.first < self.now + 60
            || t.first > self.now + 30 * DAY
            || t.ends < t.first
            || t.ends > self.now + 366 * DAY
            || !(1..=24).contains(&t.max_runs)
        {
            return Err(Fault::Invalid);
        }
        capacity(self.extension.mandates.len())?;
        if self
            .extension
            .mandates
            .values()
            .filter(|r| {
                r.scope.owner == p.owner
                    && (matches!(r.public.state, MandateState::Active | MandateState::Paused)
                        || r.public.state == MandateState::Pending
                            && r.created + 300 > self.now
                            && r.public.terms.first > self.now)
            })
            .count()
            >= 10
        {
            return Err(Fault::Limit);
        }
        let id = random_id()?;
        if self.extension.mandates.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let public = Mandate {
            id: id.clone(),
            next_due: t.first,
            terms: t,
            state: MandateState::Pending,
            paid_runs: 0,
            attempts: 0,
            retry_at: 0,
            reason: None,
        };
        self.extension.mandates.insert(
            id.clone(),
            Consent {
                public: public.clone(),
                scope: p.clone(),
                created: self.now,
                approval: None,
                history: Vec::new(),
            },
        );
        self.extension.mandate_keys.insert(slot, id);
        Ok(public)
    }
    fn mandate_row(&self, p: &Scope, id: &str) -> Result<&Consent, Fault> {
        p.customer()?;
        self.extension
            .mandates
            .get(id)
            .filter(|r| r.scope.owner == p.owner)
            .ok_or(Fault::Missing)
    }
    pub fn mandate(&self, p: &Scope, id: &str) -> Result<Mandate, Fault> {
        let r = self.mandate_row(p, id)?;
        let mut m = r.public.clone();
        if m.state == MandateState::Pending && self.now >= (r.created + 300).min(m.terms.first)
            || matches!(m.state, MandateState::Active | MandateState::Paused)
                && self.now > m.terms.ends
        {
            m.state = MandateState::Expired;
            m.reason = Some("consent_expired");
        }
        Ok(m)
    }
    pub fn mandate_history(&self, p: &Scope, id: &str) -> Result<Vec<Run>, Fault> {
        Ok(self.mandate_row(p, id)?.history.clone())
    }
    pub fn begin_mandate_auth(&mut self, p: &Scope, k: &str, id: &str) -> Result<Challenge, Fault> {
        let r = self.mandate_row(p, id)?;
        if r.scope != *p || self.mandate(p, id)?.state != MandateState::Pending {
            return Err(Fault::Forbidden);
        }
        let purpose = Purpose::Mandate {
            card: r.public.terms.card.clone(),
            id: id.into(),
            total: r.public.terms.amount,
        };
        self.begin(p, k, purpose)
    }
    fn consent_tag(&self, r: &Consent, c: &str) -> Result<[u8; 32], Fault> {
        let t = &r.public.terms;
        let a = t.amount.to_string();
        let f = t.first.to_string();
        let e = t.ends.to_string();
        let n = t.max_runs.to_string();
        let cadence = match t.cadence {
            Cadence::Daily => "daily",
            Cadence::Weekly => "weekly",
            Cadence::Monthly => "monthly",
        };
        let service = self
            .extension
            .offers
            .get(&t.offer)
            .ok_or(Fault::Internal)?
            .service
            .as_deref()
            .unwrap_or("");
        tag(
            &self.secret,
            b"r04-consent-v1",
            &[
                &r.public.id,
                &r.scope.tenant,
                &r.scope.owner,
                &r.scope.session,
                &t.card,
                &t.offer,
                &t.merchant,
                &a,
                cadence,
                &f,
                &e,
                &n,
                service,
                c,
            ],
        )
    }
    pub fn approve_mandate(&mut self, p: &Scope, id: &str, ch: &str) -> Result<Mandate, Fault> {
        let r = self.mandate_row(p, id)?;
        if r.scope != *p {
            return Err(Fault::Forbidden);
        }
        if r.approval.as_ref().is_some_and(|(c, _)| c == ch) {
            return self.mandate(p, id);
        }
        if self.mandate(p, id)?.state != MandateState::Pending {
            return Err(Fault::Conflict);
        }
        self.card(p, &r.public.terms.card)?;
        let c = self
            .challenges
            .get(ch)
            .filter(|c| c.scope == *p)
            .ok_or(Fault::Forbidden)?;
        if c.public.state != State::Verified
            || c.public.expires <= self.now
            || c.created < r.created
            || c.purpose
                != (Purpose::Mandate {
                    card: r.public.terms.card.clone(),
                    id: id.into(),
                    total: r.public.terms.amount,
                })
        {
            return Err(Fault::Forbidden);
        }
        let mac = self.consent_tag(r, ch)?;
        let r = self.extension.mandates.get_mut(id).ok_or(Fault::Internal)?;
        r.approval = Some((ch.into(), mac));
        r.public.state = MandateState::Active;
        Ok(r.public.clone())
    }
    pub fn pause_mandate(&mut self, p: &Scope, id: &str) -> Result<Mandate, Fault> {
        if !matches!(
            self.mandate(p, id)?.state,
            MandateState::Active | MandateState::Paused
        ) {
            return Err(Fault::Conflict);
        }
        let r = self.extension.mandates.get_mut(id).ok_or(Fault::Internal)?;
        r.public.state = MandateState::Paused;
        r.public.reason = Some("user_paused");
        Ok(r.public.clone())
    }
    pub fn cancel_mandate(&mut self, p: &Scope, id: &str) -> Result<Mandate, Fault> {
        if !matches!(
            self.mandate(p, id)?.state,
            MandateState::Pending
                | MandateState::Active
                | MandateState::Paused
                | MandateState::Cancelled
        ) {
            return Err(Fault::Conflict);
        }
        let r = self.extension.mandates.get_mut(id).ok_or(Fault::Internal)?;
        r.public.state = MandateState::Cancelled;
        r.public.reason = Some("user_cancelled");
        Ok(r.public.clone())
    }
    pub fn resume_mandate(&mut self, p: &Scope, id: &str) -> Result<Mandate, Fault> {
        let r = self.mandate_row(p, id)?;
        if r.scope != *p || self.mandate(p, id)?.state != MandateState::Paused {
            return Err(Fault::Forbidden);
        }
        self.card(p, &r.public.terms.card)?;
        let r = self.extension.mandates.get_mut(id).ok_or(Fault::Internal)?;
        let m = &mut r.public;
        while m.next_due <= self.now || m.attempts > 0 {
            m.next_due = next_date(m.terms.first, m.next_due, m.terms.cadence);
            m.attempts = 0;
        }
        m.retry_at = 0;
        m.reason = None;
        m.state = if m.next_due > m.terms.ends {
            MandateState::Completed
        } else {
            MandateState::Active
        };
        Ok(m.clone())
    }
    /// Trusted lab scheduler only. No customer or partner route calls this method.
    pub fn due_mandates(&self) -> Vec<String> {
        let mut due: Vec<_> = self
            .extension
            .mandates
            .values()
            .filter(|r| {
                r.public.state == MandateState::Active
                    && (self.now > r.public.terms.ends
                        || self.now >= r.public.next_due.max(r.public.retry_at))
            })
            .collect();
        due.sort_by(|a, b| {
            a.public
                .next_due
                .cmp(&b.public.next_due)
                .then(a.public.id.cmp(&b.public.id))
        });
        due.into_iter()
            .take(100)
            .map(|r| r.public.id.clone())
            .collect()
    }
    pub fn run_mandate(&mut self, id: &str, membership_allowed: bool) -> Result<RunResult, Fault> {
        let mut next = self.clone();
        let result = next.run_inner(id, membership_allowed)?;
        next.bank.audit()?;
        *self = next;
        Ok(result)
    }
    fn run_inner(&mut self, id: &str, membership_allowed: bool) -> Result<RunResult, Fault> {
        let r = self
            .extension
            .mandates
            .get(id)
            .ok_or(Fault::Missing)?
            .clone();
        let m = &r.public;
        let t = &m.terms;
        if m.state != MandateState::Active {
            return Ok(RunResult::NotDue);
        }
        if self.now > t.ends {
            let m = &mut self
                .extension
                .mandates
                .get_mut(id)
                .ok_or(Fault::Internal)?
                .public;
            m.state = MandateState::Expired;
            m.reason = Some("consent_expired");
            return Ok(RunResult::Expired);
        }
        if self.now < m.next_due.max(m.retry_at) {
            return Ok(RunResult::NotDue);
        }
        let (ch, mac) = r.approval.as_ref().ok_or(Fault::Internal)?;
        if self.consent_tag(&r, ch)? != *mac || m.paid_runs >= t.max_runs {
            return Err(Fault::Internal);
        }
        let service = self
            .extension
            .offers
            .get(&t.offer)
            .ok_or(Fault::Internal)?
            .service
            .clone();
        let reason = if self.security.paused {
            Some("security_paused")
        } else if self.security.frozen.contains(&r.scope.owner) {
            Some("card_frozen")
        } else if !membership_allowed {
            Some("membership_unavailable")
        } else if self.card(&r.scope, &t.card).is_err() {
            Some("card_unavailable")
        } else if self.now - m.next_due >= DAY {
            Some("missed_schedule")
        } else if let Some(a) = &service {
            if self.service_account(&r.scope, a)?.debt < t.amount {
                Some("service_debt_changed")
            } else {
                None
            }
        } else {
            None
        };
        if let Some(reason) = reason {
            if matches!(reason, "security_paused" | "card_frozen") {
                self.record("settlement", &r.scope.owner, id, t.amount, false)?;
            }
            let m = &mut self
                .extension
                .mandates
                .get_mut(id)
                .ok_or(Fault::Internal)?
                .public;
            m.state = MandateState::Paused;
            m.reason = Some(reason);
            return Ok(RunResult::Paused);
        }
        let shop = Scope {
            owner: MERCHANT.into(),
            ..r.scope.clone()
        };
        let inv = self.create_invoice(&shop, &random_id()?, t.amount, 900)?;
        if let Some(a) = service {
            self.extension.service_invoices.insert(inv.id.clone(), a);
        }
        let op = self.prepare_payment(
            &r.scope,
            &random_id()?,
            &t.card,
            &inv.id,
            &t.merchant,
            t.amount,
        )?;
        let row = self.ops.get(&op.id).ok_or(Fault::Internal)?.clone();
        let result = self.settle(row, None)?;
        let paid = result.state == State::Paid;
        if !paid {
            self.cancel_invoice(&shop, &inv.id)?;
        }
        let r = self.extension.mandates.get_mut(id).ok_or(Fault::Internal)?;
        let m = &mut r.public;
        m.attempts += 1;
        r.history.push(Run {
            due: m.next_due,
            attempt: m.attempts,
            amount: t.amount,
            paid,
            invoice: if paid { Some(inv.id) } else { None },
        });
        if paid {
            m.paid_runs += 1;
            m.next_due = next_date(t.first, m.next_due, t.cadence);
            m.attempts = 0;
            m.retry_at = 0;
            m.reason = None;
            if m.paid_runs >= t.max_runs || m.next_due > t.ends {
                m.state = MandateState::Completed;
            }
            Ok(RunResult::Paid)
        } else {
            m.reason = Some(if result.reason == Some(Fault::Limit) {
                "daily_payment_limit"
            } else {
                "insufficient_funds"
            });
            if m.attempts < 3 && self.now + 3600 <= t.ends && self.now + 3600 < m.next_due + DAY {
                m.retry_at = self.now + 3600;
            } else {
                m.state = MandateState::Paused;
                m.retry_at = 0;
            }
            Ok(RunResult::Declined)
        }
    }
    pub fn business_profile(&mut self, p: &Scope, name: &str) -> Result<(), Fault> {
        p.merchant()?;
        label(name)?;
        self.extension.profile = Some(name.into());
        Ok(())
    }
    pub fn create_store(&mut self, p: &Scope, name: &str) -> Result<Store, Fault> {
        p.merchant()?;
        label(name)?;
        if self.extension.profile.is_none() {
            return Err(Fault::Missing);
        }
        capacity(self.extension.stores.len())?;
        let id = random_id()?;
        if self.extension.stores.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let s = Store {
            id: id.clone(),
            name: name.into(),
        };
        self.extension.stores.insert(id, s.clone());
        Ok(s)
    }
    pub fn create_desk(&mut self, p: &Scope, store: &str, name: &str) -> Result<Desk, Fault> {
        p.merchant()?;
        label(name)?;
        if !self.extension.stores.contains_key(store) {
            return Err(Fault::Missing);
        }
        capacity(self.extension.desks.len())?;
        let id = random_id()?;
        if self.extension.desks.contains_key(&id) {
            return Err(Fault::Internal);
        }
        let d = Desk {
            id: id.clone(),
            store: store.into(),
            name: name.into(),
            enabled: true,
        };
        self.extension.desks.insert(id, d.clone());
        Ok(d)
    }
    pub fn enable_desk(&mut self, p: &Scope, desk: &str, enabled: bool) -> Result<(), Fault> {
        p.merchant()?;
        self.extension
            .desks
            .get_mut(desk)
            .ok_or(Fault::Missing)?
            .enabled = enabled;
        Ok(())
    }
    pub fn grant_partner(
        &mut self,
        p: &Scope,
        desk: &str,
        partner: &Partner,
        key: Option<[u8; 32]>,
    ) -> Result<(), Fault> {
        p.merchant()?;
        if partner.tenant != TENANT || !identity(&partner.id) {
            return Err(Fault::Forbidden);
        }
        if !self.extension.desks.contains_key(desk) {
            return Err(Fault::Missing);
        }
        let slot = (desk.into(), partner.id.clone());
        if let Some(key) = key {
            if key == [0; 32] {
                return Err(Fault::Invalid);
            }
            if !self.extension.grants.contains_key(&slot) {
                capacity(self.extension.grants.len())?;
            }
            self.extension.grants.insert(slot, key);
        } else {
            self.extension.grants.remove(&slot);
        }
        Ok(())
    }
    fn partner_key(&self, p: &Partner, desk: &str) -> Result<&[u8; 32], Fault> {
        if p.tenant != TENANT {
            return Err(Fault::Forbidden);
        }
        self.extension
            .grants
            .get(&(desk.into(), p.id.clone()))
            .ok_or(Fault::Forbidden)
    }
    pub fn partner_order(
        &mut self,
        p: &Partner,
        desk: &str,
        k: &str,
        n: i64,
    ) -> Result<Order, Fault> {
        self.partner_key(p, desk)?;
        request(k)?;
        amount(n)?;
        let slot = (desk.into(), k.into());
        if let Some(o) = self.extension.orders.get(&slot) {
            return if o.amount == n {
                Ok(o.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        if !self
            .extension
            .desks
            .get(desk)
            .ok_or(Fault::Missing)?
            .enabled
        {
            return Err(Fault::Conflict);
        }
        capacity(self.extension.orders.len())?;
        let shop = Scope {
            tenant: TENANT.into(),
            owner: MERCHANT.into(),
            session: "partner-lab".into(),
        };
        let i = self.create_invoice(&shop, &random_id()?, n, 900)?;
        let o = Order {
            desk: desk.into(),
            reference: k.into(),
            invoice: i.id,
            amount: n,
        };
        self.extension.orders.insert(slot, o.clone());
        Ok(o)
    }
    pub fn business_report(&self, p: &Scope, desk: &str) -> Result<Report, Fault> {
        p.merchant()?;
        if !self.extension.desks.contains_key(desk) {
            return Err(Fault::Missing);
        }
        let (mut gross, mut refunded) = (0, 0);
        for o in self.extension.orders.values().filter(|o| o.desk == desk) {
            let i = &self.invoices[&o.invoice].public;
            if matches!(i.state, State::Paid | State::Refunded) {
                gross += i.amount;
                refunded += i.refunded;
            }
        }
        Ok(Report {
            gross,
            refunded,
            net: gross - refunded,
        })
    }
    /// Signed snapshot, not a durable event queue or outbound webhook.
    pub fn partner_events(&self, p: &Partner, desk: &str) -> Result<Vec<Event>, Fault> {
        let key = self.partner_key(p, desk)?;
        let mut events = Vec::new();
        for o in self.extension.orders.values().filter(|o| o.desk == desk) {
            let i = &self.invoices[&o.invoice];
            events.push(make_event(
                key,
                desk,
                &o.invoice,
                "invoice.created",
                &o.invoice,
                o.amount,
            )?);
            if let Some(id) = &i.paid_by {
                events.push(make_event(
                    key,
                    desk,
                    id,
                    "invoice.paid",
                    &o.invoice,
                    o.amount,
                )?);
            }
            for r in self.refunds.values().filter(|r| r.invoice == o.invoice) {
                events.push(make_event(
                    key,
                    desk,
                    &r.id,
                    "invoice.refund",
                    &o.invoice,
                    r.amount,
                )?);
            }
        }
        Ok(events)
    }
}
fn make_event(
    key: &[u8; 32],
    desk: &str,
    id: &str,
    kind: &'static str,
    invoice: &str,
    n: i64,
) -> Result<Event, Fault> {
    let signature = tag(
        key,
        b"r04-partner-event-v1",
        &[desk, id, kind, invoice, &n.to_string()],
    )?;
    Ok(Event {
        id: id.into(),
        kind,
        invoice: invoice.into(),
        amount: n,
        signature,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monthly_anchor_leap_and_non_leap() {
        // 2024-01-31 00:00 UTC -> 2024-02-29 -> 2024-03-31.
        let jan = 1_706_659_200;
        let feb = 1_709_164_800;
        let mar = 1_711_843_200;
        assert_eq!(next_date(jan, jan, Cadence::Monthly), feb);
        assert_eq!(next_date(jan, feb, Cadence::Monthly), mar);
        assert_eq!(
            split(next_date(1_738_281_600, 1_738_281_600, Cadence::Monthly)),
            (2025, 2, 28, 0)
        );
    }
    #[test]
    fn signature_changes_with_amount() {
        let k = [9; 32];
        let a = make_event(&k, "desk", "id", "invoice.paid", "invoice", 100).unwrap();
        let b = make_event(&k, "desk", "id", "invoice.paid", "invoice", 101).unwrap();
        assert_ne!(a.signature, b.signature);
    }
}
