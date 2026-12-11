"""Opt-in private card checkout, distinct from PostgreSQL invoices and real rails."""
import time
import uuid
from spyderpay_core.ledger import PaymentError
from . import risk
from .bank_cards import uid
from .money_movement import MoneyMovement
from . import service_schema as services

FLAGS={'currency':'UZS','sandbox':True,'real_money':False,'ledger':'virtual_bank'}


def amount(n):
    if type(n) is not int or not 1<=n<=1_000_000: raise PaymentError('payment_amount_limit',422)
    return n


def merchant(p):
    if p.identity is None or p.roles!=frozenset({'merchant'}): raise PaymentError('merchant_identity_required',403)
    return p.tenant_id,p.subject


class Payments:
    def __init__(self,movement):
        if not isinstance(movement,MoneyMovement): raise ValueError('virtual_movement_required')
        self.m=movement
        self.cards,self.bank=movement.cards,movement.bank

    @staticmethod
    def expire(db,now):
        db.execute("UPDATE virtual_invoices SET state='expired' WHERE state='pending' AND expires<=?",(now,))
        db.execute("UPDATE virtual_checkout SET state='expired',reason='checkout_expired',finalized=? WHERE state='pending' AND expires<=?",(now,now))

    @staticmethod
    def invoice(db,tenant,iid):
        row=db.execute('SELECT * FROM virtual_invoices WHERE tenant=? AND id=?',(tenant,uid(iid))).fetchone()
        if row is None: raise PaymentError('virtual_invoice_not_found',404)
        return row

    @staticmethod
    def own_invoice(db,p,iid):
        tenant,owner=merchant(p); row=Payments.invoice(db,tenant,iid)
        if row['merchant']!=owner: raise PaymentError('virtual_invoice_not_found',404)
        return row

    @staticmethod
    def public_invoice(db,r):
        refunded=db.execute('SELECT coalesce(sum(amount),0) FROM virtual_payment_refunds WHERE invoice=?',(r['id'],)).fetchone()[0]
        return {k:r[k] for k in ('id','merchant','amount','created','expires','state')} | FLAGS | {'refunded_total':refunded,'payment_link':'spiderpay://sandbox/invoice/'+r['id']} | services.terms(db,'invoice',r['id'])

    def create(self,p,request_id,total,ttl=15):
        tenant,owner=merchant(p); uid(request_id); amount(total)
        if type(ttl) is not int or not 1<=ttl<=60: raise PaymentError('invalid_invoice_ttl',422)
        with self.bank._tx() as db:
            self.m._binding(db); now=int(time.time()); self.expire(db,now)
            old=db.execute('SELECT * FROM virtual_invoices WHERE tenant=? AND merchant=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if old:
                if (old['amount'],old['ttl'])!=(total,ttl): raise PaymentError('invoice_request_conflict',409)
                return self.public_invoice(db,old)
            db.execute('INSERT OR IGNORE INTO virtual_merchants VALUES(?,?,0)',(tenant,owner))
            iid=str(uuid.uuid4())
            db.execute("INSERT INTO virtual_invoices VALUES(?,?,?,?,?,?,?,?,'pending')",(iid,tenant,owner,request_id,total,ttl,now,now+ttl*60))
            return self.public_invoice(db,self.invoice(db,tenant,iid))

    def preview(self,p,iid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));r=self.invoice(db,tenant,iid)
            services.scope(db,'invoice',iid,tenant,owner)
            if r['state']!='pending' or r['merchant']==owner: raise PaymentError('virtual_invoice_unavailable',409)
            return self.public_invoice(db,r)

    def merchant_status(self,p,iid):
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));return self.public_invoice(db,self.own_invoice(db,p,iid))

    def cancel_invoice(self,p,iid):
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));r=self.own_invoice(db,p,iid)
            if r['state']=='pending': db.execute("UPDATE virtual_invoices SET state='cancelled' WHERE id=?",(iid,))
            elif r['state']!='cancelled': raise PaymentError('invoice_not_pending',409)
            return self.public_invoice(db,self.own_invoice(db,p,iid))

    @staticmethod
    def checkout(db,tenant,owner,op):
        r=db.execute('SELECT * FROM virtual_checkout WHERE tenant=? AND owner=? AND id=?',(tenant,owner,uid(op))).fetchone()
        if r is None: raise PaymentError('checkout_not_found',404)
        return r

    @staticmethod
    def public_checkout(db,r):
        inv=db.execute('SELECT * FROM virtual_invoices WHERE id=?',(r['invoice'],)).fetchone()
        return {k:r[k] for k in ('id','request_id','card_id','amount','created','expires','finalized','state','reason')} | FLAGS | {'invoice_id':r['invoice'],'merchant':inv['merchant'],'total':r['amount'],'fee':0} | services.terms(db,'invoice',r['invoice'])

    def prepare(self,p,request_id,iid,card_id,expected_merchant,expected_amount):
        tenant,owner,session=self.cards.scope(p);uid(request_id);uid(iid);uid(card_id);amount(expected_amount)
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self.expire(db,now)
            inv=self.invoice(db,tenant,iid)
            services.scope(db,'invoice',iid,tenant,owner)
            if (inv['merchant'],inv['amount'])!=(expected_merchant,expected_amount): raise PaymentError('invoice_terms_mismatch',409)
            old=db.execute('SELECT * FROM virtual_checkout WHERE tenant=? AND owner=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if old:
                if (old['invoice'],old['card_id'],old['session'])!=(iid,card_id,session): raise PaymentError('checkout_request_conflict',409)
                return self.public_checkout(db,old)
            if inv['state']!='pending' or inv['merchant']==owner: raise PaymentError('virtual_invoice_unavailable',409)
            card=self.cards.card(cdb,tenant,owner,card_id)
            if db.execute('SELECT count(*) FROM virtual_checkout WHERE tenant=? AND owner=? AND created>?',(tenant,owner,now-60)).fetchone()[0]>=5: raise PaymentError('checkout_rate_limited',429)
            op=str(uuid.uuid4())
            db.execute("INSERT INTO virtual_checkout(id,invoice,tenant,owner,session,request_id,card_id,source,amount,created,expires,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,'pending')",(op,iid,tenant,owner,session,request_id,card_id,card['fixture'],inv['amount'],now,min(now+300,inv['expires'])))
            return self.public_checkout(db,self.checkout(db,tenant,owner,op))

    def status(self,p,op):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self.expire(db,int(time.time()));return self.public_checkout(db,self.checkout(db,tenant,owner,op))

    def cancel(self,p,op):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self.expire(db,now);self.checkout(db,tenant,owner,op)
            db.execute("UPDATE virtual_checkout SET state='cancelled',reason='user_cancelled',finalized=? WHERE id=? AND state='pending'",(now,op))
            return self.public_checkout(db,self.checkout(db,tenant,owner,op))

    def execute(self,p,op,challenge_id):
        tenant,owner,session=self.cards.scope(p);uid(challenge_id)
        with self.cards.tx() as cdb,self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self.expire(db,now);r=self.checkout(db,tenant,owner,op)
            if r['session']!=session: raise PaymentError('checkout_session_mismatch',403)
            if r['state']!='pending':
                if r['challenge'] is not None and r['challenge']!=challenge_id: raise PaymentError('checkout_challenge_mismatch',409)
                return self.public_checkout(db,r)
            card=self.cards.card(cdb,tenant,owner,r['card_id']);c=self.cards.scoped_challenge(cdb,p,challenge_id)
            if card['fixture']!=r['source'] or (c['purpose'],c['state'],c['card_id'],c['operation_ref'],c['amount'])!=('authenticate','verified',r['card_id'],op,r['amount']) or c['expires']<=now or c['created']<r['created']: raise PaymentError('checkout_confirmation_required',403)
            inv=self.invoice(db,tenant,r['invoice']);reason=None
            service=services.scope(db,'invoice',inv['id'],tenant,owner)
            if inv['state']!='pending':reason='invoice_unavailable'
            elif service is not None and services.debt(db,service['id'])<r['amount']:reason='service_debt_changed'
            if reason is None:
                used=db.execute("SELECT coalesce(sum(amount),0) FROM virtual_checkout WHERE source=? AND state='paid' AND finalized>?",(r['source'],now-86400)).fetchone()[0]
                from .autopay import recurring_used
                if used+recurring_used(db,r['source'],now)+r['amount']>2_000_000:reason='daily_payment_limit'
            if reason is None:reason=risk.evaluate(db,self.bank.key,r['source'],r['amount'],now)
            if reason is None and db.execute('UPDATE virtual_accounts SET balance=balance-? WHERE card_ref=? AND balance>=?',(r['amount'],r['source'],r['amount'])).rowcount!=1:reason='insufficient_funds'
            if reason is None:
                if db.execute('UPDATE virtual_merchants SET balance=balance+? WHERE tenant=? AND owner=?',(r['amount'],tenant,inv['merchant'])).rowcount!=1:raise PaymentError('merchant_balance_missing',409)
                db.execute("UPDATE virtual_invoices SET state='paid' WHERE id=?",(inv['id'],))
            db.execute('UPDATE virtual_checkout SET state=?,reason=?,finalized=?,challenge=? WHERE id=?',('declined' if reason else 'paid',reason,now,challenge_id,op))
            risk.record(db,self.bank.key,'checkout',op,r['source'],r['amount'],reason or 'settled',now)
            self.bank._check(db);return self.public_checkout(db,self.checkout(db,tenant,owner,op))

    def receipt(self,p,op):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);r=self.checkout(db,tenant,owner,op)
            if r['state']!='paid': raise PaymentError('receipt_not_found',404)
            inv=self.invoice(db,tenant,r['invoice'])
            return self.public_checkout(db,r)|{'receipt_id':r['id'],'invoice_state':inv['state'],'refunded_total':self.public_invoice(db,inv)['refunded_total'],'fiscal':False}

    def refund(self,p,iid,request_id,total):
        tenant,owner=merchant(p);uid(request_id);amount(total)
        with self.bank._tx() as db:
            self.m._binding(db);inv=self.own_invoice(db,p,iid)
            old=db.execute('SELECT * FROM virtual_payment_refunds WHERE invoice=? AND request_id=?',(iid,request_id)).fetchone()
            if old:
                if old['amount']!=total:raise PaymentError('refund_request_conflict',409)
                return self.public_refund(old)
            previous=self.public_invoice(db,inv)['refunded_total']
            if inv['state']!='paid' or previous+total>inv['amount']:raise PaymentError('refund_exceeds_remaining',409)
            paid=db.execute("SELECT * FROM virtual_checkout WHERE invoice=? AND state='paid'",(iid,)).fetchone()
            reason=risk.evaluate(db,self.bank.key,paid['source'],total,int(time.time()),outgoing=False)
            if reason:raise PaymentError(reason,503)
            if db.execute('UPDATE virtual_merchants SET balance=balance-? WHERE tenant=? AND owner=? AND balance>=?',(total,tenant,owner,total)).rowcount!=1:raise PaymentError('merchant_insufficient_funds',409)
            if db.execute('UPDATE virtual_accounts SET balance=balance+? WHERE card_ref=?',(total,paid['source'])).rowcount!=1:raise PaymentError('refund_source_missing',409)
            rid=str(uuid.uuid4());now=int(time.time());db.execute('INSERT INTO virtual_payment_refunds VALUES(?,?,?,?,?)',(rid,iid,request_id,total,now))
            if previous+total==inv['amount']:db.execute("UPDATE virtual_invoices SET state='refunded' WHERE id=?",(iid,))
            risk.record(db,self.bank.key,'refund',rid,paid['source'],total,'settled',now)
            self.bank._check(db);return self.public_refund(db.execute('SELECT * FROM virtual_payment_refunds WHERE id=?',(rid,)).fetchone())

    @staticmethod
    def public_refund(r):
        return {'id':r['id'],'invoice_id':r['invoice'],'request_id':r['request_id'],'amount':r['amount'],'created':r['created'],'state':'refunded'}|FLAGS

    def merchant_balance(self,p):
        tenant,owner=merchant(p)
        with self.bank._tx() as db:
            self.m._binding(db);r=db.execute('SELECT balance FROM virtual_merchants WHERE tenant=? AND owner=?',(tenant,owner)).fetchone()
            return {'balance':r['balance'] if r else 0}|FLAGS
