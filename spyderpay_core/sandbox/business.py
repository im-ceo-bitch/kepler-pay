"""Private business sandbox. Existing card checkout remains the sole debit path."""
import hashlib
import hmac
import json
import re
import secrets
import time
import uuid
from spyderpay_core.ledger import PaymentError
from .bank_cards import uid
from .payments import Payments, FLAGS, amount, merchant

PARTNER = frozenset({'merchant_partner'})
ORDER = re.compile(r'[A-Za-z0-9][A-Za-z0-9._:-]{0,95}')
TOKEN = re.compile(r'[0-9a-f]{64}')


def initialize(db):
    db.execute('''CREATE TABLE IF NOT EXISTS biz_profile (tenant TEXT, owner TEXT, name TEXT NOT NULL, PRIMARY KEY(tenant,owner))''')
    db.execute('''CREATE TABLE IF NOT EXISTS biz_store (id TEXT PRIMARY KEY, tenant TEXT NOT NULL, owner TEXT NOT NULL, name TEXT NOT NULL, request_id TEXT NOT NULL, UNIQUE(tenant,owner,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS biz_desk (id TEXT PRIMARY KEY, store TEXT NOT NULL, name TEXT NOT NULL, request_id TEXT NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)), UNIQUE(store,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS biz_grant (desk TEXT NOT NULL, subject TEXT NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)), PRIMARY KEY(desk,subject))''')
    db.execute('''CREATE TABLE IF NOT EXISTS biz_order (desk TEXT NOT NULL, ref TEXT NOT NULL, invoice TEXT NOT NULL UNIQUE, token TEXT NOT NULL UNIQUE, PRIMARY KEY(desk,ref))''')
    db.execute('''CREATE TABLE IF NOT EXISTS biz_event (seq INTEGER PRIMARY KEY AUTOINCREMENT, invoice TEXT NOT NULL, kind TEXT NOT NULL, state TEXT NOT NULL, refunded INTEGER NOT NULL, created INTEGER NOT NULL)''')
    db.execute('''CREATE INDEX IF NOT EXISTS biz_event_invoice ON biz_event(invoice,seq)''')
    db.execute('''CREATE TRIGGER IF NOT EXISTS biz_invoice_event AFTER UPDATE OF state ON virtual_invoices
    WHEN NEW.state<>OLD.state AND NEW.state<>'refunded' AND EXISTS(SELECT 1 FROM biz_order WHERE invoice=NEW.id)
    BEGIN INSERT INTO biz_event(invoice,kind,state,refunded,created) VALUES(NEW.id,'invoice.'||NEW.state,NEW.state,
    (SELECT coalesce(sum(amount),0) FROM virtual_payment_refunds WHERE invoice=NEW.id), CAST(strftime('%s','now') AS INTEGER)); END''')
    db.execute('''CREATE TRIGGER IF NOT EXISTS biz_refund_event AFTER INSERT ON virtual_payment_refunds
    WHEN EXISTS(SELECT 1 FROM biz_order WHERE invoice=NEW.invoice)
    BEGIN INSERT INTO biz_event(invoice,kind,state,refunded,created) SELECT i.id,'invoice.refund',
    CASE WHEN sum(r.amount)=i.amount THEN 'refunded' ELSE 'paid' END,sum(r.amount),NEW.created
    FROM virtual_invoices i JOIN virtual_payment_refunds r ON r.invoice=i.id WHERE i.id=NEW.invoice GROUP BY i.id; END''')


def clean_name(name):
    if not isinstance(name,str) or not 1<=len(name)<=80 or name.strip()!=name or not name.isprintable():
        raise PaymentError('invalid_business_name',422)
    return name


def subject(value):
    if not isinstance(value,str) or not 1<=len(value)<=128 or not value.isprintable() or value.strip()!=value:
        raise PaymentError('invalid_partner_subject',422)
    return value


def sign_event(secret, event):
    # canonical array independent of JSON object property order
    payload=json.dumps(['spiderpay-business-event-v1',event['desk_id'],event['seq'],event['order_id'],event['invoice_id'],event['kind'],event['state'],event['amount'],event['refunded_total'],event['created'],'UZS',True,False],ensure_ascii=True,separators=(',',':')).encode()
    return hmac.new(secret,payload,hashlib.sha256).hexdigest()


class Business:
    def __init__(self,movement):
        self.pay=Payments(movement);self.m=movement;self.bank=movement.bank

    def profile(self,p,name):
        t,o=merchant(p);clean_name(name)
        with self.bank._tx() as db:
            self.m._binding(db)
            db.execute('INSERT INTO biz_profile VALUES(?,?,?) ON CONFLICT(tenant,owner) DO UPDATE SET name=excluded.name',(t,o,name))
            return {'name':name}|FLAGS

    @staticmethod
    def store(db,p,sid):
        t,o=merchant(p);r=db.execute('SELECT * FROM biz_store WHERE id=? AND tenant=? AND owner=?',(uid(sid),t,o)).fetchone()
        if not r:raise PaymentError('business_store_not_found',404)
        return r

    def create_store(self,p,rid,name):
        t,o=merchant(p);uid(rid);clean_name(name)
        with self.bank._tx() as db:
            self.m._binding(db)
            if not db.execute('SELECT 1 FROM biz_profile WHERE tenant=? AND owner=?',(t,o)).fetchone():raise PaymentError('business_profile_required',409)
            old=db.execute('SELECT * FROM biz_store WHERE tenant=? AND owner=? AND request_id=?',(t,o,rid)).fetchone()
            if old:
                if old['name']!=name:raise PaymentError('business_request_conflict',409)
                sid=old['id']
            else:
                if db.execute('SELECT count(*) FROM biz_store WHERE tenant=? AND owner=?',(t,o)).fetchone()[0]>=50:raise PaymentError('business_store_limit',409)
                sid=str(uuid.uuid4());db.execute('INSERT INTO biz_store VALUES(?,?,?,?,?)',(sid,t,o,name,rid))
            return {'id':sid,'name':name}|FLAGS

    def create_desk(self,p,sid,rid,name):
        uid(rid);clean_name(name)
        with self.bank._tx() as db:
            self.m._binding(db);self.store(db,p,sid)
            old=db.execute('SELECT * FROM biz_desk WHERE store=? AND request_id=?',(sid,rid)).fetchone()
            if old:
                if old['name']!=name:raise PaymentError('business_request_conflict',409)
                return self.desk_view(old)
            if db.execute('SELECT count(*) FROM biz_desk WHERE store=?',(sid,)).fetchone()[0]>=50:raise PaymentError('business_desk_limit',409)
            did=str(uuid.uuid4());db.execute('INSERT INTO biz_desk VALUES(?,?,?,?,1)',(did,sid,name,rid))
            return self.desk_view(db.execute('SELECT * FROM biz_desk WHERE id=?',(did,)).fetchone())

    @staticmethod
    def desk_view(r):return {'id':r['id'],'store_id':r['store'],'name':r['name'],'active':bool(r['active'])}|FLAGS

    @staticmethod
    def desk(db,p,did,*,partner=False,write=False):
        r=db.execute('SELECT d.*,s.tenant,s.owner,s.name AS store_name FROM biz_desk d JOIN biz_store s ON s.id=d.store WHERE d.id=? AND s.tenant=?',(uid(did),p.tenant_id)).fetchone()
        if partner:
            if p.identity is not None or p.roles!=PARTNER:raise PaymentError('merchant_partner_required',403)
            ok=r and db.execute('SELECT 1 FROM biz_grant WHERE desk=? AND subject=? AND active=1',(did,p.subject)).fetchone()
        else:
            _,o=merchant(p);ok=r and r['owner']==o
        if not ok:raise PaymentError('business_desk_not_found',404)
        if write and not r['active']:raise PaymentError('business_desk_disabled',409)
        return r

    def grant(self,p,did,who,active):
        subject(who)
        if type(active) is not bool:raise PaymentError('invalid_grant',422)
        with self.bank._tx() as db:
            self.m._binding(db);self.desk(db,p,did)
            db.execute('INSERT INTO biz_grant VALUES(?,?,?) ON CONFLICT(desk,subject) DO UPDATE SET active=excluded.active',(did,who,int(active)))
            return {'desk_id':did,'subject':who,'active':active}|FLAGS

    def enable(self,p,did,active):
        if type(active) is not bool:raise PaymentError('invalid_desk_state',422)
        with self.bank._tx() as db:
            self.m._binding(db);self.desk(db,p,did);db.execute('UPDATE biz_desk SET active=? WHERE id=?',(int(active),did))
            return self.desk_view(self.desk(db,p,did))

    def directory(self,p):
        t,o=merchant(p)
        with self.bank._tx() as db:
            self.m._binding(db);r=db.execute('SELECT name FROM biz_profile WHERE tenant=? AND owner=?',(t,o)).fetchone()
            stores=[]
            for s in db.execute('SELECT * FROM biz_store WHERE tenant=? AND owner=? ORDER BY id',(t,o)):
                stores.append({'id':s['id'],'name':s['name'],'desks':[self.desk_view(d) for d in db.execute('SELECT * FROM biz_desk WHERE store=? ORDER BY id',(s['id'],))]})
            return {'name':r['name'] if r else None,'stores':stores}|FLAGS

    @staticmethod
    def order_view(db,d,row):
        inv=Payments.invoice(db,d['tenant'],row['invoice']);v=Payments.public_invoice(db,inv)
        return {'desk_id':d['id'],'order_id':row['ref'],'invoice_id':inv['id'],'amount':inv['amount'],'state':inv['state'],'expires':inv['expires'],'refunded_total':v['refunded_total'],'checkout_path':'/v3/sandbox/checkout/'+row['token']}|FLAGS

    def order(self,p,did,ref,total=None,ttl=15,*,partner=False):
        if not isinstance(ref,str) or not ORDER.fullmatch(ref):raise PaymentError('invalid_partner_order',422)
        if total is not None:
            amount(total)
            if type(ttl) is not int or not 1<=ttl<=60:raise PaymentError('invalid_invoice_ttl',422)
        with self.bank._tx() as db:
            self.m._binding(db);d=self.desk(db,p,did,partner=partner);now=int(time.time());self.pay.expire(db,now)
            row=db.execute('SELECT * FROM biz_order WHERE desk=? AND ref=?',(did,ref)).fetchone()
            if row:
                i=self.pay.invoice(db,d['tenant'],row['invoice'])
                if total is not None and (total,ttl)!=(i['amount'],i['ttl']):raise PaymentError('business_order_conflict',409)
                return self.order_view(db,d,row)
            if total is None:raise PaymentError('business_order_not_found',404)
            if not d['active']:raise PaymentError('business_desk_disabled',409)
            if db.execute('SELECT count(*) FROM biz_order o JOIN virtual_invoices i ON i.id=o.invoice WHERE o.desk=? AND i.created>?',(did,now-60)).fetchone()[0]>=30:raise PaymentError('business_order_rate_limited',429)
            iid=str(uuid.uuid4());rid=str(uuid.uuid4());token=secrets.token_hex(32)
            db.execute('INSERT OR IGNORE INTO virtual_merchants VALUES(?,?,0)',(d['tenant'],d['owner']))
            db.execute("INSERT INTO virtual_invoices VALUES(?,?,?,?,?,?,?,?,'pending')",(iid,d['tenant'],d['owner'],rid,total,ttl,now,now+ttl*60))
            db.execute('INSERT INTO biz_order VALUES(?,?,?,?)',(did,ref,iid,token))
            db.execute("INSERT INTO biz_event(invoice,kind,state,refunded,created) VALUES(?,'invoice.created','pending',0,?)",(iid,now))
            return self.order_view(db,d,db.execute('SELECT * FROM biz_order WHERE invoice=?',(iid,)).fetchone())

    def public_checkout(self,token):
        if not isinstance(token,str) or not TOKEN.fullmatch(token):raise PaymentError('checkout_not_found',404)
        with self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self.pay.expire(db,now)
            r=db.execute('''SELECT i.id,i.amount,i.state,i.expires,s.name FROM biz_order o JOIN virtual_invoices i ON i.id=o.invoice JOIN biz_desk d ON d.id=o.desk JOIN biz_store s ON s.id=d.store WHERE o.token=?''',(token,)).fetchone()
            if not r or r['expires']<=now:raise PaymentError('checkout_not_found',404)
            return {'name':r['name'],'amount':r['amount'],'state':r['state'],'payment_link':'spiderpay://sandbox/invoice/'+r['id']}|FLAGS

    def events(self,p,did,after=0,limit=50,*,partner=False):
        if type(after) is not int or not 0<=after<=2**63-1 or type(limit) is not int or not 1<=limit<=100:raise PaymentError('invalid_event_cursor',422)
        with self.bank._tx() as db:
            self.m._binding(db);self.desk(db,p,did,partner=partner);self.pay.expire(db,int(time.time()))
            rows=db.execute('''SELECT e.*,o.ref,i.amount FROM biz_event e JOIN biz_order o ON o.invoice=e.invoice JOIN virtual_invoices i ON i.id=e.invoice WHERE o.desk=? AND e.seq>? ORDER BY e.seq LIMIT ?''',(did,after,limit)).fetchall()
            events=[{'desk_id':did,'seq':r['seq'],'order_id':r['ref'],'invoice_id':r['invoice'],'kind':r['kind'],'state':r['state'],'amount':r['amount'],'refunded_total':r['refunded'],'created':r['created']}|FLAGS for r in rows]
            return {'events':events,'next_cursor':events[-1]['seq'] if events else after}|FLAGS

    def report(self,p,did):
        with self.bank._tx() as db:
            self.m._binding(db);d=self.desk(db,p,did);self.pay.expire(db,int(time.time()))
            r=db.execute('''SELECT count(*) AS orders,coalesce(sum(CASE WHEN i.state IN ('paid','refunded') THEN 1 ELSE 0 END),0) AS paid_count,coalesce(sum(CASE WHEN i.state IN ('paid','refunded') THEN i.amount ELSE 0 END),0) AS gross FROM biz_order o JOIN virtual_invoices i ON i.id=o.invoice WHERE o.desk=?''',(did,)).fetchone()
            refunded=db.execute('SELECT coalesce(sum(r.amount),0) FROM virtual_payment_refunds r JOIN biz_order o ON o.invoice=r.invoice WHERE o.desk=?',(did,)).fetchone()[0]
            return dict(r)|{'desk_id':did,'refunded':refunded,'net':r['gross']-refunded,'settlement':'virtual_only'}|FLAGS
