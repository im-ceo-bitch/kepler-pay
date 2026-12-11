-- Disposable dedicated database only. Never execute against a shared ledger.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_runtime' OR pg_is_in_recovery() THEN
   RAISE EXCEPTION 'wrong database for R06 runtime';
 END IF;
END $$;
CREATE ROLE spyder_rust_runtime LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION;
REVOKE CONNECT,TEMPORARY ON DATABASE spyderpay_rust_runtime FROM PUBLIC;
GRANT CONNECT ON DATABASE spyderpay_rust_runtime TO spyder_rust_runtime;
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
CREATE SCHEMA rust_runtime;
REVOKE ALL ON SCHEMA rust_runtime FROM PUBLIC;
CREATE TABLE rust_runtime.snapshots(
 generation bigint PRIMARY KEY CHECK(generation BETWEEN 1 AND 1000),
 digest bytea NOT NULL CHECK(octet_length(digest)=32),
 payload bytea NOT NULL CHECK(octet_length(payload) BETWEEN 1 AND 33554432),
 UNIQUE(generation,digest)
);
CREATE TABLE rust_runtime.head(
 id integer PRIMARY KEY CHECK(id=1),version integer NOT NULL CHECK(version=2),
 generation bigint,digest bytea,
 CHECK((generation IS NULL AND digest IS NULL) OR (generation IS NOT NULL AND digest IS NOT NULL)),
 FOREIGN KEY(generation,digest) REFERENCES rust_runtime.snapshots(generation,digest)
);
INSERT INTO rust_runtime.head(id,version) VALUES(1,2);
-- T02: immutable, normalized double-entry journal. Each row represents both
-- opposite postings; there is no independent debit/credit insertion API.
CREATE TABLE rust_runtime.accounts(
 id text PRIMARY KEY CHECK(length(id) BETWEEN 3 AND 96)
);
CREATE TABLE rust_runtime.journals(
 seq bigint PRIMARY KEY CHECK(seq BETWEEN 1 AND 30000),
 source text NOT NULL REFERENCES rust_runtime.accounts(id),
 target text NOT NULL REFERENCES rust_runtime.accounts(id),
 amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 100000000),
 CHECK(source <> target)
);
CREATE VIEW rust_runtime.postings AS
 SELECT seq, source AS account_id, -amount AS delta FROM rust_runtime.journals
 UNION ALL
 SELECT seq, target AS account_id, amount AS delta FROM rust_runtime.journals;
CREATE VIEW rust_runtime.balances AS
 SELECT a.id, COALESCE(SUM(p.delta),0)::bigint AS balance
 FROM rust_runtime.accounts a LEFT JOIN rust_runtime.postings p ON a.id=p.account_id
 GROUP BY a.id;
GRANT SELECT,INSERT ON rust_runtime.accounts,rust_runtime.journals TO spyder_rust_runtime;
GRANT SELECT ON rust_runtime.postings,rust_runtime.balances TO spyder_rust_runtime;
GRANT USAGE ON SCHEMA rust_runtime TO spyder_rust_runtime;
GRANT SELECT,INSERT ON rust_runtime.snapshots TO spyder_rust_runtime;
GRANT SELECT,UPDATE(generation,digest) ON rust_runtime.head TO spyder_rust_runtime;
COMMIT;
