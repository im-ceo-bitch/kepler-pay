-- Disposable v9 security acceptance only; no production migration.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_security' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native security database';
 END IF;
END $$;
CREATE TABLE sp_native_security_sessions(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
 subject text NOT NULL CHECK(subject IN ('alice','bob','compliance-maker','compliance-reviewer')),
 token_hash text UNIQUE NOT NULL CHECK(token_hash ~ '^[0-9a-f]{64}$'),
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 expires_at timestamptz NOT NULL,
 revoked_at timestamptz,
 CHECK(expires_at>created_at AND expires_at<=created_at+interval '1 hour'),
 CHECK(revoked_at IS NULL OR revoked_at>=created_at)
);
GRANT SELECT ON sp_native_security_sessions,sp_compliance_reviews,sp_compliance_decisions,sp_bank_intents TO spyder_rust_native_ledger;
GRANT INSERT(subject,token_hash,expires_at), UPDATE(revoked_at) ON sp_native_security_sessions TO spyder_rust_native_ledger;
GRANT INSERT(tenant_id,account_id,kyc,screening,tier,evidence_ref,maker) ON sp_compliance_reviews TO spyder_rust_native_ledger;
GRANT INSERT(review_id,reviewer,decision,decided_at) ON sp_compliance_decisions TO spyder_rust_native_ledger;
COMMIT;
