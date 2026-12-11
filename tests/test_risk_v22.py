from concurrent.futures import ThreadPoolExecutor
import time
import pytest
from test_money_movement_v17 import lab,user,ref,prepare,challenge
from test_payments_v18 import setup,seller
from test_autopay_v19 import prepare as mandate,approve,at
from test_sandbox_v15 import instruction
from spyderpay_core.ledger import PaymentError
from spyderpay_core.postgres.virtual_bank import VirtualBank,TOTAL
from spyderpay_core.sandbox import risk


def execute(lab,amount):
    m=lab[0];q=prepare(lab,amount);return m.execute(user(),q['id'],challenge(m,q))


def pay(lab,amount):
    s,i,q,c=setup(lab,amount);return s.execute(user(),q['id'],c)


def test_cross_channel_volume(lab):
    assert execute(lab,1_000_000)['state']=='settled'
    assert pay(lab,1_000_000)['state']=='paid'
    assert pay(lab,1_000_000)['reason']=='risk_daily_volume'
    assert lab[0].bank.audit()['total']==TOTAL


def test_deposit_shares_limit(lab):
    bank=lab[0].bank;i=instruction(bank,amount=2_000_000);bank.submit(i)
    assert bank.statement_batch()['rows'][0]['status']=='settled'
    assert execute(lab,1_000_000)['reason']=='risk_daily_volume'


def test_freeze_restart_and_resume(lab):
    bank=lab[0].bank;bank.risk_control('freeze','virtual-card-alice','CASE-1')
    reopened=VirtualBank(bank.path,bank.provider,bank.key,environment='sandbox')
    assert reopened.risk_status()['frozen']==['virtual-card-alice']
    assert execute(lab,100)['reason']=='risk_card_frozen'
    assert pay(lab,100)['reason']=='risk_card_frozen'
    reopened.risk_control('unfreeze','virtual-card-alice','CASE-2')
    assert execute(lab,100)['state']=='settled'


def test_global_pause_bank_and_refund(lab):
    bank=lab[0].bank;s,i,q,c=setup(lab,100);s.execute(user(),q['id'],c)
    bank.risk_control('pause',ticket='CASE-1')
    assert pay(lab,100)['reason']=='risk_global_pause'
    x=instruction(bank,'withdrawal',100);bank.submit(x)
    assert bank.statement_batch()['rows'][0]['status']=='failed'
    with pytest.raises(PaymentError,match='risk_global_pause'):s.refund(seller(),i['id'],ref(),100)
    assert s.receipt(user(),q['id'])['amount']==100
    bank.risk_control('resume',ticket='CASE-2');bank.submit(x)
    assert bank.statement_batch()['rows'][0]['status']=='failed'
    assert s.refund(seller(),i['id'],ref(),100)['state']=='refunded'


@pytest.mark.parametrize('action,fixture,reason',[('pause','','risk_global_pause'),('freeze','virtual-card-alice','risk_card_frozen')])
def test_autopay_risk_pause(lab,monkeypatch,action,fixture,reason):
    s,o,q=mandate(lab);q,_=approve(lab,s,q);lab[0].bank.risk_control(action,fixture,'CASE-1');at(monkeypatch,q['first_due'])
    assert s.run_one(q['id'],membership_allowed=True)=='paused'
    assert s.status(user(),q['id'])['reason']==reason
    assert lab[0].bank.account('virtual-alice')['balance']==3_500_000


def test_velocity_and_rolling_window(lab,monkeypatch):
    bank=lab[0].bank;now=int(time.time())
    for _ in range(20):bank.submit(instruction(bank,amount=1))
    assert execute(lab,100)['reason']=='risk_daily_count'
    at(monkeypatch,now+86401)
    assert execute(lab,100)['state']=='settled'


@pytest.mark.parametrize('sql',["UPDATE virtual_risk_log SET decision='changed'",'DELETE FROM virtual_risk_log','UPDATE virtual_risk_head SET seq=0','UPDATE virtual_risk_log SET channel=\'resume\''])
def test_tamper_fails_closed(lab,sql):
    bank=lab[0].bank;bank.risk_control('pause',ticket='CASE-1')
    with bank._tx() as db:db.execute(sql)
    with pytest.raises(PaymentError,match='risk_journal_integrity'):bank.audit()
    with pytest.raises(PaymentError,match='risk_journal_integrity'):execute(lab,100)
    assert bank.account('virtual-alice')['balance']==3_500_000


def test_concurrent_different_channels(lab):
    bank=lab[0].bank;bank.submit(instruction(bank,amount=2_000_000))
    m=lab[0];q=prepare(lab,600_000);ch=challenge(m,q);s,i,p,c=setup(lab,600_000)
    with ThreadPoolExecutor(2) as ex:
        a=ex.submit(m.execute,user(),q['id'],ch);b=ex.submit(s.execute,user(),p['id'],c)
        results=[a.result(),b.result()]
    assert sum(r['state'] in ('settled','paid') for r in results)==1
    assert sum(r['reason']=='risk_daily_volume' for r in results)==1
    assert sum(bank.audit()['balances'].values())==TOTAL


def test_idempotent_does_not_add_event(lab):
    m=lab[0];q=prepare(lab);ch=challenge(m,q);m.execute(user(),q['id'],ch)
    before=m.bank.risk_status();m.execute(user(),q['id'],ch);assert m.bank.risk_status()==before


@pytest.mark.parametrize('action,fixture,ticket',[('unknown','','X'),('freeze','unknown','X'),('pause','virtual-card-alice','X'),('resume','',''),('pause','','bad ticket')])
def test_bad_control(lab,action,fixture,ticket):
    with pytest.raises(ValueError):lab[0].bank.risk_control(action,fixture,ticket)
    assert lab[0].bank.risk_status()['sequence']==0


def test_frozen_card_accepts_incoming_but_blocks_bank_debit(lab):
    bank=lab[0].bank;bank.risk_control('freeze','virtual-card-alice','CASE-1')
    bank.submit(instruction(bank,amount=100))
    bank.submit(instruction(bank,'withdrawal',100))
    assert [r['status'] for r in bank.statement_batch()['rows']]==['failed','settled']
    assert bank.account('virtual-alice')['balance']==3_500_100


def test_migrate_old_card_history(lab):
    bank=lab[0].bank;assert execute(lab,1_000_000)['state']=='settled'
    # Emulate v21 schema before first risk migration, preserving settlements.
    with bank._tx() as db:
        db.execute('DROP TABLE virtual_risk_log');db.execute('DROP TABLE virtual_risk_head')
    reopened=VirtualBank(bank.path,bank.provider,bank.key,environment='sandbox')
    assert reopened.risk_status()['sequence']==0
    assert pay(lab,1_000_000)['state']=='paid'
    assert pay(lab,1_000_000)['reason']=='risk_daily_volume'
