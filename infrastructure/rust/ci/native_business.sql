-- Disposable fixture extension. All payments use the existing native payment ledger.
BEGIN;
DO $$ BEGIN
 IF current_database() <> 'spyderpay_rust_native_business' OR (SELECT max(version) FROM public.sp_schema_version) IS DISTINCT FROM 9 THEN
  RAISE EXCEPTION 'wrong native business database';
 END IF;
END $$;
CREATE TABLE sp_native_service_accounts(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(), request_id uuid UNIQUE NOT NULL,
 owner_id text NOT NULL CHECK(owner_id IN ('alice','bob')),
 service text NOT NULL CHECK(service IN ('mobile','internet','electricity','gas','water','government','education')),
 created bigint NOT NULL, saved boolean NOT NULL DEFAULT false
);
CREATE TABLE sp_native_service_bills(
 account_id uuid NOT NULL REFERENCES sp_native_service_accounts(id),request_id uuid NOT NULL,
 amount bigint NOT NULL CHECK(amount BETWEEN 1 AND 1000000),created bigint NOT NULL,
 PRIMARY KEY(account_id,request_id)
);
CREATE TABLE sp_native_service_offers(
 offer_id uuid PRIMARY KEY REFERENCES sp_native_pay_offers(id),account_id uuid NOT NULL REFERENCES sp_native_service_accounts(id)
);
CREATE VIEW sp_native_service_debt AS SELECT a.*,
 ((SELECT COALESCE(sum(b.amount),0) FROM sp_native_service_bills b WHERE b.account_id=a.id)
 - (SELECT COALESCE(sum(o.amount),0) FROM sp_native_service_offers l JOIN sp_native_pay_offers o ON o.id=l.offer_id WHERE l.account_id=a.id AND o.state IN ('paid','refunded'))
 + (SELECT COALESCE(sum(r.amount),0) FROM sp_native_service_offers l JOIN sp_native_pay_refunds r ON r.offer_id=l.offer_id WHERE l.account_id=a.id))::bigint AS debt
 FROM sp_native_service_accounts a;
CREATE TABLE sp_native_business_stores(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(),request_id uuid UNIQUE NOT NULL,name text NOT NULL CHECK(length(name) BETWEEN 1 AND 80)
);
CREATE TABLE sp_native_business_desks(
 id uuid PRIMARY KEY DEFAULT gen_random_uuid(),store_id uuid NOT NULL REFERENCES sp_native_business_stores(id),request_id uuid NOT NULL,
 name text NOT NULL CHECK(length(name) BETWEEN 1 AND 80),active boolean NOT NULL DEFAULT true,partner_enabled boolean NOT NULL DEFAULT false,
 UNIQUE(store_id,request_id)
);
CREATE TABLE sp_native_business_orders(
 offer_id uuid PRIMARY KEY REFERENCES sp_native_pay_offers(id),desk_id uuid NOT NULL REFERENCES sp_native_business_desks(id),
 ref text NOT NULL CHECK(length(ref) BETWEEN 1 AND 96),UNIQUE(desk_id,ref)
);
CREATE TABLE sp_native_business_events(
 seq bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, offer_id uuid NOT NULL REFERENCES sp_native_business_orders(offer_id),
 kind text NOT NULL CHECK(kind IN ('invoice.open','invoice.paid','invoice.cancelled','invoice.refund')),
 state text NOT NULL CHECK(state IN ('open','paid','cancelled','refunded')),
 amount bigint NOT NULL,refunded_total bigint NOT NULL CHECK(refunded_total BETWEEN 0 AND amount),created bigint NOT NULL
);
-- The owner of these narrowly scoped trigger functions inserts events, not the application role.
CREATE FUNCTION sp_native_business_emit() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE ident uuid; event_kind text; event_state text; total bigint; refunded bigint;
BEGIN
 IF TG_TABLE_NAME='sp_native_business_orders' THEN ident:=NEW.offer_id;event_kind:='invoice.open';
 ELSIF TG_TABLE_NAME='sp_native_pay_refunds' THEN ident:=NEW.offer_id;event_kind:='invoice.refund';
 ELSE
  IF NEW.state=OLD.state OR NEW.state='refunded' THEN RETURN NEW; END IF;
  ident:=NEW.id;event_kind:='invoice.'||NEW.state;
 END IF;
 IF NOT EXISTS(SELECT 1 FROM sp_native_business_orders WHERE offer_id=ident) THEN RETURN NEW; END IF;
 SELECT o.amount,o.state INTO STRICT total,event_state FROM sp_native_pay_offers o WHERE o.id=ident;
 SELECT COALESCE(sum(amount),0)::bigint INTO refunded FROM sp_native_pay_refunds WHERE offer_id=ident;
 IF event_kind='invoice.refund' AND refunded=total THEN event_state:='refunded'; END IF;
 INSERT INTO sp_native_business_events(offer_id,kind,state,amount,refunded_total,created) VALUES(ident,event_kind,event_state,total,refunded,floor(extract(epoch FROM clock_timestamp()))::bigint);
 RETURN NEW;
END $$;
REVOKE ALL ON FUNCTION sp_native_business_emit() FROM PUBLIC;
CREATE TRIGGER native_business_open AFTER INSERT ON sp_native_business_orders FOR EACH ROW EXECUTE FUNCTION sp_native_business_emit();
CREATE TRIGGER native_business_state AFTER UPDATE OF state ON sp_native_pay_offers FOR EACH ROW EXECUTE FUNCTION sp_native_business_emit();
CREATE TRIGGER native_business_refund AFTER INSERT ON sp_native_pay_refunds FOR EACH ROW EXECUTE FUNCTION sp_native_business_emit();
GRANT SELECT ON sp_native_service_accounts,sp_native_service_bills,sp_native_service_offers,sp_native_service_debt,sp_native_business_stores,sp_native_business_desks,sp_native_business_orders,sp_native_business_events TO spyder_rust_native_ledger;
GRANT INSERT(request_id,owner_id,service,created),UPDATE(saved) ON sp_native_service_accounts TO spyder_rust_native_ledger;
GRANT INSERT ON sp_native_service_bills,sp_native_service_offers,sp_native_business_orders TO spyder_rust_native_ledger;
GRANT INSERT(request_id,name) ON sp_native_business_stores TO spyder_rust_native_ledger;
GRANT INSERT(store_id,request_id,name),UPDATE(active,partner_enabled) ON sp_native_business_desks TO spyder_rust_native_ledger;
COMMIT;
