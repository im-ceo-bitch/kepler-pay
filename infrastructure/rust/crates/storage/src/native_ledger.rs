//! Direct port of PgProcessor account lifecycle, transfer, sandbox funding,
//! _once, _post (transfer/funding subset) and reconcile onto existing schema v9.
//! No snapshot or new money tables.
//! ONLY a disposable database and fixed synthetic service principals. This is
//! not the OIDC path; never expose this module through a public HTTP handler.
use crate::config::Database;
pub mod bank;
mod authorization;
mod customer_recovery;
pub mod security;
pub mod service_runtime;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use spyderpay_domain::{PaymentAmount, SCHEMA_VERSION};
use sqlx::{PgPool, Postgres, Transaction};

const TENANT: &str = "native-ledger-test";
const CLEARING: &str = "8fac72a5-229e-5b17-8446-08ce2786ec61";
const DAILY_LIMIT: i64 = 500_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Config,
    InvalidAmount,
    InvalidId,
    InvalidKey,
    InvalidAccount,
    InvalidReason,
    SameAccount,
    Forbidden,
    Missing,
    Frozen,
    Insufficient,
    Limit,
    Conflict,
    Cancelled,
    Paused,
    Storage,
    Corrupt,
    CommitUnknown,
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

#[derive(Debug, Clone, Copy)]
pub enum TestCustomer {
    Alice,
    Bob,
}
impl TestCustomer {
    fn subject(self) -> &'static str {
        match self {
            Self::Alice => "alice",
            Self::Bob => "bob",
        }
    }
}

fn canonical_id(id: &str) -> Result<String, Error> {
    // Canonical UUID only: do not let PostgreSQL accept alternate spellings.
    if id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(Error::InvalidId);
    }
    Ok(id.to_ascii_lowercase())
}
fn valid_key(key: &str) -> bool {
    (12..=128).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
fn digest(payload: &Value) -> Result<String, Error> {
    // serde_json default map ordering is sorted, but explicitly sort to keep
    // Python compatibility if preserve_order is enabled by another dependency.
    let object = payload.as_object().ok_or(Error::Corrupt)?;
    let sorted: std::collections::BTreeMap<_, _> = object.iter().collect();
    let bytes = serde_json::to_vec(&sorted).map_err(|_| Error::Corrupt)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

type Account = (String, String, String, String, String, String, i64);
#[derive(Clone)]
pub struct NativeLedger {
    pool: PgPool,
    database: Database,
}
impl NativeLedger {
    pub fn local(dsn: &str) -> Result<Self, Error> {
        Self::for_database(dsn, Database::NativeLedger)
    }
    fn for_database(dsn: &str, database: Database) -> Result<Self, Error> {
        Ok(Self {
            pool: database.pool(dsn).map_err(|_| Error::Config)?,
            database,
        })
    }
    async fn begin(&self, read_only: bool) -> Result<Transaction<'_, Postgres>, Error> {
        let mut tx = self.pool.begin().await?;
        if read_only {
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("SET LOCAL search_path = pg_catalog, public")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL lock_timeout = '2s'")
            .execute(&mut *tx)
            .await?;
        let (db, role, login, standby, version): (String, String, String, bool, Option<i32>) = sqlx::query_as(
            "SELECT current_database()::text,current_user::text,session_user::text,pg_is_in_recovery(),(SELECT max(version) FROM public.sp_schema_version)"
        ).fetch_one(&mut *tx).await?;
        if db != self.database.name()
            || role != "spyder_rust_native_ledger"
            || login != role
            || standby
            || version != Some(SCHEMA_VERSION)
        {
            return Err(Error::Config);
        }
        let guard: bool = sqlx::query_scalar(
            "SELECT enabled FROM public.sp_native_ledger_test_guard WHERE singleton",
        )
        .fetch_one(&mut *tx)
        .await?;
        if !guard {
            return Err(Error::Config);
        }
        Ok(tx)
    }

    async fn claim(
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        key: &str,
        data: &Value,
        safe_while_paused: bool,
    ) -> Result<(String, Option<Value>), Error> {
        if !valid_key(key) {
            return Err(Error::InvalidKey);
        }
        let fingerprint = digest(data)?;
        let slot = json!([TENANT, actor]).to_string();
        sqlx::query("INSERT INTO sp_idempotency(actor,idem_key,request_digest) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
            .bind(&slot).bind(key).bind(&fingerprint).execute(&mut **tx).await?;
        let (stored, result): (String, Option<String>) = sqlx::query_as("SELECT request_digest,result::text FROM sp_idempotency WHERE actor=$1 AND idem_key=$2 FOR UPDATE")
            .bind(&slot).bind(key).fetch_one(&mut **tx).await?;
        if stored != fingerprint {
            return Err(Error::Conflict);
        }
        if let Some(result) = result {
            let value: Value = serde_json::from_str(&result).map_err(|_| Error::Corrupt)?;
            if !value.is_object() {
                return Err(Error::Corrupt);
            }
            if data["op"] == "transfer"
                && value.get("cancelled").and_then(Value::as_bool) == Some(true)
            {
                return Err(Error::Cancelled);
            }
            return Ok((slot, Some(value)));
        }
        if !safe_while_paused {
            let allowed: Option<bool> = sqlx::query_scalar("SELECT sp_gate_open()")
                .fetch_one(&mut **tx)
                .await?;
            if allowed != Some(true) {
                return Err(Error::Paused);
            }
        }
        Ok((slot, None))
    }

    async fn finish(
        mut tx: Transaction<'_, Postgres>,
        slot: &str,
        key: &str,
        result: Value,
    ) -> Result<Value, Error> {
        if sqlx::query("UPDATE sp_idempotency SET result=$3::text::jsonb WHERE actor=$1 AND idem_key=$2 AND result IS NULL")
            .bind(slot).bind(key).bind(result.to_string()).execute(&mut *tx).await?.rows_affected() != 1 { return Err(Error::Corrupt); }
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(result)
    }

    async fn audit(
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        action: &str,
        target: &str,
        data: &Value,
    ) -> Result<(), Error> {
        sqlx::query("INSERT INTO sp_audit_events(tenant_id,actor,action,target,payload_hash) VALUES($1,$2,$3,$4,$5)")
            .bind(TENANT).bind(actor).bind(action).bind(target).bind(digest(data)?).execute(&mut **tx).await?;
        Ok(())
    }
    async fn outbox(
        tx: &mut Transaction<'_, Postgres>,
        kind: &str,
        reference: &str,
        payload: &Value,
    ) -> Result<(), Error> {
        sqlx::query("INSERT INTO sp_outbox(tenant_id,event_type,aggregate_id,payload) VALUES($1,$2,$3,$4::text::jsonb)")
            .bind(TENANT).bind(kind).bind(reference).bind(payload.to_string()).execute(&mut **tx).await?;
        Ok(())
    }
    async fn lock_pair(
        tx: &mut Transaction<'_, Postgres>,
        source: &str,
        target: &str,
    ) -> Result<(Account, Account), Error> {
        if source == target {
            return Err(Error::SameAccount);
        }
        let rows: Vec<Account> = sqlx::query_as("SELECT id::text,tenant_id,owner_id,kind,currency,status,balance FROM sp_accounts WHERE id IN ($1::text::uuid,$2::text::uuid) ORDER BY id FOR UPDATE")
            .bind(source).bind(target).fetch_all(&mut **tx).await?;
        let src = rows
            .iter()
            .find(|r| r.0 == source)
            .ok_or(Error::Missing)?
            .clone();
        let dst = rows
            .iter()
            .find(|r| r.0 == target)
            .ok_or(Error::Missing)?
            .clone();
        Ok((src, dst))
    }
    // Private posting kernel: only reachable through the two typed commands below.
    async fn post(
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        kind: &str,
        src: &Account,
        dst: &Account,
        amount: i64,
    ) -> Result<String, Error> {
        Self::post_split(tx, actor, kind, src, dst, amount, None).await
    }
    // All accounts must already be locked in UUID order by the caller.
    async fn post_split(
        tx: &mut Transaction<'_, Postgres>,
        actor: &str,
        kind: &str,
        src: &Account,
        dst: &Account,
        amount: i64,
        fee: Option<(&Account, i64)>,
    ) -> Result<String, Error> {
        let source = &src.0;
        let target = &dst.0;
        let total = amount
            .checked_add(fee.map_or(0, |(_, n)| n))
            .ok_or(Error::InvalidAmount)?;
        if amount <= 0 || total <= 0 || source == target {
            return Err(Error::InvalidAmount);
        }
        if let Some((f, n)) = fee {
            if n <= 0
                || f.0 == *source
                || f.0 == *target
                || f.1 != TENANT
                || f.3 != "merchant"
                || f.4 != "UZS"
                || f.5 != "active"
            {
                return Err(Error::Forbidden);
            }
        }
        if src.1 != TENANT || dst.1 != TENANT {
            return Err(Error::Forbidden);
        }
        if src.4 != "UZS" || dst.4 != "UZS" {
            return Err(Error::Corrupt);
        }
        if src.5 != "active" || dst.5 != "active" {
            return Err(Error::Frozen);
        }
        let system = src.3 == "system";
        if !system {
            if src.6 < total {
                return Err(Error::Insufficient);
            }
            let within: bool = sqlx::query_scalar("SELECT COALESCE(-SUM(p.signed_amount),0)+$2::bigint <= $3::bigint FROM sp_postings p JOIN sp_journals j ON j.id=p.journal_id WHERE p.account_id=$1::text::uuid AND p.signed_amount<0 AND j.created_at>=clock_timestamp()-interval '24 hours' AND j.kind IN ('transfer','merchant_payment','bank_reserve')")
                .bind(source).bind(total).bind(DAILY_LIMIT).fetch_one(&mut **tx).await?;
            if !within {
                return Err(Error::Limit);
            }
        }
        let jid: String = sqlx::query_scalar("INSERT INTO sp_journals(tenant_id,kind,actor,currency) VALUES($1,$2,$3,'UZS') RETURNING id::text")
            .bind(TENANT).bind(kind).bind(actor).fetch_one(&mut **tx).await?;
        sqlx::query("INSERT INTO sp_postings(journal_id,account_id,signed_amount,currency) VALUES($1::text::uuid,$2::text::uuid,$3,'UZS'),($1::text::uuid,$4::text::uuid,$5,'UZS')")
            .bind(&jid).bind(source).bind(-total).bind(target).bind(amount).execute(&mut **tx).await?;
        let debit = sqlx::query("UPDATE sp_accounts SET balance=balance-$1 WHERE id=$2::text::uuid AND ($3::boolean OR balance >= $1)")
            .bind(total).bind(source).bind(system).execute(&mut **tx).await?;
        if debit.rows_affected() != 1 {
            return Err(Error::Corrupt);
        }
        if sqlx::query("UPDATE sp_accounts SET balance=balance+$1 WHERE id=$2::text::uuid")
            .bind(amount)
            .bind(target)
            .execute(&mut **tx)
            .await?
            .rows_affected()
            != 1
        {
            return Err(Error::Missing);
        }
        if let Some((f, n)) = fee {
            sqlx::query("INSERT INTO sp_postings(journal_id,account_id,signed_amount,currency) VALUES($1::text::uuid,$2::text::uuid,$3,'UZS')")
                .bind(&jid).bind(&f.0).bind(n).execute(&mut **tx).await?;
            if sqlx::query("UPDATE sp_accounts SET balance=balance+$1 WHERE id=$2::text::uuid")
                .bind(n)
                .bind(&f.0)
                .execute(&mut **tx)
                .await?
                .rows_affected()
                != 1
            {
                return Err(Error::Corrupt);
            }
        }
        if sqlx::query("UPDATE sp_journals SET sealed=true WHERE id=$1::text::uuid")
            .bind(&jid)
            .execute(&mut **tx)
            .await?
            .rows_affected()
            != 1
        {
            return Err(Error::Corrupt);
        }
        let payload = if let Some((f, n)) = fee {
            json!({"src":source,"dst":target,"amount":amount,"fee":n,"fee_account":f.0})
        } else {
            json!({"src":source,"dst":target,"amount":amount})
        };
        Self::audit(tx, actor, kind, &jid, &payload).await?;
        Self::outbox(
            tx,
            "ledger.journal.created",
            &jid,
            &json!({"journal_id":jid,"type":kind,"currency":"UZS"}),
        )
        .await?;
        Ok(jid)
    }
    /// One transaction for slot, account locks, posting, audit and outbox.
    /// Unknown commit: resolve by retrying only the identical request/key.
    pub async fn transfer(
        &self,
        actor: TestCustomer,
        source: &str,
        target: &str,
        amount: i64,
        key: &str,
    ) -> Result<Value, Error> {
        let tx = self.begin(false).await?;
        Self::transfer_in(tx, actor, source, target, amount, key, false).await
    }

    async fn transfer_in(
        mut tx: Transaction<'_, Postgres>,
        actor: TestCustomer,
        source: &str,
        target: &str,
        amount: i64,
        key: &str,
        enforce_compliance: bool,
    ) -> Result<Value, Error> {
        let amount = PaymentAmount::try_from(amount)
            .map_err(|_| Error::InvalidAmount)?
            .whole_uzs();
        let source = canonical_id(source)?;
        let target = canonical_id(target)?;
        let data = json!({"op":"transfer","source":source,"target":target,"amount":amount,"tenant":TENANT});
        let (slot, prior) = Self::claim(&mut tx, actor.subject(), key, &data, false).await?;
        if let Some(value) = prior {
            if value.get("source").and_then(Value::as_str) != Some(source.as_str())
                || value.get("target").and_then(Value::as_str) != Some(target.as_str())
                || value.get("amount").and_then(Value::as_i64) != Some(amount)
                || value.get("currency").and_then(Value::as_str) != Some("UZS")
                || value
                    .get("journal_id")
                    .and_then(Value::as_str)
                    .and_then(|id| canonical_id(id).ok())
                    .is_none()
            {
                return Err(Error::Corrupt);
            }
            tx.rollback().await?;
            return Ok(value);
        }
        let (src, dst) = Self::lock_pair(&mut tx, &source, &target).await?;
        if src.2 != actor.subject() || src.3 != "customer" || dst.3 != "customer" {
            return Err(Error::Forbidden);
        }
        if enforce_compliance {
            security::enforce_transfer(&mut tx, &src, &dst, amount).await?;
        }
        let jid = Self::post(&mut tx, actor.subject(), "transfer", &src, &dst, amount).await?;
        Self::finish(tx,&slot,key,json!({"journal_id":jid,"source":source,"target":target,"amount":amount,"currency":"UZS"})).await
    }

    /// Trusted, in-process fixture operator only; no HTTP exposure.
    pub async fn create_account(&self, owner: &str, kind: &str, key: &str) -> Result<Value, Error> {
        if !matches!(kind, "customer" | "merchant")
            || !(3..=96).contains(&owner.len())
            || !owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:@-".contains(&b))
        {
            return Err(Error::InvalidAccount);
        }
        let data = json!({"op":"create_account","tenant":TENANT,"owner":owner,"kind":kind});
        let mut tx = self.begin(false).await?;
        let (slot, prior) = Self::claim(&mut tx, "ops", key, &data, false).await?;
        if let Some(value) = prior {
            tx.rollback().await?;
            return Ok(value);
        }
        let id: String = sqlx::query_scalar("INSERT INTO sp_accounts(tenant_id,owner_id,kind,currency) VALUES($1,$2,$3,'UZS') RETURNING id::text").bind(TENANT).bind(owner).bind(kind).fetch_one(&mut *tx).await?;
        let result = json!({"id":id,"tenant_id":TENANT,"owner_id":owner,"kind":kind,"currency":"UZS","status":"active","balance":0});
        Self::audit(&mut tx, "ops", "account_created", &id, &data).await?;
        Self::finish(tx, &slot, key, result).await
    }
    pub async fn freeze(&self, account: &str, reason: &str, key: &str) -> Result<Value, Error> {
        let account = canonical_id(account)?;
        if !(8..=150).contains(&reason.chars().count()) {
            return Err(Error::InvalidReason);
        }
        let data = json!({"op":"freeze","account_id":account,"reason":reason});
        let mut tx = self.begin(false).await?;
        let (slot, prior) = Self::claim(&mut tx, "ops", key, &data, true).await?;
        if let Some(value) = prior {
            tx.rollback().await?;
            return Ok(value);
        }
        let kind: Option<String> = sqlx::query_scalar(
            "SELECT kind FROM sp_accounts WHERE id=$1::text::uuid AND tenant_id=$2 FOR UPDATE",
        )
        .bind(&account)
        .bind(TENANT)
        .fetch_optional(&mut *tx)
        .await?;
        if kind.as_deref() == Some("system") {
            return Err(Error::Forbidden);
        }
        if kind.is_none() {
            return Err(Error::Missing);
        }
        sqlx::query("UPDATE sp_accounts SET status='frozen' WHERE id=$1::text::uuid")
            .bind(&account)
            .execute(&mut *tx)
            .await?;
        Self::audit(&mut tx, "ops", "account_frozen", &account, &data).await?;
        Self::outbox(
            &mut tx,
            "account.frozen",
            &account,
            &json!({"account_id":account}),
        )
        .await?;
        Self::finish(
            tx,
            &slot,
            key,
            json!({"account_id":account,"status":"frozen"}),
        )
        .await
    }
    /// Synthetic credit from the SAME deterministic clearing account as Python.
    pub async fn sandbox_credit(
        &self,
        account: &str,
        amount: i64,
        key: &str,
    ) -> Result<Value, Error> {
        let account = canonical_id(account)?;
        let amount = PaymentAmount::try_from(amount)
            .map_err(|_| Error::InvalidAmount)?
            .whole_uzs();
        let data = json!({"op":"sandbox_credit","account_id":account,"amount":amount});
        let mut tx = self.begin(false).await?;
        let (slot, prior) = Self::claim(&mut tx, "ops", key, &data, false).await?;
        if let Some(value) = prior {
            tx.rollback().await?;
            return Ok(value);
        }
        sqlx::query("INSERT INTO sp_accounts(id,tenant_id,owner_id,kind,currency) VALUES($1::text::uuid,$2,'sandbox-only','system','UZS') ON CONFLICT DO NOTHING").bind(CLEARING).bind(TENANT).execute(&mut *tx).await?;
        let (src, dst) = Self::lock_pair(&mut tx, CLEARING, &account).await?;
        if src.3 != "system" || src.2 != "sandbox-only" || dst.3 != "customer" {
            return Err(Error::Forbidden);
        }
        let jid = Self::post(&mut tx, "ops", "sandbox_credit", &src, &dst, amount).await?;
        Self::finish(tx,&slot,key,json!({"journal_id":jid,"account_id":account,"amount":amount,"currency":"UZS","sandbox":true})).await
    }

    /// Owner-scoped account read; does not rely on the laboratory snapshot.
    pub async fn account(&self, actor: TestCustomer, id: &str) -> Result<Value, Error> {
        let id = canonical_id(id)?;
        let mut tx = self.begin(true).await?;
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(a)::text FROM sp_accounts a WHERE id=$1::text::uuid AND tenant_id=$2 AND owner_id=$3 AND kind='customer'")
            .bind(id).bind(TENANT).bind(actor.subject()).fetch_optional(&mut *tx).await?;
        let value =
            serde_json::from_str(&row.ok_or(Error::Missing)?).map_err(|_| Error::Corrupt)?;
        tx.rollback().await?;
        Ok(value)
    }

    /// Same snapshot isolation as PgProcessor.reconcile; additionally checks sealing.
    /// Fixed test tenant; no customer or network-facing operator endpoint.
    pub async fn reconcile(&self) -> Result<Value, Error> {
        let mut tx = self.begin(true).await?;
        let unbalanced: i64 = sqlx::query_scalar("SELECT count(*) FROM (SELECT j.id FROM sp_journals j LEFT JOIN sp_postings x ON x.journal_id=j.id WHERE j.tenant_id=$1 GROUP BY j.id,j.sealed HAVING count(x.id)<2 OR COALESCE(sum(x.signed_amount),0)<>0 OR NOT j.sealed) q").bind(TENANT).fetch_one(&mut *tx).await?;
        let mismatch: i64 = sqlx::query_scalar("SELECT count(*) FROM sp_accounts a LEFT JOIN (SELECT account_id,sum(signed_amount) total FROM sp_postings GROUP BY account_id) x ON x.account_id=a.id WHERE a.tenant_id=$1 AND a.balance<>COALESCE(x.total,0)").bind(TENANT).fetch_one(&mut *tx).await?;
        let negatives: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sp_accounts WHERE tenant_id=$1 AND kind<>'system' AND balance<0",
        )
        .bind(TENANT)
        .fetch_one(&mut *tx)
        .await?;
        tx.rollback().await?;
        Ok(
            json!({"ok":unbalanced==0 && mismatch==0 && negatives==0,"unbalanced":unbalanced,"balance_mismatch":mismatch,"negative_external":negatives}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn python_digest_vector() {
        let payload = json!({"op":"transfer","source":"00000000-0000-4000-8000-000000000001","target":"00000000-0000-4000-8000-000000000002","amount":100000,"tenant":TENANT});
        assert_eq!(
            digest(&payload).unwrap(),
            "e03048d1354c270d4b5bd158a27446a89687ba11e2c196dca3e8eceb1d7a8306"
        );
        assert_eq!(
            canonical_id("00000000-0000-4000-8000-00000000000A").unwrap(),
            "00000000-0000-4000-8000-00000000000a"
        );
        assert_eq!(canonical_id("invalid"), Err(Error::InvalidId));
    }
}
