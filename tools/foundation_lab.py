"""Bounded offline acceptance. No network or external accounts; not a load certification."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import secrets
import tempfile
import time
from types import SimpleNamespace
from spyderpay_core import release
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank, TOTAL
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from tools import money_movement_lab, payment_lab, autopay_lab, services_lab, business_lab
from tools.sandbox_recovery import backup,restore


def recovery_load():
    with tempfile.TemporaryDirectory(prefix='spider-foundation-') as tmp:
        root=Path(tmp);cards=BankCards(root/'cards.db',secrets.token_bytes(32),environment='sandbox')
        bank_path=root/'bank.db';bank_path.touch(mode=0o600)
        bank=VirtualBank(bank_path,'sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        def user(name):return Principal('demo','tenant-demo',name,frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject=name,sid='demo'))
        alice,bob=user('alice'),user('bob');ids=[]
        ref=money_movement_lab.ref
        for p,fixture in ((alice,'virtual-card-alice'),(bob,'virtual-card-bob')):
            cards.provision(fixture,p.tenant_id,p.subject);ch=cards.begin(p,ref(),fixture=fixture);ids.append(cards.confirm(p,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))['card_id'])
        m=MoneyMovement(cards,bank);ops=[]
        for _ in range(4):
            q=m.prepare(alice,ref(),*ids,10000)
            ch=cards.begin(alice,ref(),card_id=ids[0],amount=q['total'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']));ops.append((q['id'],ch['challenge_id']))
        def execute(op):
            start=time.perf_counter();r=m.execute(alice,*op)
            return r['state'],(time.perf_counter()-start)*1000
        start=time.perf_counter()
        with ThreadPoolExecutor(8) as pool: results=list(pool.map(execute,ops*16))
        duration=time.perf_counter()-start
        audit=bank.audit()
        assert all(state=='settled' for state,_ in results) and audit['p2p_events']==4 and sum(audit['balances'].values())==TOTAL
        assert audit['balances']['virtual-alice']==3459800 and audit['balances']['virtual-bob']==1540000 and audit['balances']['virtual-p2p-fees']==200
        bank.risk_control('pause',ticket='DRILL-2026')
        k=secrets.token_bytes(32);snapshot=backup(m,root/'snapshot',k,offline=True)
        drill=restore(root/'snapshot',root/'drill',k,cards.key,bank.key,snapshot['manifest_sha256'])
        assert drill['audit']==audit and drill['risk']['paused'] and not drill['activation_allowed']
        timings=sorted(t for _,t in results)
        return {'requests':len(results),'unique_transfers':len(ops),'workers':8,'duration_seconds':round(duration,3),'p95_ms':round(timings[(95*len(timings)+99)//100-1],2),'audit':audit,'restored_audit':drill['audit'],'restored_paused':True}


def run():
    if release.REAL_MONEY_ENABLED:raise ValueError('sandbox_only')
    checks={}
    for name,lab in [('movement',money_movement_lab),('payment',payment_lab),('autopay',autopay_lab),('services',services_lab),('business',business_lab)]:
        lab.run();checks[name]='passed'
    return {'version':release.VERSION,'scope':'isolated_local_fixture_databases','checks':checks,'recovery_concurrency':recovery_load(),'real_money':False,'postgres_tested':False,'external_banks_tested':False,'commercial_production_approved':False}

if __name__=='__main__':print(json.dumps(run(),sort_keys=True,indent=2))
