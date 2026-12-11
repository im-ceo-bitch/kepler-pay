"""Disposable differential fixture: Python writes -> Rust reads/writes -> Python replays.
Never use against a deployed database. Fixed synthetic identifiers only.
"""
import os
import sys
from pathlib import Path
from spyderpay_core.postgres.store import PgProcessor, Principal

TENANT = 'native-ledger-test'
ALICE = '00000000-0000-4000-8000-000000000001'
BOB = '00000000-0000-4000-8000-000000000002'
FROZEN = '00000000-0000-4000-8000-000000000003'
FOREIGN = '00000000-0000-4000-8000-000000000004'
OPS = Principal('native-fixture', TENANT, 'ops', frozenset({'ops'}))
CUSTOMER = Principal('native-fixture', TENANT, 'alice', frozenset({'customer'}))


def main(mode):
    import psycopg
    from psycopg.conninfo import make_conninfo
    from spyderpay_core.postgres.migrate import migrate
    if os.environ.get('SPYDERPAY_ENV') != 'test':
        raise RuntimeError('test only')
    base = os.environ['SPYDERPAY_PG_DSN']
    from psycopg.conninfo import conninfo_to_dict
    cfg = conninfo_to_dict(base)
    if cfg.get('host') != '127.0.0.1' or cfg.get('dbname') != 'spyderpay_test' or cfg.get('user') != 'spyder_test':
        raise RuntimeError('unexpected disposable admin database')
    dsn = make_conninfo(base, dbname='spyderpay_rust_native_ledger')
    p = PgProcessor(dsn)
    if mode == 'seed':
        with psycopg.connect(base, autocommit=True) as c:
            c.execute('CREATE DATABASE spyderpay_rust_native_ledger')
        if migrate(dsn) != 9:
            raise RuntimeError('unexpected schema')
        with psycopg.connect(dsn, autocommit=True) as c:
            c.execute(Path(__file__).with_name('native_ledger.sql').read_text())
            c.execute("ALTER ROLE spyder_rust_native_ledger PASSWORD 'ci-only-native-password'")
            for aid, tenant, owner, status in [(ALICE,TENANT,'alice','active'), (BOB,TENANT,'bob','active'), (FROZEN,TENANT,'bob','frozen'), (FOREIGN,'foreign-fixture','bob','active')]:
                c.execute("INSERT INTO sp_accounts(id,tenant_id,owner_id,kind,currency,status) VALUES(%s,%s,%s,'customer','UZS',%s)", (aid,tenant,owner,status))
        p.sandbox_credit(OPS, ALICE, 1_000_000, 'native-seed-credit')
        p.transfer(CUSTOMER, ALICE, BOB, 100_000, 'native-python-transfer')
        assert p.reconcile(OPS)['ok']
    elif mode == 'verify':
        with psycopg.connect(dsn) as c:
            assert c.execute('SELECT enabled FROM sp_native_ledger_test_guard WHERE singleton').fetchone() == (True,)
            def counts():
                return tuple(c.execute('SELECT count(*) FROM '+table).fetchone()[0] for table in ('sp_journals','sp_postings','sp_audit_events','sp_outbox','sp_idempotency'))
            before = counts()
            assert before == (4,8,6,5,6), before
            result = p.transfer(CUSTOMER, ALICE, BOB, 150_000, 'native-rust-transfer')
            assert result['amount'] == 150_000 and result['source'] == ALICE and result['target'] == BOB
            created = p.create_account(OPS,'native-charlie','customer','native-create-account')
            cid = created['id']
            assert p.sandbox_credit(OPS,cid,25_000,'native-fund-account')['amount'] == 25_000
            assert p.freeze(OPS,cid,'test fixture frozen','native-freeze-account')['status'] == 'frozen'
            assert p.account(OPS,cid)['balance'] == 25_000
            assert p.account(OPS,cid)['status'] == 'frozen'
            assert counts() == before
            assert p.account(OPS,ALICE)['balance'] == 750_000
            assert p.account(OPS,BOB)['balance'] == 250_000
            assert p.reconcile(OPS)['ok']
            assert c.execute('SELECT count(*) FROM sp_journals WHERE NOT sealed').fetchone()[0] == 0
    else:
        raise ValueError('seed or verify required')

if __name__ == '__main__':
    main(sys.argv[1])
