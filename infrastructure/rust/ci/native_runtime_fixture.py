"""Compose the actual v9 native modules into one disposable CI database."""
import os
import sys
from pathlib import Path
from native_payment_fixture import main as payment_fixture, M
from native_bank_fixture import A, B, FEE, RESERVE, TENANT, OPS
from spyderpay_core.postgres.store import PgProcessor, Principal

DB = 'spyderpay_rust_native_runtime'

def main(mode):
    import psycopg
    from psycopg.conninfo import conninfo_to_dict, make_conninfo
    base = os.environ['SPYDERPAY_PG_DSN']
    cfg = conninfo_to_dict(base)
    if os.environ.get('SPYDERPAY_ENV') != 'test' or (cfg.get('host'),cfg.get('dbname'),cfg.get('user')) != ('127.0.0.1','spyderpay_test','spyder_test'):
        raise RuntimeError('disposable test database required')
    dsn = make_conninfo(base, dbname=DB)
    if mode == 'seed':
        payment_fixture('seed', DB)
        with psycopg.connect(dsn, autocommit=True) as c:
            for name, old in [('native_business.sql','spyderpay_rust_native_business'),('native_security.sql','spyderpay_rust_native_security')]:
                c.execute(Path(__file__).with_name(name).read_text().replace(old, DB))
            c.execute('GRANT SELECT ON sp_invoices,sp_amount_refunds TO spyder_rust_native_ledger')
            c.execute(Path(__file__).with_name('native_authorization.sql').read_text())
            # Fixed synthetic cards and bill: no payment, PAN or issuer code.
            for card, fixture, owner in [('00000000-0000-4000-8000-000000000021','alice-uzcard','alice'),('00000000-0000-4000-8000-000000000022','bob-humo','bob')]:
                c.execute("INSERT INTO sp_native_bank_cards(id,fixture,owner_id,token,primary_card,created) VALUES(%s,%s,%s,%s,true,floor(extract(epoch FROM clock_timestamp()))::bigint)", (card,fixture,owner,'fixture-token-'+owner))
            c.execute("INSERT INTO sp_native_service_accounts(id,request_id,owner_id,service,created) VALUES('00000000-0000-4000-8000-000000000031','00000000-0000-4000-8000-000000000032','alice','electricity',floor(extract(epoch FROM clock_timestamp()))::bigint)")
            c.execute("INSERT INTO sp_native_service_bills(account_id,request_id,amount,created) VALUES('00000000-0000-4000-8000-000000000031','00000000-0000-4000-8000-000000000033',50000,floor(extract(epoch FROM clock_timestamp()))::bigint)")
            c.execute("INSERT INTO sp_native_pay_offers(id,request_id,amount,cadence,created,expires) SELECT '00000000-0000-4000-8000-000000000041','00000000-0000-4000-8000-000000000042',1000,'daily',now,now+3600 FROM (SELECT floor(extract(epoch FROM clock_timestamp()))::bigint AS now) t")
        # Existing Python records prove recovery of the original v3 schema.
        p = PgProcessor(dsn)
        alice = Principal('runtime-alice', TENANT, 'alice', frozenset({'customer'}))
        merchant = Principal('runtime-merchant', TENANT, 'payment-fixture-merchant', frozenset({'merchant'}))
        invoice = p.create_invoice(merchant, M, 4000, 'runtime-v3-invoice-01')
        p.pay_invoice(alice, invoice['id'], A, 'runtime-v3-payment-01')
        p.refund_invoice(merchant, invoice['id'], 'runtime-v3-refund-01')
    elif mode == 'verify':
        assert PgProcessor(dsn).reconcile(OPS)['ok']
        with psycopg.connect(dsn) as c:
            balances = {str(a):b for a,b in c.execute('SELECT id,balance FROM sp_accounts WHERE tenant_id=%s',(TENANT,))}
            assert [balances[a] for a in (A,B,FEE,RESERVE,M)] == [964_950,135_000,50,0,0], balances
            assert c.execute("SELECT count(*) FROM sp_journals WHERE kind='transfer'").fetchone() == (2,)
            assert c.execute('SELECT count(*) FROM sp_journals WHERE NOT sealed').fetchone() == (0,)
            assert c.execute("SELECT count(*) FROM sp_idempotency WHERE result->>'cancelled'='true'").fetchone() == (1,)
            assert c.execute("SELECT count(*) FROM sp_native_pay_intents WHERE state='cancelled' AND journal_id IS NULL").fetchone() == (2,)
            assert c.execute('SELECT count(*) FROM sp_native_pay_intents').fetchone() == (2,)
            assert c.execute("SELECT count(*) FROM sp_native_bank_ops WHERE state='cancelled' AND journal_id IS NULL").fetchone() == (1,)
            assert c.execute('SELECT count(*) FROM sp_native_bank_ops').fetchone() == (2,)
            assert c.execute("SELECT count(*) FROM sp_native_bank_ops WHERE state='settled' AND total=10050 AND fee=50 AND journal_id IS NOT NULL").fetchone() == (1,)
            assert c.execute("SELECT count(*) FROM sp_native_bank_challenges WHERE state='verified' AND attempts=1").fetchone() == (1,)
            assert c.execute('SELECT count(*) FROM sp_native_pay_runs').fetchone() == (0,)
            assert c.execute('SELECT count(*) FROM sp_native_pay_refunds').fetchone() == (0,)
            assert c.execute("SELECT debt,saved FROM sp_native_service_debt WHERE owner_id='alice'").fetchone() == (50000,True)
            assert c.execute('SELECT count(*) FROM sp_native_transfer_approvals WHERE confirmed_at IS NOT NULL').fetchone() == (2,)
            assert c.execute('SELECT count(*) FROM sp_native_transfer_approvals WHERE consumed_at IS NOT NULL').fetchone() == (1,)
            assert c.execute('SELECT count(*) FROM sp_native_security_sessions WHERE revoked_at IS NOT NULL').fetchone() == (1,)
    else:
        raise ValueError('seed or verify required')

if __name__ == '__main__':
    main(sys.argv[1])
