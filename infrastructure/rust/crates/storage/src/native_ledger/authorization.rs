//! Transaction-bound synthetic step-up. Trusted console delivers a one-time
//! proof out of band. This is not an OIDC or production MFA implementation.
use super::{customer_recovery::wallet_key, security::NativeSecurity, service_runtime::NativeRuntime, *};

fn terms(source: &str, target: &str, amount: i64, key: &str) -> Result<(String, String, i64, String), Error> {
    let source = canonical_id(source)?;
    let target = canonical_id(target)?;
    let amount = PaymentAmount::try_from(amount).map_err(|_| Error::InvalidAmount)?.whole_uzs();
    if source == target || !wallet_key(key) { return Err(Error::InvalidKey); }
    let fingerprint = digest(&json!({"op":"transfer","source":source,"target":target,"amount":amount,"tenant":TENANT}))?;
    Ok((source, target, amount, fingerprint))
}
fn proof_hash(proof: &str) -> Result<String, Error> {
    if proof.len() != 64 || !proof.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(Error::Forbidden);
    }
    Ok(format!("{:x}", Sha256::digest(proof.as_bytes())))
}
impl NativeRuntime {
    pub async fn challenge_transfer(&self, token: &str, source: &str, target: &str, amount: i64, key: &str) -> Result<Value, Error> {
        let (source, target, amount, fingerprint) = terms(source, target, amount, key)?;
        let mut tx = self.security.ledger.begin(false).await?;
        let (session, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let actor = role.customer()?.subject();
        let (src, dst) = NativeLedger::lock_pair(&mut tx, &source, &target).await?;
        if src.1 != TENANT || dst.1 != TENANT || src.2 != actor || src.3 != "customer" || dst.3 != "customer" || src.4 != "UZS" || dst.4 != "UZS" { return Err(Error::Forbidden); }
        // Session row is locked by authenticate; concurrent challenge creation is serialized.
        let existing: Option<(String,String,bool,String)> = sqlx::query_as("SELECT id::text,request_digest,expires_at>clock_timestamp() AND confirmed_at IS NULL AND consumed_at IS NULL,expires_at::text FROM sp_native_transfer_approvals WHERE session_id=$1::text::uuid AND idem_key=$2")
            .bind(&session).bind(key).fetch_optional(&mut *tx).await?;
        let (id, expires) = if let Some((id, stored, active, expires)) = existing {
            if stored != fingerprint || !active { return Err(Error::Conflict); }
            (id, expires)
        } else {
            let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sp_native_transfer_approvals WHERE session_id=$1::text::uuid AND consumed_at IS NULL AND expires_at>clock_timestamp()")
                .bind(&session).fetch_one(&mut *tx).await?;
            if count >= 10 { return Err(Error::Limit); }
            let (id, expires): (String,String) = sqlx::query_as("INSERT INTO sp_native_transfer_approvals(session_id,source_id,target_id,amount,idem_key,request_digest,expires_at) VALUES($1::text::uuid,$2::text::uuid,$3::text::uuid,$4,$5,$6,clock_timestamp()+interval '5 minutes') RETURNING id::text,expires_at::text")
                .bind(&session).bind(&source).bind(&target).bind(amount).bind(key).bind(&fingerprint).fetch_one(&mut *tx).await?;
            NativeLedger::audit(&mut tx, actor, "native_transfer_challenge", &id, &json!({"request_digest":fingerprint})).await?;
            (id, expires)
        };
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(json!({"approval_id":id,"expires_at":expires,"operation":"transfer","state":"operator_proof_required","details":{"source":source,"target":target,"amount":amount,"currency":"UZS"},"sandbox":true,"real_money":false}))
    }

    /// Trusted local operator only; no HTTP route. Explicitly review all terms.
    /// Proof returned once; only its hash is stored. Never record in logs.
    pub async fn issue_transfer_proof(&self, approval: &str, source: &str, target: &str, amount: i64, key: &str) -> Result<String, Error> {
        let approval = canonical_id(approval)?;
        let (_, _, _, fingerprint) = terms(source, target, amount, key)?;
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|_| Error::Storage)?;
        let proof = bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
        let mut tx = self.security.ledger.begin(false).await?;
        let row: Option<String> = sqlx::query_scalar("UPDATE sp_native_transfer_approvals a SET proof_hash=$1 WHERE a.id=$2::text::uuid AND a.request_digest=$3 AND a.idem_key=$4 AND a.proof_hash IS NULL AND a.confirmed_at IS NULL AND a.consumed_at IS NULL AND a.expires_at>clock_timestamp() AND EXISTS(SELECT 1 FROM sp_native_security_sessions s WHERE s.id=a.session_id AND s.revoked_at IS NULL AND s.expires_at>clock_timestamp()) RETURNING a.id::text")
            .bind(proof_hash(&proof)?).bind(&approval).bind(&fingerprint).bind(key).fetch_optional(&mut *tx).await?;
        if row.is_none() { return Err(Error::Forbidden); }
        NativeLedger::audit(&mut tx, "fixture-operator", "native_transfer_proof_issued", &approval, &json!({"request_digest":fingerprint})).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(proof)
    }

    pub async fn confirm_transfer(&self, token: &str, approval: &str, proof: &str) -> Result<Value, Error> {
        let approval = canonical_id(approval)?;
        let hash = proof_hash(proof)?;
        let mut tx = self.security.ledger.begin(false).await?;
        let (session, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let actor = role.customer()?.subject();
        let expires: Option<String> = sqlx::query_scalar("UPDATE sp_native_transfer_approvals SET confirmed_at=clock_timestamp(),expires_at=least(expires_at,clock_timestamp()+interval '90 seconds') WHERE id=$1::text::uuid AND session_id=$2::text::uuid AND proof_hash=$3 AND confirmed_at IS NULL AND consumed_at IS NULL AND expires_at>clock_timestamp() RETURNING expires_at::text")
            .bind(&approval).bind(&session).bind(hash).fetch_optional(&mut *tx).await?;
        let expires = expires.ok_or(Error::Forbidden)?;
        NativeLedger::audit(&mut tx, actor, "native_transfer_confirmed", &approval, &json!({"approval_id":approval})).await?;
        tx.commit().await.map_err(|_| Error::CommitUnknown)?;
        Ok(json!({"approval_id":approval,"expires_at":expires,"state":"confirmed","sandbox":true,"real_money":false}))
    }

    pub async fn authorized_transfer(&self, token: &str, source: &str, target: &str, amount: i64, key: &str, approval: &str) -> Result<Value, Error> {
        let (source, target, amount, fingerprint) = terms(source, target, amount, key)?;
        let approval = canonical_id(approval)?;
        let mut tx = self.security.ledger.begin(false).await?;
        let (session, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let customer = role.customer()?;
        let row: Option<String> = sqlx::query_scalar("UPDATE sp_native_transfer_approvals SET consumed_at=clock_timestamp() WHERE id=$1::text::uuid AND session_id=$2::text::uuid AND idem_key=$3 AND request_digest=$4 AND confirmed_at IS NOT NULL AND consumed_at IS NULL AND expires_at>clock_timestamp() RETURNING id::text")
            .bind(&approval).bind(&session).bind(key).bind(&fingerprint).fetch_optional(&mut *tx).await?;
        if row.is_none() { return Err(Error::Forbidden); }
        NativeLedger::audit(&mut tx, customer.subject(), "native_transfer_approval_consumed", &approval, &json!({"request_digest":fingerprint})).await?;
        // The posting and approval consumption commit together. A failure rolls
        // both back; after an uncertain response use the existing resolution API.
        NativeLedger::transfer_in(tx, customer, &source, &target, amount, key, true).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proof_and_terms_validation() {
        assert_eq!(proof_hash(&"a".repeat(64)).unwrap().len(), 64);
        assert_eq!(proof_hash("123456"), Err(Error::Forbidden));
        let a = "00000000-0000-4000-8000-000000000011";
        let b = "00000000-0000-4000-8000-000000000012";
        let k = "wallet-transfer-00000000-0000-4000-8000-000000000001";
        assert_ne!(terms(a,b,10,k).unwrap().3, terms(a,b,11,k).unwrap().3);
        assert!(terms(a,a,10,k).is_err());
        assert!(terms(a,b,10,"wrong-key").is_err());
    }
}
