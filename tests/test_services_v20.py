from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
from types import SimpleNamespace
import time
import pytest
from test_money_movement_v17 import lab,user,ref
from test_payments_v18 import seller,setup
from test_autopay_v19 import approve,at
from spyderpay_core.ledger import PaymentError
from spyderpay_core.sandbox.services import Services
from spyderpay_core.sandbox.autopay import Autopay,DAY
from spyderpay_core.sandbox.payments import Payments
from spyderpay_core.postgres.virtual_bank import TOTAL,VirtualBank
from spyderpay_core.sandbox.money_movement import MoneyMovement


def provision(lab,total=150000,code='internet'):
    s=Services(lab[0]);a=s.provision(seller(),ref(),code,'alice');s.bill(seller(),a['id'],ref(),total);return s,a['id']


@pytest.mark.parametrize('code',['mobile','internet','electricity','gas','water','government','education'])
def test_catalog(lab,code):
    s,aid=provision(lab,code=code);assert code in [c['code'] for c in s.catalog(user())['services']]
    assert s.account(user(),aid)['service']==code


def test_pay_refund_debt(lab):
    s,aid=provision(lab);i=s.invoice(user(),aid,ref(),100000);p,i,q,c=setup(lab,inv=i)
    assert i['service_account_id']==aid and q['service_code']=='internet'
    assert p.execute(user(),q['id'],c)['state']=='paid';assert s.account(user(),aid)['debt']==50000
    p.refund(seller(),i['id'],ref(),30000);assert s.account(user(),aid)['debt']==80000
    p.refund(seller(),i['id'],ref(),70000);assert s.account(user(),aid)['debt']==150000
    assert p.receipt(user(),q['id'])['service_account_id']==aid
    assert sum(lab[0].bank.audit()['balances'].values())==TOTAL


def test_two_invoices_cannot_overpay(lab):
    s,aid=provision(lab,100000)
    p,i,q,c=setup(lab,inv=s.invoice(user(),aid,ref(),100000))
    p,i2,q2,c2=setup(lab,inv=s.invoice(user(),aid,ref(),100000))
    with ThreadPoolExecutor(2) as e:
        f=e.submit(p.execute,user(),q['id'],c);g=e.submit(p.execute,user(),q2['id'],c2)
        r=[f.result(),g.result()]
    assert sorted(x['state'] for x in r)==['declined','paid']
    assert next(x for x in r if x['state']=='declined')['reason']=='service_debt_changed'
    assert s.account(user(),aid)['debt']==0


def test_idempotency(lab):
    s=Services(lab[0]);k=ref();a=s.provision(seller(),k,'mobile','alice');assert s.provision(seller(),k,'mobile','alice')==a
    with pytest.raises(PaymentError):s.provision(seller(),k,'gas','alice')
    aid=a['id'];b=ref();assert s.bill(seller(),aid,b,120000)==s.bill(seller(),aid,b,120000)
    with pytest.raises(PaymentError):s.bill(seller(),aid,b,1)
    i=ref();assert s.invoice(user(),aid,i,100000)==s.invoice(user(),aid,i,100000)
    with pytest.raises(PaymentError):s.invoice(user(),aid,i,1)
    o=ref();assert s.offer(seller(),aid,o,100000,'daily')==s.offer(seller(),aid,o,100000,'daily')
    with pytest.raises(PaymentError):s.offer(seller(),aid,o,100000,'weekly')


@pytest.mark.parametrize('p',[user('bob'),user(tenant='other')])
def test_customer_scope(lab,p):
    s,aid=provision(lab);i=s.invoice(user(),aid,ref(),100000);o=s.offer(seller(),aid,ref(),100000,'daily')
    for fn,args in [(s.account,(aid,)),(s.save,(aid,True)),(s.invoice,(aid,ref(),1)),(s.offers,(aid,)),(Payments(lab[0]).preview,(i['id'],)),(Autopay(lab[0]).preview,(o['id'],)),(Payments(lab[0]).prepare,(ref(),i['id'],lab[2],i['merchant'],i['amount']))]:
        with pytest.raises(PaymentError):fn(p,*args)
    assert not s.accounts(p)['accounts']


@pytest.mark.parametrize('p',[seller('other'),seller(tenant='other'),user()])
def test_provider_scope(lab,p):
    s,aid=provision(lab)
    for fn,args in [(s.bill,(aid,ref(),1)),(s.offer,(aid,ref(),1,'daily'))]:
        with pytest.raises(PaymentError):fn(p,*args)


def test_templates_and_reopen(lab):
    s,aid=provision(lab);assert s.save(user(),aid,True)['saved']
    m=lab[0];r=Services(MoneyMovement(m.cards,VirtualBank(m.bank.path,m.bank.provider,m.bank.key,environment='sandbox')))
    assert r.accounts(user())['accounts'][0]['saved'];assert not r.save(user(),aid,False)['saved']
    assert r.account(user(),aid)['debt']==150000


@pytest.mark.parametrize('n',[0,-1,True,150001,1000001])
def test_invalid_invoice(lab,n):
    s,aid=provision(lab)
    with pytest.raises(PaymentError):s.invoice(user(),aid,ref(),n)


def test_service_autopay(lab,monkeypatch):
    s,aid=provision(lab,120000);a=Autopay(lab[0]);o=s.offer(seller(),aid,ref(),120000,'daily');assert s.offers(user(),aid)['offers']==[o]
    first=int(time.time())+120;q=a.prepare(user(),ref(),o['id'],lab[1],o['merchant'],120000,'daily',first,first+10*DAY,3)
    q,_=approve(lab,a,q);assert q['service_account_id']==aid
    at(monkeypatch,first);assert a.run_one(q['id'],membership_allowed=True)=='paid';assert s.account(user(),aid)['debt']==0
    at(monkeypatch,first+DAY);assert a.run_one(q['id'],membership_allowed=True)=='paused';assert a.status(user(),q['id'])['reason']=='service_debt_changed'
    assert a.status(user(),q['id'])['paid_runs']==1
    assert sum(lab[0].bank.audit()['balances'].values())==TOTAL


def test_manual_payment_prevents_autopay(lab,monkeypatch):
    s,aid=provision(lab,100000);a=Autopay(lab[0]);o=s.offer(seller(),aid,ref(),100000,'daily');first=int(time.time())+120
    q=a.prepare(user(),ref(),o['id'],lab[1],o['merchant'],100000,'daily',first,first+DAY,2);q,_=approve(lab,a,q)
    p,i,c,ch=setup(lab,inv=s.invoice(user(),aid,ref(),100000));p.execute(user(),c['id'],ch)
    at(monkeypatch,first);assert a.run_one(q['id'],membership_allowed=True)=='paused';assert a.status(user(),q['id'])['paid_runs']==0


def test_scope_on_mandate_prepare(lab):
    s,aid=provision(lab);a=Autopay(lab[0]);o=s.offer(seller(),aid,ref(),120000,'daily');first=int(time.time())+120
    with pytest.raises(PaymentError):a.prepare(user('bob'),ref(),o['id'],lab[2],o['merchant'],120000,'daily',first,first+DAY,2)


def test_debt_replay(lab):
    s,aid=provision(lab);p,i,q,c=setup(lab,inv=s.invoice(user(),aid,ref(),100000));p.execute(user(),q['id'],c)
    with lab[0].bank._tx() as db:db.execute('DELETE FROM virtual_service_bills WHERE account=?',(aid,))
    with pytest.raises(PaymentError):lab[0].bank.audit()


def test_http_boundary(lab,monkeypatch):
    from fastapi import FastAPI,Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import services_sandbox_api as api
    app=FastAPI();identity=[seller()];calls=[];gate=[True]
    @app.middleware('http')
    async def auth(request:Request,call_next):
        request.state.principal=identity[0];return await call_next(request)
    @app.exception_handler(PaymentError)
    async def err(request,exc):return JSONResponse({'error':exc.code},status_code=exc.status)
    conn=SimpleNamespace(transaction=lambda:nullcontext());processor=SimpleNamespace(_connect=lambda:nullcontext(conn));verifier=SimpleNamespace(require_mfa=lambda i:calls.append('mfa'))
    monkeypatch.setattr(api,'assert_membership',lambda *a:calls.append('membership'))
    def check(*a):
        if not gate[0]:raise PaymentError('financial_traffic_paused',503)
    monkeypatch.setattr(api,'require_open_for',check)
    api.mount_services_routes(app,processor,verifier,lab[0]);c=TestClient(app);base=api.PREFIX
    r=c.post(base+'/merchant/accounts',json={'request_id':ref(),'service':'water','customer':'alice'});assert r.status_code==200;aid=r.json()['id'];assert calls==['mfa','membership']
    assert c.post(base+f'/merchant/accounts/{aid}/bills',json={'request_id':ref(),'amount':50000}).status_code==200
    identity[0]=user();assert c.get(base+'/catalog').status_code==200;assert c.get(base+f'/accounts/{aid}').json()['debt']==50000
    assert c.post(base+f'/accounts/{aid}/template',json={'saved':True}).json()['saved']
    assert c.post(base+f'/accounts/{aid}/invoice',json={'request_id':ref(),'amount':True}).status_code==422
    gate[0]=False;assert c.post(base+f'/accounts/{aid}/invoice',json={'request_id':ref(),'amount':50000}).status_code==503
    identity[0]=user('bob');assert c.get(base+f'/accounts/{aid}').status_code==404


def test_lab():
    from tools.services_lab import run
    r=run();assert r['debt_after_autopay']==0 and r['mandate_reason']=='service_debt_changed'
