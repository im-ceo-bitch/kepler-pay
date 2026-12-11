"""Disposable security fixture and independent postcondition verifier."""
import os
import sys
from pathlib import Path
from spyderpay_core.postgres.store import PgProcessor, Principal

DB = 'spyderpay_rust_native_security'
TENANT = 'native-ledger-test'
A = '00000000-0000-4000-8000-000000000001'
B = '00000000-0000-4000-8000-000000000002'
A2 = '00000000-0000-4000-8000-000000000005'
OPS = Principal('native-security-fixture', TENANT, 'ops', frozenset({'ops'}))


def main(mode):
    import psycopg
    from psycopg.conninfo import make_conninfo, conninfo_to_dict
    from spyderpay_core.postgres.migrate import migrate
    base = os.environ['SPYDERPAY_PG_DSN']
    cfg = conninfo_to_dict(base)
    if os.environ.get('SPYDERPAY_ENV') != 'test' or (cfg.get('host'), cfg.get('dbname'), cfg.get('user')) != ('127.0.0.1','spyderpay_test','spyder_test'):
        raise RuntimeError('disposable test database required')
    dsn = make_conninfo(base, dbname=DB)
    p = PgProcessor(dsn)
    if mode == 'seed':
        with psycopg.connect(base, autocommit=True) as c:
            c.execute('CREATE DATABASE '+DB)
        if migrate(dsn) != 9:
            raise RuntimeError('unexpected schema')
        sql = Path(__file__).with_name('native_ledger.sql').read_text()
        role = 'CREATE ROLE spyder_rust_native_ledger LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION NOBYPASSRLS;'
        assert sql.count(role) == 1
        with psycopg.connect(dsn, autocommit=True) as c:
            c.execute(sql.replace(role, '').replace('spyderpay_rust_native_ledger', DB))
            c.execute(Path(__file__).with_name('native_security.sql').read_text())
            for account, owner in [(A,'alice'),(B,'bob'),(A2,'alice')]:
                c.execute("INSERT INTO sp_accounts(id,tenant_id,owner_id,kind,currency) VALUES(%s,%s,%s,'customer','UZS')", (account,TENANT,owner))
        p.sandbox_credit(OPS,A,1_000_000,'native-security-credit-a')
        p.sandbox_credit(OPS,A2,1_000_000,'native-security-credit-b')
    elif mode == 'verify':
        assert p.reconcile(OPS)['ok']
        with psycopg.connect(dsn) as c:
            balances = {str(a): b for a,b in c.execute('SELECT id,balance FROM sp_accounts WHERE tenant_id=%s',(TENANT,))}
            assert balances[A] + balances[A2] == 1_900_000 and balances[B] == 100_000, balances
            assert c.execute("SELECT count(*) FROM sp_journals WHERE kind='transfer'").fetchone() == (10,)
            assert c.execute('SELECT count(*) FROM sp_compliance_reviews').fetchone() == (4,)
            assert c.execute("SELECT count(*) FROM sp_compliance_decisions WHERE decision='approved'").fetchone() == (3,)
            assert c.execute('SELECT count(*) FROM sp_native_security_sessions WHERE revoked_at IS NOT NULL').fetchone() == (1,)
            assert c.execute("SELECT count(*) FROM sp_audit_events WHERE action='session_revoked'").fetchone() == (1,)
            for table in ('sp_compliance_reviews','sp_compliance_decisions'):
                assert c.execute("SELECT has_table_privilege('spyder_rust_native_ledger',%s,'UPDATE,DELETE,TRUNCATE')",(table,)).fetchone() == (False,)
    else:
        raise ValueError('seed or verify required')

if __name__ == '__main__':
    main(sys.argv[1])
