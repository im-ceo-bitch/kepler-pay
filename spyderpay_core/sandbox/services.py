"""Private virtual service providers, billing and customer templates."""
import re
import time
import uuid
from spyderpay_core.ledger import PaymentError
from .bank_cards import uid
from .payments import Payments, FLAGS, amount, merchant
from .autopay import Autopay, CADENCES
from .service_schema import CATALOG, debt, terms


def new_id():return str(uuid.uuid4())


class Services:
    def __init__(self,movement):
        self.p=Payments(movement);self.m,self.cards,self.bank=self.p.m,self.p.cards,self.p.bank

    def catalog(self,p):
        self.cards.scope(p)
        return {'services':[{'code':k,'name':v[0],'category':v[1],'provider':'virtual','autopay':True} for k,v in CATALOG.items()]}|FLAGS

    @staticmethod
    def _account(db,tenant,aid,subject,*,seller=False):
        r=db.execute('SELECT * FROM virtual_service_accounts WHERE id=? AND tenant=?',(uid(aid),tenant)).fetchone()
        if not r or r['merchant' if seller else 'owner']!=subject:raise PaymentError('service_account_not_found',404)
        return r

    @staticmethod
    def _public(db,r):
        return {k:r[k] for k in ('id','merchant','service','created')}|FLAGS|{'name':CATALOG[r['service']][0],'debt':debt(db,r['id']),'saved':bool(db.execute('SELECT 1 FROM virtual_service_templates WHERE account=?',(r['id'],)).fetchone())}

    def provision(self,p,request_id,service,customer):
        tenant,owner=merchant(p);uid(request_id)
        if service not in CATALOG or not isinstance(customer,str) or not re.fullmatch(r'[A-Za-z0-9_.:-]{1,96}',customer) or owner==customer:raise PaymentError('invalid_service_account',422)
        with self.bank._tx() as db:
            self.m._binding(db)
            old=db.execute('SELECT * FROM virtual_service_accounts WHERE tenant=? AND merchant=? AND request_id=?',(tenant,owner,request_id)).fetchone()
            if old:
                if (old['service'],old['owner'])!=(service,customer):raise PaymentError('service_request_conflict',409)
                return self._public(db,old)
            if db.execute('SELECT count(*) FROM virtual_service_accounts WHERE tenant=? AND merchant=? AND owner=?',(tenant,owner,customer)).fetchone()[0]>=50:raise PaymentError('service_account_limit',429)
            aid=new_id();db.execute('INSERT INTO virtual_service_accounts VALUES(?,?,?,?,?,?,?)',(aid,tenant,owner,customer,service,request_id,int(time.time())))
            db.execute('INSERT OR IGNORE INTO virtual_merchants VALUES(?,?,0)',(tenant,owner))
            return self._public(db,self._account(db,tenant,aid,owner,seller=True))

    def bill(self,p,aid,request_id,total):
        tenant,owner=merchant(p);uid(request_id);amount(total)
        with self.bank._tx() as db:
            self.m._binding(db);r=self._account(db,tenant,aid,owner,seller=True)
            old=db.execute('SELECT * FROM virtual_service_bills WHERE account=? AND request_id=?',(aid,request_id)).fetchone()
            if old and old['amount']!=total:raise PaymentError('bill_request_conflict',409)
            if not old:
                if debt(db,aid)+total>10_000_000:raise PaymentError('service_debt_limit',409)
                db.execute('INSERT INTO virtual_service_bills VALUES(?,?,?,?)',(aid,request_id,total,int(time.time())))
            return self._public(db,r)

    def accounts(self,p):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db)
            return {'accounts':[self._public(db,r) for r in db.execute('SELECT * FROM virtual_service_accounts WHERE tenant=? AND owner=? ORDER BY created DESC,id LIMIT 100',(tenant,owner))]}|FLAGS

    def account(self,p,aid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);return self._public(db,self._account(db,tenant,aid,owner))

    def save(self,p,aid,saved):
        tenant,owner,_=self.cards.scope(p)
        if type(saved) is not bool:raise PaymentError('invalid_template_state',422)
        with self.bank._tx() as db:
            self.m._binding(db);r=self._account(db,tenant,aid,owner)
            if saved:db.execute('INSERT OR IGNORE INTO virtual_service_templates VALUES(?,?)',(aid,int(time.time())))
            else:db.execute('DELETE FROM virtual_service_templates WHERE account=?',(aid,))
            return self._public(db,r)

    def invoice(self,p,aid,request_id,total):
        tenant,owner,_=self.cards.scope(p);uid(request_id);amount(total)
        with self.bank._tx() as db:
            self.m._binding(db);now=int(time.time());self.p.expire(db,now);a=self._account(db,tenant,aid,owner)
            old=db.execute('SELECT invoice FROM virtual_service_invoices WHERE account=? AND request_id=?',(aid,request_id)).fetchone()
            if old:
                i=self.p.invoice(db,tenant,old['invoice'])
                if i['amount']!=total:raise PaymentError('service_request_conflict',409)
                return self.p.public_invoice(db,i)
            if total>debt(db,aid):raise PaymentError('service_debt_changed',409)
            if db.execute('SELECT count(*) FROM virtual_service_invoices l JOIN virtual_invoices i ON i.id=l.invoice WHERE l.account=? AND i.created>?',(aid,now-60)).fetchone()[0]>=5:raise PaymentError('service_invoice_rate_limited',429)
            iid=new_id()
            db.execute("INSERT INTO virtual_invoices VALUES(?,?,?,?,?,?,?,?,'pending')",(iid,tenant,a['merchant'],new_id(),total,15,now,now+900))
            db.execute('INSERT INTO virtual_service_invoices VALUES(?,?,?)',(iid,aid,request_id))
            return self.p.public_invoice(db,self.p.invoice(db,tenant,iid))

    def offer(self,p,aid,request_id,total,cadence):
        tenant,owner=merchant(p);uid(request_id);amount(total)
        if cadence not in CADENCES:raise PaymentError('invalid_cadence',422)
        with self.bank._tx() as db:
            self.m._binding(db);self._account(db,tenant,aid,owner,seller=True)
            old=db.execute('SELECT offer FROM virtual_service_offers WHERE account=? AND request_id=?',(aid,request_id)).fetchone()
            if old:
                o=Autopay._offer(db,tenant,old['offer'])
                if (o['amount'],o['cadence'],o['issuer'],o['subject'])!=(total,cadence,p.identity.issuer,p.identity.subject):raise PaymentError('service_request_conflict',409)
            else:
                oid=new_id();db.execute('INSERT INTO virtual_recurring_offers VALUES(?,?,?,?,?,?,?,?,?)',(oid,tenant,owner,new_id(),p.identity.issuer,p.identity.subject,total,cadence,int(time.time())))
                db.execute('INSERT INTO virtual_service_offers VALUES(?,?,?)',(oid,aid,request_id));o=Autopay._offer(db,tenant,oid)
            return Autopay.public_offer(o)|terms(db,'offer',o['id'])

    def offers(self,p,aid):
        tenant,owner,_=self.cards.scope(p)
        with self.bank._tx() as db:
            self.m._binding(db);self._account(db,tenant,aid,owner)
            return {'offers':[Autopay.public_offer(o)|terms(db,'offer',o['id']) for o in db.execute('SELECT o.* FROM virtual_service_offers l JOIN virtual_recurring_offers o ON o.id=l.offer WHERE l.account=? ORDER BY o.created DESC,o.id LIMIT 50',(aid,))]}|FLAGS
