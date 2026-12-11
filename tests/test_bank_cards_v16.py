from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from types import SimpleNamespace
import secrets
import uuid
import sqlite3
import pytest
from spyderpay_core.ledger import PaymentError
from spyderpay_core.sandbox.bank_cards import BankCards, TTL
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.bank_card_api import Link, OTP, Authentication


def ref(): return str(uuid.uuid4())

def user(owner='alice',tenant='tenant-a',sid='session-a'):
    return Principal('test',tenant,owner,frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject=owner,sid=sid))

@pytest.fixture
def store(tmp_path):
    s=BankCards(tmp_path/'cards.sqlite',secrets.token_bytes(32),environment='sandbox')
    s.provision('virtual-card-alice','tenant-a','alice')
    return s


def begin(s,p=None,**kw):
    return s.begin(p or user(),ref(),fixture='virtual-card-alice',**kw)


def link(s,p=None,fixture='virtual-card-alice'):
    p=p or user(); c=s.begin(p,ref(),fixture=fixture)
    return s.confirm(p,c['challenge_id'],s.issuer_code(c['challenge_id']))


def test_link_restart_and_no_secret_exposed(store):
    c=link(store); assert c['state']=='verified' and not c['payment_authority']
    reopened=BankCards(store.path,store.key,environment='sandbox')
    row=reopened.directory(user())['cards'][0]
    assert row['id']==c['card_id'] and row['primary'] and row['brand']=='UZCARD'
    assert 'token' not in row and 'code' not in c
    with reopened.tx() as db:
        assert db.execute('SELECT token FROM linked').fetchone()[0].startswith('sandbox-token-')
    with pytest.raises(ValueError):BankCards(store.path,secrets.token_bytes(32),environment='sandbox')

@pytest.mark.parametrize('p',[user('bob'),user(tenant='tenant-b'),user(sid='different')])
def test_challenge_isolation(store,p):
    c=begin(store); code=store.issuer_code(c['challenge_id'])
    for action,args in [(store.status,()),(store.confirm,(code,)),(store.cancel,())]:
        with pytest.raises(PaymentError):action(p,c['challenge_id'],*args)
    assert store.status(user(),c['challenge_id'])['attempts_remaining']==5

@pytest.mark.parametrize('p',[user('bob'),user(tenant='tenant-b'),replace(user(),identity=None),replace(user(),roles=frozenset({'merchant'}))])
def test_assignment_and_role(store,p):
    with pytest.raises(PaymentError):begin(store,p)


def test_reassign_denied(store):
    with pytest.raises(PaymentError):store.provision('virtual-card-alice','tenant-a','bob')


def test_idempotency(store):
    req=ref(); c=store.begin(user(),req,fixture='virtual-card-alice')
    assert store.begin(user(),req,fixture='virtual-card-alice')==c
    with pytest.raises(PaymentError):store.begin(user(),req,fixture='virtual-card-bob')
    code=store.issuer_code(c['challenge_id']); first=store.confirm(user(),c['challenge_id'],code)
    assert store.confirm(user(),c['challenge_id'],code)==first
    assert len(store.directory(user())['cards'])==1


def test_otp_lock_persists(store):
    c=begin(store); cid=c['challenge_id']; code=store.issuer_code(cid); wrong='000000' if code!='000000' else '111111'
    for remaining in reversed(range(5)):
        s=store.confirm(user(),cid,wrong); assert s['attempts_remaining']==remaining
    assert s['state']=='locked'
    assert store.confirm(user(),cid,code)['state']=='locked'
    assert not store.directory(user())['cards']


def test_expiry(store,monkeypatch):
    import spyderpay_core.sandbox.bank_cards as m
    c=begin(store); cid=c['challenge_id']; code=store.issuer_code(cid)
    monkeypatch.setattr(m.time,'time',lambda:c['expires_at'])
    assert store.confirm(user(),cid,code)['state']=='expired'
    assert not store.directory(user())['cards']


def test_cancel(store):
    c=begin(store); cid=c['challenge_id']; code=store.issuer_code(cid)
    assert store.cancel(user(),cid)['state']=='cancelled'
    assert store.confirm(user(),cid,code)['state']=='cancelled'
    assert begin(store)['challenge_id']!=cid


def test_concurrent_confirm(store):
    c=begin(store); cid=c['challenge_id']; code=store.issuer_code(cid)
    with ThreadPoolExecutor(8) as ex: results=list(ex.map(lambda _:store.confirm(user(),cid,code),range(8)))
    assert all(r['state']=='verified' for r in results) and len(store.directory(user())['cards'])==1


def test_primary_revoke_and_relink(store):
    a=link(store)['card_id']; store.provision('virtual-card-bob','tenant-a','alice'); b=link(store,fixture='virtual-card-bob')['card_id']
    assert store.primary(user(),b)['primary']
    assert store.directory(user())['cards'][0]['id']==b
    c=store.begin(user(),ref(),card_id=b,amount=100,operation_ref=ref()); code=store.issuer_code(c['challenge_id'])
    assert store.revoke(user(),b)['state']=='revoked'
    assert store.confirm(user(),c['challenge_id'],code)['state']=='cancelled'
    assert store.directory(user())['cards'][0]['id']==a
    with store.tx() as db: assert db.execute('SELECT token FROM linked WHERE id=?',(b,)).fetchone()[0] is None
    assert store.revoke(user(),b)['state']=='revoked'
    assert link(store,fixture='virtual-card-bob')['card_id']!=b


def test_authentication_has_no_payment_authority(store):
    a=link(store)['card_id']; operation=ref(); req=ref()
    c=store.begin(user(),req,card_id=a,amount=20000,operation_ref=operation)
    assert c['method']=='simulated_3ds_challenge' and c['operation_ref']==operation and c['amount']==20000
    with pytest.raises(PaymentError):store.begin(user(),req,card_id=a,amount=20001,operation_ref=operation)
    r=store.confirm(user(),c['challenge_id'],store.issuer_code(c['challenge_id']))
    assert r['state']=='verified' and not r['payment_authority']

@pytest.mark.parametrize('amount',[True,0,-1,100000001,'100'])
def test_amount_validation(store,amount):
    a=link(store)['card_id']
    with pytest.raises(PaymentError):store.begin(user(),ref(),card_id=a,amount=amount,operation_ref=ref())


def test_rate_limit(store):
    for _ in range(5):
        c=begin(store);store.cancel(user(),c['challenge_id'])
    with pytest.raises(PaymentError,match='bank_card_rate_limited'):begin(store)


def test_real_money_gate(store,monkeypatch):
    from spyderpay_core import release
    monkeypatch.setattr(release,'REAL_MONEY_ENABLED',True)
    with pytest.raises(PaymentError):store.directory(user())
    with pytest.raises(ValueError):BankCards(store.path,store.key,environment='sandbox')


def test_strict_api_models():
    from pydantic import ValidationError
    with pytest.raises(ValidationError):Link(fixture='virtual-card-alice',request_id=ref(),pan='1234567890123456')
    with pytest.raises(ValidationError):OTP(code='123456',cvv='123')
    with pytest.raises(ValidationError):Authentication(request_id=ref(),operation_ref=ref(),amount=True)


def test_api_routes_mfa_and_membership(store,monkeypatch):
    from contextlib import nullcontext
    from fastapi import FastAPI, Request
    from fastapi.responses import JSONResponse
    from fastapi.testclient import TestClient
    from spyderpay_core.postgres import bank_card_api as api
    p=user(); calls=[]
    class Conn:
        def transaction(self):return nullcontext()
    class Processor:
        def _connect(self):return nullcontext(Conn())
    class Verifier:
        def require_mfa(self,i):calls.append('mfa')
    monkeypatch.setattr(api,'assert_membership',lambda c,p:calls.append('membership'))
    app=FastAPI()
    @app.middleware('http')
    async def auth(request:Request,call_next):
        request.state.principal=p;return await call_next(request)
    @app.exception_handler(PaymentError)
    async def error(request,exc):return JSONResponse({'error':exc.code},status_code=exc.status)
    api.mount_bank_card_routes(app,Processor(),Verifier(),store)
    client=TestClient(app); prefix=api.PREFIX
    assert client.get(prefix).status_code==200
    r=client.post(prefix+'/link',json={'fixture':'virtual-card-alice','request_id':ref()}); assert r.status_code==200
    cid=r.json()['challenge_id']; assert 'code' not in r.json()
    assert client.post(prefix+'/challenges/'+cid+'/confirm',json={'code':store.issuer_code(cid)}).json()['state']=='verified'
    assert calls==['membership','mfa','membership','mfa','membership']
    assert client.get(prefix+'/issuer-code/'+cid).status_code==404
    p=replace(p,identity=None)
    assert client.get(prefix).status_code==403
