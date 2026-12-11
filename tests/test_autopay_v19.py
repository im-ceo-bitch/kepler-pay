from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
from datetime import datetime, timezone
from types import SimpleNamespace
import time
import pytest
from test_money_movement_v17 import lab,user,ref
from test_payments_v18 import seller,setup
from spyderpay_core.ledger import PaymentError
from spyderpay_core.sandbox.autopay import Autopay,DAY,next_date
from spyderpay_core.sandbox.payments import Payments
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.postgres.virtual_bank import VirtualBank,TOTAL


def prepare(lab,*,n=100000,cadence='daily',p=None,card=None,max_runs=3,days=30):
    m,a,b=lab;s=Autopay(m);p=p or user();o=s.offer(seller(),ref(),n,cadence);first=int(time.time())+120
    q=s.prepare(p,ref(),o['id'],card or a,o['merchant'],n,cadence,first,first+days*DAY,max_runs)
    return s,o,q


def approve(lab,s,q,p=None):
    p=p or user();c=lab[0].cards;ch=c.begin(p,ref(),card_id=q['card_id'],amount=q['amount'],operation_ref=q['id']);cid=ch['challenge_id'];c.confirm(p,cid,c.issuer_code(cid));return s.approve(p,q['id'],cid),cid


def at(monkeypatch,n):monkeypatch.setattr('spyderpay_core.sandbox.autopay.time.time',lambda:n)


def test_recurring_and_reopen(lab,monkeypatch):
    m,a,b=lab;s,o,q=prepare(lab,cadence='weekly');q,cid=approve(lab,s,q)
    assert s.approve(user(),q['id'],cid)==q and not s.due()
    for i in range(3):
        at(monkeypatch,q['first_due']+i*7*DAY);assert s.due()==[q['id']];assert s.run_one(q['id'],membership_allowed=True)=='paid';assert s.run_one(q['id'],membership_allowed=True)=='not_due'
    assert s.status(user(),q['id'])['state']=='completed'
    assert m.balance(user(),a)['balance']==3200000 and Payments(m).merchant_balance(seller())['balance']==300000
    assert sum(m.bank.audit()['balances'].values())==TOTAL
    r=Autopay(MoneyMovement(BankCards(m.cards.path,m.cards.key,environment='sandbox'),VirtualBank(m.bank.path,m.bank.provider,m.bank.key,environment='sandbox')))
    assert r.status(user(sid='new'),q['id'])['paid_runs']==3 and len(r.history(user(),q['id'])['runs'])==3


def test_concurrent_ticks(lab,monkeypatch):
    s,o,q=prepare(lab);q,_=approve(lab,s,q);at(monkeypatch,q['first_due'])
    with ThreadPoolExecutor(8) as ex:res=list(ex.map(lambda _:s.run_one(q['id'],membership_allowed=True),range(8)))
    assert res.count('paid')==1 and res.count('not_due')==7
    assert s.bank.audit()['recurring_events']==1

@pytest.mark.parametrize('cadence,expected',[('daily',86400),('weekly',604800)])
def test_next_interval(cadence,expected):assert next_date(100000,100000,cadence)==100000+expected

@pytest.mark.parametrize('year,day',[(2027,28),(2028,29)])
def test_month_anchor(year,day):
    a=int(datetime(year,1,31,7,30,tzinfo=timezone.utc).timestamp());b=next_date(a,a,'monthly');c=next_date(a,b,'monthly')
    assert datetime.fromtimestamp(b,timezone.utc).day==day and datetime.fromtimestamp(c,timezone.utc).day==31

@pytest.mark.parametrize('mode',['cancel','pause','revoked','membership','missed','expired','unapproved'])
def test_stops(lab,monkeypatch,mode):
    s,o,q=prepare(lab)
    if mode!='unapproved':q,_=approve(lab,s,q)
    if mode in ('cancel','pause'):s.change(user(),q['id'],mode)
    if mode=='revoked':lab[0].cards.revoke(user(),q['card_id'])
    at(monkeypatch,q['ends']+1 if mode=='expired' else q['first_due']+(DAY if mode=='missed' else 0))
    assert s.run_one(q['id'],membership_allowed=mode!='membership')!='paid'
    assert Payments(lab[0]).merchant_balance(seller())['balance']==0


def test_resume_skips_overdue(lab,monkeypatch):
    s,o,q=prepare(lab);q,_=approve(lab,s,q);s.change(user(),q['id'],'pause');at(monkeypatch,q['first_due']+60)
    with pytest.raises(PaymentError):s.change(user(sid='new'),q['id'],'resume')
    r=s.change(user(),q['id'],'resume');assert r['next_due']==q['first_due']+DAY and not s.due()
    s.change(user(),q['id'],'cancel')
    with pytest.raises(PaymentError):s.change(user(),q['id'],'resume')


def test_retry_insufficient(lab,monkeypatch):
    s,o,q=prepare(lab,n=1_000_000,p=user('bob'),card=lab[2]);q,_=approve(lab,s,q,user('bob'))
    at(monkeypatch,q['first_due']);assert s.run_one(q['id'],membership_allowed=True)=='paid'
    due=q['first_due']+DAY;at(monkeypatch,due);assert s.run_one(q['id'],membership_allowed=True)=='declined';assert not s.due()
    for i in (1,2):
        at(monkeypatch,due+i*3600);assert s.run_one(q['id'],membership_allowed=True)=='declined'
    assert s.status(user('bob'),q['id'])['state']=='paused'
    runs=s.history(user('bob'),q['id'])['runs'];assert len(runs)==4 and [r['attempt'] for r in runs[:3]]==[3,2,1]
    assert s.bank.audit()['recurring_events']==1


def test_shared_limit(lab,monkeypatch):
    s,o,q=prepare(lab,n=1_000_000);q,_=approve(lab,s,q);at(monkeypatch,q['first_due']);assert s.run_one(q['id'],membership_allowed=True)=='paid'
    p,i,c,ch=setup(lab,1_000_000);assert p.execute(user(),c['id'],ch)['state']=='paid'
    p,i,c,ch=setup(lab,1);assert p.execute(user(),c['id'],ch)['reason']=='daily_payment_limit'

@pytest.mark.parametrize('field,value',[('expected_amount',100001),('expected_merchant','wrong'),('cadence','weekly'),('max_runs',25),('first_due',0),('ends',0),('card_id','bad')])
def test_terms(lab,field,value):
    s,o,q=prepare(lab);args=dict(request_id=ref(),oid=o['id'],card_id=q['card_id'],expected_merchant=o['merchant'],expected_amount=o['amount'],cadence=o['cadence'],first_due=q['first_due'],ends=q['ends'],max_runs=q['max_runs']);args[field]=value
    with pytest.raises(PaymentError):s.prepare(user(),**args)

@pytest.mark.parametrize('mode',['wrong_amount','wrong_operation','unverified','other_session'])
def test_otp(lab,mode):
    s,o,q=prepare(lab);c=lab[0].cards;ch=c.begin(user(),ref(),card_id=q['card_id'],amount=q['amount']+int(mode=='wrong_amount'),operation_ref=ref() if mode=='wrong_operation' else q['id']);cid=ch['challenge_id']
    if mode!='unverified':c.confirm(user(),cid,c.issuer_code(cid))
    with pytest.raises(PaymentError):s.approve(user(sid='new') if mode=='other_session' else user(),q['id'],cid)


def test_scope(lab):
    s,o,q=prepare(lab)
    for p in (user('bob'),user(tenant='other')):
        for action in (s.status,s.history):
            with pytest.raises(PaymentError):action(p,q['id'])
        with pytest.raises(PaymentError):s.change(p,q['id'],'cancel')
        assert not s.list(p)['mandates']


def test_replay_detects_tampering(lab,monkeypatch):
    s,o,q=prepare(lab);q,_=approve(lab,s,q);at(monkeypatch,q['first_due']);s.run_one(q['id'],membership_allowed=True)
    with s.bank._tx() as db:
        db.execute('UPDATE virtual_merchants SET balance=balance-1');db.execute("UPDATE virtual_accounts SET balance=balance+1 WHERE account_ref='virtual-alice'")
    with pytest.raises(PaymentError):s.bank.audit()


def test_worker_gate(lab,monkeypatch):
    from spyderpay_core.postgres import autopay_worker as worker
    s,o,q=prepare(lab);q,_=approve(lab,s,q);at(monkeypatch,q['first_due']);processor=SimpleNamespace(_connect=lambda:nullcontext(SimpleNamespace(transaction=lambda:nullcontext())))
    monkeypatch.setattr(worker,'member_allowed',lambda conn,ids:True)
    def blocked(*args):raise PaymentError('financial_traffic_paused',503)
    monkeypatch.setattr(worker,'require_open_for',blocked);assert worker.tick(processor,s)=={'gate_closed':1}
    monkeypatch.setattr(worker,'require_open_for',lambda *args:None);assert worker.tick(processor,s)=={'paid':1}


def test_http_boundary(lab,monkeypatch):
    from fastapi import FastAPI,Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import autopay_sandbox_api as api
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
    api.mount_autopay_routes(app,processor,SimpleNamespace(require_mfa=lambda i:events.append('mfa')),lab[0]);client=TestClient(app);prefix=api.PREFIX
    o=client.post(prefix+'/offers',json={'request_id':ref(),'amount':100,'cadence':'monthly'}).json();identity[0]=user();first=int(time.time())+120
    q=client.post(prefix+'/mandates',json={'request_id':ref(),'offer_id':o['id'],'card_id':lab[1],'expected_merchant':o['merchant'],'expected_amount':100,'cadence':'monthly','first_due':first,'ends':first+DAY*90,'max_runs':3}).json()
    assert q['state']=='pending' and client.get(prefix+'/mandates').json()['mandates'][0]['id']==q['id']
    c=lab[0].cards;ch=c.begin(user(),ref(),card_id=q['card_id'],amount=100,operation_ref=q['id']);cid=ch['challenge_id'];c.confirm(user(),cid,c.issuer_code(cid));url=prefix+'/mandates/'+q['id']
    gate[0]=False;assert client.post(url+'/approve',json={'challenge_id':cid}).status_code==503
    gate[0]=True;assert client.post(url+'/approve',json={'challenge_id':cid}).json()['state']=='active'
    assert client.post(url+'/execute',json={}).status_code==404
    gate[0]=False;assert client.post(url+'/pause',json={}).json()['state']=='paused';assert client.post(url+'/resume',json={}).status_code==503
    assert client.post(url+'/cancel',json={}).json()['state']=='cancelled' and 'mfa' in events and 'membership' in events

@pytest.mark.parametrize('mode',['valid','disabled','revoked','wrong_role','missing'])
def test_worker_identity(mode):
    from spyderpay_core.postgres.autopay_worker import member_allowed
    def execute(sql,params):
        if 'sp_lock_member' in sql:
            value=None if mode=='missing' else {'tenant_id':'t','owner_id':params[1],'role':'customer' if params[1]=='alice' else 'merchant','enabled':mode!='disabled'}
            if value and mode=='wrong_role':value['role']='other'
        else:value=(1,) if mode=='revoked' else None
        return SimpleNamespace(fetchone=lambda:value)
    conn=SimpleNamespace(execute=execute)
    assert member_allowed(conn,[('issuer','alice','t','alice','customer','sid'),('issuer','shop','t','shop','merchant',None)])==(mode=='valid')


def test_consent_tampering(lab,monkeypatch):
    s,o,q=prepare(lab);q,_=approve(lab,s,q);at(monkeypatch,q['first_due'])
    with s.bank._tx() as db:db.execute('UPDATE virtual_mandates SET max_runs=24 WHERE id=?',(q['id'],))
    with pytest.raises(PaymentError,match='mandate_consent_integrity_failed'):s.run_one(q['id'],membership_allowed=True)
    assert Payments(lab[0]).merchant_balance(seller())['balance']==0


def test_expired_pending(lab,monkeypatch):
    s,o,q=prepare(lab);at(monkeypatch,q['first_due']);assert s.status(user(),q['id'])['state']=='expired'


def test_lab():
    from tools.autopay_lab import run
    r=run();assert r['mandate']['paid_runs']==3 and r['after_runs'][-1]['balances']['virtual-merchant-total']==360000
