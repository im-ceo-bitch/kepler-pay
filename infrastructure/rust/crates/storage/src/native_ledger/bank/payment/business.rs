//! Private fixture services and single-merchant business. No HTTP or real bank access.
use super::*;
const CATALOG: [(&str, &str, &str); 7] = [
    ("mobile", "Мобильная связь", "communications"),
    ("internet", "Интернет", "communications"),
    ("electricity", "Электричество", "utilities"),
    ("gas", "Газ", "utilities"),
    ("water", "Водоснабжение", "utilities"),
    ("government", "Государственные услуги", "public"),
    ("education", "Образовательные услуги", "public"),
];
const MAX_DEBT: i64 = 10_000_000;
#[derive(Clone)]
pub struct NativeBusiness {
    payment: NativePayment,
}
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 80 && s.trim() == s && !s.chars().any(char::is_control)
}
fn ref_ok(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}
fn flags(mut v: Value) -> Value {
    v["sandbox"] = json!(true);
    v["real_money"] = json!(false);
    v["currency"] = json!("UZS");
    v
}
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}
async fn service(tx: &mut Transaction<'_, Postgres>, id: &str) -> ResultB<Value> {
    let row: Option<String> = sqlx::query_scalar(
        "SELECT to_jsonb(a)::text FROM sp_native_service_debt a WHERE id=$1::text::uuid",
    )
    .bind(identifier(id)?)
    .fetch_optional(&mut **tx)
    .await?;
    let v = decode(row.ok_or(BankError::Missing)?)?;
    if !(0..=MAX_DEBT).contains(&num(&v, "debt")?) {
        return Err(Error::Corrupt.into());
    }
    Ok(v)
}
async fn service_for_offer(
    tx: &mut Transaction<'_, Postgres>,
    offer: &str,
) -> ResultB<Option<Value>> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT account_id::text FROM sp_native_service_offers WHERE offer_id=$1::text::uuid",
    )
    .bind(identifier(offer)?)
    .fetch_optional(&mut **tx)
    .await?;
    match id {
        Some(id) => Ok(Some(service(tx, &id).await?)),
        None => Ok(None),
    }
}
pub(super) async fn check_service_owner(
    tx: &mut Transaction<'_, Postgres>,
    offer: &str,
    owner: &str,
) -> ResultB<()> {
    if let Some(a) = service_for_offer(tx, offer).await? {
        if a["owner_id"] != owner {
            return Err(BankError::Missing);
        }
    }
    Ok(())
}
// Called within the very same bank transaction and advisory lock as charge().
pub(super) async fn service_can_pay(
    tx: &mut Transaction<'_, Postgres>,
    intent: &Value,
) -> ResultB<bool> {
    if let Some(a) = service_for_offer(tx, val(intent, "offer_id")?).await? {
        Ok(a["owner_id"] == intent["owner_id"]
            && intent["cadence"] == "once"
            && num(&a, "debt")? >= num(intent, "amount")?)
    } else {
        Ok(true)
    }
}
async fn new_offer(
    tx: &mut Transaction<'_, Postgres>,
    request: &str,
    amount: i64,
    now: i64,
) -> ResultB<String> {
    amount_ok(amount)?;
    // A request UUID cannot be silently reused between business and service flows.
    let row:Option<String>=sqlx::query_scalar("INSERT INTO sp_native_pay_offers(request_id,amount,cadence,created,expires) VALUES($1::text::uuid,$2,'once',$3,$4) ON CONFLICT(request_id) DO NOTHING RETURNING id::text").bind(identifier(request)?).bind(amount).bind(now).bind(now+900).fetch_optional(&mut **tx).await?;
    row.ok_or(BankError::Conflict)
}
impl NativeBusiness {
    pub fn local(dsn: &str, key: [u8; 32]) -> ResultB<Self> {
        Ok(Self {
            payment: NativePayment {
                bank: NativeBank::for_database(dsn, key, Database::NativeBusiness)?,
            },
        })
    }
    pub(in crate::native_ledger) fn runtime(dsn: &str, key: [u8; 32]) -> ResultB<Self> {
        Ok(Self {
            payment: NativePayment {
                bank: NativeBank::for_database(dsn, key, Database::NativeRuntime)?,
            },
        })
    }
    /// Trusted fixture driver only. Merchant authority is not delegated to customer callers.
    pub fn payment(&self) -> &NativePayment {
        &self.payment
    }
    pub fn catalog(&self) -> Value {
        flags(
            json!({"services":CATALOG.iter().map(|(code,name,category)|json!({"code":code,"name":name,"category":category,"provider":"virtual","autopay":false})).collect::<Vec<_>>()}),
        )
    }
    pub async fn provision(
        &self,
        request: &str,
        customer: TestCustomer,
        code: &str,
    ) -> ResultB<Value> {
        let request = identifier(request)?;
        if !CATALOG.iter().any(|(c, _, _)| *c == code) {
            return Err(BankError::Invalid);
        }
        let (mut tx, now) = self.payment.bank.tx().await?;
        let prior: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM sp_native_service_accounts WHERE request_id=$1::text::uuid",
        )
        .bind(&request)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = prior {
            let v = service(&mut tx, &id).await?;
            if v["owner_id"] != customer.subject() || v["service"] != code {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, flags(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM sp_native_service_accounts WHERE owner_id=$1")
                .bind(customer.subject())
                .fetch_one(&mut *tx)
                .await?;
        if count >= 50 {
            return Err(BankError::RateLimit);
        }
        let id:String=sqlx::query_scalar("INSERT INTO sp_native_service_accounts(request_id,owner_id,service,created) VALUES($1::text::uuid,$2,$3,$4) RETURNING id::text").bind(request).bind(customer.subject()).bind(code).bind(now).fetch_one(&mut *tx).await?;
        let v = service(&mut tx, &id).await?;
        NativeBank::done(tx, flags(v)).await
    }
    pub async fn bill(&self, id: &str, request: &str, amount: i64) -> ResultB<Value> {
        let request = identifier(request)?;
        amount_ok(amount)?;
        let (mut tx, now) = self.payment.bank.tx().await?;
        let a = service(&mut tx, id).await?;
        let old:Option<i64>=sqlx::query_scalar("SELECT amount FROM sp_native_service_bills WHERE account_id=$1::text::uuid AND request_id=$2::text::uuid").bind(id).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(old) = old {
            if old != amount {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, flags(a)).await;
        }
        NativeBank::gate(&mut tx).await?;
        // Bound lifetime outstanding + refundable credit, not merely current debt.
        let billed:i64=sqlx::query_scalar("SELECT COALESCE(sum(amount),0)::bigint FROM sp_native_service_bills WHERE account_id=$1::text::uuid").bind(id).fetch_one(&mut *tx).await?;
        if billed.checked_add(amount).ok_or(Error::Corrupt)? > MAX_DEBT {
            return Err(BankError::Conflict);
        }
        sqlx::query("INSERT INTO sp_native_service_bills(account_id,request_id,amount,created) VALUES($1::text::uuid,$2::text::uuid,$3,$4)").bind(id).bind(request).bind(amount).bind(now).execute(&mut *tx).await?;
        let v = service(&mut tx, id).await?;
        NativeBank::done(tx, flags(v)).await
    }
    pub async fn account(&self, scope: &BankScope, id: &str) -> ResultB<Value> {
        let (mut tx, _) = self.payment.bank.tx().await?;
        let v = service(&mut tx, id).await?;
        if v["owner_id"] != scope.owner() {
            return Err(BankError::Missing);
        }
        NativeBank::done(tx, flags(v)).await
    }
    pub async fn accounts(&self, scope: &BankScope) -> ResultB<Value> {
        let (mut tx, _) = self.payment.bank.tx().await?;
        let rows:Vec<String>=sqlx::query_scalar("SELECT to_jsonb(a)::text FROM sp_native_service_debt a WHERE owner_id=$1 ORDER BY created DESC,id LIMIT 50").bind(scope.owner()).fetch_all(&mut *tx).await?;
        let rows = rows.into_iter().map(decode).collect::<ResultB<Vec<_>>>()?;
        for a in &rows {
            if !(0..=MAX_DEBT).contains(&num(a, "debt")?) {
                return Err(Error::Corrupt.into());
            }
        }
        NativeBank::done(tx, flags(json!({"accounts":rows}))).await
    }
    pub async fn save(&self, scope: &BankScope, id: &str, saved: bool) -> ResultB<Value> {
        let (mut tx, _) = self.payment.bank.tx().await?;
        let a = service(&mut tx, id).await?;
        if a["owner_id"] != scope.owner() {
            return Err(BankError::Missing);
        }
        sqlx::query("UPDATE sp_native_service_accounts SET saved=$2 WHERE id=$1::text::uuid")
            .bind(id)
            .bind(saved)
            .execute(&mut *tx)
            .await?;
        let v = service(&mut tx, id).await?;
        NativeBank::done(tx, flags(v)).await
    }
    pub async fn service_offer(
        &self,
        scope: &BankScope,
        id: &str,
        request: &str,
        amount: i64,
    ) -> ResultB<Value> {
        let request = identifier(request)?;
        amount_ok(amount)?;
        let (mut tx, now) = self.payment.bank.tx().await?;
        let a = service(&mut tx, id).await?;
        if a["owner_id"] != scope.owner() {
            return Err(BankError::Missing);
        }
        let old:Option<String>=sqlx::query_scalar("SELECT o.id::text FROM sp_native_pay_offers o JOIN sp_native_service_offers l ON l.offer_id=o.id WHERE o.request_id=$1::text::uuid AND l.account_id=$2::text::uuid").bind(&request).bind(id).fetch_optional(&mut *tx).await?;
        if let Some(old) = old {
            let v = NativePayment::offer(&mut tx, &old).await?;
            if v["amount"] != amount {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, exposed(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        if amount > num(&a, "debt")? {
            return Err(BankError::Conflict);
        }
        let offer = new_offer(&mut tx, &request, amount, now).await?;
        sqlx::query("INSERT INTO sp_native_service_offers(offer_id,account_id) VALUES($1::text::uuid,$2::text::uuid)").bind(&offer).bind(id).execute(&mut *tx).await?;
        let v = NativePayment::offer(&mut tx, &offer).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    pub async fn store(&self, request: &str, name: &str) -> ResultB<Value> {
        let request = identifier(request)?;
        if !name_ok(name) {
            return Err(BankError::Invalid);
        }
        let (mut tx, _) = self.payment.bank.tx().await?;
        let prior:Option<String>=sqlx::query_scalar("SELECT to_jsonb(s)::text FROM sp_native_business_stores s WHERE request_id=$1::text::uuid").bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(s) = prior {
            let v = decode(s)?;
            if v["name"] != name {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, flags(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        let v:String=sqlx::query_scalar("INSERT INTO sp_native_business_stores(request_id,name) VALUES($1::text::uuid,$2) RETURNING to_jsonb(sp_native_business_stores)::text").bind(request).bind(name).fetch_one(&mut *tx).await?;
        NativeBank::done(tx, flags(decode(v)?)).await
    }
    pub async fn desk(&self, store: &str, request: &str, name: &str) -> ResultB<Value> {
        let store = identifier(store)?;
        let request = identifier(request)?;
        if !name_ok(name) {
            return Err(BankError::Invalid);
        }
        let (mut tx, _) = self.payment.bank.tx().await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sp_native_business_stores WHERE id=$1::text::uuid)",
        )
        .bind(&store)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            return Err(BankError::Missing);
        }
        let prior:Option<String>=sqlx::query_scalar("SELECT to_jsonb(d)::text FROM sp_native_business_desks d WHERE store_id=$1::text::uuid AND request_id=$2::text::uuid").bind(&store).bind(&request).fetch_optional(&mut *tx).await?;
        if let Some(s) = prior {
            let v = decode(s)?;
            if v["name"] != name {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, flags(v)).await;
        }
        NativeBank::gate(&mut tx).await?;
        let v:String=sqlx::query_scalar("INSERT INTO sp_native_business_desks(store_id,request_id,name) VALUES($1::text::uuid,$2::text::uuid,$3) RETURNING to_jsonb(sp_native_business_desks)::text").bind(store).bind(request).bind(name).fetch_one(&mut *tx).await?;
        NativeBank::done(tx, flags(decode(v)?)).await
    }
    /// Operator-only fixture controls, not exposed as customer routes.
    pub async fn configure_desk(
        &self,
        desk: &str,
        active: bool,
        partner_enabled: bool,
    ) -> ResultB<Value> {
        let desk = identifier(desk)?;
        let (mut tx, _) = self.payment.bank.tx().await?;
        let v:Option<String>=sqlx::query_scalar("UPDATE sp_native_business_desks SET active=$2,partner_enabled=$3 WHERE id=$1::text::uuid RETURNING to_jsonb(sp_native_business_desks)::text").bind(desk).bind(active).bind(partner_enabled).fetch_optional(&mut *tx).await?;
        NativeBank::done(tx, flags(decode(v.ok_or(BankError::Missing)?)?)).await
    }
    pub async fn order(
        &self,
        desk: &str,
        reference: &str,
        request: &str,
        amount: i64,
    ) -> ResultB<Value> {
        let desk = identifier(desk)?;
        let request = identifier(request)?;
        amount_ok(amount)?;
        if !ref_ok(reference) {
            return Err(BankError::Invalid);
        }
        let (mut tx, now) = self.payment.bank.tx().await?;
        let active: Option<bool> = sqlx::query_scalar(
            "SELECT active FROM sp_native_business_desks WHERE id=$1::text::uuid",
        )
        .bind(&desk)
        .fetch_optional(&mut *tx)
        .await?;
        let prior:Option<String>=sqlx::query_scalar("SELECT o.id::text FROM sp_native_pay_offers o JOIN sp_native_business_orders b ON b.offer_id=o.id WHERE b.desk_id=$1::text::uuid AND b.ref=$2").bind(&desk).bind(reference).fetch_optional(&mut *tx).await?;
        if let Some(id) = prior {
            let v = NativePayment::offer(&mut tx, &id).await?;
            if v["amount"] != amount || v["request_id"] != request {
                return Err(BankError::Conflict);
            }
            return NativeBank::done(tx, exposed(v)).await;
        }
        if active != Some(true) {
            return Err(BankError::Forbidden);
        }
        NativeBank::gate(&mut tx).await?;
        let offer = new_offer(&mut tx, &request, amount, now).await?;
        sqlx::query("INSERT INTO sp_native_business_orders(offer_id,desk_id,ref) VALUES($1::text::uuid,$2::text::uuid,$3)").bind(&offer).bind(desk).bind(reference).execute(&mut *tx).await?;
        let v = NativePayment::offer(&mut tx, &offer).await?;
        NativeBank::done(tx, exposed(v)).await
    }
    /// Fixture partner credential is desk-scoped. Revoking the grant blocks polling.
    /// No token issuance endpoint or external webhook network transport exists.
    pub fn partner_token(&self, desk: &str) -> ResultB<String> {
        let desk = identifier(desk)?;
        Ok(hex(&mac(
            &self.payment.bank.key,
            format!("native-partner-token-v1:{desk}").as_bytes(),
        )))
    }
    fn event_key(&self, desk: &str) -> [u8; 32] {
        mac(
            &self.payment.bank.key,
            format!("native-partner-event-v1:{desk}").as_bytes(),
        )
    }
    pub async fn events(&self, desk: &str, token: &str, after: i64, limit: i64) -> ResultB<Value> {
        let desk = identifier(desk)?;
        if after < 0 || !(1..=100).contains(&limit) || token.len() != 64 {
            return Err(BankError::Invalid);
        }
        let mut h = HmacSha256::new_from_slice(&self.payment.bank.key).expect("fixed key");
        h.update(token.as_bytes());
        if h.verify_slice(&mac(
            &self.payment.bank.key,
            self.partner_token(&desk)?.as_bytes(),
        ))
        .is_err()
        {
            return Err(BankError::Forbidden);
        }
        let (mut tx, _) = self.payment.bank.tx().await?;
        let enabled:Option<bool>=sqlx::query_scalar("SELECT active AND partner_enabled FROM sp_native_business_desks WHERE id=$1::text::uuid").bind(&desk).fetch_optional(&mut *tx).await?;
        if enabled != Some(true) {
            return Err(BankError::Forbidden);
        }
        let rows:Vec<String>=sqlx::query_scalar("SELECT (to_jsonb(e)||jsonb_build_object('desk_id',o.desk_id,'order_ref',o.ref))::text FROM sp_native_business_events e JOIN sp_native_business_orders o ON o.offer_id=e.offer_id WHERE o.desk_id=$1::text::uuid AND e.seq>$2 ORDER BY e.seq LIMIT $3").bind(&desk).bind(after).bind(limit).fetch_all(&mut *tx).await?;
        let mut events = Vec::new();
        let mut next = after;
        for row in rows {
            let mut e = flags(decode(row)?);
            next = num(&e, "seq")?;
            let data = json!([
                "native-business-event-v1",
                e["desk_id"],
                e["seq"],
                e["order_ref"],
                e["offer_id"],
                e["kind"],
                e["state"],
                e["amount"],
                e["refunded_total"],
                e["created"],
                "UZS",
                true,
                false
            ]);
            e["signature"] = json!(hex(&mac(
                &self.event_key(&desk),
                data.to_string().as_bytes()
            )));
            events.push(e);
        }
        NativeBank::done(tx, flags(json!({"events":events,"next_cursor":next}))).await
    }
    /// Trusted merchant reporting, based on paid intents and refund records.
    pub async fn report(&self, desk: &str) -> ResultB<Value> {
        let desk = identifier(desk)?;
        let (mut tx, _) = self.payment.bank.tx().await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sp_native_business_desks WHERE id=$1::text::uuid)",
        )
        .bind(&desk)
        .fetch_one(&mut *tx)
        .await?;
        if !exists {
            return Err(BankError::Missing);
        }
        let (orders,paid,refunded):(i64,i64,i64)=sqlx::query_as("SELECT count(*),COALESCE(sum(p.amount),0)::bigint,COALESCE(sum((SELECT COALESCE(sum(r.amount),0) FROM sp_native_pay_refunds r WHERE r.offer_id=o.offer_id)),0)::bigint FROM sp_native_business_orders o LEFT JOIN sp_native_pay_intents p ON p.offer_id=o.offer_id AND p.state='paid' WHERE o.desk_id=$1::text::uuid").bind(desk).fetch_one(&mut *tx).await?;
        if refunded > paid {
            return Err(Error::Corrupt.into());
        }
        NativeBank::done(
            tx,
            flags(json!({"orders":orders,"paid":paid,"refunded":refunded,"net":paid-refunded})),
        )
        .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_inputs() {
        assert!(name_ok("Касса 1"));
        assert!(!name_ok(" A"));
        assert!(!name_ok("A\nB"));
        assert!(ref_ok("order-1"));
        assert!(!ref_ok(".order"));
        assert!(!ref_ok("a/b"));
        assert_eq!(CATALOG.len(), 7);
    }
}
