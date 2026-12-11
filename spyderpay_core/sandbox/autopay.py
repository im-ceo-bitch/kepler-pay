"""Fixed-price, bounded recurring consent; private virtual bank only.
No external charges, no raw card data and no HTTP endpoint to execute a run.
"""
import calendar
import hmac
from datetime import datetime, timezone
import time
import uuid
from spyderpay_core.ledger import PaymentError
from . import risk
from .bank_cards import uid
from .payments import Payments, FLAGS, amount, merchant
from . import service_schema as services

DAY=86400
CADENCES=('daily','weekly','monthly')


def new_id(): return str(uuid.uuid4())


def next_date(first, due, cadence):
    if cadence in ('daily','weekly'): return due+DAY*(1 if cadence=='daily' else 7)
    d=datetime.fromtimestamp(due,timezone.utc); anchor=datetime.fromtimestamp(first,timezone.utc)
    y,m=(d.year+1,1) if d.month==12 else (d.year,d.month+1)
    return int(anchor.replace(year=y,month=m,day=min(anchor.day,calendar.monthrange(y,m)[1])).timestamp())


def recurring_used(db,source,now):
    return db.execute("""SELECT coalesce(sum(r.amount),0) FROM virtual_recurring_runs r JOIN virtual_mandates m ON m.id=r.mandate WHERE m.source=? AND r.state='paid' AND r.created>?""",(source,now-DAY)).fetchone()[0]


class Autopay:
    def __init__(self,movement):
        p=Payments(movement);self.m,self.cards,self.bank=p.m,p.cards,p.bank

    def offer(self,p,request_id,total,cadence):
        tenant,owner=merchant(p);uid(request_id);amount(total)
        if cadence not in CADENCES: raise PaymentError('invalid_cadence',422)
        i=p.identity
        with self.bank._tx() as db:
            self.m._binding(db)
            old=db.execute('SELECT * FROM virtual_recurring_offers WHERE tenant=? AND merchant=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if old:
                if (old['amount'],old['cadence'],old['issuer'],old['subject'])!=(total,cadence,i.issuer,i.subject):raise PaymentError('offer_conflict',409)
                return self.public_offer(old)
            oid=new_id();db.execute('INSERT OR IGNORE INTO virtual_merchants VALUES(?,?,0)',(tenant,owner))
            db.execute('INSERT INTO virtual_recurring_offers VALUES(?,?,?,?,?,?,?,?,?)',(oid,tenant,owner,request_id,i.issuer,i.subject,total,cadence,int(time.time())))
            return self.public_offer(self._offer(db,tenant,oid))

    @staticmethod
    def _offer(db,tenant,oid):
        r=db.execute('SELECT * FROM virtual_recurring_offers WHERE tenant=? AND id=?',(tenant,uid(oid))).fetchone()
        if not r:raise PaymentError('recurring_offer_not_found',404)
        return r

    @staticmethod
    def public_offer(r):return {k:r[k] for k in ('id','merchant','amount','cadence','created')}|FLAGS

    def preview(self,p,oid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);o=self._offer(db,tenant,oid)
            services.scope(db,'offer',oid,tenant,owner)
            return self.public_offer(o)|services.terms(db,'offer',oid)

    @staticmethod
    def _row(db,tenant,owner,mid):
        r=db.execute('SELECT * FROM virtual_mandates WHERE tenant=? AND owner=? AND id=?',(tenant,owner,uid(mid))).fetchone()
        if not r:raise PaymentError('mandate_not_found',404)
        return r

    @staticmethod
    def _public(db,r):
        paid=db.execute("SELECT count(*) FROM virtual_recurring_runs WHERE mandate=? AND state='paid'",(r['id'],)).fetchone()[0]
        o=db.execute('SELECT merchant FROM virtual_recurring_offers WHERE id=?',(r['offer'],)).fetchone()
        return {k:r[k] for k in ('id','request_id','card_id','amount','cadence','first_due','next_due','ends','max_runs','created','approved','state','reason','retry_at')}|FLAGS|{'offer_id':r['offer'],'merchant':o['merchant'],'paid_runs':paid,'max_total':r['amount']*r['max_runs']}|services.terms(db,'offer',r['offer'])

    def prepare(self,p,request_id,oid,card_id,expected_merchant,expected_amount,cadence,first_due,ends,max_runs):
        tenant,owner,session=self.cards.scope(p);uid(request_id);uid(card_id);amount(expected_amount)
        if any(type(v) is not int for v in (first_due,ends,max_runs)) or not 1<=max_runs<=24 or not first_due<=ends<=first_due+366*DAY:raise PaymentError('invalid_mandate_bounds',422)
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());o=self._offer(db,tenant,oid)
            services.scope(db,'offer',oid,tenant,owner)
            if (o['merchant'],o['amount'],o['cadence'])!=(expected_merchant,expected_amount,cadence) or owner==o['merchant']:raise PaymentError('recurring_terms_mismatch',409)
            old=db.execute('SELECT * FROM virtual_mandates WHERE tenant=? AND owner=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if old:
                if (old['offer'],old['card_id'],old['first_due'],old['ends'],old['max_runs'],old['session'])!=(oid,card_id,first_due,ends,max_runs,session):raise PaymentError('mandate_conflict',409)
                return self._public(db,old)
            if not now+60<=first_due<=now+30*DAY or ends>now+366*DAY:raise PaymentError('invalid_first_due',422)
            card=self.cards.card(cdb,tenant,owner,card_id)
            if db.execute("SELECT count(*) FROM virtual_mandates WHERE tenant=? AND owner=? AND (state IN ('active','paused') OR (state='pending' AND created>?))",(tenant,owner,now-300)).fetchone()[0]>=10:raise PaymentError('mandate_limit',429)
            mid=new_id();i=p.identity
            db.execute('''INSERT INTO virtual_mandates(id,tenant,owner,request_id,issuer,subject,sid,session,offer,card_id,source,amount,cadence,first_due,next_due,ends,max_runs,created,state)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'pending')''',(mid,tenant,owner,request_id,i.issuer,i.subject,i.sid,session,oid,card_id,card['fixture'],expected_amount,cadence,first_due,first_due,ends,max_runs,now))
            return self._public(db,self._row(db,tenant,owner,mid))

    def consent_mac(self,r,o,approved,challenge,service=None):
        return self.cards.mac('autopay-consent-v1', *[r[k] for k in ('id','tenant','owner','issuer','subject','sid','session','offer','card_id','source','amount','cadence','first_due','ends','max_runs')],o['merchant'],o['issuer'],o['subject'],approved,challenge,*([service['id'],service['service']] if service is not None else []))

    def approve(self,p,mid,challenge_id):
        tenant,owner,session=self.cards.scope(p);uid(challenge_id)
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);r=self._row(db,tenant,owner,mid);now=int(time.time())
            if r['session']!=session:raise PaymentError('mandate_session_mismatch',403)
            if r['approved'] is not None and r['challenge']==challenge_id:return self._public(db,r)
            if r['state']!='pending' or now>=min(r['created']+300,r['first_due']):raise PaymentError('mandate_unavailable',409)
            card=self.cards.card(cdb,tenant,owner,r['card_id']);c=self.cards.scoped_challenge(cdb,p,challenge_id)
            if card['fixture']!=r['source'] or (c['purpose'],c['state'],c['card_id'],c['operation_ref'],c['amount'])!=('authenticate','verified',r['card_id'],mid,r['amount']) or c['expires']<=now or c['created']<r['created']:raise PaymentError('mandate_confirmation_required',403)
            o=self._offer(db,tenant,r['offer'])
            service=services.scope(db,'offer',r['offer'],tenant,owner)
            mac=self.consent_mac(r,o,now,challenge_id,service)
            db.execute("UPDATE virtual_mandates SET state='active',approved=?,challenge=?,consent_mac=? WHERE id=?",(now,challenge_id,mac,mid))
            return self._public(db,self._row(db,tenant,owner,mid))

    @staticmethod
    def expire(db,now):
        db.execute("UPDATE virtual_mandates SET state='expired',reason='consent_expired' WHERE (state='pending' AND (created+300<=? OR first_due<=?)) OR (state IN ('active','paused') AND ends<?)",(now,now,now))

    def status(self,p,mid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));return self._public(db,self._row(db,tenant,owner,mid))

    def list(self,p):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));return {'mandates':[self._public(db,r) for r in db.execute('SELECT * FROM virtual_mandates WHERE tenant=? AND owner=? ORDER BY created DESC,id LIMIT 50',(tenant,owner))]}|FLAGS

    def history(self,p,mid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self._row(db,tenant,owner,mid)
            return {'runs':[dict(r) for r in db.execute('SELECT id,due,attempt,amount,created,state,reason FROM virtual_recurring_runs WHERE mandate=? ORDER BY due DESC,attempt DESC LIMIT 100',(mid,))]}|FLAGS

    def change(self,p,mid,action):
        tenant,owner,_=self.cards.scope(p)
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);r=self._row(db,tenant,owner,mid);now=int(time.time())
            if action=='cancel' and r['state'] in ('pending','active','paused','cancelled'):
                db.execute("UPDATE virtual_mandates SET state='cancelled',reason='user_cancelled' WHERE id=?",(mid,))
            elif action=='pause' and r['state'] in ('active','paused'):
                db.execute("UPDATE virtual_mandates SET state='paused',reason='user_paused' WHERE id=?",(mid,))
            elif action=='resume' and r['state']=='paused' and r['session']==self.cards.scope(p)[2]:
                self.cards.card(cdb,tenant,owner,r['card_id']);due=r['next_due']
                # Never replay an overdue or partially attempted occurrence.
                while due<=now or (due==r['next_due'] and r['attempts']):due=next_date(r['first_due'],due,r['cadence'])
                state='active' if due<=r['ends'] else 'completed'
                db.execute('UPDATE virtual_mandates SET state=?,reason=NULL,next_due=?,retry_at=0,attempts=0 WHERE id=?',(state,due,mid))
            else:raise PaymentError('invalid_mandate_transition',409)
            return self._public(db,self._row(db,tenant,owner,mid))

    def due(self,limit=20):
        if type(limit) is not int or not 1<=limit<=100:raise ValueError('invalid_batch_limit')
        with self.bank._tx() as db:
            self.m._binding(db);now=int(time.time())
            return [r['id'] for r in db.execute("SELECT id FROM virtual_mandates WHERE state='active' AND (ends<? OR (next_due<=? AND retry_at<=?)) ORDER BY next_due,id LIMIT ?",(now,now,now,limit))]

    def identities(self,mid):
        with self.bank._tx() as db:
            self.m._binding(db);r=db.execute('SELECT * FROM virtual_mandates WHERE id=?',(uid(mid),)).fetchone()
            if not r:raise PaymentError('mandate_not_found',404)
            o=self._offer(db,r['tenant'],r['offer'])
            return [(r['issuer'],r['subject'],r['tenant'],r['owner'],'customer',r['sid']),(o['issuer'],o['subject'],r['tenant'],o['merchant'],'merchant',None)]

    def run_one(self,mid,*,membership_allowed):
        # Only trusted scheduler calls this after checking durable identity/gate.
        if type(membership_allowed) is not bool:raise ValueError('membership_decision_required')
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());r=db.execute('SELECT * FROM virtual_mandates WHERE id=?',(uid(mid),)).fetchone()
            if not r or r['state']!='active':return 'not_due'
            if now>r['ends']:
                db.execute("UPDATE virtual_mandates SET state='expired',reason='consent_expired' WHERE id=?",(mid,));return 'expired'
            if max(r['next_due'],r['retry_at'])>now:return 'not_due'
            reason=None
            if not membership_allowed:reason='membership_unavailable'
            card=cdb.execute('SELECT * FROM linked WHERE id=? AND tenant=? AND owner=? AND revoked IS NULL',(r['card_id'],r['tenant'],r['owner'])).fetchone()
            if not card or card['fixture']!=r['source']:reason='card_unavailable'
            if now-r['next_due']>=DAY:reason='missed_schedule'
            if reason:
                db.execute("UPDATE virtual_mandates SET state='paused',reason=? WHERE id=?",(reason,mid));return 'paused'
            o=self._offer(db,r['tenant'],r['offer']);total=r['amount'];attempt=r['attempts']+1
            service=services.scope(db,'offer',r['offer'],r['tenant'],r['owner'])
            if not r['consent_mac'] or not hmac.compare_digest(r['consent_mac'],self.consent_mac(r,o,r['approved'],r['challenge'],service)):raise PaymentError('mandate_consent_integrity_failed',409)
            paid=db.execute("SELECT count(*) FROM virtual_recurring_runs WHERE mandate=? AND state='paid'",(mid,)).fetchone()[0]
            if paid>=r['max_runs'] or (o['amount'],o['cadence'])!=(total,r['cadence']) or o['merchant']==r['owner']:raise PaymentError('mandate_invariant_failed',409)
            used=db.execute("SELECT coalesce(sum(amount),0) FROM virtual_checkout WHERE source=? AND state='paid' AND finalized>?",(r['source'],now-DAY)).fetchone()[0]+recurring_used(db,r['source'],now)
            if service is not None and services.debt(db,service['id'])<total:
                db.execute("UPDATE virtual_mandates SET state='paused',reason='service_debt_changed' WHERE id=?",(mid,));return 'paused'
            reason=risk.evaluate(db,self.bank.key,r['source'],total,now,limits=False)
            if reason is None:
                reason='daily_payment_limit' if used+total>2_000_000 else risk.evaluate(db,self.bank.key,r['source'],total,now)
            if reason in ('risk_global_pause','risk_card_frozen','risk_daily_volume','risk_daily_count'):
                risk.record(db,self.bank.key,'autopay',mid,r['source'],total,reason,now)
                db.execute("UPDATE virtual_mandates SET state='paused',reason=?,retry_at=0 WHERE id=?",(reason,mid));return 'paused'
            if reason is None and db.execute('UPDATE virtual_accounts SET balance=balance-? WHERE card_ref=? AND balance>=?',(total,r['source'],total)).rowcount!=1:reason='insufficient_funds'
            if reason is None:
                if db.execute('UPDATE virtual_merchants SET balance=balance+? WHERE tenant=? AND owner=?',(total,r['tenant'],o['merchant'])).rowcount!=1:raise PaymentError('merchant_balance_missing',409)
            db.execute('INSERT INTO virtual_recurring_runs VALUES(?,?,?,?,?,?,?,?)',(new_id(),mid,r['next_due'],attempt,total,now,'declined' if reason else 'paid',reason))
            if reason:
                retry=now+3600
                if attempt<3 and retry<=r['ends'] and retry<r['next_due']+DAY:
                    db.execute('UPDATE virtual_mandates SET attempts=?,retry_at=?,reason=? WHERE id=?',(attempt,retry,reason,mid))
                else:db.execute("UPDATE virtual_mandates SET state='paused',reason=?,retry_at=0 WHERE id=?",(reason,mid))
            else:
                due=next_date(r['first_due'],r['next_due'],r['cadence'])
                state='completed' if paid+1>=r['max_runs'] or due>r['ends'] else 'active'
                db.execute('UPDATE virtual_mandates SET state=?,next_due=?,attempts=0,retry_at=0,reason=NULL WHERE id=?',(state,due,mid))
            risk.record(db,self.bank.key,'autopay',mid,r['source'],total,reason or 'settled',now)
            self.bank._check(db);return 'declined' if reason else 'paid'
