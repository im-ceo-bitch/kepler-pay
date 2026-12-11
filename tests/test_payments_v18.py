from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
import secrets
import pytest
from test_money_movement_v17 import lab, user, ref, challenge
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.virtual_bank import VirtualBank, TOTAL
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.payments import Payments


def seller(owner='shop',tenant='tenant-demo'):
    return replace(user(owner,tenant),roles=frozenset({'merchant'}))


def setup(lab,total=100_000,p=None,inv=None,card=None):
    m,a,b=lab; s=Payments(m);p=p or user();inv=inv or s.create(seller(),ref(),total)
    q=s.prepare(p,ref(),inv['id'],card or a,inv['merchant'],inv['amount'])
    ch=m.cards.begin(p,ref(),card_id=q['card_id'],amount=q['amount'],operation_ref=q['id'])
    cid=ch['challenge_id'];m.cards.confirm(p,cid,m.cards.issuer_code(cid))
    return s,inv,q,cid


def test_payment_refunds_and_reopen(lab):
    m,a,b=lab;s,i,q,c=setup(lab)
    assert s.preview(user(),i['id'])==i
    with pytest.raises(PaymentError):s.receipt(user(),q['id'])
    paid=s.execute(user(),q['id'],c); assert paid['state']=='paid' and paid['fee']==0
    assert m.balance(user(),a)['balance']==3400000 and s.merchant_balance(seller())['balance']==100000
    assert s.receipt(user(),q['id'])['fiscal'] is False
    k=ref();r=s.refund(seller(),i['id'],k,30000);assert s.refund(seller(),i['id'],k,30000)==r
    assert s.receipt(user(),q['id'])['refunded_total']==30000
    assert m.balance(user(),a)['balance']==3430000
    s.refund(seller(),i['id'],ref(),70000)
    assert s.merchant_status(seller(),i['id'])['state']=='refunded'
    assert m.balance(user(),a)['balance']==3500000 and s.merchant_balance(seller())['balance']==0
    reopened=Payments(MoneyMovement(BankCards(m.cards.path,m.cards.key,environment='sandbox'),VirtualBank(m.bank.path,m.bank.provider,m.bank.key,environment='sandbox')))
    assert reopened.receipt(user(sid='new'),q['id'])['refunded_total']==100000
    assert reopened.execute(user(),q['id'],c)==paid
    assert reopened.bank.audit()['total']==TOTAL and reopened.bank.audit()['refund_events']==2


def test_concurrent_duplicate(lab):
    s,i,q,c=setup(lab)
    with ThreadPoolExecutor(8) as ex: results=list(ex.map(lambda _:s.execute(user(),q['id'],c),range(8)))
    assert all(r==results[0] for r in results) and s.bank.audit()['payment_events']==1


def test_two_payers_one_invoice(lab):
    s,i,q,c=setup(lab);_,_,q2,c2=setup(lab,p=user('bob'),inv=i,card=lab[2])
    with ThreadPoolExecutor(2) as ex:
        a=ex.submit(s.execute,user(),q['id'],c);b=ex.submit(s.execute,user('bob'),q2['id'],c2)
        assert sorted([a.result()['state'],b.result()['state']])==['declined','paid']
    assert s.merchant_balance(seller())['balance']==100000


def test_refund_race(lab):
    s,i,q,c=setup(lab);s.execute(user(),q['id'],c)
    def run(_):
        try:return s.refund(seller(),i['id'],ref(),60000)['state']
        except PaymentError as e:return e.code
    with ThreadPoolExecutor(2) as ex: assert sorted(ex.map(run,range(2)))==['refund_exceeds_remaining','refunded']
    assert s.merchant_balance(seller())['balance']==40000


def test_idempotent_terms(lab):
    s=Payments(lab[0]);k=ref();i=s.create(seller(),k,100)
    assert s.create(seller(),k,100)==i
    with pytest.raises(PaymentError):s.create(seller(),k,101)
    q=s.prepare(user(),k,i['id'],lab[1],i['merchant'],100)
    assert s.prepare(user(),k,i['id'],lab[1],i['merchant'],100)==q
    with pytest.raises(PaymentError):s.prepare(user(sid='new'),k,i['id'],lab[1],i['merchant'],100)

@pytest.mark.parametrize('mode',['amount','merchant','card','tenant'])
def test_prepare_binding(lab,mode):
    s=Payments(lab[0]);i=s.create(seller(),ref(),100)
    with pytest.raises(PaymentError):s.prepare(user(tenant='other') if mode=='tenant' else user(),ref(),i['id'],lab[2] if mode=='card' else lab[1],'other' if mode=='merchant' else i['merchant'],101 if mode=='amount' else 100)

@pytest.mark.parametrize('mode',['wrong_amount','wrong_op','not_verified','revoked','other_session'])
def test_execute_binding(lab,mode):
    s,i,q,c=setup(lab);m=lab[0]
    if mode in ('wrong_amount','wrong_op','not_verified'):
        ch=m.cards.begin(user(),ref(),card_id=q['card_id'],amount=q['amount']+1 if mode=='wrong_amount' else q['amount'],operation_ref=ref() if mode=='wrong_op' else q['id']);c=ch['challenge_id']
        if mode!='not_verified':m.cards.confirm(user(),c,m.cards.issuer_code(c))
    if mode=='revoked':m.cards.revoke(user(),q['card_id'])
    with pytest.raises(PaymentError):s.execute(user(sid='new') if mode=='other_session' else user(),q['id'],c)
    assert s.merchant_balance(seller())['balance']==0

@pytest.mark.parametrize('method',['status','receipt','execute','cancel'])
def test_payer_scope(lab,method):
    s,i,q,c=setup(lab)
    with pytest.raises(PaymentError):getattr(s,method)(user('bob'),q['id'],*([c] if method=='execute' else []))


def test_seller_scope(lab):
    s,i,q,c=setup(lab);s.execute(user(),q['id'],c)
    for p in [seller('other'),seller(tenant='other'),user(),replace(seller(),identity=None)]:
        with pytest.raises(PaymentError):s.refund(p,i['id'],ref(),100)
    assert s.merchant_balance(seller())['balance']==100000


def test_cancel_and_expire(lab,monkeypatch):
    s,i,q,c=setup(lab);s.cancel_invoice(seller(),i['id']);assert s.execute(user(),q['id'],c)['state']=='declined'
    s,i,q,c=setup(lab);s.cancel(user(),q['id']);assert s.execute(user(),q['id'],c)['state']=='cancelled'
    s,i,q,c=setup(lab);monkeypatch.setattr('spyderpay_core.sandbox.payments.time.time',lambda:q['expires']);assert s.execute(user(),q['id'],c)['state']=='expired'
    assert s.merchant_balance(seller())['balance']==0


def test_insufficient_and_limit(lab):
    s,i,q,c=setup(lab,1_000_000,p=user('bob'),card=lab[2]);assert s.execute(user('bob'),q['id'],c)['state']=='paid'
    s,i,q,c=setup(lab,1_000_000,p=user('bob'),card=lab[2]);assert s.execute(user('bob'),q['id'],c)['reason']=='insufficient_funds'
    for _ in range(2):
        s,i,q,c=setup(lab,1_000_000);assert s.execute(user(),q['id'],c)['state']=='paid'
    s,i,q,c=setup(lab,1);assert s.execute(user(),q['id'],c)['reason']=='daily_payment_limit'


def test_mixed_p2p_and_checkout(lab):
    m,a,b=lab;s,i,q,c=setup(lab);s.execute(user(),q['id'],c)
    p=m.prepare(user(),ref(),a,b,100000);m.execute(user(),p['id'],challenge(m,p));s.refund(seller(),i['id'],ref(),25000)
    r=m.bank.audit();assert r['total']==TOTAL and sum(r['balances'].values())==TOTAL and r['balances']['virtual-merchant-total']==75000


def test_balanced_tampering(lab):
    s,i,q,c=setup(lab);s.execute(user(),q['id'],c)
    with s.bank._tx() as db:
        db.execute('UPDATE virtual_merchants SET balance=balance-1')
        db.execute("UPDATE virtual_accounts SET balance=balance+1 WHERE account_ref='virtual-alice'")
    with pytest.raises(PaymentError):s.bank.audit()

@pytest.mark.parametrize('n',[True,0,-1,1000001,1.0,'100'])
def test_invalid_amount(lab,n):
    with pytest.raises(PaymentError):Payments(lab[0]).create(seller(),ref(),n)


def test_lab():
    from tools.payment_lab import run
    r=run();assert r['receipt']['refunded_total']==150000 and r['after_full_refund']['balances']['virtual-merchant-total']==0


def test_http_boundary(lab,monkeypatch):
    from contextlib import nullcontext
    from types import SimpleNamespace
    from fastapi import FastAPI, Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import payment_sandbox_api as api
    app=FastAPI();identity=[seller()];events=[];gate=[True]
    @app.middleware('http')
    async def auth(request:Request,call_next):
        request.state.principal=identity[0];return await call_next(request)
    @app.exception_handler(PaymentError)
    async def err(request,exc):return JSONResponse({'error':exc.code},status_code=exc.status)
    processor=SimpleNamespace(_connect=lambda:nullcontext(SimpleNamespace(transaction=lambda:nullcontext())))
    monkeypatch.setattr(api,'assert_membership',lambda conn,p:events.append('membership'))
    def guard(conn,op):
        events.append(op)
        if not gate[0]:raise PaymentError('financial_traffic_paused',503)
    monkeypatch.setattr(api,'require_open_for',guard)
    api.mount_payment_routes(app,processor,SimpleNamespace(require_mfa=lambda i:events.append('mfa')),lab[0])
    client=TestClient(app);prefix=api.PREFIX
    i=client.post(prefix+'/invoices',json={'request_id':ref(),'amount':100}).json();assert i['state']=='pending'
    identity[0]=user();assert client.get(prefix+'/invoices/'+i['id']).status_code==403
    assert client.get(prefix+'/invoices/'+i['id']+'/preview').status_code==200
    q=client.post(prefix+'/checkout',json={'request_id':ref(),'invoice_id':i['id'],'card_id':lab[1],'expected_merchant':i['merchant'],'expected_amount':100}).json()
    m=lab[0];ch=m.cards.begin(user(),ref(),card_id=lab[1],amount=100,operation_ref=q['id']);cid=ch['challenge_id'];m.cards.confirm(user(),cid,m.cards.issuer_code(cid))
    gate[0]=False;assert client.post(prefix+'/checkout/'+q['id']+'/execute',json={'challenge_id':cid}).status_code==503
    gate[0]=True;assert client.post(prefix+'/checkout/'+q['id']+'/execute',json={'challenge_id':cid}).json()['state']=='paid'
    assert client.get(prefix+'/checkout/'+q['id']+'/receipt').json()['fiscal'] is False
    identity[0]=seller();gate[0]=False;assert client.post(prefix+'/invoices/'+i['id']+'/refund',json={'request_id':ref(),'amount':100}).status_code==503
    assert 'mfa' in events and 'membership' in events and 'sandbox_payment' in events
