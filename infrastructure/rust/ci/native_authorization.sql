-- Disposable native runtime only. No production OIDC or MFA migration.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_runtime' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native authorization database';
 END IF;
END $$;
CREATE TABLE sp_native_transfer_approvals (
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
 session_id uuid NOT NULL REFERENCES sp_native_security_sessions(id),
 source_id uuid NOT NULL REFERENCES sp_accounts(id),
 target_id uuid NOT NULL REFERENCES sp_accounts(id),
 amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 100000000),
 idem_key text NOT NULL CHECK(length(idem_key) BETWEEN 12 AND 128),
 request_digest text NOT NULL CHECK(request_digest ~ '^[0-9a-f]{64}$'),
 created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
 expires_at timestamptz NOT NULL,
 proof_hash text CHECK(proof_hash ~ '^[0-9a-f]{64}$'),
 confirmed_at timestamptz,
 consumed_at timestamptz,
 UNIQUE(session_id,idem_key),
 CHECK(source_id<>target_id),
 CHECK(expires_at>created_at AND expires_at<=created_at+interval '5 minutes'),
 CHECK(confirmed_at IS NULL OR (proof_hash IS NOT NULL AND confirmed_at>=created_at AND confirmed_at<expires_at)),
 CHECK(consumed_at IS NULL OR (confirmed_at IS NOT NULL AND consumed_at>=confirmed_at AND consumed_at<expires_at))
);
GRANT SELECT ON sp_native_transfer_approvals TO spyder_rust_native_ledger;
GRANT INSERT(session_id,source_id,target_id,amount,idem_key,request_digest,expires_at), UPDATE(proof_hash,confirmed_at,consumed_at,expires_at) ON sp_native_transfer_approvals TO spyder_rust_native_ledger;
COMMIT;
