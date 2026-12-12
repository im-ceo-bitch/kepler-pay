//! Direct port of the synthetic BankCards/MoneyMovement workflow to the native
//! ledger. No PAN, external banking, HTTP exposure or real money. Fixed test
//! identities only; the caller is a trusted fixture driver, not an auth service.
use super::*;
pub mod payment;
use hmac::{Hmac, Mac};
type HmacSha256 = Hmac<Sha256>;
const FEES: &str = "00000000-0000-4000-8000-000000000013";
const RESERVE: &str = "00000000-0000-4000-8000-000000000014";
const MAX_P2P: i64 = 1_000_000;
const DAILY_P2P: i64 = 2_000_000;
const TTL: i64 = 180;
const QUOTE_TTL: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankError {
    Ledger(Error),
    Invalid,
    Missing,
    Conflict,
    Forbidden,
    RateLimit,
    Paused,
}
impl From<Error> for BankError {
    fn from(e: Error) -> Self {
        Self::Ledger(e)
    }
}
impl From<sqlx::Error> for BankError {
    fn from(e: sqlx::Error) -> Self {
        Self::Ledger(e.into())
    }
}
type ResultB<T> = Result<T, BankError>;
#[derive(Clone)]
pub struct BankScope {
    customer: TestCustomer,
    session: String,
}
impl BankScope {
    pub fn fixture(customer: TestCustomer, session: &str) -> ResultB<Self> {
        if !valid_key(session) {
            return Err(BankError::Invalid);
        }
        Ok(Self {
            customer,
            session: session.into(),
        })
    }
    fn owner(&self) -> &'static str {
        self.customer.subject()
    }
}
#[derive(Clone)]
pub struct NativeBank {
    ledger: NativeLedger,
    key: [u8; 32],
}
fn mac(key: &[u8; 32], data: &[u8]) -> [u8; 32] {
    let mut h = HmacSha256::new_from_slice(key).expect("fixed-size HMAC key");
    h.update(data);
    h.finalize().into_bytes().into()
}
fn terms(amount: i64) -> ResultB<(i64, i64)> {
    if !(1..=MAX_P2P).contains(&amount) {
        return Err(BankError::Invalid);
    }
    let fee = (amount * 50 + 9999) / 10000;
    Ok((fee, amount + fee))
}
fn identifier(s: &str) -> ResultB<String> {
    let id = canonical_id(s)?;
    if id != s {
        return Err(BankError::Invalid);
    }
    Ok(id)
}
fn val<'a>(v: &'a Value, name: &str) -> ResultB<&'a str> {
    v[name].as_str().ok_or(BankError::Ledger(Error::Corrupt))
}
fn num(v: &Value, name: &str) -> ResultB<i64> {
    v[name].as_i64().ok_or(BankError::Ledger(Error::Corrupt))
}
fn decode(s: String) -> ResultB<Value> {
    serde_json::from_str(&s).map_err(|_| BankError::Ledger(Error::Corrupt))
}
fn public_challenge(v: &Value) -> Value {
    json!({"challenge_id":v["id"],"request_id":v["request_id"],"card_id":v["card_id"],"purpose":v["purpose"],"fixture":if v["purpose"]=="link" {v["fixture"].clone()} else {Value::Null},"state":v["state"],"expires_at":v["expires"],"attempts_remaining":5-v["attempts"].as_i64().unwrap_or(5),"amount":v["amount"],"operation_ref":v["operation_ref"],"currency":"UZS","method":if v["purpose"]=="link" {"sandbox_otp"} else {"simulated_3ds_challenge"},"sandbox":true,"payment_authority":false})
}
fn public_op(v: &Value) -> Value {
    json!({"id":v["id"],"request_id":v["request_id"],"source_card":v["source_card"],"target_card":v["target_card"],"amount":v["amount"],"fee":v["fee"],"total":v["total"],"created":v["created"],"expires":v["expires"],"finalized":v["finalized"],"state":v["state"],"reason":v["reason"],"currency":"UZS","sandbox":true,"real_money":false,"ledger":"native_postgres"})
}
impl NativeBank {
    pub fn local(dsn: &str, key: [u8; 32]) -> ResultB<Self> {
        Self::for_database(dsn, key, Database::NativeBank)
    }
    fn for_database(dsn: &str, key: [u8; 32], database: Database) -> ResultB<Self> {
        if key.iter().all(|x| *x == 0) {
            return Err(BankError::Invalid);
        }
        Ok(Self {
            ledger: NativeLedger::for_database(dsn, database)?,
            key,
        })
    }
    async fn tx(&self) -> ResultB<(Transaction<'_, Postgres>, i64)> {
        let mut tx = self.ledger.begin(false).await?;
        let now = self.prepare_tx(&mut tx).await?;
        Ok((tx, now))
    }
    async fn prepare_tx(&self, tx: &mut Transaction<'_, Postgres>) -> ResultB<i64> {
        // Serializes the small fixture contour, including issue/confirm/revoke
        // and settlement. Account locks remain sorted for ledger concurrency.
        sqlx::query("SELECT pg_advisory_xact_lock(7350380301::bigint)")
            .execute(&mut **tx)
            .await?;
        let stored: String =
            sqlx::query_scalar("SELECT key_check FROM sp_native_bank_guard WHERE singleton")
                .fetch_one(&mut **tx)
                .await?;
        let expected = format!("{:x}", Sha256::digest(mac(&self.key, b"native-bank-v1")));
        if stored != expected {
            return Err(BankError::Forbidden);
        }
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(&mut **tx)
                .await?;
        sqlx::query("UPDATE sp_native_bank_challenges SET state='expired' WHERE state='pending' AND expires<=$1").bind(now).execute(&mut **tx).await?;
        sqlx::query("UPDATE sp_native_bank_ops SET state='expired',finalized=$1,reason='quote_expired' WHERE state='pending' AND expires<=$1").bind(now).execute(&mut **tx).await?;
        Ok(now)
    }
    async fn done(tx: Transaction<'_, Postgres>, value: Value) -> ResultB<Value> {
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(value)
    }
    async fn gate(tx: &mut Transaction<'_, Postgres>) -> ResultB<()> {
        let allowed: Option<bool> = sqlx::query_scalar("SELECT sp_gate_open()")
            .fetch_one(&mut **tx)
            .await?;
        if allowed != Some(true) {
            return Err(BankError::Paused);
        }
        Ok(())
    }
    async fn card(tx: &mut Transaction<'_, Postgres>, id: &str) -> ResultB<Value> {
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM sp_native_bank_cards c WHERE id=$1::text::uuid AND revoked IS NULL").bind(identifier(id)?).fetch_optional(&mut **tx).await?;
        decode(row.ok_or(BankError::Missing)?)
    }
    async fn challenge(
        tx: &mut Transaction<'_, Postgres>,
        scope: &BankScope,
        id: &str,
    ) -> ResultB<Value> {
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM sp_native_bank_challenges c WHERE id=$1::text::uuid AND owner_id=$2 AND session_id=$3")
            .bind(identifier(id)?).bind(scope.owner()).bind(&scope.session).fetch_optional(&mut **tx).await?;
        decode(row.ok_or(BankError::Missing)?)
    }
    async fn operation(
        tx: &mut Transaction<'_, Postgres>,
        scope: &BankScope,
        id: &str,
    ) -> ResultB<Value> {
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(o)::text FROM sp_native_bank_ops o WHERE id=$1::text::uuid AND owner_id=$2 AND session_id=$3")
            .bind(identifier(id)?).bind(scope.owner()).bind(&scope.session).fetch_optional(&mut **tx).await?;
        decode(row.ok_or(BankError::Missing)?)
    }
    pub async fn directory(&self, scope: &BankScope) -> ResultB<Value> {
        let (mut tx, _) = self.tx().await?;
        let cards: String = sqlx::query_scalar("SELECT COALESCE(jsonb_agg(jsonb_build_object('id',c.id,'brand',f.brand,'last4',f.last4,'primary',c.primary_card,'state','active','currency','UZS','sandbox',true,'payment_authority',false) ORDER BY c.primary_card DESC,c.created,c.id),'[]'::jsonb)::text FROM sp_native_bank_cards c JOIN sp_native_bank_fixtures f ON f.fixture=c.fixture WHERE c.owner_id=$1 AND c.revoked IS NULL").bind(scope.owner()).fetch_one(&mut *tx).await?;
        let available: String = sqlx::query_scalar("SELECT COALESCE(jsonb_agg(jsonb_build_object('fixture',f.fixture,'brand',f.brand,'last4',f.last4) ORDER BY f.fixture),'[]'::jsonb)::text FROM sp_native_bank_fixtures f WHERE f.owner_id=$1 AND NOT EXISTS (SELECT 1 FROM sp_native_bank_cards c WHERE c.fixture=f.fixture AND c.revoked IS NULL)").bind(scope.owner()).fetch_one(&mut *tx).await?;
        Self::done(tx,json!({"cards":decode(cards)?,"available":decode(available)?,"sandbox":true,"payment_authority":false})).await
    }
    pub async fn begin_link(
        &self,
        scope: &BankScope,
        request: &str,
        fixture: &str,
    ) -> ResultB<Value> {
        self.issue(scope, request, Some(fixture), None).await
    }
    pub async fn begin_auth(&self, scope: &BankScope, request: &str, op: &str) -> ResultB<Value> {
        self.issue(scope, request, None, Some(op)).await
    }
    async fn issue(
        &self,
        scope: &BankScope,
        request: &str,
        fixture: Option<&str>,
        op: Option<&str>,
    ) -> ResultB<Value> {
        let request = identifier(request)?;
        let (mut tx, now) = self.tx().await?;
        let prior: Option<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM sp_native_bank_challenges c WHERE owner_id=$1 AND request_id=$2::text::uuid").bind(scope.owner()).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            let v = decode(prior)?;
            if v["session_id"] != scope.session
                || (match (fixture, op) {
                    (Some(f), None) => v["purpose"] != "link" || v["fixture"] != f,
                    (None, Some(o)) => v["purpose"] != "authenticate" || v["operation_ref"] != o,
                    _ => true,
                })
            {
                return Err(BankError::Conflict);
            }
            return Self::done(tx, public_challenge(&v)).await;
        }
        let (fixture, card, purpose, amount, op): (
            String,
            String,
            &str,
            Option<i64>,
            Option<String>,
        ) = if let Some(f) = fixture {
            let assigned: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_native_bank_fixtures WHERE fixture=$1 AND owner_id=$2)").bind(f).bind(scope.owner()).fetch_one(&mut *tx).await?;
            if !assigned {
                return Err(BankError::Missing);
            }
            let active: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_native_bank_cards WHERE fixture=$1 AND revoked IS NULL)").bind(f).fetch_one(&mut *tx).await?;
            if active {
                return Err(BankError::Conflict);
            }
            let id: String = sqlx::query_scalar("SELECT gen_random_uuid()::text")
                .fetch_one(&mut *tx)
                .await?;
            (f.into(), id, "link", None, None)
        } else {
            let o = self::identifier(op.ok_or(BankError::Invalid)?)?;
            let row = Self::operation(&mut tx, scope, &o).await?;
            if row["state"] != "pending" {
                return Err(BankError::Conflict);
            }
            let id = val(&row, "source_card")?.to_owned();
            let c = Self::card(&mut tx, &id).await?;
            if c["owner_id"] != scope.owner() {
                return Err(BankError::Forbidden);
            }
            (
                val(&c, "fixture")?.into(),
                id,
                "authenticate",
                Some(num(&row, "total")?),
                Some(o),
            )
        };
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sp_native_bank_challenges WHERE owner_id=$1 AND created>$2",
        )
        .bind(scope.owner())
        .bind(now - 60)
        .fetch_one(&mut *tx)
        .await?;
        if count >= 5 {
            return Err(BankError::RateLimit);
        }
        let pending: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_native_bank_challenges WHERE fixture=$1 AND purpose=$2 AND state='pending')").bind(&fixture).bind(purpose).fetch_one(&mut *tx).await?;
        if pending {
            return Err(BankError::Conflict);
        }
        let id: String = sqlx::query_scalar("INSERT INTO sp_native_bank_challenges(request_id,owner_id,session_id,fixture,purpose,card_id,amount,operation_ref,created,expires) VALUES($1::text::uuid,$2,$3,$4,$5,$6::text::uuid,$7,$8::text::uuid,$9,$10) RETURNING id::text")
            .bind(request).bind(scope.owner()).bind(&scope.session).bind(fixture).bind(purpose).bind(card).bind(amount).bind(op).bind(now).bind(now+TTL).fetch_one(&mut *tx).await?;
        let row = Self::challenge(&mut tx, scope, &id).await?;
        Self::done(tx, public_challenge(&row)).await
    }
    fn code(&self, row: &Value) -> String {
        let transcript = json!([
            "otp-v1",
            row["id"],
            row["session_id"],
            row["purpose"],
            row["card_id"],
            row["amount"],
            row["operation_ref"]
        ]);
        let n = mac(&self.key, transcript.to_string().as_bytes())
            .iter()
            .fold(0u64, |n, b| (n * 256 + u64::from(*b)) % 1_000_000);
        format!("{n:06}")
    }
    /// Local issuer fixture only, never a customer HTTP endpoint.
    pub async fn issuer_code(&self, id: &str) -> ResultB<String> {
        let (mut tx, _) = self.tx().await?;
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM sp_native_bank_challenges c WHERE id=$1::text::uuid AND state='pending'").bind(identifier(id)?).fetch_optional(&mut *tx).await?;
        let code = self.code(&decode(row.ok_or(BankError::Missing)?)?);
        tx.rollback().await?;
        Ok(code)
    }
    pub(super) async fn runtime_p2p_code(&self, id: &str, source: &str, target: &str, total: i64) -> ResultB<String> {
        if !matches!(self.ledger.database, Database::NativeRuntime) || total <= 0 {
            return Err(BankError::Forbidden);
        }
        let (mut tx, _) = self.tx().await?;
        let row: Option<String> = sqlx::query_scalar("SELECT to_jsonb(c)::text FROM sp_native_bank_challenges c JOIN sp_native_bank_ops o ON o.id=c.operation_ref JOIN sp_native_security_sessions s ON s.id::text=c.session_id WHERE c.id=$1::text::uuid AND c.purpose='authenticate' AND c.state='pending' AND o.state='pending' AND c.owner_id=o.owner_id AND c.session_id=o.session_id AND c.card_id=o.source_card AND c.amount=o.total AND o.source_card=$2::text::uuid AND o.target_card=$3::text::uuid AND o.total=$4 AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()")
            .bind(identifier(id)?).bind(identifier(source)?).bind(identifier(target)?).bind(total).fetch_optional(&mut *tx).await?;
        let code = self.code(&decode(row.ok_or(BankError::Forbidden)?)?);
        tx.rollback().await?;
        Ok(code)
    }
    pub async fn confirm(&self, scope: &BankScope, id: &str, code: &str) -> ResultB<Value> {
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BankError::Invalid);
        }
        let (mut tx, now) = self.tx().await?;
        let row = Self::challenge(&mut tx, scope, id).await?;
        if matches!(self.ledger.database, Database::NativeRuntime) && row["purpose"] != "authenticate" {
            return Err(BankError::Forbidden);
        }
        if row["state"] != "pending" {
            return Self::done(tx, public_challenge(&row)).await;
        }
        let mut verifier = HmacSha256::new_from_slice(&self.key).expect("fixed-size key");
        verifier.update(code.as_bytes());
        let expected = mac(&self.key, self.code(&row).as_bytes());
        if verifier.verify_slice(&expected).is_err() {
            sqlx::query("UPDATE sp_native_bank_challenges SET attempts=attempts+1,state=CASE WHEN attempts+1>=5 THEN 'locked' ELSE 'pending' END WHERE id=$1::text::uuid").bind(id).execute(&mut *tx).await?;
        } else {
            if row["purpose"] == "link" {
                sqlx::query("INSERT INTO sp_native_bank_cards(id,fixture,owner_id,token,primary_card,created) VALUES($1::text::uuid,$2,$3,gen_random_uuid()::text || gen_random_uuid()::text,NOT EXISTS(SELECT 1 FROM sp_native_bank_cards WHERE owner_id=$3 AND revoked IS NULL),$4)")
                    .bind(val(&row,"card_id")?).bind(val(&row,"fixture")?).bind(scope.owner()).bind(now).execute(&mut *tx).await?;
            } else {
                let c = Self::card(&mut tx, val(&row, "card_id")?).await?;
                if c["owner_id"] != scope.owner() {
                    return Err(BankError::Forbidden);
                }
            }
            sqlx::query(
                "UPDATE sp_native_bank_challenges SET state='verified' WHERE id=$1::text::uuid",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        let updated = Self::challenge(&mut tx, scope, id).await?;
        Self::done(tx, public_challenge(&updated)).await
    }
    pub async fn challenge_status(
        &self,
        scope: &BankScope,
        id: &str,
        cancel: bool,
    ) -> ResultB<Value> {
        let (mut tx, _) = self.tx().await?;
        Self::challenge(&mut tx, scope, id).await?;
        if cancel {
            sqlx::query("UPDATE sp_native_bank_challenges SET state='cancelled' WHERE id=$1::text::uuid AND state='pending'").bind(id).execute(&mut *tx).await?;
        }
        let row = Self::challenge(&mut tx, scope, id).await?;
        Self::done(tx, public_challenge(&row)).await
    }
    pub async fn revoke(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, now) = self.tx().await?;
        let owner: Option<String> =
            sqlx::query_scalar("SELECT owner_id FROM sp_native_bank_cards WHERE id=$1::text::uuid")
                .bind(identifier(id)?)
                .fetch_optional(&mut *tx)
                .await?;
        if owner.as_deref() != Some(scope.owner()) {
            return Err(BankError::Missing);
        }
        sqlx::query("UPDATE sp_native_bank_cards SET token=NULL,primary_card=false,revoked=$2 WHERE id=$1::text::uuid AND revoked IS NULL").bind(id).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE sp_native_bank_challenges SET state='cancelled' WHERE card_id=$1::text::uuid AND state='pending'").bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE sp_native_bank_cards SET primary_card=true WHERE id=(SELECT id FROM sp_native_bank_cards WHERE owner_id=$1 AND revoked IS NULL ORDER BY created,id LIMIT 1) AND NOT EXISTS(SELECT 1 FROM sp_native_bank_cards WHERE owner_id=$1 AND primary_card)").bind(scope.owner()).execute(&mut *tx).await?;
        Self::done(tx, json!({"id":id,"state":"revoked","sandbox":true})).await
    }
    pub async fn primary(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.tx().await?;
        if Self::card(&mut tx, id).await?["owner_id"] != scope.owner() {
            return Err(BankError::Missing);
        }
        sqlx::query(
            "UPDATE sp_native_bank_cards SET primary_card=false WHERE owner_id=$1 AND primary_card",
        )
        .bind(scope.owner())
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE sp_native_bank_cards SET primary_card=true WHERE id=$1::text::uuid")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        Self::done(tx, json!({"id":id,"primary":true,"sandbox":true})).await
    }
    pub async fn balance(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.tx().await?;
        let c = Self::card(&mut tx, id).await?;
        if c["owner_id"] != scope.owner() {
            return Err(BankError::Missing);
        }
        let balance: i64 = sqlx::query_scalar("SELECT a.balance FROM sp_native_bank_fixtures f JOIN sp_accounts a ON a.id=f.account_id WHERE f.fixture=$1 AND f.owner_id=$2 AND a.tenant_id=$3 AND a.owner_id=$2 AND a.kind='customer' AND a.currency='UZS'").bind(val(&c,"fixture")?).bind(scope.owner()).bind(TENANT).fetch_one(&mut *tx).await?;
        Self::done(tx,json!({"card_id":id,"balance":balance,"currency":"UZS","sandbox":true,"real_money":false})).await
    }
    pub async fn prepare(
        &self,
        scope: &BankScope,
        request: &str,
        source: &str,
        target: &str,
        amount: i64,
    ) -> ResultB<Value> {
        let (fee, total) = terms(amount)?;
        let request = identifier(request)?;
        let source = identifier(source)?;
        let target = identifier(target)?;
        let (mut tx, now) = self.tx().await?;
        let prior: Option<String> = sqlx::query_scalar("SELECT to_jsonb(o)::text FROM sp_native_bank_ops o WHERE owner_id=$1 AND request_id=$2::text::uuid").bind(scope.owner()).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(row) = prior {
            let v = decode(row)?;
            if v["session_id"] != scope.session
                || v["source_card"] != source
                || v["target_card"] != target
                || v["amount"] != amount
            {
                return Err(BankError::Conflict);
            }
            return Self::done(tx, public_op(&v)).await;
        }
        Self::gate(&mut tx).await?;
        let src = Self::card(&mut tx, &source).await?;
        let dst = Self::card(&mut tx, &target).await?;
        if src["owner_id"] != scope.owner() || dst["owner_id"] == scope.owner() {
            return Err(BankError::Forbidden);
        }
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sp_native_bank_ops WHERE owner_id=$1 AND created>$2",
        )
        .bind(scope.owner())
        .bind(now - 60)
        .fetch_one(&mut *tx)
        .await?;
        if count >= 5 {
            return Err(BankError::RateLimit);
        }
        let id:String=sqlx::query_scalar("INSERT INTO sp_native_bank_ops(request_id,owner_id,session_id,recipient_owner,source_card,target_card,amount,fee,total,created,expires) VALUES($1::text::uuid,$2,$3,$4,$5::text::uuid,$6::text::uuid,$7,$8,$9,$10,$11) RETURNING id::text")
            .bind(request).bind(scope.owner()).bind(&scope.session).bind(val(&dst,"owner_id")?).bind(source).bind(target).bind(amount).bind(fee).bind(total).bind(now).bind(now+QUOTE_TTL).fetch_one(&mut *tx).await?;
        let row = Self::operation(&mut tx, scope, &id).await?;
        Self::done(tx, public_op(&row)).await
    }
    pub async fn operation_status(
        &self,
        scope: &BankScope,
        id: &str,
        cancel: bool,
    ) -> ResultB<Value> {
        let (mut tx, now) = self.tx().await?;
        Self::operation(&mut tx, scope, id).await?;
        if cancel {
            sqlx::query("UPDATE sp_native_bank_ops SET state='cancelled',finalized=$2,reason='user_cancelled' WHERE id=$1::text::uuid AND state='pending'").bind(id).bind(now).execute(&mut *tx).await?;
        }
        let row = Self::operation(&mut tx, scope, id).await?;
        Self::done(tx, public_op(&row)).await
    }
    pub async fn execute(&self, scope: &BankScope, id: &str, challenge: &str) -> ResultB<Value> {
        // The unified runtime must authenticate in the same transaction.
        if matches!(self.ledger.database, Database::NativeRuntime) {
            return Err(BankError::Forbidden);
        }
        let (tx, now) = self.tx().await?;
        self.execute_in(tx, now, scope, id, challenge, false).await
    }
    pub(super) async fn execute_runtime(&self, token: &str, id: &str, challenge: &str) -> ResultB<Value> {
        if !matches!(self.ledger.database, Database::NativeRuntime) {
            return Err(BankError::Forbidden);
        }
        let mut tx = self.ledger.begin(false).await?;
        let (session, role) = super::security::NativeSecurity::authenticate(&mut tx, token).await?;
        let scope = BankScope::fixture(role.customer()?, &session)?;
        let now = self.prepare_tx(&mut tx).await?;
        // Recheck expiry after waiting for the bank lock.
        super::security::NativeSecurity::authenticate(&mut tx, token).await?;
        self.execute_in(tx, now, &scope, id, challenge, true).await
    }
    async fn execute_in(&self, mut tx: Transaction<'_, Postgres>, now: i64, scope: &BankScope, id: &str, challenge: &str, compliance: bool) -> ResultB<Value> {
        identifier(challenge)?;
        let row = Self::operation(&mut tx, scope, id).await?;
        if row["state"] != "pending" {
            if !row["challenge"].is_null() && row["challenge"] != challenge {
                return Err(BankError::Conflict);
            }
            return Self::done(tx, public_op(&row)).await;
        }
        Self::gate(&mut tx).await?;
        let c = Self::challenge(&mut tx, scope, challenge).await?;
        if c["purpose"] != "authenticate"
            || c["state"] != "verified"
            || c["card_id"] != row["source_card"]
            || c["operation_ref"] != id
            || c["amount"] != row["total"]
            || num(&c, "expires")? <= now
            || num(&c, "created")? < num(&row, "created")?
        {
            return Err(BankError::Forbidden);
        }
        let src = Self::card(&mut tx, val(&row, "source_card")?).await?;
        let dst = Self::card(&mut tx, val(&row, "target_card")?).await?;
        if src["owner_id"] != scope.owner() || dst["owner_id"] != row["recipient_owner"] {
            return Err(BankError::Forbidden);
        }
        let source: String = sqlx::query_scalar(
            "SELECT account_id::text FROM sp_native_bank_fixtures WHERE fixture=$1 AND owner_id=$2",
        )
        .bind(val(&src, "fixture")?)
        .bind(scope.owner())
        .fetch_one(&mut *tx)
        .await?;
        let target: String = sqlx::query_scalar(
            "SELECT account_id::text FROM sp_native_bank_fixtures WHERE fixture=$1 AND owner_id=$2",
        )
        .bind(val(&dst, "fixture")?)
        .bind(val(&dst, "owner_id")?)
        .fetch_one(&mut *tx)
        .await?;
        let rows: Vec<Account>=sqlx::query_as("SELECT id::text,tenant_id,owner_id,kind,currency,status,balance FROM sp_accounts WHERE id IN ($1::text::uuid,$2::text::uuid,$3::text::uuid) ORDER BY id FOR UPDATE").bind(&source).bind(&target).bind(FEES).fetch_all(&mut *tx).await?;
        let a = rows
            .iter()
            .find(|r| r.0 == source)
            .ok_or(BankError::Missing)?;
        let b = rows
            .iter()
            .find(|r| r.0 == target)
            .ok_or(BankError::Missing)?;
        let f = rows
            .iter()
            .find(|r| r.0 == FEES)
            .ok_or(BankError::Missing)?;
        if a.2 != scope.owner()
            || b.2 != val(&dst, "owner_id")?
            || a.3 != "customer"
            || b.3 != "customer"
            || f.2 != "bank-fees"
        {
            return Err(BankError::Forbidden);
        }
        let (fee, total) = terms(num(&row, "amount")?)?;
        if num(&row, "fee")? != fee || num(&row, "total")? != total {
            return Err(Error::Corrupt.into());
        }
        if compliance {
            super::security::enforce_transfer(&mut tx, a, b, total).await?;
        }
        let within:bool=sqlx::query_scalar("SELECT COALESCE(sum(total),0)+$2::bigint <= $3::bigint FROM sp_native_bank_ops WHERE source_card IN (SELECT id FROM sp_native_bank_cards WHERE fixture=$1) AND state='settled' AND finalized>$4").bind(val(&src,"fixture")?).bind(total).bind(DAILY_P2P).bind(now-86400).fetch_one(&mut *tx).await?;
        let (state, reason, journal) = if !within {
            ("declined", Some("daily_limit"), None)
        } else {
            match NativeLedger::post_split(
                &mut tx,
                scope.owner(),
                "transfer",
                a,
                b,
                num(&row, "amount")?,
                Some((f, fee)),
            )
            .await
            {
                Ok(j) => ("settled", None, Some(j)),
                Err(Error::Insufficient) => ("declined", Some("insufficient_funds"), None),
                Err(Error::Limit) => ("declined", Some("daily_limit"), None),
                Err(Error::Frozen) => ("declined", Some("account_frozen"), None),
                Err(e) => return Err(e.into()),
            }
        };
        sqlx::query("UPDATE sp_native_bank_ops SET state=$2,reason=$3,journal_id=$4::text::uuid,challenge=$5::text::uuid,finalized=$6 WHERE id=$1::text::uuid").bind(id).bind(state).bind(reason).bind(journal).bind(challenge).bind(now).execute(&mut *tx).await?;
        let updated = Self::operation(&mut tx, scope, id).await?;
        Self::done(tx, public_op(&updated)).await
    }
    pub async fn activity(&self, scope: &BankScope) -> ResultB<Value> {
        let (mut tx, _) = self.tx().await?;
        let rows:Vec<String>=sqlx::query_scalar("SELECT to_jsonb(o)::text FROM sp_native_bank_ops o WHERE owner_id=$1 OR (recipient_owner=$1 AND state='settled') ORDER BY created DESC,id DESC LIMIT 50").bind(scope.owner()).fetch_all(&mut *tx).await?;
        let mut operations = Vec::new();
        for row in rows {
            let row = decode(row)?;
            let mut v = public_op(&row);
            v["direction"] = json!(if row["owner_id"] == scope.owner() {
                "outgoing"
            } else {
                "incoming"
            });
            operations.push(v);
        }
        Self::done(
            tx,
            json!({"operations":operations,"sandbox":true,"real_money":false}),
        )
        .await
    }
    /// Trusted fixture operator: reserve movements only. Not a customer API or
    /// provider evidence. Same idempotency and ledger as all native transfers.
    pub async fn reserve_movement(
        &self,
        scope: &BankScope,
        card: &str,
        amount: i64,
        deposit: bool,
        key: &str,
    ) -> ResultB<Value> {
        let amount = PaymentAmount::try_from(amount)
            .map_err(|_| Error::InvalidAmount)?
            .whole_uzs();
        let (mut tx, _) = self.tx().await?;
        let c = Self::card(&mut tx, card).await?;
        if c["owner_id"] != scope.owner() {
            return Err(BankError::Forbidden);
        }
        let account: String = sqlx::query_scalar(
            "SELECT account_id::text FROM sp_native_bank_fixtures WHERE fixture=$1 AND owner_id=$2",
        )
        .bind(val(&c, "fixture")?)
        .bind(scope.owner())
        .fetch_one(&mut *tx)
        .await?;
        let (source, target) = if deposit {
            (RESERVE, account.as_str())
        } else {
            (account.as_str(), RESERVE)
        };
        let data = json!({"op":"native_bank_reserve","card":card,"owner":scope.owner(),"amount":amount,"deposit":deposit});
        let (slot, prior) = NativeLedger::claim(&mut tx, "bank-ops", key, &data, false).await?;
        if let Some(v) = prior {
            return Self::done(tx, v).await;
        }
        let (a, b) = NativeLedger::lock_pair(&mut tx, source, target).await?;
        let (cust, res) = if deposit { (&b, &a) } else { (&a, &b) };
        if cust.2 != scope.owner()
            || cust.3 != "customer"
            || res.2 != "bank-reserve"
            || res.3 != "merchant"
        {
            return Err(BankError::Forbidden);
        }
        let j = NativeLedger::post(&mut tx, "bank-ops", "transfer", &a, &b, amount).await?;
        Ok(NativeLedger::finish(tx,&slot,key,json!({"journal_id":j,"amount":amount,"deposit":deposit,"sandbox":true,"real_money":false})).await?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fee_vectors() {
        assert_eq!(terms(1), Ok((1, 2)));
        assert_eq!(terms(100_001), Ok((501, 100_502)));
        assert_eq!(terms(1_000_000), Ok((5000, 1_005_000)));
        assert_eq!(terms(1_000_001), Err(BankError::Invalid));
    }
}
