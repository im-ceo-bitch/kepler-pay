from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from types import SimpleNamespace
from contextlib import nullcontext
import pytest
from test_money_movement_v17 import lab, user, ref
from test_payments_v18 import seller, setup
from spyderpay_core.ledger import PaymentError
from spyderpay_core.sandbox.business import Business, sign_event
from spyderpay_core.postgres.virtual_bank import TOTAL, VirtualBank
from spyderpay_core.sandbox.money_movement import MoneyMovement


def partner(name='integration',tenant='tenant-demo'):
    return replace(user(name,tenant),roles=frozenset({'merchant_partner'}),identity=None)


def provision(lab):
    b=Business(lab[0]);b.profile(seller(),'Demo shop');s=b.create_store(seller(),ref(),'Web store');d=b.create_desk(seller(),s['id'],ref(),'Checkout')['id'];b.grant(seller(),d,'integration',True);return b,d


def test_full_cycle(lab):
    b,d=provision(lab);p=partner();o=b.order(p,d,'order-1',150000,partner=True)
    assert b.public_checkout(o['checkout_path'].split('/')[-1])['amount']==150000
    assert b.order(p,d,'order-1',150000,partner=True)==o
    inv=b.pay.preview(user(),o['invoice_id']);s,i,q,c=setup(lab,inv=inv);s.execute(user(),q['id'],c)
    assert b.order(p,d,'order-1',partner=True)['state']=='paid'
    s.refund(seller(),i['id'],ref(),50000);s.refund(seller(),i['id'],ref(),100000)
    ev=b.events(p,d,partner=True)['events'];assert [e['kind'] for e in ev]==['invoice.created','invoice.paid','invoice.refund','invoice.refund'];assert [e['refunded_total'] for e in ev]==[0,0,50000,150000];assert ev[-1]['state']=='refunded'
    assert b.report(seller(),d)['net']==0 and b.report(seller(),d)['gross']==150000
    assert lab[0].bank.audit()['total']==TOTAL
    assert b.events(p,d,ev[1]['seq'],partner=True)['events']==ev[2:]
    m=lab[0];b2=Business(MoneyMovement(m.cards,VirtualBank(m.bank.path,m.bank.provider,m.bank.key,environment='sandbox')));assert b2.events(p,d,partner=True)['events']==ev


def test_duplicate_concurrency(lab):
    b,d=provision(lab)
    with ThreadPoolExecutor(8) as pool:rows=list(pool.map(lambda _:b.order(partner(),d,'same',100,partner=True),range(8)))
    assert len({r['invoice_id'] for r in rows})==1 and len(b.events(partner(),d,partner=True)['events'])==1

@pytest.mark.parametrize('p',[partner('other'),partner(tenant='other'),user(),seller()])
def test_partner_scope(lab,p):
    b,d=provision(lab)
    with pytest.raises(PaymentError):b.order(p,d,'order',100,partner=True)
    with pytest.raises(PaymentError):b.events(p,d,partner=True)


def test_grant_revocation_and_disable(lab):
    b,d=provision(lab);b.order(partner(),d,'order',100,partner=True);b.enable(seller(),d,False)
    with pytest.raises(PaymentError):b.order(partner(),d,'new',100,partner=True)
    assert b.order(partner(),d,'order',partner=True)['state']=='pending'
    b.grant(seller(),d,'integration',False)
    with pytest.raises(PaymentError):b.order(partner(),d,'order',partner=True)
    with pytest.raises(PaymentError):b.events(partner(),d,partner=True)


def test_store_scope(lab):
    b,d=provision(lab)
    for p in [seller('other'),seller(tenant='other'),user()]:
        with pytest.raises(PaymentError):b.grant(p,d,'attacker',True)
        with pytest.raises(PaymentError):b.report(p,d)
    assert b.directory(seller('other'))['stores']==[]

@pytest.mark.parametrize('amount',[True,0,-1,1000001,1.5,'100'])
def test_amount(lab,amount):
    b,d=provision(lab)
    with pytest.raises(PaymentError):b.order(partner(),d,'order',amount,partner=True)


def test_conflicting_order(lab):
    b,d=provision(lab);b.order(partner(),d,'order',100,partner=True)
    for total,ttl in [(101,15),(100,16)]:
        with pytest.raises(PaymentError):b.order(partner(),d,'order',total,ttl,partner=True)


def test_expiry_and_cancel(lab,monkeypatch):
    b,d=provision(lab);o=b.order(seller(),d,'one',100);o2=b.order(seller(),d,'two',100)
    b.pay.cancel_invoice(seller(),o['invoice_id']);assert b.order(seller(),d,'one')['state']=='cancelled'
    monkeypatch.setattr('spyderpay_core.sandbox.business.time.time',lambda:o2['expires'])
    assert b.order(seller(),d,'two')['state']=='expired'
    with pytest.raises(PaymentError):b.public_checkout(o2['checkout_path'].split('/')[-1])
    assert {e['kind'] for e in b.events(seller(),d)['events']}=={'invoice.created','invoice.cancelled','invoice.expired'}


def test_no_leak_and_escape(lab):
    from spyderpay_core.postgres.business_sandbox_api import render_checkout
    b=Business(lab[0]);b.profile(seller(),'shop');s=b.create_store(seller(),ref(),'<script>alert(1)</script>');d=b.create_desk(seller(),s['id'],ref(),'Desk')['id'];o=b.order(seller(),d,'secret-order',100)
    token=o['checkout_path'].split('/')[-1];v=b.public_checkout(token);assert 'merchant' not in v and 'order_id' not in v
    page=render_checkout(v).body.decode();assert '<script>' not in page and '&lt;script&gt;' in page and 'secret-order' not in page
    with pytest.raises(PaymentError):b.public_checkout('a'*64)


def test_http_boundary(lab,monkeypatch):
    from fastapi import FastAPI,Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import business_sandbox_api as api
    b,d=provision(lab);app=FastAPI();identity=[partner()];gate=[True];calls=[];secret=b'x'*32
    @app.middleware('http')
    async def auth(request:Request,call_next):request.state.principal=identity[0];return await call_next(request)
    @app.exception_handler(PaymentError)
    async def err(request,exc):return JSONResponse({'error':exc.code},status_code=exc.status)
    conn=SimpleNamespace(transaction=lambda:nullcontext());processor=SimpleNamespace(_connect=lambda:nullcontext(conn));verifier=SimpleNamespace(require_mfa=lambda i:calls.append('mfa'))
    monkeypatch.setattr(api,'assert_membership',lambda *a:calls.append('membership'))
    def check(*a):
        if not gate[0]:raise PaymentError('financial_traffic_paused',503)
    monkeypatch.setattr(api,'require_open_for',check)
    api.mount_business_routes(app,processor,verifier,lab[0],{'test':SimpleNamespace(service=SimpleNamespace(secret=secret))});c=TestClient(app)
    data={'desk_id':d,'order_id':'test-order','amount':100}
    gate[0]=False;assert c.post(api.PARTNER_PREFIX+'/orders/create',json=data).status_code==503
    gate[0]=True;o=c.post(api.PARTNER_PREFIX+'/orders/create',json=data).json();assert o['state']=='pending';assert c.get(o['checkout_path']).status_code==200
    event=c.post(api.PARTNER_PREFIX+'/events',json={'desk_id':d}).json()['events'][0];assert event['signature']==sign_event(secret,event)
    assert c.post(api.PREFIX+'/orders/create',json=data).status_code==403
    identity[0]=seller();gate[0]=False;assert c.post(api.PREFIX+f'/desks/{d}/grant',json={'subject':'integration','active':False}).status_code==200;assert calls==['mfa','membership']
    identity[0]=partner();assert c.post(api.PARTNER_PREFIX+'/events',json={'desk_id':d}).status_code==404

# Real middleware and HMAC signature verification, with only database gate mocked.
from test_security_v3 import oidc, Nonces, headers

def test_full_api_boundary(lab,oidc,monkeypatch):
    import json,base64,time
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import api_v3, business_sandbox_api
    b,d=provision(lab);secret=b'a'*32;now=int(time.time());cfg=json.dumps([{'key_id':'ops-key','secret_b64':base64.b64encode(secret).decode(),'tenant_id':'tenant-demo','subject':'integration','roles':['merchant_partner'],'not_before':now-100,'not_after':now+600}])
    conn=SimpleNamespace(transaction=lambda:nullcontext());processor=SimpleNamespace(_connect=lambda:nullcontext(conn));monkeypatch.setattr(api_v3,'PostgresNonceStore',Nonces);monkeypatch.setattr(business_sandbox_api,'require_open_for',lambda *a:None)
    opts=dict(bank_card_store=lab[0].cards,movement_store=lab[0],payment_sandbox=True)
    c=TestClient(api_v3.create_app(processor,cfg,oidc[0],business_sandbox=True,**opts))
    path='/v3/partner/sandbox/business/orders/create';body=json.dumps({'desk_id':d,'order_id':'signed','amount':50000}).encode();h=headers(secret,now,path,body)
    result=c.post(path,content=body,headers=h);assert result.status_code==200,result.text
    o=result.json();assert c.post(path,content=body,headers=h).status_code==409
    page=c.get(o['checkout_path']);assert page.status_code==200 and page.headers['Cache-Control']=='no-store' and page.headers['X-Frame-Options']=='DENY'
    assert c.get('/v3/sandbox/business/directory').status_code==401
    assert c.post(o['checkout_path'],json={}).status_code==401
    assert c.get('/v3/sandbox/checkout/'+'a'*64).status_code==404
    off=TestClient(api_v3.create_app(processor,cfg,oidc[0],**opts));assert off.get(o['checkout_path']).status_code==401
    with pytest.raises(ValueError):api_v3.create_app(processor,cfg,oidc[0],business_sandbox=True)

def test_lab():
    from tools.business_lab import run
    r=run();assert r['report']['net']==200000 and r['event_types']==['invoice.created','invoice.paid','invoice.refund']
