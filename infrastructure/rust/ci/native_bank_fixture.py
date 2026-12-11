"""Dedicated synthetic bank fixture; never used against deployed databases."""
import hashlib
import hmac
import os
import sys
from pathlib import Path
from spyderpay_core.postgres.store import PgProcessor, Principal

DB = 'spyderpay_rust_native_bank'
TENANT = 'native-ledger-test'
A = '00000000-0000-4000-8000-000000000011'
B = '00000000-0000-4000-8000-000000000012'
FEE = '00000000-0000-4000-8000-000000000013'
RESERVE = '00000000-0000-4000-8000-000000000014'
OPS = Principal('native-bank-fixture', TENANT, 'ops', frozenset({'ops'}))


def main(mode, db=DB):
    if db not in (DB, "spyderpay_rust_native_payment", "spyderpay_rust_native_business", "spyderpay_rust_native_runtime"):
        raise ValueError("disposable bank or payment database required")
    import psycopg
    from psycopg.conninfo import make_conninfo, conninfo_to_dict
    from spyderpay_core.postgres.migrate import migrate
    base = os.environ['SPYDERPAY_PG_DSN']
    cfg = conninfo_to_dict(base)
    if os.environ.get('SPYDERPAY_ENV') != 'test' or (cfg.get('host'), cfg.get('dbname'), cfg.get('user')) != ('127.0.0.1','spyderpay_test','spyder_test'):
        raise RuntimeError('disposable test database required')
    dsn = make_conninfo(base, dbname=db)
    p = PgProcessor(dsn)
    if mode == 'seed':
        with psycopg.connect(base, autocommit=True) as c:
            c.execute('CREATE DATABASE '+db)
        if migrate(dsn) != 9:
            raise RuntimeError('unexpected schema')
        sql = Path(__file__).with_name('native_ledger.sql').read_text()
        role = 'CREATE ROLE spyder_rust_native_ledger LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS;'
        assert sql.count(role) == 1
        with psycopg.connect(dsn, autocommit=True) as c:
            c.execute(sql.replace(role, '').replace('spyderpay_rust_native_ledger', db))
            c.execute(Path(__file__).with_name('native_bank.sql').read_text().replace(DB, db))
            digest = hashlib.sha256(hmac.digest(bytes([42])*32, b'native-bank-v1', 'sha256')).hexdigest()
            c.execute('INSERT INTO sp_native_bank_guard VALUES(true,%s)', (digest,))
            for aid, owner, kind in [(A,'alice','customer'),(B,'bob','customer'),(FEE,'bank-fees','merchant'),(RESERVE,'bank-reserve','merchant')]:
                c.execute("INSERT INTO sp_accounts(id,tenant_id,owner_id,kind,currency) VALUES(%s,%s,%s,%s,'UZS')", (aid,TENANT,owner,kind))
            for fixture, owner, brand, last4, aid in [('alice-uzcard','alice','UZCARD','1001',A),('bob-humo','bob','HUMO','2002',B)]:
                c.execute('INSERT INTO sp_native_bank_fixtures VALUES(%s,%s,%s,%s,%s)', (fixture,owner,brand,last4,aid))
        p.sandbox_credit(OPS,A,1_000_000,'native-bank-seed-a')
        p.sandbox_credit(OPS,B,100_000,'native-bank-seed-b')
    elif mode == 'verify':
        if db != DB:
            raise ValueError('use payment-specific verifier')
        assert p.reconcile(OPS)['ok']
        with psycopg.connect(dsn) as c:
            balances = {str(a):b for a,b in c.execute('SELECT id,balance FROM sp_accounts WHERE tenant_id=%s',(TENANT,))}
            assert [balances[a] for a in (A,B,FEE,RESERVE)] == [879_500,200_000,500,20_000], balances
            assert c.execute("SELECT count(*) FROM sp_native_bank_ops WHERE state='settled'").fetchone() == (1,)
            assert c.execute("SELECT count(*) FROM sp_native_bank_ops WHERE state='declined'").fetchone() == (1,)
            assert c.execute('SELECT count(*) FROM sp_journals').fetchone() == (5,)
            assert c.execute('SELECT count(*) FROM sp_postings').fetchone() == (11,)
            assert c.execute('SELECT count(*) FROM sp_journals WHERE NOT sealed').fetchone() == (0,)
    else:
        raise ValueError('seed or verify required')

if __name__ == '__main__':
    main(sys.argv[1])
