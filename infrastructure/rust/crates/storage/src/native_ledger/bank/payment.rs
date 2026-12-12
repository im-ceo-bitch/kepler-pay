//! Synthetic merchant checkout and bounded recurring consent on the v9 ledger.
//! In-process fixture API only, no external payment authority or OIDC claims.
use super::*;
pub mod business;
const MERCHANT: &str = "00000000-0000-4000-8000-000000000015";
const MERCHANT_OWNER: &str = "payment-fixture-merchant";
const DAY: i64 = 86400;
const DAILY_PAYMENT: i64 = 2_000_000;

#[derive(Clone)]
pub struct NativePayment {
    bank: NativeBank,
}
fn amount_ok(n: i64) -> ResultB<()> {
    if (1..=1_000_000).contains(&n) {
        Ok(())
    } else {
        Err(BankError::Invalid)
    }
}
fn exposed(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        for k in ["session_id", "source", "consent_mac"] {
            o.remove(k);
        }
    }
    v["sandbox"] = json!(true);
    v["real_money"] = json!(false);
    v["currency"] = json!("UZS");
    v["merchant"] = json!(MERCHANT_OWNER);
    v
}
fn consent_data(v: &Value) -> Value {
    json!([
        "native-payment-v1",
        TENANT,
        MERCHANT,
        v["id"],
        v["offer_id"],
        v["owner_id"],
        v["session_id"],
        v["card_id"],
        v["source"],
        v["amount"],
        v["cadence"],
        v["created"],
        v["expires"],
        v["first_due"],
        v["ends"],
        v["max_runs"]
    ])
}
impl NativePayment {
    pub fn local(dsn: &str, key: [u8; 32]) -> ResultB<Self> {
        Ok(Self {
            bank: NativeBank::for_database(dsn, key, Database::NativePayment)?,
        })
    }
    pub fn bank(&self) -> &NativeBank {
        &self.bank
    }
    async fn offer(tx: &mut Transaction<'_, Postgres>, id: &str) -> ResultB<Value> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT to_jsonb(o)::text FROM sp_native_pay_offers o WHERE id=$1::text::uuid",
        )
        .bind(identifier(id)?)
        .fetch_optional(&mut **tx)
        .await?;
        decode(row.ok_or(BankError::Missing)?)
    }
    async fn intent(tx: &mut Transaction<'_, Postgres>, id: &str) -> ResultB<Value> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT to_jsonb(i)::text FROM sp_native_pay_intents i WHERE id=$1::text::uuid",
        )
        .bind(identifier(id)?)
        .fetch_optional(&mut **tx)
        .await?;
        decode(row.ok_or(BankError::Missing)?)
    }
    async fn owned(
        tx: &mut Transaction<'_, Postgres>,
        scope: &BankScope,
        id: &str,
    ) -> ResultB<Value> {
        let v = Self::intent(tx, id).await?;
        if v["owner_id"] != scope.owner() || v["session_id"] != scope.session {
            return Err(BankError::Missing);
        }
        Ok(v)
    }
    fn otp(&self, v: &Value) -> String {
        let n = mac(&self.bank.key, consent_data(v).to_string().as_bytes())
            .iter()
            .fold(0u64, |n, b| (n * 256 + u64::from(*b)) % 1_000_000);
        format!("{n:06}")
    }
    fn signed_consent(&self, v: &Value, approved: i64) -> String {
        let data = json!(["approved-consent-v1", consent_data(v), approved]);
        mac(&self.bank.key, data.to_string().as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("")
    }
    fn verify_consent(&self, v: &Value) -> ResultB<()> {
        let approved = num(v, "approved")?;
        if v["consent_mac"] != self.signed_consent(v, approved) {
            return Err(Error::Corrupt.into());
        }
        Ok(())
    }
    async fn expire(tx: &mut Transaction<'_, Postgres>, now: i64) -> ResultB<()> {
        sqlx::query("UPDATE sp_native_pay_intents SET state='expired',reason='consent_expired' WHERE state='pending' AND expires<=$1").bind(now).execute(&mut **tx).await?;
        sqlx::query("UPDATE sp_native_pay_intents SET state='completed',reason='term_ended' WHERE state IN ('active','paused') AND ends<$1").bind(now).execute(&mut **tx).await?;
        Ok(())
    }
    /// Metadata-only runtime maintenance, using the existing bank transaction
    /// and advisory lock. Never authorize, resume, or execute a payment.
    pub(in crate::native_ledger) async fn expire_runtime_metadata(&self) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let due: i64 = sqlx::query_scalar("SELECT count(*) FROM sp_native_pay_intents WHERE state='active' AND next_due<=$1")
            .bind(now).fetch_one(&mut *tx).await?;
        NativeBank::done(tx, json!({"deferred_due":due,"sandbox":true,"real_money":false})).await
    }
    /// Trusted merchant fixture, never customer accessible. Recurring offers use the same immutable terms.
    pub async fn create_offer(
        &self,
        request: &str,
        amount: i64,
        cadence: &str,
        ttl_minutes: i64,
    ) -> ResultB<Value> {
        let request = identifier(request)?;
        amount_ok(amount)?;
        if !matches!(cadence, "once" | "daily" | "weekly" | "monthly")
            || !(1..=60).contains(&ttl_minutes)
        {
            return Err(BankError::Invalid);
        }
        let (mut tx, now) = self.bank.tx().await?;
        let prior: Option<String> = sqlx::query_scalar(
            "SELECT to_jsonb(o)::text FROM sp_native_pay_offers o WHERE request_id=$1::text::uuid",
        )
        .bind(&request)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(s) = prior {
            let v = decode(s)?;
            if v["amount"] != amount
                || v["cadence"] != cadence
                || num(&v, "expires")? - num(&v, "created")? != ttl_minutes * 60
            {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, exposed(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        let id:String=sqlx::query_scalar("INSERT INTO sp_native_pay_offers(request_id,amount,cadence,created,expires) VALUES($1::text::uuid,$2,$3,$4,$5) RETURNING id::text").bind(request).bind(amount).bind(cadence).bind(now).bind(now+ttl_minutes*60).fetch_one(&mut *tx).await?;
        let v = Self::offer(&mut tx, &id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    pub async fn preview(&self, id: &str) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        let mut v = Self::offer(&mut tx, id).await?;
        if v["state"] == "open" && num(&v, "expires")? <= now {
            v["state"] = json!("expired");
        }
        NativeBank::done(tx, exposed(v)).await
    }
    pub async fn cancel_offer(&self, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.bank.tx().await?;
        let v = Self::offer(&mut tx, id).await?;
        if v["state"] == "open" {
            sqlx::query(
                "UPDATE sp_native_pay_offers SET state='cancelled' WHERE id=$1::text::uuid",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        let v = Self::offer(&mut tx, id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    /// `schedule=None` for a one-off invoice; otherwise first due, end, max runs.
    pub async fn prepare(
        &self,
        scope: &BankScope,
        request: &str,
        offer: &str,
        card: &str,
        expected_merchant: &str,
        expected_amount: i64,
        expected_cadence: &str,
        schedule: Option<(i64, i64, i32)>,
    ) -> ResultB<Value> {
        let request = identifier(request)?;
        let card = identifier(card)?;
        amount_ok(expected_amount)?;
        if expected_merchant != MERCHANT_OWNER {
            return Err(BankError::Conflict);
        }
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let o = Self::offer(&mut tx, offer).await?;
        if matches!(self.bank.ledger.database, Database::NativeBusiness | Database::NativeRuntime) {
            business::check_service_owner(&mut tx, offer, scope.owner()).await?;
        }
        if o["amount"] != expected_amount
            || o["cadence"] != expected_cadence
            || (expected_cadence == "once") != schedule.is_none()
        {
            return Err(BankError::Conflict);
        }
        let prior:Option<String>=sqlx::query_scalar("SELECT to_jsonb(i)::text FROM sp_native_pay_intents i WHERE owner_id=$1 AND request_id=$2::text::uuid").bind(scope.owner()).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(s) = prior {
            let v = decode(s)?;
            if v["session_id"] != scope.session
                || v["offer_id"] != offer
                || v["card_id"] != card
                || schedule.is_some_and(|(f, e, m)| {
                    v["first_due"] != f || v["ends"] != e || v["max_runs"] != m
                })
            {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, exposed(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        if o["state"] != "open" || num(&o, "expires")? <= now {
            return Err(BankError::Conflict);
        }
        let (first, ends, runs) = schedule.unwrap_or((now, now, 1));
        if schedule.is_some()
            && (!(now + 60..=now + 30 * DAY).contains(&first)
                || !(first..=now + 366 * DAY).contains(&ends)
                || !(1..=24).contains(&runs))
        {
            return Err(BankError::Invalid);
        }
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM sp_native_pay_intents WHERE owner_id=$1 AND (created>$2 OR state IN ('active','paused'))").bind(scope.owner()).bind(now-300).fetch_one(&mut *tx).await?;
        if count >= 10 {
            return Err(BankError::RateLimit);
        }
        let c = NativeBank::card(&mut tx, &card).await?;
        if c["owner_id"] != scope.owner() {
            return Err(BankError::Forbidden);
        }
        let source: String = sqlx::query_scalar(
            "SELECT account_id::text FROM sp_native_bank_fixtures WHERE fixture=$1 AND owner_id=$2",
        )
        .bind(val(&c, "fixture")?)
        .bind(scope.owner())
        .fetch_one(&mut *tx)
        .await?;
        let expires = (now + TTL)
            .min(num(&o, "expires")?)
            .min(if schedule.is_some() { first } else { i64::MAX });
        let id:String=sqlx::query_scalar("INSERT INTO sp_native_pay_intents(request_id,offer_id,owner_id,session_id,card_id,source,amount,cadence,created,expires,first_due,next_due,ends,max_runs) VALUES($1::text::uuid,$2::text::uuid,$3,$4,$5::text::uuid,$6::text::uuid,$7,$8,$9,$10,$11,$11,$12,$13) RETURNING id::text").bind(request).bind(offer).bind(scope.owner()).bind(&scope.session).bind(card).bind(source).bind(expected_amount).bind(expected_cadence).bind(now).bind(expires).bind(first).bind(ends).bind(runs).fetch_one(&mut *tx).await?;
        let v = Self::intent(&mut tx, &id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    /// Local issuer test helper; never publish it to a client route.
    pub async fn issuer_code(&self, id: &str) -> ResultB<String> {
        let (mut tx, now) = self.bank.tx().await?;
        let v = Self::intent(&mut tx, id).await?;
        if v["state"] != "pending" || num(&v, "expires")? <= now {
            return Err(BankError::Conflict);
        }
        let code = self.otp(&v);
        tx.rollback().await?;
        Ok(code)
    }
    async fn source_active(tx: &mut Transaction<'_, Postgres>, v: &Value) -> ResultB<bool> {
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_native_bank_cards c JOIN sp_native_bank_fixtures f ON f.fixture=c.fixture WHERE c.id=$1::text::uuid AND c.revoked IS NULL AND c.owner_id=$2 AND f.owner_id=$2 AND f.account_id=$3::text::uuid)").bind(val(v,"card_id")?).bind(val(v,"owner_id")?).bind(val(v,"source")?).fetch_one(&mut **tx).await?)
    }
    async fn charge(
        tx: &mut Transaction<'_, Postgres>,
        v: &Value,
    ) -> ResultB<(Option<String>, Option<&'static str>)> {
        if !Self::source_active(tx, v).await? {
            return Ok((None, Some("card_revoked")));
        }
        let (a, b) = NativeLedger::lock_pair(tx, val(v, "source")?, MERCHANT).await?;
        if a.2 != val(v, "owner_id")?
            || a.3 != "customer"
            || b.2 != MERCHANT_OWNER
            || b.3 != "merchant"
        {
            return Err(Error::Forbidden.into());
        }
        let amount = num(v, "amount")?;
        let within:bool=sqlx::query_scalar("SELECT COALESCE(-sum(p.signed_amount),0)+$2::bigint <= $3::bigint FROM sp_postings p JOIN sp_journals j ON j.id=p.journal_id WHERE p.account_id=$1::text::uuid AND p.signed_amount<0 AND j.kind='merchant_payment' AND j.created_at>clock_timestamp()-interval '24 hours'").bind(&a.0).bind(amount).bind(DAILY_PAYMENT).fetch_one(&mut **tx).await?;
        if !within {
            return Ok((None, Some("daily_payment_limit")));
        }
        match NativeLedger::post(tx, val(v, "owner_id")?, "merchant_payment", &a, &b, amount).await
        {
            Ok(j) => Ok((Some(j), None)),
            Err(Error::Insufficient) => Ok((None, Some("insufficient_funds"))),
            Err(Error::Frozen) => Ok((None, Some("account_frozen"))),
            Err(Error::Limit) => Ok((None, Some("daily_limit"))),
            Err(e) => Err(e.into()),
        }
    }
    /// OTP verification and one-off settlement/recurring consent are atomic.
    pub async fn confirm(&self, scope: &BankScope, id: &str, code: &str) -> ResultB<Value> {
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BankError::Invalid);
        }
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        if v["state"] != "pending" {
            return NativeBank::done(tx, exposed(v)).await;
        }
        let mut verifier = HmacSha256::new_from_slice(&self.bank.key).expect("fixed size key");
        verifier.update(code.as_bytes());
        if verifier
            .verify_slice(&mac(&self.bank.key, self.otp(&v).as_bytes()))
            .is_err()
        {
            sqlx::query("UPDATE sp_native_pay_intents SET attempts=attempts+1,state=CASE WHEN attempts+1>=5 THEN 'locked' ELSE 'pending' END WHERE id=$1::text::uuid").bind(id).execute(&mut *tx).await?;
        } else {
            NativeBank::gate(&mut tx).await?;
            let o = Self::offer(&mut tx, val(&v, "offer_id")?).await?;
            let (state, reason, journal) = if o["state"] != "open" || num(&o, "expires")? <= now {
                ("declined", Some("offer_unavailable"), None)
            } else if !Self::source_active(&mut tx, &v).await? {
                ("declined", Some("card_revoked"), None)
            } else if matches!(self.bank.ledger.database, Database::NativeBusiness | Database::NativeRuntime)
                && !business::service_can_pay(&mut tx, &v).await?
            {
                ("declined", Some("service_debt_changed"), None)
            } else if v["cadence"] == "once" {
                let (j, r) = Self::charge(&mut tx, &v).await?;
                (if j.is_some() { "paid" } else { "declined" }, r, j)
            } else {
                ("active", None, None)
            };
            let signature = self.signed_consent(&v, now);
            sqlx::query("UPDATE sp_native_pay_intents SET state=$2,reason=$3,approved=$4,consent_mac=$5,journal_id=$6::text::uuid WHERE id=$1::text::uuid").bind(id).bind(state).bind(reason).bind(now).bind(signature).bind(journal).execute(&mut *tx).await?;
            if state == "paid" {
                sqlx::query("UPDATE sp_native_pay_offers SET state='paid' WHERE id=$1::text::uuid")
                    .bind(val(&v, "offer_id")?)
                    .execute(&mut *tx)
                    .await?;
            }
            NativeLedger::audit(
                &mut tx,
                scope.owner(),
                "payment_consent",
                id,
                &json!({"state":state,"amount":v["amount"]}),
            )
            .await?;
        }
        let v = Self::intent(&mut tx, id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    /// Customer directory is session-bound, like the underlying payment intents.
    pub async fn mandates(&self, scope: &BankScope) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let rows: Vec<String> = sqlx::query_scalar("SELECT to_jsonb(i)::text FROM sp_native_pay_intents i WHERE owner_id=$1 AND session_id=$2 AND cadence<>'once' ORDER BY created DESC,id LIMIT 101")
            .bind(scope.owner()).bind(&scope.session).fetch_all(&mut *tx).await?;
        let more = rows.len() > 100;
        let mandates = rows.into_iter().take(100).map(|row| decode(row).map(exposed)).collect::<ResultB<Vec<_>>>()?;
        NativeBank::done(tx, json!({"mandates":mandates,"has_more":more,"sandbox":true,"real_money":false})).await
    }
    pub async fn typed_status(&self, scope: &BankScope, id: &str, recurring: bool) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        if (v["cadence"] != "once") != recurring {
            return Err(BankError::Missing);
        }
        NativeBank::done(tx, exposed(v)).await
    }
    /// Only offer terms, never customer data; service offers remain owner scoped.
    pub async fn scoped_preview(&self, scope: &BankScope, id: &str, recurring: bool) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        let mut v = Self::offer(&mut tx, id).await?;
        if (v["cadence"] != "once") != recurring {
            return Err(BankError::Missing);
        }
        if matches!(self.bank.ledger.database, Database::NativeBusiness | Database::NativeRuntime) {
            business::check_service_owner(&mut tx, id, scope.owner()).await?;
        }
        if v["state"] == "open" && num(&v, "expires")? <= now {
            v["state"] = json!("expired");
        }
        NativeBank::done(tx, exposed(v)).await
    }
    /// A cancellation or pause may reduce authority but never restore it.
    pub async fn restrict(&self, scope: &BankScope, id: &str, recurring: bool, pause: bool) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        if (v["cadence"] != "once") != recurring {
            return Err(BankError::Missing);
        }
        let state = val(&v, "state")?;
        let (next, reason) = if pause && recurring && matches!(state, "active" | "paused") {
            ("paused", "user_paused")
        } else if !pause && (matches!(state, "pending" | "cancelled") || (recurring && matches!(state, "active" | "paused"))) {
            ("cancelled", "user_cancelled")
        } else {
            return Err(BankError::Conflict);
        };
        sqlx::query("UPDATE sp_native_pay_intents SET state=$2,reason=$3 WHERE id=$1::text::uuid")
            .bind(id).bind(next).bind(reason).execute(&mut *tx).await?;
        let updated = Self::intent(&mut tx, id).await?;
        NativeBank::done(tx, exposed(updated)).await
    }
    pub async fn status(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    pub async fn receipt(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.bank.tx().await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        if v["state"] != "paid" {
            return Err(BankError::Missing);
        }
        let o = Self::offer(&mut tx, val(&v, "offer_id")?).await?;
        let refunded:i64=sqlx::query_scalar("SELECT COALESCE(sum(amount),0)::bigint FROM sp_native_pay_refunds WHERE offer_id=$1::text::uuid").bind(val(&v,"offer_id")?).fetch_one(&mut *tx).await?;
        let mut out = exposed(v);
        out["receipt_id"] = json!(id);
        out["fiscal"] = json!(false);
        out["invoice_state"] = o["state"].clone();
        out["refunded_total"] = json!(refunded);
        NativeBank::done(tx, out).await
    }
    /// Trusted merchant fixture only; replay same request even after full refund.
    pub async fn refund(&self, offer: &str, request: &str, amount: i64) -> ResultB<Value> {
        let request = identifier(request)?;
        amount_ok(amount)?;
        let (mut tx, now) = self.bank.tx().await?;
        let o = Self::offer(&mut tx, offer).await?;
        let prior:Option<String>=sqlx::query_scalar("SELECT to_jsonb(r)::text FROM sp_native_pay_refunds r WHERE offer_id=$1::text::uuid AND request_id=$2::text::uuid").bind(offer).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(s) = prior {
            let v = decode(s)?;
            if v["amount"] != amount {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, exposed(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        if o["state"] != "paid" {
            return Err(BankError::Conflict);
        }
        let total:i64=sqlx::query_scalar("SELECT COALESCE(sum(amount),0)::bigint FROM sp_native_pay_refunds WHERE offer_id=$1::text::uuid").bind(offer).fetch_one(&mut *tx).await?;
        if total < 0 || total + amount > num(&o, "amount")? {
            return Err(BankError::Conflict);
        }
        let p:String=sqlx::query_scalar("SELECT to_jsonb(i)::text FROM sp_native_pay_intents i WHERE offer_id=$1::text::uuid AND state='paid'").bind(offer).fetch_one(&mut *tx).await?;
        let p = decode(p)?;
        self.verify_consent(&p)?;
        let (a, b) = NativeLedger::lock_pair(&mut tx, MERCHANT, val(&p, "source")?).await?;
        if a.2 != MERCHANT_OWNER
            || a.3 != "merchant"
            || b.2 != val(&p, "owner_id")?
            || b.3 != "customer"
        {
            return Err(Error::Forbidden.into());
        }
        let j =
            NativeLedger::post(&mut tx, MERCHANT_OWNER, "merchant_refund", &a, &b, amount).await?;
        let r:String=sqlx::query_scalar("INSERT INTO sp_native_pay_refunds(offer_id,request_id,amount,created,journal_id) VALUES($1::text::uuid,$2::text::uuid,$3,$4,$5::text::uuid) RETURNING to_jsonb(sp_native_pay_refunds)::text").bind(offer).bind(request).bind(amount).bind(now).bind(j).fetch_one(&mut *tx).await?;
        if total + amount == num(&o, "amount")? {
            sqlx::query("UPDATE sp_native_pay_offers SET state='refunded' WHERE id=$1::text::uuid")
                .bind(offer)
                .execute(&mut *tx)
                .await?;
        }
        NativeBank::done(tx, exposed(decode(r)?)).await
    }
    async fn due_at(tx: &mut Transaction<'_, Postgres>, v: &Value, ordinal: i32) -> ResultB<i64> {
        let first = num(v, "first_due")?;
        if !(0..=367).contains(&ordinal) {
            return Err(Error::Corrupt.into());
        }
        match val(v,"cadence")? {"daily"=>Ok(first+i64::from(ordinal)*DAY),"weekly"=>Ok(first+i64::from(ordinal)*7*DAY),"monthly"=>Ok(sqlx::query_scalar("SELECT extract(epoch FROM ((timezone('UTC',to_timestamp($1::bigint::double precision))+make_interval(months=>$2)) AT TIME ZONE 'UTC'))::bigint").bind(first).bind(ordinal).fetch_one(&mut **tx).await?),_=>Err(Error::Corrupt.into())}
    }
    /// Resume skips missed occurrences; never replay a failed or elapsed due.
    pub async fn change(&self, scope: &BankScope, id: &str, action: &str) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        let state = val(&v, "state")?;
        match (action, state) {
            ("cancel", "pending" | "active" | "paused" | "cancelled") => {
                sqlx::query("UPDATE sp_native_pay_intents SET state='cancelled',reason='user_cancelled' WHERE id=$1::text::uuid").bind(id).execute(&mut *tx).await?;
            }
            ("pause", "active" | "paused") => {
                sqlx::query("UPDATE sp_native_pay_intents SET state='paused',reason='user_paused' WHERE id=$1::text::uuid").bind(id).execute(&mut *tx).await?;
            }
            ("resume", "paused") => {
                self.verify_consent(&v)?;
                NativeBank::gate(&mut tx).await?;
                if !Self::source_active(&mut tx, &v).await? {
                    return Err(BankError::Forbidden);
                }
                let mut ordinal = i32::try_from(num(&v, "ordinal")?).map_err(|_| Error::Corrupt)?;
                let mut due = Self::due_at(&mut tx, &v, ordinal).await?;
                while due <= now {
                    ordinal += 1;
                    due = Self::due_at(&mut tx, &v, ordinal).await?;
                }
                let state = if due > num(&v, "ends")? {
                    "completed"
                } else {
                    "active"
                };
                sqlx::query("UPDATE sp_native_pay_intents SET state=$2,reason=NULL,next_due=$3,ordinal=$4 WHERE id=$1::text::uuid").bind(id).bind(state).bind(due).bind(ordinal).execute(&mut *tx).await?;
            }
            _ => return Err(BankError::Conflict),
        }
        let v = Self::intent(&mut tx, id).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    /// One server-side due occurrence per call; no client endpoint. PostgreSQL clock and shared bank lock.
    /// On ambiguous commit inspect history before running another scheduler cycle.
    pub async fn run_due(&self) -> ResultB<Value> {
        let (mut tx, now) = self.bank.tx().await?;
        Self::expire(&mut tx, now).await?;
        NativeBank::gate(&mut tx).await?;
        let row:Option<String>=sqlx::query_scalar("SELECT to_jsonb(i)::text FROM sp_native_pay_intents i WHERE state='active' AND next_due<=$1 ORDER BY next_due,id LIMIT 1").bind(now).fetch_optional(&mut *tx).await?;
        let Some(row) = row else {
            return NativeBank::done(tx, json!({"state":"idle","sandbox":true})).await;
        };
        let v = decode(row)?;
        self.verify_consent(&v)?;
        let id = val(&v, "id")?;
        let due = num(&v, "next_due")?;
        let ordinal = i32::try_from(num(&v, "ordinal")?).map_err(|_| Error::Corrupt)?;
        if Self::due_at(&mut tx, &v, ordinal).await? != due || due > num(&v, "ends")? {
            return Err(Error::Corrupt.into());
        }
        let paid:i64=sqlx::query_scalar("SELECT count(*) FROM sp_native_pay_runs WHERE intent_id=$1::text::uuid AND state='paid'").bind(id).fetch_one(&mut *tx).await?;
        if paid >= num(&v, "max_runs")? {
            return Err(Error::Corrupt.into());
        }
        let (j, reason) = if now - due >= DAY {
            (None, Some("missed_due"))
        } else {
            Self::charge(&mut tx, &v).await?
        };
        let success = j.is_some();
        let next = Self::due_at(&mut tx, &v, ordinal + 1).await?;
        let state = if !success {
            "paused"
        } else if paid + 1 >= num(&v, "max_runs")? || next > num(&v, "ends")? {
            "completed"
        } else {
            "active"
        };
        let r:String=sqlx::query_scalar("INSERT INTO sp_native_pay_runs(intent_id,due,amount,created,state,reason,journal_id) VALUES($1::text::uuid,$2,$3,$4,$5,$6,$7::text::uuid) RETURNING to_jsonb(sp_native_pay_runs)::text").bind(id).bind(due).bind(num(&v,"amount")?).bind(now).bind(if success{"paid"}else{"declined"}).bind(reason).bind(j).fetch_one(&mut *tx).await?;
        sqlx::query("UPDATE sp_native_pay_intents SET state=$2,reason=$3,next_due=$4,ordinal=$5 WHERE id=$1::text::uuid").bind(id).bind(state).bind(reason).bind(next).bind(ordinal+1).execute(&mut *tx).await?;
        NativeBank::done(tx, exposed(decode(r)?)).await
    }
    /// Bounded operator/worker batch. Stop immediately on any uncertain commit.
    pub async fn run_cycle(&self, limit: usize) -> ResultB<Vec<Value>> {
        if !(1..=20).contains(&limit) {
            return Err(BankError::Invalid);
        }
        let mut runs = Vec::new();
        for _ in 0..limit {
            let v = self.run_due().await?;
            if v["state"] == "idle" {
                break;
            }
            runs.push(v);
        }
        Ok(runs)
    }
    pub async fn history(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.bank.tx().await?;
        let v = Self::owned(&mut tx, scope, id).await?;
        if v["cadence"] == "once" {
            return Err(BankError::Missing);
        }
        let rows:Vec<String>=sqlx::query_scalar("SELECT to_jsonb(r)::text FROM sp_native_pay_runs r WHERE intent_id=$1::text::uuid ORDER BY due DESC LIMIT 100").bind(id).fetch_all(&mut *tx).await?;
        let runs: Vec<Value> = rows.into_iter().map(decode).collect::<ResultB<Vec<_>>>()?;
        NativeBank::done(tx, json!({"runs":runs,"sandbox":true,"real_money":false})).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn amount_limits_and_consent_transcript() {
        assert!(amount_ok(1).is_ok());
        assert!(amount_ok(1_000_000).is_ok());
        assert_eq!(amount_ok(0), Err(BankError::Invalid));
        assert_eq!(amount_ok(1_000_001), Err(BankError::Invalid));
        let original = json!({"id":"intent","owner_id":"alice","session_id":"session","card_id":"card","offer_id":"offer","source":"account","amount":100,"cadence":"daily","created":1,"expires":2,"first_due":3,"ends":4,"max_runs":1});
        for field in [
            "id",
            "owner_id",
            "session_id",
            "card_id",
            "offer_id",
            "source",
            "amount",
            "cadence",
            "created",
            "expires",
            "first_due",
            "ends",
            "max_runs",
        ] {
            let mut changed = original.clone();
            changed[field] = json!("different");
            assert_ne!(consent_data(&original), consent_data(&changed));
        }
        let mut changed = original.clone();
        changed["next_due"] = json!(10);
        assert_eq!(consent_data(&original), consent_data(&changed));
    }
}
