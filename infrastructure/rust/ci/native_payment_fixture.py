"""Separate disposable native checkout database, independently reconcile after Rust tests."""
import os
import sys
from pathlib import Path
from native_bank_fixture import main as bank_fixture, A, B, TENANT, OPS
from spyderpay_core.postgres.store import PgProcessor
from spyderpay_core.sandbox.autopay import next_date

DB = 'spyderpay_rust_native_payment'
M = '00000000-0000-4000-8000-000000000015'


def main(mode, db=DB):
    if db not in (DB, "spyderpay_rust_native_business", "spyderpay_rust_native_runtime") or (mode != "seed" and db != DB):
        raise ValueError("invalid disposable payment fixture")
    import psycopg
    from psycopg.conninfo import conninfo_to_dict, make_conninfo
    base = os.environ['SPYDERPAY_PG_DSN']
    cfg = conninfo_to_dict(base)
    if os.environ.get('SPYDERPAY_ENV') != 'test' or (cfg.get('host'), cfg.get('dbname'), cfg.get('user')) != ('127.0.0.1', 'spyderpay_test', 'spyder_test'):
        raise RuntimeError('disposable test database required')
    dsn = make_conninfo(base, dbname=db)
    if mode == 'seed':
        bank_fixture('seed', db)
        with psycopg.connect(dsn, autocommit=True) as c:
            c.execute(Path(__file__).with_name('native_payment.sql').read_text().replace(DB, db))
            c.execute("INSERT INTO sp_accounts(id,tenant_id,owner_id,kind,currency) VALUES(%s,%s,'payment-fixture-merchant','merchant','UZS')", (M,TENANT))
    elif mode == 'verify':
        assert PgProcessor(dsn).reconcile(OPS)['ok']
        with psycopg.connect(dsn) as c:
            balances = {str(a): b for a,b in c.execute('SELECT id,balance FROM sp_accounts WHERE tenant_id=%s',(TENANT,))}
            assert [balances[k] for k in (A,B,M)] == [880_000,100_000,120_000], balances
            assert c.execute("SELECT count(*) FROM sp_native_pay_intents WHERE state='paid'").fetchone() == (1,)
            assert c.execute("SELECT count(*),sum(amount) FROM sp_native_pay_refunds").fetchone() == (2,150_000)
            assert dict(c.execute('SELECT state,count(*) FROM sp_native_pay_runs GROUP BY state')) == {'paid':1,'declined':1}
            assert c.execute('SELECT count(*) FROM sp_journals').fetchone() == (6,)
            assert c.execute('SELECT count(*) FROM sp_postings').fetchone() == (12,)
            assert c.execute('SELECT count(*) FROM sp_journals WHERE NOT sealed').fetchone() == (0,)
            first, due = c.execute("SELECT first_due,next_due FROM sp_native_pay_intents WHERE cadence='monthly'").fetchone()
            assert due == next_date(first,first,'monthly')
            # Check every payment/refund/run is backed by exactly the expected two postings.
            rows = c.execute("""SELECT journal_id,source,%s::uuid,amount FROM sp_native_pay_intents WHERE state='paid'
                UNION ALL SELECT r.journal_id,%s::uuid,i.source,r.amount FROM sp_native_pay_refunds r JOIN sp_native_pay_intents i ON i.offer_id=r.offer_id AND i.state='paid'
                UNION ALL SELECT r.journal_id,i.source,%s::uuid,r.amount FROM sp_native_pay_runs r JOIN sp_native_pay_intents i ON i.id=r.intent_id WHERE r.state='paid'""", (M,M,M)).fetchall()
            assert len(rows) == 4
            for j,source,target,amount in rows:
                assert dict(c.execute('SELECT account_id,signed_amount FROM sp_postings WHERE journal_id=%s',(j,))) == {source:-amount,target:amount}
    else:
        raise ValueError('seed or verify required')


if __name__ == '__main__':
    main(sys.argv[1])
