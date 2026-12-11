-- Apply only after the real Python v9 migrations in the disposable CI database.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_ledger' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native ledger test database';
 END IF;
END $$;
CREATE ROLE spyder_rust_native_ledger LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
CREATE TABLE public.sp_native_ledger_test_guard(singleton boolean PRIMARY KEY CHECK(singleton),enabled boolean NOT NULL);
INSERT INTO public.sp_native_ledger_test_guard VALUES(true,true);
GRANT CONNECT ON DATABASE spyderpay_rust_native_ledger TO spyder_rust_native_ledger;
GRANT USAGE ON SCHEMA public TO spyder_rust_native_ledger;
GRANT SELECT ON sp_native_ledger_test_guard,sp_schema_version,sp_accounts,sp_journals,sp_postings,sp_idempotency TO spyder_rust_native_ledger;
GRANT INSERT(id,tenant_id,owner_id,kind,currency),UPDATE(balance,status) ON sp_accounts TO spyder_rust_native_ledger;
GRANT INSERT(tenant_id,kind,actor,currency),UPDATE(sealed) ON sp_journals TO spyder_rust_native_ledger;
GRANT INSERT(journal_id,account_id,signed_amount,currency) ON sp_postings TO spyder_rust_native_ledger;
GRANT INSERT(actor,idem_key,request_digest),UPDATE(result) ON sp_idempotency TO spyder_rust_native_ledger;
GRANT INSERT(tenant_id,actor,action,target,payload_hash) ON sp_audit_events TO spyder_rust_native_ledger;
GRANT INSERT(tenant_id,event_type,aggregate_id,payload) ON sp_outbox TO spyder_rust_native_ledger;
GRANT USAGE ON SEQUENCE sp_postings_id_seq,sp_audit_events_id_seq TO spyder_rust_native_ledger;
GRANT EXECUTE ON FUNCTION sp_gate_open() TO spyder_rust_native_ledger;
COMMIT;
