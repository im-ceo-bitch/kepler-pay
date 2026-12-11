"""Isolated fixture card directory and issuer challenge simulator. Never authorizes money."""
import hashlib
import hmac
import json
import os
import re
import secrets
import sqlite3
import stat
import time
import uuid
from contextlib import contextmanager
from pathlib import Path

from spyderpay_core import release
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.virtual_bank import FIXTURES
from spyderpay_core.postgres.cards import require_user

CATALOG = {r[1]: (r[2], f'{i+1:04d}') for i, r in enumerate(FIXTURES)}
TTL = 180
ATTEMPTS = 5
FLAGS = {'sandbox': True, 'payment_authority': False}


def uid(value):
    try:
        if isinstance(value, str) and str(uuid.UUID(value)) == value:
            return value
    except ValueError:
        pass
    raise PaymentError('invalid_card_reference', 422)


def digest(*values):
    return json.dumps(values, separators=(',', ':'), ensure_ascii=True).encode()


class BankCards:
    def __init__(self, path, key, *, environment):
        if release.REAL_MONEY_ENABLED or environment != 'sandbox' or type(key) is not bytes or len(key) < 32:
            raise ValueError('card_sandbox_requires_private_key')
        self.path = Path(path)
        if self.path.is_symlink() or not self.path.parent.is_dir():
            raise ValueError('invalid_card_store_path')
        fd = os.open(self.path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
        try:
            info = os.fstat(fd)
            if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077 or info.st_nlink != 1:
                raise ValueError('card_store_requires_private_file')
        finally:
            os.close(fd)
        self.key = key
        with self.tx() as db:
            db.execute('CREATE TABLE IF NOT EXISTS card_meta (version INTEGER PRIMARY KEY, key_check TEXT NOT NULL)')
            fingerprint = self.mac('store-v1')
            row = db.execute('SELECT * FROM card_meta').fetchone()
            if row is None:
                db.execute('INSERT INTO card_meta VALUES (1,?)', (fingerprint,))
            elif row['version'] != 1 or not hmac.compare_digest(row['key_check'], fingerprint):
                raise ValueError('card_store_key_or_version_mismatch')
            db.execute('''CREATE TABLE IF NOT EXISTS fixtures (fixture TEXT PRIMARY KEY, tenant TEXT NOT NULL, owner TEXT NOT NULL)''')
            db.execute('''CREATE TABLE IF NOT EXISTS linked (id TEXT PRIMARY KEY, fixture TEXT NOT NULL REFERENCES fixtures(fixture), tenant TEXT NOT NULL, owner TEXT NOT NULL,
                token TEXT UNIQUE, primary_card INTEGER NOT NULL CHECK(primary_card IN (0,1)), created INTEGER NOT NULL, revoked INTEGER,
                CHECK((revoked IS NULL AND token IS NOT NULL) OR (revoked IS NOT NULL AND token IS NULL AND primary_card=0)))''')
            db.execute('CREATE UNIQUE INDEX IF NOT EXISTS active_fixture ON linked(fixture) WHERE revoked IS NULL')
            db.execute('CREATE UNIQUE INDEX IF NOT EXISTS one_primary ON linked(tenant,owner) WHERE primary_card=1')
            db.execute('''CREATE TABLE IF NOT EXISTS challenges (id TEXT PRIMARY KEY, request_id TEXT NOT NULL, tenant TEXT NOT NULL, owner TEXT NOT NULL, session TEXT NOT NULL,
                fixture TEXT NOT NULL REFERENCES fixtures(fixture), purpose TEXT NOT NULL CHECK(purpose IN ('link','authenticate')), card_id TEXT NOT NULL,
                amount INTEGER, operation_ref TEXT, created INTEGER NOT NULL, expires INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
                state TEXT NOT NULL CHECK(state IN ('pending','verified','locked','expired','cancelled')), UNIQUE(tenant,owner,request_id))''')
            db.execute('CREATE INDEX IF NOT EXISTS challenge_owner ON challenges(tenant,owner,created)')

    @contextmanager
    def tx(self):
        if release.REAL_MONEY_ENABLED:
            raise PaymentError('sandbox_only', 403)
        db = sqlite3.connect(self.path, timeout=5, isolation_level=None)
        db.row_factory = sqlite3.Row
        try:
            db.execute('PRAGMA foreign_keys=ON')
            db.execute('BEGIN IMMEDIATE')
            yield db
            db.commit()
        except BaseException:
            db.rollback()
            raise
        finally:
            db.close()

    def mac(self, *values):
        return hmac.new(self.key, digest(*values), hashlib.sha256).hexdigest()

    def provision(self, fixture, tenant, owner):
        """Trusted local operator only. No API for assigning a fixture to oneself."""
        if fixture not in CATALOG or not all(isinstance(x, str) and re.fullmatch(r'[A-Za-z0-9_.:-]{1,96}', x) for x in (tenant, owner)):
            raise PaymentError('invalid_fixture_assignment', 422)
        with self.tx() as db:
            db.execute('INSERT OR IGNORE INTO fixtures VALUES (?,?,?)', (fixture, tenant, owner))
            row = db.execute('SELECT * FROM fixtures WHERE fixture=?', (fixture,)).fetchone()
            if (row['tenant'], row['owner']) != (tenant, owner):
                raise PaymentError('fixture_already_assigned', 409)

    def scope(self, p):
        require_user(p)
        i = p.identity
        return p.tenant_id, p.subject, self.mac('session', i.issuer, i.subject, i.sid)

    @staticmethod
    def card(db, tenant, owner, cid):
        row = db.execute('SELECT * FROM linked WHERE id=? AND tenant=? AND owner=? AND revoked IS NULL', (uid(cid), tenant, owner)).fetchone()
        if row is None:
            raise PaymentError('bank_card_unavailable', 404)
        return row

    @staticmethod
    def public_card(row):
        brand, last4 = CATALOG[row['fixture']]
        return dict(id=row['id'], brand=brand, last4=last4, primary=bool(row['primary_card']), state='active' if row['revoked'] is None else 'revoked', currency='UZS', **FLAGS)

    def directory(self, p):
        tenant, owner, _ = self.scope(p)
        with self.tx() as db:
            rows = db.execute('SELECT * FROM linked WHERE tenant=? AND owner=? AND revoked IS NULL ORDER BY primary_card DESC,created,id', (tenant, owner)).fetchall()
            fixtures = db.execute('SELECT fixture FROM fixtures WHERE tenant=? AND owner=? ORDER BY fixture', (tenant, owner)).fetchall()
            active = {r['fixture'] for r in rows}
            return dict(cards=[self.public_card(r) for r in rows], available=[dict(fixture=r['fixture'], brand=CATALOG[r['fixture']][0], last4=CATALOG[r['fixture']][1]) for r in fixtures if r['fixture'] not in active], **FLAGS)

    @staticmethod
    def expire(db, now):
        db.execute("UPDATE challenges SET state='expired' WHERE state='pending' AND expires<=?", (now,))

    def begin(self, p, request_id, *, fixture=None, card_id=None, amount=None, operation_ref=None):
        tenant, owner, session = self.scope(p)
        uid(request_id)
        purpose = 'link' if fixture is not None else 'authenticate'
        if purpose == 'link':
            if not isinstance(fixture, str) or fixture not in CATALOG or any(x is not None for x in (card_id, amount, operation_ref)):
                raise PaymentError('invalid_fixture', 422)
        elif type(amount) is not int or not 1 <= amount <= 100_000_000 or uid(operation_ref) != operation_ref:
            raise PaymentError('invalid_card_authentication', 422)
        now = int(time.time())
        with self.tx() as db:
            self.expire(db, now)
            existing = db.execute('SELECT * FROM challenges WHERE tenant=? AND owner=? AND request_id=?', (tenant, owner, request_id)).fetchone()
            if existing:
                if existing['session'] != session or existing['purpose'] != purpose or (purpose == 'link' and existing['fixture'] != fixture) or (purpose == 'authenticate' and (existing['card_id'], existing['amount'], existing['operation_ref']) != (card_id, amount, operation_ref)):
                    raise PaymentError('card_request_conflict', 409)
                return self.public_challenge(existing)
            if purpose == 'link':
                assigned = db.execute('SELECT 1 FROM fixtures WHERE fixture=? AND tenant=? AND owner=?', (fixture, tenant, owner)).fetchone()
                if not assigned:
                    raise PaymentError('bank_card_unavailable', 404)
                if db.execute('SELECT 1 FROM linked WHERE fixture=? AND revoked IS NULL', (fixture,)).fetchone():
                    raise PaymentError('bank_card_already_linked', 409)
                card_id = str(uuid.uuid4())
            else:
                fixture = self.card(db, tenant, owner, card_id)['fixture']
            if db.execute('SELECT count(*) FROM challenges WHERE tenant=? AND owner=? AND created>?', (tenant, owner, now-60)).fetchone()[0] >= 5:
                raise PaymentError('bank_card_rate_limited', 429)
            if db.execute("SELECT 1 FROM challenges WHERE fixture=? AND purpose=? AND state='pending'", (fixture, purpose)).fetchone():
                raise PaymentError('bank_card_challenge_pending', 409)
            cid = str(uuid.uuid4())
            db.execute('INSERT INTO challenges(id,request_id,tenant,owner,session,fixture,purpose,card_id,amount,operation_ref,created,expires,state) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)', (cid,request_id,tenant,owner,session,fixture,purpose,card_id,amount,operation_ref,now,now+TTL,'pending'))
            return self.public_challenge(db.execute('SELECT * FROM challenges WHERE id=?', (cid,)).fetchone())

    @staticmethod
    def public_challenge(row):
        return dict(challenge_id=row['id'], request_id=row['request_id'], card_id=row['card_id'], purpose=row['purpose'], fixture=row['fixture'] if row['purpose']=='link' else None, state=row['state'], expires_at=row['expires'], attempts_remaining=max(0,ATTEMPTS-row['attempts']), amount=row['amount'], operation_ref=row['operation_ref'], currency='UZS', method='sandbox_otp' if row['purpose']=='link' else 'simulated_3ds_challenge', **FLAGS)

    def scoped_challenge(self, db, p, cid):
        tenant, owner, session = self.scope(p)
        row = db.execute('SELECT * FROM challenges WHERE id=? AND tenant=? AND owner=? AND session=?', (uid(cid),tenant,owner,session)).fetchone()
        if row is None:
            raise PaymentError('bank_card_challenge_unavailable', 404)
        return row

    def status(self, p, cid):
        with self.tx() as db:
            self.expire(db, int(time.time()))
            return self.public_challenge(self.scoped_challenge(db,p,cid))

    def _code(self, row):
        return f"{int(self.mac('otp-v1',row['id'],row['session'],row['purpose'],row['card_id'],row['amount'],row['operation_ref']),16)%1_000_000:06d}"

    def issuer_code(self, cid):
        """Local issuer simulator only; do not mount in any customer HTTP API."""
        with self.tx() as db:
            row = db.execute("SELECT * FROM challenges WHERE id=? AND state='pending' AND expires>?", (uid(cid),int(time.time()))).fetchone()
            if row is None:
                raise PaymentError('bank_card_challenge_unavailable', 404)
            return self._code(row)

    def confirm(self, p, cid, code):
        if not isinstance(code,str) or not re.fullmatch(r'[0-9]{6}',code):
            raise PaymentError('invalid_otp_format',422)
        now = int(time.time())
        with self.tx() as db:
            self.expire(db,now)
            row = self.scoped_challenge(db,p,cid)
            if row['state'] != 'pending':
                return self.public_challenge(row)
            if not hmac.compare_digest(self._code(row),code):
                attempts = row['attempts']+1
                db.execute('UPDATE challenges SET attempts=?,state=? WHERE id=?',(attempts,'locked' if attempts>=ATTEMPTS else 'pending',cid))
            else:
                if row['purpose']=='link':
                    primary = not db.execute('SELECT 1 FROM linked WHERE tenant=? AND owner=? AND revoked IS NULL',(row['tenant'],row['owner'])).fetchone()
                    db.execute('INSERT INTO linked VALUES (?,?,?,?,?,?,?,NULL)',(row['card_id'],row['fixture'],row['tenant'],row['owner'],'sandbox-token-'+secrets.token_hex(32),int(primary),now))
                else:
                    self.card(db,row['tenant'],row['owner'],row['card_id'])
                db.execute("UPDATE challenges SET state='verified' WHERE id=?",(cid,))
            return self.public_challenge(db.execute('SELECT * FROM challenges WHERE id=?',(cid,)).fetchone())

    def cancel(self,p,cid):
        with self.tx() as db:
            self.expire(db,int(time.time()))
            row=self.scoped_challenge(db,p,cid)
            if row['state']=='pending':
                db.execute("UPDATE challenges SET state='cancelled' WHERE id=?",(cid,))
            return self.public_challenge(db.execute('SELECT * FROM challenges WHERE id=?',(cid,)).fetchone())

    def primary(self,p,cid):
        tenant,owner,_=self.scope(p)
        with self.tx() as db:
            self.card(db,tenant,owner,cid)
            db.execute('UPDATE linked SET primary_card=0 WHERE tenant=? AND owner=? AND primary_card=1',(tenant,owner))
            db.execute('UPDATE linked SET primary_card=1 WHERE id=?',(cid,))
            return self.public_card(self.card(db,tenant,owner,cid))

    def revoke(self,p,cid):
        tenant,owner,_=self.scope(p)
        with self.tx() as db:
            row=db.execute('SELECT * FROM linked WHERE id=? AND tenant=? AND owner=?',(uid(cid),tenant,owner)).fetchone()
            if row is None:
                raise PaymentError('bank_card_unavailable',404)
            if row['revoked'] is None:
                db.execute('UPDATE linked SET token=NULL,primary_card=0,revoked=? WHERE id=?',(int(time.time()),cid))
                db.execute("UPDATE challenges SET state='cancelled' WHERE card_id=? AND state='pending'",(cid,))
                if row['primary_card']:
                    db.execute('UPDATE linked SET primary_card=1 WHERE id=(SELECT id FROM linked WHERE tenant=? AND owner=? AND revoked IS NULL ORDER BY created,id LIMIT 1)',(tenant,owner))
            return self.public_card(db.execute('SELECT * FROM linked WHERE id=?',(cid,)).fetchone())
