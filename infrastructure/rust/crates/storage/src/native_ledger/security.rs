//! Private, disposable security acceptance contour. No public login, real KYC,
//! OIDC or production authority. Sessions are issued only by a trusted fixture.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureRole {
    Alice,
    Bob,
    Maker,
    Reviewer,
}
impl FixtureRole {
    fn subject(self) -> &'static str {
        match self {
            Self::Alice => "alice",
            Self::Bob => "bob",
            Self::Maker => "compliance-maker",
            Self::Reviewer => "compliance-reviewer",
        }
    }
    fn from_subject(s: &str) -> Result<Self, Error> {
        match s {
            "alice" => Ok(Self::Alice),
            "bob" => Ok(Self::Bob),
            "compliance-maker" => Ok(Self::Maker),
            "compliance-reviewer" => Ok(Self::Reviewer),
            _ => Err(Error::Corrupt),
        }
    }
    pub(super) fn customer(self) -> Result<TestCustomer, Error> {
        match self {
            Self::Alice => Ok(TestCustomer::Alice),
            Self::Bob => Ok(TestCustomer::Bob),
            _ => Err(Error::Forbidden),
        }
    }
}

#[derive(Clone)]
pub struct NativeSecurity {
    pub(super) ledger: NativeLedger,
}

fn token_hash(token: &str) -> Result<String, Error> {
    if token.len() != 64
        || !token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::Forbidden);
    }
    Ok(format!("{:x}", Sha256::digest(token.as_bytes())))
}
fn policy(tier: &str, amount: i64, volume: i64, count: i64) -> Result<(), Error> {
    let (single, daily, velocity) = match tier {
        "standard" => (10_000_000, 30_000_000, 10),
        "enhanced" => (50_000_000, 100_000_000, 30),
        _ => return Err(Error::Forbidden),
    };
    if amount < 0 || volume < 0 || count < 0 {
        return Err(Error::Corrupt);
    }
    if amount > single
        || volume.checked_add(amount).ok_or(Error::Limit)? > daily
        || (amount > 0 && count >= velocity)
    {
        return Err(Error::Limit);
    }
    Ok(())
}
async fn tier(tx: &mut Transaction<'_, Postgres>, account: &str) -> Result<String, Error> {
    // Check the latest review, including undecided/rejected reviews; never fall
    // back to an earlier approval. Caller holds the account row lock.
    let review: Option<(String,bool)> = sqlx::query_as("SELECT r.tier,COALESCE(d.decision='approved' AND r.kyc='verified' AND r.screening='clear' AND r.created_at>=clock_timestamp()-interval '24 hours' AND r.created_at<=d.decided_at AND d.decided_at<=clock_timestamp(),false) FROM sp_compliance_reviews r LEFT JOIN sp_compliance_decisions d ON d.review_id=r.id WHERE r.tenant_id=$1 AND r.account_id=$2::text::uuid ORDER BY r.created_at DESC,r.id DESC LIMIT 1")
        .bind(TENANT).bind(account).fetch_optional(&mut **tx).await?;
    match review {
        Some((t, true)) if matches!(t.as_str(), "standard" | "enhanced") => Ok(t),
        _ => Err(Error::Forbidden),
    }
}
pub(super) async fn enforce_transfer(
    tx: &mut Transaction<'_, Postgres>,
    source: &Account,
    target: &Account,
    amount: i64,
) -> Result<(), Error> {
    if source.1 != TENANT || target.1 != TENANT {
        return Err(Error::Forbidden);
    }
    tier(tx, &target.0).await?;
    let t = tier(tx, &source.0).await?;
    // Same owner-lock namespace as Python compliance.enforce. The same lock
    // spans checks and commit, even if the sender uses different accounts.
    let lock = json!(["spyderpay-risk-owner-v1", TENANT, source.2]).to_string();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(lock)
        .execute(&mut **tx)
        .await?;
    let (volume,count): (i64,i64) = sqlx::query_as("SELECT (COALESCE((SELECT sum(i.amount) FROM sp_bank_intents i JOIN sp_accounts a ON a.id=i.account_id AND a.tenant_id=i.tenant_id WHERE i.tenant_id=$1 AND a.owner_id=$2 AND i.created_at>=now()-interval '24 hours'),0)+COALESCE((SELECT sum(-p.signed_amount) FROM sp_postings p JOIN sp_journals j ON j.id=p.journal_id JOIN sp_accounts a ON a.id=p.account_id AND a.tenant_id=j.tenant_id WHERE j.tenant_id=$1 AND a.owner_id=$2 AND a.kind IN ('customer','merchant') AND p.signed_amount<0 AND j.kind IN ('transfer','merchant_payment','merchant_refund') AND j.created_at>=now()-interval '24 hours'),0))::bigint, (SELECT count(*) FROM sp_bank_intents i JOIN sp_accounts a ON a.id=i.account_id AND a.tenant_id=i.tenant_id WHERE i.tenant_id=$1 AND a.owner_id=$2 AND i.created_at>=now()-interval '24 hours')+(SELECT count(*) FROM sp_postings p JOIN sp_journals j ON j.id=p.journal_id JOIN sp_accounts a ON a.id=p.account_id AND a.tenant_id=j.tenant_id WHERE j.tenant_id=$1 AND a.owner_id=$2 AND a.kind IN ('customer','merchant') AND p.signed_amount<0 AND j.kind IN ('transfer','merchant_payment','merchant_refund') AND j.created_at>=now()-interval '24 hours')")
        .bind(TENANT).bind(&source.2).fetch_one(&mut **tx).await?;
    policy(&t, amount, volume, count)
}

impl NativeSecurity {
    pub fn local(dsn: &str) -> Result<Self, Error> {
        Ok(Self {
            ledger: NativeLedger::for_database(dsn, Database::NativeSecurity)?,
        })
    }
    pub fn runtime_fixture(dsn: &str) -> Result<Self, Error> {
        Ok(Self {
            ledger: NativeLedger::for_database(dsn, Database::NativeRuntime)?,
        })
    }
    /// Trusted fixture driver only. Never expose as an unauthenticated endpoint.
    /// Token is returned once, only a SHA-256 digest is stored. No logging.
    pub async fn issue_fixture(&self, role: FixtureRole, ttl: i64) -> Result<String, Error> {
        if !(1..=3600).contains(&ttl) {
            return Err(Error::InvalidAmount);
        }
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|_| Error::Storage)?;
        let token: String = bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let mut tx = self.ledger.begin(false).await?;
        let id: String=sqlx::query_scalar("INSERT INTO sp_native_security_sessions(subject,token_hash,expires_at) VALUES($1,$2,clock_timestamp()+$3::bigint*interval '1 second') RETURNING id::text")
            .bind(role.subject()).bind(token_hash(&token)?).bind(ttl).fetch_one(&mut *tx).await?;
        NativeLedger::audit(
            &mut tx,
            "fixture-issuer",
            "session_issued",
            &id,
            &json!({"subject":role.subject(),"ttl":ttl}),
        )
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(token)
    }
    pub(super) async fn authenticate(
        tx: &mut Transaction<'_, Postgres>,
        token: &str,
    ) -> Result<(String, FixtureRole), Error> {
        // FOR UPDATE serializes a mutation and revocation. Clock checked after
        // row acquisition so a long wait cannot resurrect an expired session.
        let row: Option<(String,String)>=sqlx::query_as("SELECT id::text,subject FROM sp_native_security_sessions WHERE token_hash=$1 FOR UPDATE")
            .bind(token_hash(token)?).fetch_optional(&mut **tx).await?;
        let (id, subject) = row.ok_or(Error::Forbidden)?;
        let valid: bool=sqlx::query_scalar("SELECT revoked_at IS NULL AND expires_at>clock_timestamp() FROM sp_native_security_sessions WHERE id=$1::text::uuid").bind(&id).fetch_one(&mut **tx).await?;
        if !valid {
            return Err(Error::Forbidden);
        }
        Ok((id, FixtureRole::from_subject(&subject)?))
    }
    pub async fn revoke_self(&self, token: &str) -> Result<(), Error> {
        let mut tx = self.ledger.begin(false).await?;
        let (id, role) = Self::authenticate(&mut tx, token).await?;
        sqlx::query("UPDATE sp_native_security_sessions SET revoked_at=clock_timestamp() WHERE id=$1::text::uuid AND revoked_at IS NULL").bind(&id).execute(&mut *tx).await?;
        NativeLedger::audit(
            &mut tx,
            role.subject(),
            "session_revoked",
            &id,
            &json!({"subject":role.subject()}),
        )
        .await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)
    }
    async fn lock_account(tx: &mut Transaction<'_, Postgres>, account: &str) -> Result<(), Error> {
        let exists: Option<String>=sqlx::query_scalar("SELECT id::text FROM sp_accounts WHERE tenant_id=$1 AND id=$2::text::uuid AND kind IN ('customer','merchant') FOR UPDATE").bind(TENANT).bind(account).fetch_optional(&mut **tx).await?;
        exists.ok_or(Error::Missing)?;
        Ok(())
    }
    pub async fn record(
        &self,
        token: &str,
        account: &str,
        kyc: &str,
        screening: &str,
        tier: &str,
        evidence: &str,
        key: &str,
    ) -> Result<Value, Error> {
        let account = canonical_id(account)?;
        if !matches!(kyc, "verified" | "rejected" | "pending")
            || !matches!(screening, "clear" | "hit" | "pending")
            || !matches!(tier, "standard" | "enhanced")
            || !valid_key(evidence)
        {
            return Err(Error::InvalidReason);
        }
        let data = json!({"op":"compliance_record","account":account,"kyc":kyc,"screening":screening,"tier":tier,"evidence_ref":evidence});
        let mut tx = self.ledger.begin(false).await?;
        let (_, role) = Self::authenticate(&mut tx, token).await?;
        if role != FixtureRole::Maker {
            return Err(Error::Forbidden);
        }
        let (slot, prior) = NativeLedger::claim(&mut tx, role.subject(), key, &data, false).await?;
        if let Some(value) = prior {
            tx.rollback().await?;
            return Ok(value);
        }
        Self::lock_account(&mut tx, &account).await?;
        let row: Option<String>=sqlx::query_scalar("INSERT INTO sp_compliance_reviews(tenant_id,account_id,kyc,screening,tier,evidence_ref,maker) VALUES($1,$2::text::uuid,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING RETURNING to_jsonb(sp_compliance_reviews)::text")
            .bind(TENANT).bind(&account).bind(kyc).bind(screening).bind(tier).bind(evidence).bind(role.subject()).fetch_optional(&mut *tx).await?;
        let value: Value =
            serde_json::from_str(&row.ok_or(Error::Conflict)?).map_err(|_| Error::Corrupt)?;
        let id = value["id"].as_str().ok_or(Error::Corrupt)?;
        NativeLedger::audit(&mut tx, role.subject(), "compliance_record", id, &data).await?;
        NativeLedger::outbox(
            &mut tx,
            "compliance.review.created",
            id,
            &json!({"account_id":account,"review_id":id}),
        )
        .await?;
        NativeLedger::finish(tx, &slot, key, value).await
    }
    pub async fn decide(
        &self,
        token: &str,
        review: &str,
        decision: &str,
        key: &str,
    ) -> Result<Value, Error> {
        let review = canonical_id(review)?;
        if !matches!(decision, "approved" | "rejected") {
            return Err(Error::InvalidReason);
        }
        let data = json!({"op":"compliance_decide","review_id":review,"decision":decision});
        let mut tx = self.ledger.begin(false).await?;
        let (_, role) = Self::authenticate(&mut tx, token).await?;
        if role != FixtureRole::Reviewer {
            return Err(Error::Forbidden);
        }
        let (slot, prior) = NativeLedger::claim(&mut tx, role.subject(), key, &data, false).await?;
        if let Some(value) = prior {
            tx.rollback().await?;
            return Ok(value);
        }
        let row: Option<(String,String,String,String)>=sqlx::query_as("SELECT account_id::text,maker,kyc,screening FROM sp_compliance_reviews WHERE tenant_id=$1 AND id=$2::text::uuid").bind(TENANT).bind(&review).fetch_optional(&mut *tx).await?;
        let (account, maker, kyc, screening) = row.ok_or(Error::Missing)?;
        Self::lock_account(&mut tx, &account).await?;
        if maker == role.subject()
            || (decision == "approved" && (kyc != "verified" || screening != "clear"))
        {
            return Err(Error::Forbidden);
        }
        let row: Option<String>=sqlx::query_scalar("INSERT INTO sp_compliance_decisions(review_id,reviewer,decision,decided_at) VALUES($1::text::uuid,$2,$3,clock_timestamp()) ON CONFLICT DO NOTHING RETURNING to_jsonb(sp_compliance_decisions)::text").bind(&review).bind(role.subject()).bind(decision).fetch_optional(&mut *tx).await?;
        let value: Value =
            serde_json::from_str(&row.ok_or(Error::Conflict)?).map_err(|_| Error::Corrupt)?;
        NativeLedger::audit(
            &mut tx,
            role.subject(),
            "compliance_decision",
            &review,
            &json!({"decision":decision}),
        )
        .await?;
        NativeLedger::finish(tx, &slot, key, value).await
    }
    pub async fn transfer(
        &self,
        token: &str,
        source: &str,
        target: &str,
        amount: i64,
        key: &str,
    ) -> Result<Value, Error> {
        let mut tx = self.ledger.begin(false).await?;
        let (_, role) = Self::authenticate(&mut tx, token).await?;
        NativeLedger::transfer_in(tx, role.customer()?, source, target, amount, key, true).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_risk_limits() {
        assert_eq!(policy("standard", 10_000_000, 20_000_000, 9), Ok(()));
        assert_eq!(policy("standard", 10_000_001, 0, 0), Err(Error::Limit));
        assert_eq!(policy("standard", 1, 30_000_000, 0), Err(Error::Limit));
        assert_eq!(policy("standard", 1, 0, 10), Err(Error::Limit));
        assert_eq!(policy("enhanced", 50_000_000, 50_000_000, 29), Ok(()));
        assert_eq!(policy("unknown", 1, 0, 0), Err(Error::Forbidden));
        assert_eq!(policy("standard", 1, i64::MAX, 0), Err(Error::Limit));
        assert_eq!(token_hash(&"a".repeat(64)).unwrap().len(), 64);
        assert_eq!(token_hash(&"A".repeat(64)), Err(Error::Forbidden));
    }
}
