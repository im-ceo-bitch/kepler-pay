-- Disposable schema extension, never a production migration.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_bank' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native bank database';
 END IF;
END $$;
CREATE TABLE sp_native_bank_guard(singleton boolean PRIMARY KEY CHECK(singleton), key_check text NOT NULL CHECK(length(key_check)=64));
CREATE TABLE sp_native_bank_fixtures(fixture text PRIMARY KEY,owner_id text NOT NULL CHECK(owner_id IN ('alice','bob')),brand text NOT NULL CHECK(brand IN ('UZCARD','HUMO')),last4 text NOT NULL CHECK(last4 ~ '^[0-9]{4}$'),account_id uuid NOT NULL UNIQUE REFERENCES sp_accounts(id));
CREATE TABLE sp_native_bank_cards(id uuid PRIMARY KEY,fixture text NOT NULL REFERENCES sp_native_bank_fixtures(fixture),owner_id text NOT NULL,token text UNIQUE,primary_card boolean NOT NULL,created bigint NOT NULL,revoked bigint,CHECK((revoked IS NULL AND token IS NOT NULL) OR (revoked IS NOT NULL AND token IS NULL AND NOT primary_card)));
CREATE UNIQUE INDEX native_bank_one_card ON sp_native_bank_cards(fixture) WHERE revoked IS NULL;
CREATE UNIQUE INDEX native_bank_one_primary ON sp_native_bank_cards(owner_id) WHERE primary_card;
CREATE TABLE sp_native_bank_ops(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),request_id uuid NOT NULL,owner_id text NOT NULL,session_id text NOT NULL,recipient_owner text NOT NULL,source_card uuid NOT NULL REFERENCES sp_native_bank_cards(id),target_card uuid NOT NULL REFERENCES sp_native_bank_cards(id),amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000),fee bigint NOT NULL CHECK(fee=(amount*50+9999)/10000),total bigint NOT NULL CHECK(total=amount+fee),created bigint NOT NULL,expires bigint NOT NULL,state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','settled','declined','cancelled','expired')),finalized bigint,reason text,journal_id uuid UNIQUE REFERENCES sp_journals(id),challenge uuid UNIQUE,UNIQUE(owner_id,request_id),CHECK(owner_id<>recipient_owner AND source_card<>target_card AND expires>created),CHECK((state='settled')=(journal_id IS NOT NULL)),CHECK((state='pending')=(finalized IS NULL)));
CREATE TABLE sp_native_bank_challenges(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),request_id uuid NOT NULL,owner_id text NOT NULL,session_id text NOT NULL,fixture text NOT NULL REFERENCES sp_native_bank_fixtures(fixture),purpose text NOT NULL CHECK(purpose IN ('link','authenticate')),card_id uuid NOT NULL,amount bigint,operation_ref uuid REFERENCES sp_native_bank_ops(id),created bigint NOT NULL,expires bigint NOT NULL,attempts integer NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 5),state text NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','verified','locked','cancelled','expired')),UNIQUE(owner_id,request_id),CHECK(expires>created),CHECK((purpose='link' AND amount IS NULL AND operation_ref IS NULL) OR (purpose='authenticate' AND amount>0 AND operation_ref IS NOT NULL)));
CREATE UNIQUE INDEX native_bank_one_pending ON sp_native_bank_challenges(fixture,purpose) WHERE state='pending';
ALTER TABLE sp_native_bank_ops ADD FOREIGN KEY(challenge) REFERENCES sp_native_bank_challenges(id);
GRANT SELECT ON sp_native_bank_guard,sp_native_bank_fixtures,sp_native_bank_cards,sp_native_bank_ops,sp_native_bank_challenges TO spyder_rust_native_ledger;
GRANT INSERT(id,fixture,owner_id,token,primary_card,created),UPDATE(token,primary_card,revoked) ON sp_native_bank_cards TO spyder_rust_native_ledger;
GRANT INSERT(request_id,owner_id,session_id,recipient_owner,source_card,target_card,amount,fee,total,created,expires),UPDATE(state,finalized,reason,journal_id,challenge) ON sp_native_bank_ops TO spyder_rust_native_ledger;
GRANT INSERT(request_id,owner_id,session_id,fixture,purpose,card_id,amount,operation_ref,created,expires),UPDATE(state,attempts) ON sp_native_bank_challenges TO spyder_rust_native_ledger;
COMMIT;
