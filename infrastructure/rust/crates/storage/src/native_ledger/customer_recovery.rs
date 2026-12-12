//! Native ports of customer_activity, customer_receipt and customer_transfer.
//! Session-scoped synthetic runtime only. No new money movement is authorized.
use super::{security::NativeSecurity, service_runtime::NativeRuntime, *};

pub(super) fn wallet_key(key: &str) -> bool {
    key.strip_prefix("wallet-transfer-")
        .map(|id| canonical_id(id).map(|normalized| normalized == id).unwrap_or(false))
        .unwrap_or(false)
}

async fn own_account(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    id: &str,
) -> Result<(), Error> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_accounts WHERE id=$1::text::uuid AND tenant_id=$2 AND owner_id=$3 AND kind='customer')")
        .bind(id).bind(TENANT).bind(owner).fetch_one(&mut **tx).await?;
    if exists {
        Ok(())
    } else {
        Err(Error::Missing)
    }
}

impl NativeRuntime {
    pub async fn customer_activity(&self, token: &str, account: &str) -> Result<Value, Error> {
        let account = canonical_id(account)?;
        let mut tx = self.security.ledger.begin(false).await?;
        let (_, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        own_account(&mut tx, role.customer()?.subject(), &account).await?;
        let rows: Vec<String> = sqlx::query_scalar("SELECT jsonb_build_object('journal_id',j.id,'kind',j.kind,'created_at',j.created_at,'amount',x.signed_amount,'currency',x.currency,'invoice_id',i.id)::text FROM sp_postings x JOIN sp_journals j ON j.id=x.journal_id LEFT JOIN sp_invoices i ON i.payment_journal=j.id AND i.tenant_id=j.tenant_id AND i.payer_account=x.account_id WHERE x.account_id=$1::text::uuid AND j.tenant_id=$2 AND x.currency='UZS' AND j.sealed ORDER BY x.created_at DESC,x.id DESC LIMIT 51")
            .bind(&account).bind(TENANT).fetch_all(&mut *tx).await?;
        let more = rows.len() > 50;
        let activity = rows.into_iter().take(50).map(|row| {
            serde_json::from_str::<Value>(&row).map_err(|_| Error::Corrupt)
        }).collect::<Result<Vec<_>, _>>()?;
        tx.rollback().await?;
        Ok(json!({"account_id":account,"currency":"UZS","real_money":false,"has_more":more,"activity":activity}))
    }

    pub async fn customer_receipt(&self, token: &str, invoice: &str) -> Result<Value, Error> {
        let invoice = canonical_id(invoice)?;
        let mut tx = self.security.ledger.begin(false).await?;
        let (_, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        // One statement reads invoice state and refund total from the same snapshot.
        let row: Option<String> = sqlx::query_scalar("SELECT jsonb_build_object('id',i.id,'state',i.state,'amount',i.amount,'merchant_account',i.merchant_account,'payer_account',i.payer_account,'payment_journal',i.payment_journal,'refunded_total',CASE WHEN i.state='refunded' THEN i.amount ELSE COALESCE((SELECT sum(r.amount) FROM sp_amount_refunds r WHERE r.invoice_id=i.id),0) END,'currency','UZS','real_money',false)::text FROM sp_invoices i JOIN sp_accounts a ON a.id=i.payer_account JOIN sp_journals j ON j.id=i.payment_journal AND j.tenant_id=i.tenant_id AND j.sealed WHERE i.id=$1::text::uuid AND i.tenant_id=$2 AND a.tenant_id=i.tenant_id AND a.owner_id=$3 AND a.kind='customer' AND i.state IN ('paid','refunded')")
            .bind(&invoice).bind(TENANT).bind(role.customer()?.subject()).fetch_optional(&mut *tx).await?;
        let value: Value = serde_json::from_str(&row.ok_or(Error::Missing)?).map_err(|_| Error::Corrupt)?;
        let amount = value["amount"].as_i64().ok_or(Error::Corrupt)?;
        let refunded = value["refunded_total"].as_i64().ok_or(Error::Corrupt)?;
        if amount <= 0 || !(0..=amount).contains(&refunded) {
            return Err(Error::Corrupt);
        }
        tx.rollback().await?;
        Ok(value)
    }

    /// Uses the same actor, fingerprint and row lock as transfer_in. Cancellation
    /// is a durable reservation of the idempotency key, never a reversal.
    pub async fn resolve_transfer(
        &self,
        token: &str,
        source: &str,
        target: &str,
        amount: i64,
        key: &str,
        cancel: bool,
    ) -> Result<Value, Error> {
        let source = canonical_id(source)?;
        let target = canonical_id(target)?;
        let amount = PaymentAmount::try_from(amount).map_err(|_| Error::InvalidAmount)?.whole_uzs();
        if source == target || !wallet_key(key) {
            return Err(Error::InvalidKey);
        }
        let mut tx = self.security.ledger.begin(false).await?;
        let (_, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let actor = role.customer()?.subject();
        own_account(&mut tx, actor, &source).await?;
        let slot = json!([TENANT, actor]).to_string();
        let data = json!({"op":"transfer","source":source,"target":target,"amount":amount,"tenant":TENANT});
        let fingerprint = digest(&data)?;
        let mut response = json!({"source":source,"target":target,"amount":amount,"currency":"UZS","real_money":false,"state":"unresolved","journal_id":null});
        if cancel {
            sqlx::query("INSERT INTO sp_idempotency(actor,idem_key,request_digest) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(&slot).bind(key).bind(&fingerprint).execute(&mut *tx).await?;
        }
        let row: Option<(String, Option<String>)> = sqlx::query_as("SELECT request_digest,result::text FROM sp_idempotency WHERE actor=$1 AND idem_key=$2 FOR UPDATE")
            .bind(&slot).bind(key).fetch_optional(&mut *tx).await?;
        if let Some((stored, result)) = row {
            if stored != fingerprint {
                return Err(Error::Conflict);
            }
            if let Some(result) = result {
                let value: Value = serde_json::from_str(&result).map_err(|_| Error::Corrupt)?;
                if ["source", "target", "amount", "currency"].iter().any(|k| value[*k] != response[*k]) {
                    return Err(Error::Corrupt);
                }
                if value["cancelled"] == true {
                    response["state"] = json!("cancelled");
                } else {
                    let journal = canonical_id(value["journal_id"].as_str().ok_or(Error::Corrupt)?).map_err(|_| Error::Corrupt)?;
                    let valid: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sp_journals j JOIN sp_postings a ON a.journal_id=j.id JOIN sp_postings b ON b.journal_id=j.id WHERE j.id=$1::text::uuid AND j.tenant_id=$2 AND j.kind='transfer' AND j.currency='UZS' AND j.sealed AND a.account_id=$3::text::uuid AND b.account_id=$4::text::uuid AND a.signed_amount=$5 AND b.signed_amount=$6 AND a.currency='UZS' AND b.currency='UZS')")
                        .bind(&journal).bind(TENANT).bind(&source).bind(&target).bind(-amount).bind(amount).fetch_one(&mut *tx).await?;
                    if !valid {
                        return Err(Error::Corrupt);
                    }
                    response["state"] = json!("committed");
                    response["journal_id"] = json!(journal);
                }
            } else if cancel {
                let marker = json!({"cancelled":true,"source":source,"target":target,"amount":amount,"currency":"UZS"});
                NativeLedger::audit(&mut tx, actor, "wallet_transfer_cancelled", key, &json!({"request_digest":fingerprint})).await?;
                NativeLedger::finish(tx, &slot, key, marker).await?;
                response["state"] = json!("cancelled");
                return Ok(response);
            }
        } else if cancel {
            return Err(Error::Corrupt);
        }
        tx.rollback().await?;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallet_key_matches_reference() {
        assert!(wallet_key("wallet-transfer-00000000-0000-4000-8000-000000000001"));
        assert!(!wallet_key("wallet-transfer-00000000-0000-4000-8000-00000000000A"));
        assert!(!wallet_key("other-00000000-0000-4000-8000-000000000001"));
    }
}
