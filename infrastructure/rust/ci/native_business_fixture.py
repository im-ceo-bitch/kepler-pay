"""Independent reconciliation of the disposable native business contour."""
import os
import sys
from pathlib import Path
from native_payment_fixture import main as payment_fixture, M
from native_bank_fixture import A, B, TENANT, OPS
from spyderpay_core.postgres.store import PgProcessor

DB = 'spyderpay_rust_native_business'


def main(mode):
    import psycopg
    from psycopg.conninfo import conninfo_to_dict, make_conninfo
    base = os.environ['SPYDERPAY_PG_DSN']
    cfg = conninfo_to_dict(base)
    if os.environ.get('SPYDERPAY_ENV') != 'test' or (cfg.get('host'), cfg.get('dbname'), cfg.get('user')) != ('127.0.0.1','spyderpay_test','spyder_test'):
        raise RuntimeError('disposable test database required')
    dsn = make_conninfo(base, dbname=DB)
    if mode == 'seed':
        payment_fixture('seed', DB)
        with psycopg.connect(dsn, autocommit=True) as c:
            c.execute(Path(__file__).with_name('native_business.sql').read_text())
    elif mode == 'verify':
        assert PgProcessor(dsn).reconcile(OPS)['ok']
        with psycopg.connect(dsn) as c:
            balances = {str(a): b for a,b in c.execute('SELECT id,balance FROM sp_accounts WHERE tenant_id=%s',(TENANT,))}
            assert [balances[k] for k in (A,B,M)] == [900_000,100_000,100_000], balances
            assert c.execute('SELECT count(*) FROM sp_journals').fetchone() == (7,)
            assert c.execute('SELECT count(*) FROM sp_postings').fetchone() == (14,)
            assert c.execute('SELECT count(*) FROM sp_journals WHERE NOT sealed').fetchone() == (0,)
            assert c.execute('SELECT debt FROM sp_native_service_debt').fetchone() == (50_000,)
            assert c.execute('SELECT count(*) FROM sp_native_pay_intents WHERE state=%s',('paid',)).fetchone() == (2,)
            assert c.execute('SELECT count(*),sum(amount) FROM sp_native_pay_refunds').fetchone() == (3,110_000)
            events = c.execute('SELECT kind,state,refunded_total FROM sp_native_business_events ORDER BY seq').fetchall()
            assert events == [('invoice.open','open',0),('invoice.paid','paid',0),('invoice.refund','paid',20_000),('invoice.refund','refunded',60_000)]
            assert c.execute("SELECT has_table_privilege('spyder_rust_native_ledger','sp_native_business_events','INSERT,UPDATE,DELETE,TRUNCATE')").fetchone() == (False,)
            rows = c.execute('''SELECT journal_id,source,%s::uuid,amount FROM sp_native_pay_intents WHERE state='paid'
                UNION ALL SELECT r.journal_id,%s::uuid,i.source,r.amount FROM sp_native_pay_refunds r JOIN sp_native_pay_intents i ON i.offer_id=r.offer_id AND i.state='paid' ''',(M,M)).fetchall()
            assert len(rows) == 5
            for j,source,target,amount in rows:
                assert dict(c.execute('SELECT account_id,signed_amount FROM sp_postings WHERE journal_id=%s',(j,))) == {source:-amount,target:amount}
    else:
        raise ValueError('seed or verify required')

if __name__ == '__main__':
    main(sys.argv[1])
