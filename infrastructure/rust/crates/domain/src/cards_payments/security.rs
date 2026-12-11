//! R05 trusted lab control plane. No public HTTP, production identity or bank API.
use super::*;
use serde::{de::DeserializeOwned, Deserializer, Serializer};
use sha2::Digest;
use std::collections::BTreeSet;

const MAX_AUDIT: usize = 30_000;
pub const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;

// Serialize tuple-key maps as ordered pairs; JSON object keys cannot be tuples.
pub(super) mod pairs {
    use super::*;
    pub fn serialize<S: Serializer, K: Serialize + Ord, V: Serialize>(
        m: &BTreeMap<K, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        m.iter().collect::<Vec<_>>().serialize(s)
    }
    pub fn deserialize<
        'de,
        D: Deserializer<'de>,
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
    >(
        d: D,
    ) -> Result<BTreeMap<K, V>, D::Error> {
        let entries = Vec::<(K, V)>::deserialize(d)?;
        let mut map = BTreeMap::new();
        for (k, v) in entries {
            if map.insert(k, v).is_some() {
                return Err(serde::de::Error::custom("duplicate key"));
            }
        }
        Ok(map)
    }
}
pub(super) fn account<'de, D: Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    match String::deserialize(d)?.as_str() {
        "virtual-alice" => Ok("virtual-alice"),
        "virtual-bob" => Ok("virtual-bob"),
        MERCHANT => Ok(MERCHANT),
        _ => Err(serde::de::Error::custom("unknown lab account")),
    }
}
pub(super) fn last4<'de, D: Deserializer<'de>>(d: D) -> Result<&'static str, D::Error> {
    match String::deserialize(d)?.as_str() {
        "0001" => Ok("0001"),
        "0002" => Ok("0002"),
        _ => Err(serde::de::Error::custom("unknown fixture card")),
    }
}
pub(super) fn mandate_reason<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<&'static str>, D::Error> {
    Ok(match Option::<String>::deserialize(d)?.as_deref() {
        None => None,
        Some(s) => Some(match s {
            "consent_expired" => "consent_expired",
            "user_paused" => "user_paused",
            "user_cancelled" => "user_cancelled",
            "membership_unavailable" => "membership_unavailable",
            "card_unavailable" => "card_unavailable",
            "missed_schedule" => "missed_schedule",
            "service_debt_changed" => "service_debt_changed",
            "daily_payment_limit" => "daily_payment_limit",
            "insufficient_funds" => "insufficient_funds",
            "security_paused" => "security_paused",
            "card_frozen" => "card_frozen",
            _ => return Err(serde::de::Error::custom("unknown mandate reason")),
        }),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditEntry {
    pub seq: u64,
    pub at: i64,
    pub action: String,
    pub subject: String,
    pub reference: String,
    pub amount: i64,
    pub allowed: bool,
    pub previous: [u8; 32],
    pub tag: [u8; 32],
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Security {
    pub(super) paused: bool,
    pub(super) frozen: BTreeSet<String>,
    audit: Vec<AuditEntry>,
}
fn mac(secret: &[u8; 32], domain: &[u8], bytes: &[u8]) -> Result<Hmac256, Fault> {
    let mut m = Hmac256::new_from_slice(secret).map_err(|_| Fault::Internal)?;
    m.update(domain);
    m.update(bytes);
    Ok(m)
}
fn sign(secret: &[u8; 32], domain: &[u8], bytes: &[u8]) -> Result<[u8; 32], Fault> {
    Ok(mac(secret, domain, bytes)?.finalize().into_bytes().into())
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn body(e: &AuditEntry) -> Result<Vec<u8>, Fault> {
    serde_json::to_vec(&(
        e.seq,
        e.at,
        &e.action,
        &e.subject,
        &e.reference,
        e.amount,
        e.allowed,
        e.previous,
    ))
    .map_err(|_| Fault::Internal)
}
impl CardLab {
    pub(super) fn record(
        &mut self,
        action: &str,
        subject: &str,
        reference: &str,
        amount: i64,
        allowed: bool,
    ) -> Result<(), Fault> {
        if self.security.audit.len() >= MAX_AUDIT {
            return Err(Fault::Capacity);
        }
        let mut e = AuditEntry {
            seq: self.security.audit.len() as u64 + 1,
            at: self.now,
            action: action.into(),
            subject: subject.into(),
            reference: reference.into(),
            amount,
            allowed,
            previous: self.security.audit.last().map(|x| x.tag).unwrap_or([0; 32]),
            tag: [0; 32],
        };
        e.tag = sign(&self.secret, b"r05-audit-v1", &body(&e)?)?;
        self.security.audit.push(e);
        Ok(())
    }
    /// Trusted operator only; not a customer or partner capability.
    pub fn operator_pause(&mut self, paused: bool, reason: &str) -> Result<(), Fault> {
        if !identity(reason) {
            return Err(Fault::Invalid);
        }
        if self.security.paused == paused {
            return Ok(());
        }
        self.record(
            if paused { "pause" } else { "resume" },
            "lab-system",
            reason,
            0,
            true,
        )?;
        self.security.paused = paused;
        Ok(())
    }
    /// Freeze the underlying account, surviving token revocation and re-linking.
    pub fn operator_freeze(
        &mut self,
        account: &str,
        frozen: bool,
        reason: &str,
    ) -> Result<(), Fault> {
        if !matches!(account, "virtual-alice" | "virtual-bob") || !identity(reason) {
            return Err(Fault::Invalid);
        }
        if self.security.frozen.contains(account) == frozen {
            return Ok(());
        }
        self.record(
            if frozen { "freeze" } else { "unfreeze" },
            account,
            reason,
            0,
            true,
        )?;
        if frozen {
            self.security.frozen.insert(account.into());
        } else {
            self.security.frozen.remove(account);
        }
        Ok(())
    }
    pub fn security_status(&self) -> (bool, Vec<String>) {
        (
            self.security.paused,
            self.security.frozen.iter().cloned().collect(),
        )
    }
    pub fn security_audit(&self) -> Result<Vec<AuditEntry>, Fault> {
        self.verify_audit()?;
        Ok(self.security.audit.clone())
    }
    pub(super) fn security_gate(
        &mut self,
        account: &str,
        action: &str,
        reference: &str,
        amount: i64,
    ) -> Result<(), Fault> {
        let allowed = !self.security.paused && !self.security.frozen.contains(account);
        self.record(action, account, reference, amount, allowed)?;
        if allowed {
            Ok(())
        } else {
            Err(Fault::Locked)
        }
    }
    fn verify_audit(&self) -> Result<(), Fault> {
        if self.security.audit.len() > MAX_AUDIT {
            return Err(Fault::Capacity);
        }
        let (mut previous, mut at, mut paused, mut frozen) = ([0; 32], 0, false, BTreeSet::new());
        for (i, e) in self.security.audit.iter().enumerate() {
            if e.seq != i as u64 + 1 || e.previous != previous || e.at < at || e.at > self.now {
                return Err(Fault::Internal);
            }
            mac(&self.secret, b"r05-audit-v1", &body(e)?)?
                .verify_slice(&e.tag)
                .map_err(|_| Fault::Internal)?;
            match e.action.as_str() {
                "pause" => paused = true,
                "resume" => paused = false,
                "freeze" => {
                    frozen.insert(e.subject.clone());
                }
                "unfreeze" => {
                    frozen.remove(&e.subject);
                }
                "settlement" | "refund" | "bank_instruction" => {}
                _ => return Err(Fault::Internal),
            }
            at = e.at;
            previous = e.tag;
        }
        if paused != self.security.paused || frozen != self.security.frozen {
            return Err(Fault::Internal);
        }
        Ok(())
    }
}

// Private serialization adapter: CardLab does not implement public Deserialize.
#[derive(Serialize, Deserialize)]
#[serde(remote = "CardLab")]
struct SnapshotState {
    #[serde(default)]
    bank_records: BTreeMap<String, bank_ops::BankRecord>,
    extension: Extension,
    security: Security,
    bank: Ledger,
    secret: [u8; 32],
    now: i64,
    cards: BTreeMap<String, Linked>,
    challenges: BTreeMap<String, ChallengeRow>,
    #[serde(with = "pairs")]
    challenge_keys: BTreeMap<(String, String), String>,
    ops: BTreeMap<String, OpRow>,
    #[serde(with = "pairs")]
    op_keys: BTreeMap<(String, String), String>,
    invoices: BTreeMap<String, InvoiceRow>,
    invoice_keys: BTreeMap<String, String>,
    #[serde(with = "pairs")]
    refunds: BTreeMap<(String, String), Refund>,
}
#[derive(Serialize, Deserialize)]
struct Payload(#[serde(with = "SnapshotState")] CardLab);
/// Persist the anchor separately from the snapshot in a trusted control plane.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Anchor {
    pub generation: u64,
    pub digest: [u8; 32],
}
#[derive(Serialize, Deserialize)]
struct Signed {
    version: u8,
    generation: u64,
    previous: [u8; 32],
    payload: Vec<u8>,
    tag: [u8; 32],
}
fn decode<T: DeserializeOwned>(b: &[u8]) -> Result<T, Fault> {
    serde_json::from_slice(b).map_err(|_| Fault::Internal)
}
fn signed_bytes(s: &Signed) -> Result<Vec<u8>, Fault> {
    serde_json::to_vec(&(s.version, s.generation, s.previous, &s.payload))
        .map_err(|_| Fault::Internal)
}
fn valid_key(key: &[u8; 32]) -> Result<(), Fault> {
    if *key == [0; 32] {
        Err(Fault::Invalid)
    } else {
        Ok(())
    }
}
impl CardLab {
    /// Snapshot contains test secrets and must be stored confidentially. HMAC is not encryption.
    pub fn checkpoint(
        &self,
        key: &[u8; 32],
        previous: Option<Anchor>,
    ) -> Result<(Vec<u8>, Anchor), Fault> {
        valid_key(key)?;
        self.balances()?;
        self.verify_audit()?;
        let payload = serde_json::to_vec(&Payload(self.clone())).map_err(|_| Fault::Internal)?;
        if payload.len() > MAX_SNAPSHOT_BYTES / 4 {
            return Err(Fault::Capacity);
        }
        let generation = match previous {
            None => 1,
            Some(a) => a
                .generation
                .checked_add(1)
                .filter(|_| a.generation > 0)
                .ok_or(Fault::Capacity)?,
        };
        let mut s = Signed {
            version: 1,
            generation,
            previous: previous.map(|a| a.digest).unwrap_or([0; 32]),
            payload,
            tag: [0; 32],
        };
        s.tag = sign(key, b"r05-snapshot-v1", &signed_bytes(&s)?)?;
        let bytes = serde_json::to_vec(&s).map_err(|_| Fault::Internal)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(Fault::Capacity);
        }
        let anchor = Anchor {
            generation,
            digest: digest(&bytes),
        };
        Ok((bytes, anchor))
    }
    /// Never restore without the separately trusted expected generation and digest.
    pub fn restore(bytes: &[u8], key: &[u8; 32], expected: Anchor) -> Result<Self, Fault> {
        valid_key(key)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES
            || expected.generation == 0
            || digest(bytes) != expected.digest
        {
            return Err(Fault::Invalid);
        }
        let s: Signed = decode(bytes)?;
        if s.version != 1
            || s.generation != expected.generation
            || s.payload.len() > MAX_SNAPSHOT_BYTES / 4
        {
            return Err(Fault::Invalid);
        }
        mac(key, b"r05-snapshot-v1", &signed_bytes(&s)?)?
            .verify_slice(&s.tag)
            .map_err(|_| Fault::Forbidden)?;
        let Payload(lab) = decode(&s.payload)?;
        lab.balances()?;
        lab.verify_audit()?;
        Ok(lab)
    }
}

impl CardLab {
    /// Bounded trusted worker tick. No wall-clock or membership input from clients.
    /// Caller must checkpoint and publish the new anchor before acknowledging a batch.
    pub fn worker_tick(
        &mut self,
        now: i64,
        mut membership: impl FnMut(&str) -> bool,
    ) -> Result<Vec<(String, recurring_business::RunResult)>, Fault> {
        if now > 253_402_214_400 {
            return Err(Fault::Invalid);
        }
        let mut next = self.clone();
        next.advance(now)?;
        let mut results = Vec::new();
        for id in next.due_mandates() {
            let allowed = membership(&id);
            let result = next.run_mandate(&id, allowed)?;
            results.push((id, result));
        }
        next.balances()?;
        next.verify_audit()?;
        *self = next;
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshot_records_are_owned_and_fixture_values_are_validated() {
        fn require_owned<T: DeserializeOwned>() {}
        require_owned::<Card>();
        require_owned::<Linked>();
        require_owned::<Purpose>();
        require_owned::<ChallengeRow>();
        require_owned::<OpRow>();
        require_owned::<recurring_business::Mandate>();
        require_owned::<Extension>();
        require_owned::<Payload>();

        let card = serde_json::json!({
            "id": "fixture", "brand": "Uzcard", "last4": "0001",
            "primary": true, "revoked": false
        });
        let parsed: Card = serde_json::from_value(card.clone()).unwrap();
        assert_eq!(parsed.last4, "0001");
        let mut invalid = card;
        invalid["last4"] = serde_json::json!("9999");
        assert!(serde_json::from_value::<Card>(invalid).is_err());

        let link = serde_json::json!({"Link": {"account": "virtual-alice"}});
        assert!(matches!(
            serde_json::from_value::<Purpose>(link).unwrap(),
            Purpose::Link { account: "virtual-alice" }
        ));
        let invalid = serde_json::json!({"Link": {"account": "foreign-account"}});
        assert!(serde_json::from_value::<Purpose>(invalid).is_err());
    }

    #[test]
    fn audit_rejects_mutated_and_removed_records() {
        let mut l = CardLab::new(1_800_000_000).unwrap();
        l.operator_pause(true, "incident").unwrap();
        l.operator_freeze("virtual-alice", true, "review").unwrap();
        let mut bad = l.clone();
        bad.security.audit[0].reference = "edited".into();
        assert!(bad.security_audit().is_err());
        l.security.audit.remove(0);
        assert!(l.security_audit().is_err());
    }
    #[test]
    fn audit_rejects_control_state_mismatch() {
        let mut l = CardLab::new(1_800_000_000).unwrap();
        l.operator_pause(true, "incident").unwrap();
        l.security.paused = false;
        assert!(l.security_audit().is_err());
    }
}
