-- Run as administrator ONLY in a fresh disposable spyderpay_rust_lab database.
-- No migration or access to the Python schema. Do not run against other DBs.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_lab' OR pg_is_in_recovery() THEN
   RAISE EXCEPTION 'wrong database for R02 lab';
 END IF;
END $$;
CREATE ROLE spyder_rust_lab LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION;
REVOKE CONNECT,TEMPORARY ON DATABASE spyderpay_rust_lab FROM PUBLIC;
GRANT CONNECT ON DATABASE spyderpay_rust_lab TO spyder_rust_lab;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
CREATE SCHEMA rust_lab;
REVOKE ALL ON SCHEMA rust_lab FROM PUBLIC;
CREATE TABLE rust_lab.guard(id integer PRIMARY KEY CHECK(id=1),version integer NOT NULL CHECK(version=1));
INSERT INTO rust_lab.guard VALUES(1,1);
CREATE TABLE rust_lab.events(
 seq bigint PRIMARY KEY CHECK(seq BETWEEN 1 AND 10000),
 command text NOT NULL CHECK(octet_length(command) BETWEEN 2 AND 4096),
 outcome text NOT NULL CHECK(outcome IN ('"settled"','"failed"'))
);
GRANT USAGE ON SCHEMA rust_lab TO spyder_rust_lab;
-- PostgreSQL requires UPDATE privilege on at least one column for FOR UPDATE.
-- The version CHECK constrains the only granted update to the same value.
GRANT SELECT,UPDATE(version) ON rust_lab.guard TO spyder_rust_lab;
GRANT SELECT,INSERT ON rust_lab.events TO spyder_rust_lab;
COMMIT;
