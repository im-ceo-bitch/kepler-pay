from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
import secrets
import sqlite3
import uuid
import pytest
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.sandbox_rail import SandboxRail
from spyderpay_core.postgres.virtual_bank import VirtualBank, TOTAL
from spyderpay_core.postgres.rail_contract import RailInstruction
from spyderpay_core.postgres.partner_reconciliation import reconcile
from spyderpay_core.sandbox.payme import PaymeSandboxProbe, ProbeError, signature, AMOUNT, MERCHANT, PATHS


@pytest.fixture
def bank(tmp_path):
    return VirtualBank(tmp_path/'virtual.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')


def instruction(bank, direction='deposit', amount=50_000, ref='virtual-card-alice'):
    return RailInstruction(str(uuid.uuid4()),bank.provider,direction,amount,ref)


def test_virtual_fixture_restart(bank):
    assert bank.account('virtual-card-alice')['balance']==3_500_000
    assert bank.account('virtual-bob')['brand']=='HUMO'
    bank.submit(instruction(bank))
    reopened=VirtualBank(bank.path,bank.provider,bank.key,environment='test')
    assert reopened.account('virtual-alice')['balance']==3_450_000
    assert reopened.audit()['total']==TOTAL
    with pytest.raises(ValueError,match='sandbox_rail_kind_mismatch'):
        SandboxRail(bank.path,bank.provider,bank.key,environment='test')


def test_legacy_cannot_convert(tmp_path):
    b=SandboxRail(tmp_path/'old.db','sandbox-virtual',secrets.token_bytes(32),environment='test')
    with pytest.raises(ValueError):VirtualBank(b.path,b.provider,b.key,environment='test')


def test_two_users_and_independent_evidence(bank):
    a=instruction(bank);b=instruction(bank,'withdrawal',25_000,'virtual-bob')
    intents=[]
    for i in (a,b):
        bank.submit(i)
        raw,headers=bank.callback(i.idempotency_reference)
        ev=bank.verify_callback(raw,headers)
        assert ev['status']=='settled'
        intents.append({**{k:ev[k] for k in ('provider_ref','direction','amount','beneficiary_ref')},'state':'settled'})
    batch=bank.statement_batch(limit=1);tail=bank.statement_batch(batch['cursor'])
    assert reconcile(bank.provider,0,[batch,tail],intents)['balanced']
    assert bank.audit()=={'environment':'sandbox','total':TOTAL,'balances':{'virtual-alice':3_450_000,'virtual-bob':1_525_000,'virtual-reserve':10_025_000},'events':2}


@pytest.mark.parametrize('direction,amount,ref',[('deposit',3_500_001,'virtual-alice'),('withdrawal',10_000_001,'virtual-bob'),('deposit',1,'missing-card'),('withdrawal',1,'virtual-reserve')])
def test_decline_keeps_balances(bank,direction,amount,ref):
    initial=bank.audit()['balances'];i=instruction(bank,direction,amount,ref)
    bank.submit(i)
    assert bank.statement_batch()['rows'][0]['status']=='failed'
    assert bank.audit()['balances']==initial


def test_lost_response_and_duplicate(bank):
    i=instruction(bank)
    with pytest.raises(TimeoutError):bank.simulate(i,lose_response=True)
    assert bank.lookup(i.idempotency_reference).state=='accepted'
    bank.submit(i)
    with pytest.raises(PaymentError,match='reference_conflict'):bank.submit(replace(i,amount=1))
    assert bank.audit()['events']==1 and bank.account('virtual-alice')['balance']==3_450_000


def test_concurrent_insufficient_funds(bank):
    items=[instruction(bank,amount=2_000_000) for _ in range(2)]
    with ThreadPoolExecutor(max_workers=2) as pool:list(pool.map(bank.submit,items))
    assert sorted(r['status'] for r in bank.statement_batch()['rows'])==['failed','settled']
    assert bank.account('virtual-alice')['balance']==1_500_000


def test_audit_detects_balanced_tampering(bank):
    with sqlite3.connect(bank.path) as db:
        db.execute("UPDATE virtual_accounts SET balance=balance-1 WHERE account_ref='virtual-alice'")
        db.execute("UPDATE virtual_accounts SET balance=balance+1 WHERE account_ref='virtual-bob'")
    with pytest.raises(PaymentError,match='invariant_failed'):bank.audit()


def test_provider_documented_signature():
    fields={'server_callback_url':'http://myshop/callback/','order_id':'TestOrder2','currency':'UZS','merchant_id':4056281,'order_desc':'Test payment','amount':1000}
    # The printed example hash differs from the stated algorithm; use the literal canonical string.
    assert signature(fields)=='e93ea1bf30004ce83308ccd390d12bc39bb10c37'
    assert signature({'a':0})!=signature({'a':''})


@pytest.fixture
def order():return 'spyder-sandbox-'+uuid.uuid4().hex


def test_payme_checkout_and_status(order):
    calls=[]
    def transport(path,fields):
        calls.append(path)
        assert fields['merchant_id']==MERCHANT and fields['order_id']==order and fields['signature']==signature(fields)
        if path==PATHS[0]:
            assert fields['amount']==AMOUNT and fields['currency']=='UZS'
            assert set(fields)=={'merchant_id','order_id','version','currency','amount','order_desc','lifetime','signature'}
            return {'response':{'response_status':'success','checkout_url':'https://pay.payme.uz/merchants/test/index.html?token=abc'}}
        r={'response_status':'success','order_id':order,'merchant_id':MERCHANT,'amount':str(AMOUNT),'currency':'UZS','tran_type':'purchase','order_status':'approved','response_signature_string':'ignored'}
        r['signature']=signature(r)
        return {'response':r}
    p=PaymeSandboxProbe(environment='sandbox',transport=transport)
    assert p.create_checkout(order)['financial_evidence'] is False
    assert p.status(order)=={'order_id':order,'provider_status':'approved','environment':'sandbox','financial_evidence':False}
    assert calls==list(PATHS)


@pytest.mark.parametrize('url',['http://pay.payme.uz/merchants/test','https://pay.payme.uz.evil.com/merchants/test','https://pay.payme.uz@evil.com/merchants/test','https://pay.payme.uz/else','https://pay.payme.uz/merchants/test#fragment'])
def test_bad_checkout_url(order,url):
    p=PaymeSandboxProbe(environment='sandbox',transport=lambda *_:{'response':{'response_status':'success','checkout_url':url}})
    with pytest.raises(ProbeError):p.create_checkout(order)


@pytest.mark.parametrize('change',[{'amount':2000},{'merchant_id':1},{'currency':'USD'},{'order_id':'different'},{'tran_type':'credit'}])
def test_status_mismatch(order,change):
    r={'response_status':'success','order_id':order,'merchant_id':MERCHANT,'amount':AMOUNT,'currency':'UZS','tran_type':'purchase','order_status':'approved',**change};r['signature']=signature(r)
    p=PaymeSandboxProbe(environment='sandbox',transport=lambda *_:{'response':r})
    with pytest.raises(ProbeError,match='binding_mismatch'):p.status(order)


def test_status_bad_signature(order):
    p=PaymeSandboxProbe(environment='sandbox',transport=lambda *_:{'response':{'response_status':'success','signature':'0'*40}})
    with pytest.raises(ProbeError,match='signature_mismatch'):p.status(order)


def test_no_live_or_unscoped_order(order,monkeypatch):
    with pytest.raises(ProbeError):PaymeSandboxProbe(environment='production')
    p=PaymeSandboxProbe(environment='sandbox',transport=lambda *_:pytest.fail('network called'))
    with pytest.raises(ProbeError):p.create_checkout('real-customer-order')
    monkeypatch.setattr('spyderpay_core.release.REAL_MONEY_ENABLED',True)
    with pytest.raises(ProbeError):p.status(order)


def test_offline_lab():
    from tools.virtual_bank_lab import run
    report=run()
    assert report['scope']=='local_bank_only' and report['reconciliation']['balanced']
    assert report['after']['events']==3


def test_payme_network_failure_no_retries(order,monkeypatch):
    from spyderpay_core.sandbox import payme
    calls=[]
    class Connection:
        def __init__(self,host,**kwargs):
            assert host==payme.HOST
        def request(self,method,path,**kwargs):
            calls.append((method,path))
            raise TimeoutError()
        def close(self):pass
    monkeypatch.setattr(payme.http.client,'HTTPSConnection',Connection)
    with pytest.raises(ProbeError,match='network_or_response_unknown'):
        PaymeSandboxProbe(environment='sandbox').create_checkout(order)
    assert calls==[('POST',PATHS[0])]
