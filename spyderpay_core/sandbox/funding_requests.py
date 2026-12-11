"""Customer consent request for existing independently reviewed PostgreSQL bank rail.
Confirmation does NOT move money. Operator attests the exact terms through Consent.
"""
import time
import uuid
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.banking import authorize_role
from spyderpay_core.postgres.store import _digest
from spyderpay_core.postgres.consent import Consent
from .bank_cards import uid
from .money_movement import MAX_TRANSFER, QUOTE_TTL


class FundingRequests:
    def __init__(self,movement):
        self.m=movement
        with movement.bank._tx() as db:
            movement._binding(db)
            db.execute('''CREATE TABLE IF NOT EXISTS virtual_funding_requests (
                id TEXT PRIMARY KEY, request_id TEXT NOT NULL, tenant TEXT NOT NULL, owner TEXT NOT NULL,
                session TEXT NOT NULL, card_id TEXT NOT NULL, fixture TEXT NOT NULL, account TEXT NOT NULL,
                provider TEXT NOT NULL, direction TEXT NOT NULL CHECK(direction IN ('deposit','withdrawal')),
                amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000), created INTEGER NOT NULL,
                expires INTEGER NOT NULL, confirmed INTEGER, challenge TEXT UNIQUE,
                state TEXT NOT NULL CHECK(state IN ('pending','confirmed','cancelled','expired')),
                UNIQUE(tenant,owner,request_id), CHECK(state<>'confirmed' OR (confirmed IS NOT NULL AND challenge IS NOT NULL)))''')

    @staticmethod
    def _public(r):
        return {k:r[k] for k in ('id','request_id','card_id','account','provider','direction','amount','state','created','expires')} | {'currency':'UZS','sandbox':True,'real_money':False,'payment_authority':False}

    @staticmethod
    def _get(db,tenant,owner,op):
        r=db.execute('SELECT * FROM virtual_funding_requests WHERE id=? AND tenant=? AND owner=?',(uid(op),tenant,owner)).fetchone()
        if r is None:raise PaymentError('funding_request_not_found',404)
        return r

    @staticmethod
    def _expire(db,now):
        db.execute("UPDATE virtual_funding_requests SET state='expired' WHERE state='pending' AND expires<=?",(now,))

    def prepare(self,p,request_id,card_id,account,direction,amount):
        tenant,owner,session=self.m.cards.scope(p);uid(request_id);uid(card_id);uid(account)
        if direction not in ('deposit','withdrawal') or type(amount) is not int or not 1<=amount<=MAX_TRANSFER:
            raise PaymentError('invalid_funding_request',422)
        now=int(time.time())
        with self.m.cards.tx() as cdb,self.m.bank._tx() as db:
            self.m._binding(db);self._expire(db,now)
            row=db.execute('SELECT * FROM virtual_funding_requests WHERE tenant=? AND owner=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if row:
                if (row['session'],row['card_id'],row['account'],row['direction'],row['amount'])!=(session,card_id,account,direction,amount):raise PaymentError('funding_request_conflict',409)
                return self._public(row)
            c=self.m.cards.card(cdb,tenant,owner,card_id)
            if db.execute('SELECT count(*) FROM virtual_funding_requests WHERE tenant=? AND owner=? AND created>?',(tenant,owner,now-60)).fetchone()[0]>=5:raise PaymentError('funding_rate_limited',429)
            op=str(uuid.uuid4())
            db.execute('''INSERT INTO virtual_funding_requests(id,request_id,tenant,owner,session,card_id,fixture,account,provider,direction,amount,created,expires,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,'pending')''',(op,request_id,tenant,owner,session,card_id,c['fixture'],account,self.m.bank.provider,direction,amount,now,now+QUOTE_TTL))
            return self._public(self._get(db,tenant,owner,op))

    def status(self,p,op):
        t,o,_=self.m.cards.scope(p)
        with self.m.bank._tx() as db:
            self.m._binding(db);self._expire(db,int(time.time()));return self._public(self._get(db,t,o,op))

    def confirm(self,p,op,cid):
        t,o,s=self.m.cards.scope(p);uid(cid)
        with self.m.cards.tx() as cdb,self.m.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self._expire(db,now);r=self._get(db,t,o,op)
            if s!=r['session']:raise PaymentError('funding_session_mismatch',403)
            if r['state']!='pending':
                if r['challenge'] is not None and r['challenge']!=cid:raise PaymentError('funding_challenge_mismatch',409)
                return self._public(r)
            card=self.m.cards.card(cdb,t,o,r['card_id']);c=self.m.cards.scoped_challenge(cdb,p,cid)
            if card['fixture']!=r['fixture'] or (c['purpose'],c['state'],c['card_id'],c['operation_ref'],c['amount'])!=('authenticate','verified',r['card_id'],op,r['amount']) or c['expires']<=now or c['created']<r['created']:
                raise PaymentError('funding_confirmation_required',403)
            if db.execute('SELECT 1 FROM virtual_funding_requests WHERE challenge=?',(cid,)).fetchone():raise PaymentError('funding_challenge_used',409)
            db.execute("UPDATE virtual_funding_requests SET state='confirmed',confirmed=?,challenge=? WHERE id=?",(now,cid,op))
            return self._public(self._get(db,t,o,op))

    def cancel(self,p,op):
        t,o,_=self.m.cards.scope(p)
        with self.m.bank._tx() as db:
            self.m._binding(db);self._expire(db,int(time.time()));self._get(db,t,o,op)
            # Confirmed requests may already have been attested: use Banking.cancel for actual bank intent.
            db.execute("UPDATE virtual_funding_requests SET state='cancelled' WHERE id=? AND state='pending'",(op,))
            return self._public(self._get(db,t,o,op))

    def attest(self,processor,p,op):
        authorize_role(p,'bank_consent');uid(op)
        # Read immutable request; no locks held when entering PostgreSQL _once.
        with self.m.bank._tx() as db:
            self.m._binding(db)
            row=db.execute('SELECT * FROM virtual_funding_requests WHERE id=? AND tenant=?',(op,p.tenant_id)).fetchone()
            if row is None or row['state']!='confirmed':raise PaymentError('funding_confirmation_required',403)
            r=dict(row)
        evidence=_digest({'kind':'virtual_funding_consent_v1',**r})
        def guard(conn):
            # Under PG account lock and idempotency transaction, revalidate exact
            # ownership and local confirmation. No money mutation in this guard.
            a=conn.execute("SELECT id FROM sp_accounts WHERE id=%s AND tenant_id=%s AND owner_id=%s AND kind='customer' AND status='active' FOR UPDATE",(r['account'],r['tenant'],r['owner'])).fetchone()
            if not a:raise PaymentError('account_not_found',404)
            with self.m.cards.tx() as cdb,self.m.bank._tx() as db:
                self.m._binding(db)
                current=self._get(db,r['tenant'],r['owner'],op)
                if dict(current)!=r or int(time.time())>=r['expires'] or r['confirmed'] is None:
                    raise PaymentError('funding_confirmation_expired',403)
                card=self.m.cards.card(cdb,r['tenant'],r['owner'],r['card_id'])
                if card['fixture']!=r['fixture']:raise PaymentError('funding_card_mismatch',409)
        return Consent(processor).attest(p,r['account'],r['provider'],r['direction'],r['amount'],r['fixture'],'funding-'+op,evidence,'funding-attest-'+op,guard=guard)
