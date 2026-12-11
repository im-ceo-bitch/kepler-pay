-- ONLY for a disposable, locally bound spyderpay_test database.
-- Run as its separate test administrator, not from the Rust runtime.
-- Create the LOGIN password separately (see CI template); no credentials here.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_test' THEN
   RAISE EXCEPTION 'test_database_required';
 END IF;
 IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'spyder_rust_probe') THEN
   CREATE ROLE spyder_rust_probe LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS NOINHERIT;
 ELSE
   RAISE EXCEPTION 'use_fresh_probe_role';
 END IF;
END $$;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
REVOKE TEMPORARY ON DATABASE spyderpay_test FROM PUBLIC;
GRANT CONNECT ON DATABASE spyderpay_test TO spyder_rust_probe;
GRANT USAGE ON SCHEMA public TO spyder_rust_probe;
GRANT SELECT ON public.sp_schema_version TO spyder_rust_probe;
ALTER ROLE spyder_rust_probe IN DATABASE spyderpay_test SET default_transaction_read_only = on;
COMMIT;
