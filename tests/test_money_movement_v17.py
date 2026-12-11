from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from types import SimpleNamespace
import secrets
import uuid
import pytest
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank, TOTAL
from spyderpay_core.postgres.rail_contract import RailInstruction
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement, terms


def ref(): return str(uuid.uuid4())
def user(owner='alice',tenant='tenant-demo',sid='session'):
    return Principal('test',tenant,owner,frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject=owner,sid=sid))

def link(cards,p,fixture):
    cards.provision(fixture,p.tenant_id,p.subject)
    ch=cards.begin(p,ref(),fixture=fixture)
    return cards.confirm(p,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))['card_id']

@pytest.fixture
def lab(tmp_path):
    cards=BankCards(tmp_path/'cards.db',secrets.token_bytes(32),environment='sandbox')
    bank=VirtualBank(tmp_path/'bank.db','sandbox-bank',secrets.token_bytes(32),environment='sandbox')
    a=link(cards,user(),'virtual-card-alice'); b=link(cards,user('bob'),'virtual-card-bob')
    return MoneyMovement(cards,bank),a,b

def prepare(lab,amount=100_000,p=None):
    m,a,b=lab
    return m.prepare(p or user(),ref(),a,b,amount)

def challenge(m,q,p=None,*,amount=None,op=None,verify=True):
    p=p or user()
    ch=m.cards.begin(p,ref(),card_id=q['source_card'],amount=q['total'] if amount is None else amount,operation_ref=op or q['id'])
    cid=ch['challenge_id']
    if verify:m.cards.confirm(p,cid,m.cards.issuer_code(cid))
    return cid

@pytest.mark.parametrize('amount,expected',[(1,1),(200,1),(201,2),(100000,500),(1000000,5000)])
def test_fee(amount,expected):assert terms(amount)==(amount,expected,amount+expected)

@pytest.mark.parametrize('amount',[True,False,-1,0,1000001,1.0,'100'])
def test_invalid_amount(amount):
    with pytest.raises(PaymentError):terms(amount)

def test_p2p_commit_receipt_and_reopen(lab):
    m,a,b=lab; q=prepare(lab); cid=challenge(m,q)
    assert q['state']=='pending' and q['fee']==500 and q['total']==100500
    assert m.balance(user(),a)['balance']==3500000
    r=m.execute(user(),q['id'],cid)
    assert r['state']=='settled' and r['ledger']=='virtual_bank' and not r['real_money']
    assert m.balance(user(),a)['balance']==3399500
    assert m.balance(user('bob'),b)['balance']==1600000
    report=m.bank.audit(); assert report['total']==TOTAL and report['balances']['virtual-p2p-fees']==500 and report['p2p_events']==1
    cards=BankCards(m.cards.path,m.cards.key,environment='sandbox')
    bank=VirtualBank(m.bank.path,m.bank.provider,m.bank.key,environment='sandbox')
    reopened=MoneyMovement(cards,bank)
    assert reopened.status(user(sid='new'),q['id'])==r
    assert reopened.execute(user(),q['id'],cid)==r
    assert reopened.bank.audit()==report
    assert reopened.activity(user())['operations'][0]['direction']=='outgoing'
    assert reopened.activity(user('bob'))['operations'][0]['direction']=='incoming'
    assert not reopened.activity(user('eve'))['operations']

def test_duplicate_prepare_and_conflict(lab):
    m,a,b=lab;q=prepare(lab)
    assert m.prepare(user(),q['request_id'],a,b,q['amount'])==q
    for p,amount in [(user(),q['amount']+1),(user(sid='new'),q['amount'])]:
        with pytest.raises(PaymentError,match='p2p_request_conflict'):m.prepare(p,q['request_id'],a,b,amount)

@pytest.mark.parametrize('mode',['amount','operation','pending'])
def test_challenge_binding(lab,mode):
    m,a,b=lab;q=prepare(lab)
    cid=challenge(m,q,amount=q['amount'] if mode=='amount' else None,op=ref() if mode=='operation' else None,verify=mode!='pending')
    with pytest.raises(PaymentError,match='p2p_confirmation_required'):m.execute(user(),q['id'],cid)
    assert m.status(user(),q['id'])['state']=='pending' and m.bank.audit()['balances']['virtual-alice']==3500000

def test_other_owner_session_tenant(lab):
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q)
    for p in [user('bob'),user(tenant='tenant-other'),replace(user(),identity=None),replace(user(),roles=frozenset({'merchant'}))]:
        with pytest.raises(PaymentError):m.status(p,q['id'])
        with pytest.raises(PaymentError):m.execute(p,q['id'],cid)
    with pytest.raises(PaymentError,match='p2p_session_mismatch'):m.execute(user(sid='other'),q['id'],cid)
    with pytest.raises(PaymentError):m.balance(user(),b)
    with pytest.raises(PaymentError):m.prepare(user(),ref(),a,a,100)

def test_recipient_tenant(tmp_path):
    c=BankCards(tmp_path/'cards.db',secrets.token_bytes(32),environment='sandbox')
    bank=VirtualBank(tmp_path/'bank.db','sandbox-bank',secrets.token_bytes(32),environment='sandbox')
    a=link(c,user(),'virtual-card-alice');b=link(c,user('bob','other'),'virtual-card-bob')
    with pytest.raises(PaymentError,match='p2p_recipient_unavailable'):MoneyMovement(c,bank).prepare(user(),ref(),a,b,100)

@pytest.mark.parametrize('owner,which',[('alice',1),('bob',2)])
def test_revoke_after_challenge(lab,owner,which):
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q);m.cards.revoke(user(owner),lab[which])
    with pytest.raises(PaymentError):m.execute(user(),q['id'],cid)
    assert m.bank.audit()['balances']['virtual-alice']==3500000

def test_cancel_and_retry(lab):
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q)
    r=m.cancel(user(),q['id']);assert r['state']=='cancelled'
    assert m.execute(user(),q['id'],cid)==r
    assert m.bank.audit()['events']==0 and 'p2p_events' not in m.bank.audit()

def test_expired_otp_and_quote(lab,monkeypatch):
    import spyderpay_core.sandbox.money_movement as mm
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q)
    monkeypatch.setattr(mm.time,'time',lambda:q['created']+181)
    with pytest.raises(PaymentError,match='p2p_confirmation_required'):m.execute(user(),q['id'],cid)
    monkeypatch.setattr(mm.time,'time',lambda:q['expires'])
    assert m.status(user(),q['id'])['state']=='expired'
    assert m.execute(user(),q['id'],cid)['state']=='expired'

def test_concurrent_execution(lab):
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q)
    with ThreadPoolExecutor(8) as ex:results=list(ex.map(lambda _:m.execute(user(),q['id'],cid),range(8)))
    assert all(r==results[0] for r in results) and m.bank.audit()['p2p_events']==1

def test_cancel_race(lab):
    m,a,b=lab;q=prepare(lab);cid=challenge(m,q)
    with ThreadPoolExecutor(2) as ex:
        a=ex.submit(m.execute,user(),q['id'],cid);b=ex.submit(m.cancel,user(),q['id'])
        assert a.result()==b.result()
    assert m.bank.audit().get('p2p_events',0)==int(a.result()['state']=='settled')

def test_daily_limit(lab):
    m,a,b=lab;q=prepare(lab,1_000_000);assert m.execute(user(),q['id'],challenge(m,q))['state']=='settled'
    q=prepare(lab,1_000_000);r=m.execute(user(),q['id'],challenge(m,q));assert r['state']=='declined' and r['reason']=='daily_limit'
    assert m.bank.audit()['p2p_events']==1

def test_insufficient_balance_with_existing_rail(lab,monkeypatch):
    import time
    m,a,b=lab
    now=int(time.time())
    i=RailInstruction(ref(),m.bank.provider,'deposit',3_000_000,'virtual-card-alice')
    m.bank.submit(i)
    assert m.bank.account('virtual-alice')['balance']==500_000
    monkeypatch.setattr(time,'time',lambda:now+86401)
    i=RailInstruction(ref(),m.bank.provider,'deposit',450_000,'virtual-card-alice')
    m.bank.submit(i);q=prepare(lab,50_000);r=m.execute(user(),q['id'],challenge(m,q))
    assert r['state']=='declined' and r['reason']=='insufficient_funds'
    assert m.balance(user(),a)['balance']==50_000

def test_p2p_and_existing_bank_rail_reconcile(lab):
    m,a,b=lab;q=prepare(lab);m.execute(user(),q['id'],challenge(m,q))
    for direction,ref_,amount in [('deposit','virtual-card-bob',50_000),('withdrawal','virtual-card-alice',25_000)]:
        i=RailInstruction(ref(),m.bank.provider,direction,amount,ref_);m.bank.submit(i);m.bank.submit(i)
        raw,h=m.bank.callback(i.idempotency_reference);assert m.bank.verify_callback(raw,h)['status']=='settled'
    report=m.bank.audit();assert sum(report['balances'].values())==TOTAL and report['p2p_events']==1 and report['events']==2
    batch=m.bank.statement_batch();assert batch['closing']==25000 and len(batch['rows'])==2

def test_binding_and_balance_tampering(lab,tmp_path):
    m,a,b=lab
    other=BankCards(tmp_path/'other.db',secrets.token_bytes(32),environment='sandbox')
    with pytest.raises(PaymentError,match='p2p_binding_invalid'):MoneyMovement(other,m.bank)
    q=prepare(lab);m.execute(user(),q['id'],challenge(m,q))
    with m.bank._tx() as db:
        db.execute('UPDATE virtual_p2p_fees SET balance=balance-1')
        db.execute("UPDATE virtual_accounts SET balance=balance+1 WHERE card_ref='virtual-card-alice'")
    with pytest.raises(PaymentError,match='virtual_bank_invariant_failed'):m.bank.audit()

def test_rate_limit(lab):
    m,a,b=lab
    for _ in range(5):m.cancel(user(),prepare(lab)['id'])
    with pytest.raises(PaymentError,match='p2p_rate_limited'):prepare(lab)

def test_real_money_gate(lab,monkeypatch):
    from spyderpay_core import release
    m,a,b=lab;q=prepare(lab);monkeypatch.setattr(release,'REAL_MONEY_ENABLED',True)
    with pytest.raises(PaymentError):m.status(user(),q['id'])
    with pytest.raises(ValueError):MoneyMovement(m.cards,m.bank)

def test_api(lab,monkeypatch):
    from contextlib import nullcontext
    from fastapi import FastAPI,Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import money_movement_api as api
    m,a,b=lab;p=user();calls=[]
    class Conn:
        def transaction(self):return nullcontext()
    class Processor:
        def _connect(self):return nullcontext(Conn())
    class Verifier:
        def require_mfa(self,i):calls.append('mfa')
    monkeypatch.setattr(api,'assert_membership',lambda c,p:calls.append('member'))
    monkeypatch.setattr(api,'require_open_for',lambda c,op:calls.append('gate'))
    app=FastAPI()
    @app.middleware('http')
    async def auth(request:Request,call_next):request.state.principal=p;return await call_next(request)
    @app.exception_handler(PaymentError)
    async def error(request,exc):return JSONResponse({'error':exc.code},status_code=exc.status)
    api.mount_movement_routes(app,Processor(),Verifier(),m); client=TestClient(app);prefix=api.PREFIX
    body={'request_id':ref(),'source_card':a,'target_card':b,'amount':100000}
    assert client.post(prefix+'/p2p',json={**body,'amount':True}).status_code==422
    q=client.post(prefix+'/p2p',json=body).json();cid=challenge(m,q)
    assert client.post(prefix+'/p2p/'+q['id']+'/execute',json={'challenge_id':cid}).json()['state']=='settled'
    assert calls==['member','mfa','member','gate']
    assert client.get(prefix+'/cards/'+a+'/balance').json()['balance']==3399500
    assert client.get(prefix+'/p2p/'+q['id']).json()['state']=='settled'
    p=user('bob');assert client.get(prefix+'/activity').json()['operations'][0]['direction']=='incoming'
    assert client.get(prefix+'/p2p/'+q['id']).status_code==404

@pytest.mark.parametrize('direction',['deposit','withdrawal'])
def test_funding_confirmation_no_money(lab,direction):
    from spyderpay_core.sandbox.funding_requests import FundingRequests
    m,a,b=lab;f=FundingRequests(m);account=ref();req=ref()
    q=f.prepare(user(),req,a,account,direction,50000)
    assert f.prepare(user(),req,a,account,direction,50000)==q
    with pytest.raises(PaymentError):f.prepare(user(),req,a,account,direction,50001)
    c=challenge(m,{'source_card':a,'id':q['id'],'total':q['amount']})
    before=m.bank.audit();r=f.confirm(user(),q['id'],c)
    assert r['state']=='confirmed' and not r['payment_authority']
    assert f.confirm(user(),q['id'],c)==r and f.cancel(user(),q['id'])==r
    assert f.status(user(sid='new'),q['id'])==r and before==m.bank.audit()
    with pytest.raises(PaymentError):f.status(user('bob'),q['id'])
    with pytest.raises(PaymentError):f.attest(None,user(),q['id'])


def test_funding_attest_guard(lab,monkeypatch):
    from spyderpay_core.sandbox import funding_requests as mod
    m,a,b=lab;f=mod.FundingRequests(m);q=f.prepare(user(),ref(),a,ref(),'deposit',25000)
    actor=Principal('service','tenant-demo','consent-operator',frozenset({'bank_consent'}))
    with pytest.raises(PaymentError):f.attest(None,actor,q['id'])
    cid=challenge(m,{'source_card':a,'id':q['id'],'total':25000});f.confirm(user(),q['id'],cid)
    calls=[];allowed=True
    class Conn:
        def execute(self,sql,params):
            calls.append(params);return SimpleNamespace(fetchone=lambda:{'id':q['account']} if allowed else None)
    class Consent:
        def __init__(self,p):pass
        def attest(self,p,*args,guard):guard(Conn());return args
    monkeypatch.setattr(mod,'Consent',Consent)
    r=f.attest(None,actor,q['id']);assert r[:5]==(q['account'],m.bank.provider,'deposit',25000,'virtual-card-alice')
    assert r[5]=='funding-'+q['id'] and r[-1]=='funding-attest-'+q['id']
    assert calls[0]==(q['account'],'tenant-demo','alice')
    allowed=False
    with pytest.raises(PaymentError,match='account_not_found'):f.attest(None,actor,q['id'])
    allowed=True
    m.cards.revoke(user(),a)
    with pytest.raises(PaymentError):f.attest(None,actor,q['id'])


def test_funding_wrong_challenge_cancel(lab):
    from spyderpay_core.sandbox.funding_requests import FundingRequests
    m,a,b=lab;f=FundingRequests(m);q=f.prepare(user(),ref(),a,ref(),'withdrawal',25000)
    p2p=prepare(lab,25000);cid=challenge(m,p2p)
    with pytest.raises(PaymentError):f.confirm(user(),q['id'],cid)
    assert f.cancel(user(),q['id'])['state']=='cancelled'
    assert f.confirm(user(),q['id'],cid)['state']=='cancelled'
