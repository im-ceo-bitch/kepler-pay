"""Private synthetic P2P rail. Never posts to PostgreSQL or authorizes real money.
Lock order: membership (HTTP), cards SQLite, virtual bank SQLite. Only bank DB
is mutated during execution; challenge is read under the card lock and bound to
one immutable server-generated operation. No distributed transaction required.
"""
import time
import uuid
import hmac
from spyderpay_core import release
from spyderpay_core.ledger import PaymentError
from .bank_cards import BankCards, uid
from . import risk
from spyderpay_core.postgres.virtual_bank import VirtualBank

MAX_TRANSFER = 1_000_000
DAILY_DEBIT = 2_000_000
QUOTE_TTL = 300


def terms(amount):
    if type(amount) is not int or not 1 <= amount <= MAX_TRANSFER:
        raise PaymentError('p2p_amount_limit', 422)
    fee = (amount * 50 + 9999) // 10000
    return amount, fee, amount + fee


class MoneyMovement:
    def __init__(self, cards, bank):
        if release.REAL_MONEY_ENABLED or not isinstance(cards, BankCards) or not isinstance(bank, VirtualBank) or cards.path.resolve() == bank.path.resolve():
            raise ValueError('private_virtual_bank_required')
        self.cards, self.bank = cards, bank
        # Bind bank to a specific card store and key. Deployment paths are stable.
        fingerprint = cards.mac('p2p-binding-v1', str(cards.path.resolve()), bank.provider)
        with bank._tx() as db:
            db.execute('INSERT OR IGNORE INTO virtual_p2p_binding VALUES(1,?)', (fingerprint,))
            self.fingerprint = fingerprint
            self._binding(db)

    def _binding(self, db):
        row = db.execute('SELECT fingerprint FROM virtual_p2p_binding WHERE id=1').fetchone()
        if release.REAL_MONEY_ENABLED or row is None or not hmac.compare_digest(row[0], self.fingerprint):
            raise PaymentError('p2p_binding_invalid', 409)
        self.bank._check(db)

    @staticmethod
    def _public(row):
        return {k: row[k] for k in ('id','request_id','source_card','target_card','amount','fee','created','expires','finalized','state','reason')} | {
            'total': row['amount'] + row['fee'], 'currency':'UZS','sandbox':True,'real_money':False, 'ledger':'virtual_bank'}

    @staticmethod
    def _row(db, tenant, owner, op):
        row = db.execute('SELECT * FROM virtual_p2p WHERE id=? AND tenant=? AND owner=?', (uid(op), tenant, owner)).fetchone()
        if row is None:
            raise PaymentError('p2p_not_found',404)
        return row

    @staticmethod
    def _expire(db, now):
        db.execute("UPDATE virtual_p2p SET state='expired',finalized=?,reason='quote_expired' WHERE state='pending' AND expires<=?",(now,now))

    @staticmethod
    def _recipient(cdb, tenant, owner, target):
        row = cdb.execute('SELECT * FROM linked WHERE id=? AND tenant=? AND owner<>? AND revoked IS NULL',(uid(target),tenant,owner)).fetchone()
        if row is None:
            raise PaymentError('p2p_recipient_unavailable',404)
        return row

    def prepare(self, p, request_id, source_card, target_card, amount):
        tenant, owner, session = self.cards.scope(p)
        uid(request_id); uid(source_card); uid(target_card)
        amount, fee, _ = terms(amount)
        now = int(time.time())
        with self.cards.tx() as cdb, self.bank._tx() as db:
            self._binding(db); self._expire(db,now)
            existing = db.execute('SELECT * FROM virtual_p2p WHERE tenant=? AND owner=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if existing:
                if (existing['source_card'],existing['target_card'],existing['amount'],existing['session']) != (source_card,target_card,amount,session):
                    raise PaymentError('p2p_request_conflict',409)
                return self._public(existing)
            src = self.cards.card(cdb,tenant,owner,source_card)
            dst = self._recipient(cdb,tenant,owner,target_card)
            if db.execute('SELECT count(*) FROM virtual_p2p WHERE tenant=? AND owner=? AND created>?',(tenant,owner,now-60)).fetchone()[0] >= 5:
                raise PaymentError('p2p_rate_limited',429)
            op = str(uuid.uuid4())
            db.execute('''INSERT INTO virtual_p2p(id,request_id,tenant,owner,session,recipient_owner,source_card,target_card,source,target,amount,fee,created,expires,state)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,'pending')''',(op,request_id,tenant,owner,session,dst['owner'],source_card,target_card,src['fixture'],dst['fixture'],amount,fee,now,now+QUOTE_TTL))
            return self._public(self._row(db,tenant,owner,op))

    def status(self,p,op):
        tenant, owner, _ = self.cards.scope(p)
        with self.bank._tx() as db:
            self._binding(db); self._expire(db,int(time.time()))
            return self._public(self._row(db,tenant,owner,op))

    def cancel(self,p,op):
        tenant,owner,_ = self.cards.scope(p)
        with self.bank._tx() as db:
            self._binding(db); now=int(time.time()); self._expire(db,now)
            self._row(db,tenant,owner,op)
            db.execute("UPDATE virtual_p2p SET state='cancelled',finalized=?,reason='user_cancelled' WHERE id=? AND state='pending'",(now,op))
            return self._public(self._row(db,tenant,owner,op))

    def execute(self,p,op,challenge_id):
        tenant,owner,session = self.cards.scope(p)
        uid(challenge_id)
        with self.cards.tx() as cdb, self.bank._tx() as db:
            self._binding(db); now=int(time.time()); self._expire(db,now)
            row=self._row(db,tenant,owner,op)
            if row['session'] != session:
                raise PaymentError('p2p_session_mismatch',403)
            if row['state']!='pending':
                if row['challenge'] is not None and row['challenge']!=challenge_id:
                    raise PaymentError('p2p_challenge_mismatch',409)
                return self._public(row)
            src=self.cards.card(cdb,tenant,owner,row['source_card'])
            dst=self._recipient(cdb,tenant,owner,row['target_card'])
            if (src['fixture'],dst['fixture'],dst['owner'])!=(row['source'],row['target'],row['recipient_owner']):
                raise PaymentError('p2p_card_mismatch',409)
            c=self.cards.scoped_challenge(cdb,p,challenge_id)
            total=row['amount']+row['fee']
            if (c['purpose'],c['state'],c['card_id'],c['operation_ref'],c['amount'])!=('authenticate','verified',row['source_card'],op,total) or c['expires']<=now or c['created']<row['created']:
                raise PaymentError('p2p_confirmation_required',403)
            if db.execute('SELECT 1 FROM virtual_p2p WHERE challenge=?',(challenge_id,)).fetchone():
                raise PaymentError('p2p_challenge_used',409)
            outgoing=db.execute("SELECT coalesce(sum(amount+fee),0) FROM virtual_p2p WHERE source=? AND state='settled' AND finalized>?",(row['source'],now-86400)).fetchone()[0]
            reason = 'daily_limit' if outgoing+total>DAILY_DEBIT else risk.evaluate(db,self.bank.key,row['source'],total,now)
            if reason is None:
                debit=db.execute('UPDATE virtual_accounts SET balance=balance-? WHERE card_ref=? AND balance>=?',(total,row['source'],total))
                if debit.rowcount!=1:
                    reason='insufficient_funds'
            if reason is None:
                if db.execute('UPDATE virtual_accounts SET balance=balance+? WHERE card_ref=?',(row['amount'],row['target'])).rowcount!=1:
                    raise PaymentError('p2p_recipient_unavailable',409)
                db.execute('UPDATE virtual_p2p_fees SET balance=balance+? WHERE id=1',(row['fee'],))
            db.execute('UPDATE virtual_p2p SET state=?,finalized=?,reason=?,challenge=? WHERE id=?',('declined' if reason else 'settled',now,reason,challenge_id,op))
            risk.record(db,self.bank.key,'p2p',op,row['source'],total,reason or 'settled',now)
            self.bank._check(db)
            return self._public(self._row(db,tenant,owner,op))

    def activity(self,p):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self._binding(db); self._expire(db,int(time.time()))
            rows=db.execute("SELECT * FROM virtual_p2p WHERE tenant=? AND (owner=? OR (recipient_owner=? AND state='settled')) ORDER BY created DESC,id DESC LIMIT 50",(tenant,owner,owner)).fetchall()
            return {'operations':[self._public(r)|{'direction':'outgoing' if r['owner']==owner else 'incoming'} for r in rows], 'sandbox':True,'real_money':False}

    def balance(self,p,card_id):
        tenant,owner,_=self.cards.scope(p)
        with self.cards.tx() as cdb, self.bank._tx() as db:
            self._binding(db)
            card=self.cards.card(cdb,tenant,owner,card_id)
            r=db.execute('SELECT balance FROM virtual_accounts WHERE card_ref=?',(card['fixture'],)).fetchone()
            if r is None:raise PaymentError('p2p_card_mismatch',409)
            return {'card_id':card_id,'balance':r['balance'],'currency':'UZS','sandbox':True,'real_money':False}
