import json
import secrets
import uuid
from dataclasses import replace
from unittest.mock import Mock, MagicMock
import pytest
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.merchant_partner import PartnerOrders, order_key, merchant
from spyderpay_core.postgres.http_sandbox_rail import HttpSandboxRail, SandboxHTTPS, PATHS, signed_headers, verify
from spyderpay_core.postgres.sandbox_rail import canonical
from spyderpay_core.postgres.rail_contract import RailInstruction
from spyderpay_core.postgres.clearing import validate_batch

NOW=1800000000
PROVIDER='sandbox-bank'
KEYS=[secrets.token_bytes(32) for _ in range(4)]
ACCOUNT=str(uuid.uuid4())
PARTNER=Principal('partner-key','tenant-demo','coffee',frozenset({'merchant_partner'}))

class Transport:
    def __init__(self,fault=None):self.fault=fault;self.calls=[]
    def post(self,path,raw,headers):
        channel=next(k for k,v in PATHS.items() if v==path)
        p=verify(KEYS[0],'request:'+channel,raw,headers,NOW)
        self.calls.append((channel,p))
        if self.fault=='timeout':raise TimeoutError()
        obj={'provider':p['provider'],'request_id':p['request_id']}
        if channel=='statement':
            rows=[dict(event_ref='statement-001',provider_ref='reference-001',direction='deposit',amount=100,beneficiary_ref='account-001',status='settled')]
            b=dict(batch_ref='batch-001',opening=0,closing=100,credits=100,debits=0,rows=rows,cursor='cursor-001')
            b['digest']=validate_batch(PROVIDER,b['batch_ref'],0,100,100,0,rows)
            if self.fault=='digest':b['digest']='0'*64
            obj.update(previous_cursor=p['cursor'],batch=b)
        else:obj.update(reference=p['reference'],state='accepted')
        if self.fault=='reference':obj['reference']='wrong-ref'
        if self.fault=='provider':obj['provider']='sandbox-other'
        if self.fault=='request_id':obj['request_id']='wrong-id'
        if self.fault=='not_dispatched':obj['state']='not_dispatched'
        if self.fault=='cursor':obj['previous_cursor']='wrong-cursor'
        body=canonical(obj);key=KEYS[3] if channel=='statement' else KEYS[1]
        if self.fault=='signature':key=KEYS[0]
        return body,signed_headers(key,'response:'+channel,body,NOW)


def rail(transport):
    return HttpSandboxRail(PROVIDER,transport,request_key=KEYS[0],response_key=KEYS[1],callback_key=KEYS[2],statement_key=KEYS[3],environment='sandbox',clock=lambda:NOW)


def instruction():return RailInstruction(str(uuid.uuid4()),PROVIDER,'deposit',100,'account-001')


def test_dispatch_ref_and_digest_bound():
    t=Transport();r=rail(t);i=instruction()
    assert r.submit(i).state=='accepted'
    assert r.lookup(i.idempotency_reference).state=='accepted'
    assert t.calls[0][1]['instruction_digest']==i.digest
    assert t.calls[0][1]['reference']==t.calls[1][1]['reference']==i.idempotency_reference
    assert t.calls[0][1]['request_id']!=t.calls[1][1]['request_id']

@pytest.mark.parametrize('fault',['timeout','reference','provider','request_id','not_dispatched','signature'])
def test_uncertain_dispatch_never_retries(fault):
    t=Transport(fault);i=instruction()
    assert rail(t).submit(i).state=='unknown'
    assert len(t.calls)==1


def test_independent_statement_and_callback():
    r=rail(Transport());b=r.statement_batch();row={**b['rows'][0],'event_ref':'callback-001'}
    raw=canonical({'provider':PROVIDER,**row})
    assert r.verify_callback(raw,signed_headers(KEYS[2],'callback',raw,NOW))['amount']==100
    with pytest.raises(PaymentError):r.verify_callback(raw,signed_headers(KEYS[3],'callback',raw,NOW))
    with pytest.raises(PaymentError):r.verify_callback(raw,signed_headers(KEYS[2],'callback',raw,NOW-121))
    with pytest.raises(PaymentError):r.verify_callback(raw+b' ',signed_headers(KEYS[2],'callback',raw,NOW))
    assert b['closing']==100

@pytest.mark.parametrize('fault',['digest','cursor','signature','provider','request_id'])
def test_invalid_statement(fault):
    with pytest.raises(PaymentError):rail(Transport(fault)).statement_batch()

@pytest.mark.parametrize('origin,host,env',[('https://bank.example','bank.example','sandbox'),('https://sandbox.example','sandbox.example','production'),('http://sandbox.example','sandbox.example','sandbox'),('https://sandbox.example@evil.example','sandbox.example','sandbox'),('https://sandbox.example/path','sandbox.example','sandbox')])
def test_no_live_or_arbitrary_origins(origin,host,env):
    with pytest.raises(ValueError):SandboxHTTPS(origin,approved_host=host,ca_file='unused',cert_file='unused',key_file='unused',environment=env)


def test_distinct_keys_required():
    with pytest.raises(ValueError):HttpSandboxRail(PROVIDER,Transport(),request_key=KEYS[0],response_key=KEYS[0],callback_key=KEYS[2],statement_key=KEYS[3],environment='sandbox')


def test_order_key_scope_and_rotation():
    assert order_key(ACCOUNT,'order-001')==order_key(ACCOUNT,'order-001')
    assert order_key(ACCOUNT,'order-001')!=order_key(str(uuid.uuid4()),'order-001')
    assert order_key(ACCOUNT,'order-001')!=order_key(ACCOUNT,'order-002')
    with pytest.raises(PaymentError):order_key(ACCOUNT,'../bad')
    with pytest.raises(PaymentError):merchant(replace(PARTNER,roles=frozenset({'ops'})))
    with pytest.raises(PaymentError):merchant(replace(PARTNER,identity=object()))


def test_partner_projection_and_no_ledger_access():
    iid=str(uuid.uuid4());proc=MagicMock()
    proc.create_invoice.return_value={'id':iid}
    conn=proc._connect.return_value.__enter__.return_value
    conn.execute.return_value.fetchone.return_value={'result':{'id':iid,'merchant_account':ACCOUNT}}
    proc.invoice.return_value={'id':iid,'merchant_account':ACCOUNT,'amount':100,'state':'paid','expires_at':'2026-12-11T00:00:00Z','refunded_total':0,'payer_account':'private','payment_journal':'private'}
    r=PartnerOrders(proc).create(PARTNER,ACCOUNT,'order-001',100,15)
    assert r['state']=='paid' and r['real_money'] is False and 'payer_account' not in r and 'payment_journal' not in r
    assert proc.create_invoice.call_args.args[3]==order_key(ACCOUNT,'order-001')
    proc.pay_invoice.assert_not_called();proc.refund_invoice.assert_not_called()
    conn.execute.return_value.fetchone.return_value=None
    with pytest.raises(PaymentError):PartnerOrders(proc).status(PARTNER,ACCOUNT,'order-001')


def test_ingress_only_imports_evidence():
    from spyderpay_core.postgres.partner_ingestion import CallbackIngress, StatementIngress
    r=rail(Transport());proc=Mock();cb=replace(PARTNER,roles=frozenset({'bank_callback'}));st=replace(PARTNER,roles=frozenset({'bank_statement'}),subject='statement-actor')
    from unittest.mock import patch
    row={**r.statement_batch()['rows'][0],'event_ref':'callback-001'}
    raw=canonical({'provider':PROVIDER,**row});headers=signed_headers(KEYS[2],'callback',raw,NOW)
    with patch('spyderpay_core.postgres.partner_ingestion.Banking') as bank,patch('spyderpay_core.postgres.partner_ingestion.Clearing') as clearing:
        c=CallbackIngress(proc,cb,r,tenant_id=cb.tenant_id,provider_id=PROVIDER)
        c.ingest(raw,headers);c.ingest(raw,headers)
        assert bank.return_value.evidence.call_args_list[0]==bank.return_value.evidence.call_args_list[1]
        assert bank.return_value.settle.call_count==0
        s=StatementIngress(proc,st,r,tenant_id=st.tenant_id,provider_id=PROVIDER)
        assert s.ingest_next()['review_required'] is True
        clearing.return_value.approve.assert_not_called()
        with pytest.raises(PaymentError):CallbackIngress(proc,st,r,tenant_id=st.tenant_id,provider_id=PROVIDER)
        with pytest.raises(PaymentError):StatementIngress(proc,st,r,tenant_id='other-tenant',provider_id=PROVIDER)
