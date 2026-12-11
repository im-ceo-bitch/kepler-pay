-- Disposable payment extension over native bank + Python v9 ledger. No production migration.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_payment' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native payment database';
 END IF;
END $$;
CREATE TABLE sp_native_pay_offers(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), request_id uuid NOT NULL UNIQUE,
 amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
 cadence text NOT NULL CHECK(cadence IN ('once','daily','weekly','monthly')),
 created bigint NOT NULL, expires bigint NOT NULL, state text NOT NULL DEFAULT 'open' CHECK(state IN ('open','paid','refunded','cancelled')),
 CHECK(expires>created), CHECK(cadence='once' OR state IN ('open','cancelled'))
);
CREATE TABLE sp_native_pay_intents(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), request_id uuid NOT NULL,
 offer_id uuid NOT NULL REFERENCES sp_native_pay_offers(id), owner_id text NOT NULL CHECK(owner_id IN ('alice','bob')),
 session_id text NOT NULL, card_id uuid NOT NULL REFERENCES sp_native_bank_cards(id), source uuid NOT NULL REFERENCES sp_accounts(id),
 amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000), cadence text NOT NULL CHECK(cadence IN ('once','daily','weekly','monthly')),
 created bigint NOT NULL, expires bigint NOT NULL, first_due bigint NOT NULL, next_due bigint NOT NULL, ends bigint NOT NULL,
 max_runs integer NOT NULL CHECK(max_runs BETWEEN 1 AND 24), ordinal integer NOT NULL DEFAULT 0 CHECK(ordinal BETWEEN 0 AND 367),
 attempts integer NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 5),
 state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','paid','declined','locked','expired','cancelled','active','paused','completed')),
 reason text, approved bigint, consent_mac text, journal_id uuid UNIQUE REFERENCES sp_journals(id),
 UNIQUE(owner_id,request_id), CHECK(expires>created AND ends>=first_due AND next_due>=first_due),
 CHECK((state='paid')=(journal_id IS NOT NULL)), CHECK((approved IS NULL)=(consent_mac IS NULL)),
 CHECK(consent_mac IS NULL OR length(consent_mac)=64), CHECK(cadence<>'once' OR (max_runs=1 AND state NOT IN ('active','paused','completed'))),
 CHECK(state NOT IN ('active','paused','completed','paid') OR approved IS NOT NULL)
);
CREATE UNIQUE INDEX native_pay_one_paid ON sp_native_pay_intents(offer_id) WHERE state='paid';
CREATE INDEX native_pay_due ON sp_native_pay_intents(next_due,id) WHERE state='active';
CREATE TABLE sp_native_pay_refunds(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), offer_id uuid NOT NULL REFERENCES sp_native_pay_offers(id),
 request_id uuid NOT NULL, amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000), created bigint NOT NULL,
 journal_id uuid NOT NULL UNIQUE REFERENCES sp_journals(id), UNIQUE(offer_id,request_id)
);
CREATE TABLE sp_native_pay_runs(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), intent_id uuid NOT NULL REFERENCES sp_native_pay_intents(id),
 due bigint NOT NULL, amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000), created bigint NOT NULL,
 state text NOT NULL CHECK(state IN ('paid','declined')), reason text, journal_id uuid UNIQUE REFERENCES sp_journals(id),
 UNIQUE(intent_id,due), CHECK((state='paid')=(journal_id IS NOT NULL)), CHECK((state='paid')=(reason IS NULL))
);
GRANT SELECT ON sp_native_pay_offers,sp_native_pay_intents,sp_native_pay_refunds,sp_native_pay_runs TO spyder_rust_native_ledger;
GRANT INSERT(request_id,amount,cadence,created,expires),UPDATE(state) ON sp_native_pay_offers TO spyder_rust_native_ledger;
GRANT INSERT(request_id,offer_id,owner_id,session_id,card_id,source,amount,cadence,created,expires,first_due,next_due,ends,max_runs),UPDATE(state,reason,attempts,approved,consent_mac,journal_id,next_due,ordinal) ON sp_native_pay_intents TO spyder_rust_native_ledger;
GRANT INSERT(offer_id,request_id,amount,created,journal_id) ON sp_native_pay_refunds TO spyder_rust_native_ledger;
GRANT INSERT(intent_id,due,amount,created,state,reason,journal_id) ON sp_native_pay_runs TO spyder_rust_native_ledger;
COMMIT;
