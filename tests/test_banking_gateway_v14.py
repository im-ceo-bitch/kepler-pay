from dataclasses import replace
import secrets
import pytest
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.banking_gateway import BankingGateway, Route, Capability, ACTIVE
from spyderpay_core.postgres.sandbox_rail import SandboxRail
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.dispatch_worker import DispatchWorker
from test_dispatch_v6 import FakeDispatch


def actor(role='bank_ops', tenant='tenant-alpha'):
    return Principal('key-001', tenant, 'actor-001', frozenset({role}))


def rail(tmp_path, name, cls=SandboxRail):
    return cls(tmp_path/(name+'.db'), name, secrets.token_bytes(32), environment='test')


@pytest.fixture
def routes(tmp_path):
    a=rail(tmp_path,'sandbox-test')
    b=rail(tmp_path,'sandbox-other')
    c=rail(tmp_path,'sandbox-tenant-b')
    return [Route('tenant-alpha',a.provider,a,priority=20),
            Route('tenant-alpha',b.provider,b,priority=10,capabilities=frozenset({Capability.DEPOSIT}),max_amount=1000),
            Route('tenant-beta',c.provider,c,priority=1)]


def test_selection_is_deterministic_and_tenant_bound(routes):
    g=BankingGateway(reversed(routes));p=actor()
    assert g.select(p,Capability.DEPOSIT,500)=='sandbox-other'
    assert g.select(p,Capability.DEPOSIT,1001)=='sandbox-test'
    assert g.select(p,Capability.WITHDRAWAL,500)=='sandbox-test'
    assert g.select(p,Capability.DEPOSIT,500,provider_id='sandbox-test')=='sandbox-test'
    assert g.select(actor(tenant='tenant-beta'),Capability.DEPOSIT,500)=='sandbox-tenant-b'
    for name in ('sandbox-tenant-b','sandbox-missing'):
        with pytest.raises(PaymentError,match='gateway_route_unavailable'):
            g.select(p,Capability.DEPOSIT,500,provider_id=name)
    with pytest.raises(PaymentError):g.select(p,Capability.WITHDRAWAL,500,provider_id='sandbox-other')


def test_equal_priority_tie_break(routes):
    g=BankingGateway([routes[0],replace(routes[1],priority=20)])
    assert g.select(actor(),Capability.DEPOSIT,500)=='sandbox-other'


@pytest.mark.parametrize('cap',set(Capability)-ACTIVE)
def test_future_capabilities_not_advertised_as_active(routes,cap):
    with pytest.raises(ValueError):replace(routes[0],capabilities=frozenset({cap}))
    with pytest.raises(PaymentError):BankingGateway(routes).select(actor(),cap,500)


@pytest.mark.parametrize('params',[{'environment':'production'},{'currency':'USD'},{'priority':True},
                                   {'enabled':'false'},{'min_amount':1001,'max_amount':1000},
                                   {'capabilities':frozenset({'deposit'})},{'provider_id':'sandbox-mismatch'}])
def test_bad_policy(routes,params):
    with pytest.raises((ValueError,PaymentError)):replace(routes[0],**params)


@pytest.mark.parametrize('amount',[0,-1,True,1.2,100_000_001])
def test_invalid_amount(routes,amount):
    with pytest.raises(PaymentError):BankingGateway(routes).select(actor(),Capability.DEPOSIT,amount)


def test_production_gate(routes,monkeypatch):
    monkeypatch.setattr('spyderpay_core.release.REAL_MONEY_ENABLED',True)
    with pytest.raises(ValueError):BankingGateway(routes)
    with pytest.raises(ValueError):replace(routes[0])


def test_duplicate_bindings(routes,tmp_path):
    with pytest.raises(ValueError):BankingGateway([routes[0],routes[0]])
    with pytest.raises(ValueError):BankingGateway([routes[0],replace(routes[0],tenant_id='tenant-beta')])
    another=SandboxRail(tmp_path/'second.db',routes[0].provider_id,secrets.token_bytes(32),environment='test')
    with pytest.raises(ValueError):BankingGateway([routes[0],replace(routes[0],tenant_id='tenant-beta',adapter=another)])


@pytest.mark.parametrize('role',['customer','merchant','bank_callback','bank_dispatch','bank_statement'])
def test_selection_roles(routes,role):
    with pytest.raises(PaymentError):BankingGateway(routes).select(actor(role),Capability.DEPOSIT,500)


def test_ingress_role_and_tenant_binding(routes):
    g=BankingGateway(routes)
    assert g.callback_ingress(object(),actor('bank_callback'),'sandbox-test').rail is routes[0].adapter
    assert g.statement_ingress(object(),actor('bank_statement'),'sandbox-test').rail is routes[0].adapter
    for method,role in [(g.callback_ingress,'bank_callback'),(g.statement_ingress,'bank_statement')]:
        with pytest.raises(PaymentError):method(object(),actor('bank_dispatch'),'sandbox-test')
        with pytest.raises(PaymentError):method(object(),actor(role,'tenant-beta'),'sandbox-test')


def test_no_failover_after_claim_and_recovery_of_disabled_route(routes):
    d=FakeDispatch();p=actor('bank_dispatch')
    disabled=replace(routes[0],enabled=False)
    # Alternate provider also supports withdrawals and has better priority.
    alternate=replace(routes[1],capabilities=ACTIVE)
    g=BankingGateway([disabled,alternate]);w=DispatchWorker(d,p,gateway=g)
    assert g.select(actor(),Capability.WITHDRAWAL,500)=='sandbox-other'
    assert w.execute(d.instruction.intent_id)['outcome']=='not_dispatched'
    assert w.recover(d.instruction.intent_id)['observation']=='unknown'
    assert alternate.adapter.statement_batch() is None
    assert disabled.adapter.statement_batch() is None
    with pytest.raises(PaymentError):w.execute(d.instruction.intent_id)


def test_real_local_rail_lost_response_and_evidence(tmp_path):
    class LostRail(SandboxRail):
        def submit(self,instruction):return self.simulate(instruction,lose_response=True)
    a=rail(tmp_path,'sandbox-test',LostRail);d=FakeDispatch();p=actor('bank_dispatch')
    route=Route(p.tenant_id,a.provider,a)
    other=rail(tmp_path,'sandbox-other')
    g=BankingGateway([route,Route(p.tenant_id,other.provider,other,priority=1)])
    w=DispatchWorker(d,p,gateway=g)
    assert w.execute(d.instruction.intent_id)['outcome']=='unknown'
    with pytest.raises(PaymentError):w.execute(d.instruction.intent_id)
    # Restart with same durable provider, now disabled for new dispatch.
    w=DispatchWorker(d,p,gateway=BankingGateway([replace(route,enabled=False)]))
    assert w.recover(d.instruction.intent_id)['observation']=='accepted'
    batch=a.statement_batch();assert len(batch['rows'])==1 and batch['debits']==500
    raw,headers=a.callback(d.instruction.idempotency_reference)
    assert a.verify_callback(raw,headers)['status']=='settled'
    assert other.statement_batch() is None


def test_cross_tenant_dispatch_never_sends(routes):
    d=FakeDispatch();g=BankingGateway(routes)
    w=DispatchWorker(d,actor('bank_dispatch','tenant-beta'),gateway=g)
    assert w.execute(d.instruction.intent_id)['outcome']=='not_dispatched'
    assert w.recover(d.instruction.intent_id)['action']=='manual_review'
    assert routes[0].adapter.statement_batch() is None


def test_create_does_not_select_another_provider(routes,monkeypatch):
    g=BankingGateway(routes);calls=[]
    monkeypatch.setattr('spyderpay_core.postgres.banking.Banking.create',lambda self,*args: calls.append(args) or {'provider':args[3]})
    p=actor()
    assert g.create_intent(object(),p,'account','deposit','sandbox-test',500,'ref-123','consent-001','idem-001')['provider']=='sandbox-test'
    assert len(calls)==1
    with pytest.raises(PaymentError):g.create_intent(object(),p,'account','withdrawal','sandbox-other',500,'ref-123','consent-001','idem-001')
    with pytest.raises(PaymentError):g.create_intent(object(),p,'account','deposit',None,500,'ref-123','consent-001','idem-001')
    assert len(calls)==1
