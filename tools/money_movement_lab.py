"""Offline acceptance: actual synthetic card-to-card movement, not PG settlement."""
import json
import secrets
import tempfile
import uuid
from pathlib import Path
from types import SimpleNamespace
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.funding_requests import FundingRequests


def ref():return str(uuid.uuid4())

def run():
    with tempfile.TemporaryDirectory(prefix='spider-movement-') as tmp:
        path=Path(tmp);cards=BankCards(path/'cards.db',secrets.token_bytes(32),environment='sandbox')
        bank=VirtualBank(path/'bank.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        def user(name):return Principal('demo','tenant-demo',name,frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject=name,sid='demo'))
        alice,bob=user('alice'),user('bob')
        ids=[]
        for p,fixture in [(alice,'virtual-card-alice'),(bob,'virtual-card-bob')]:
            cards.provision(fixture,p.tenant_id,p.subject);c=cards.begin(p,ref(),fixture=fixture)
            ids.append(cards.confirm(p,c['challenge_id'],cards.issuer_code(c['challenge_id']))['card_id'])
        m=MoneyMovement(cards,bank);before=bank.audit()
        q=m.prepare(alice,ref(),*ids,100000)
        c=cards.begin(alice,ref(),card_id=ids[0],amount=q['total'],operation_ref=q['id'])
        cards.confirm(alice,c['challenge_id'],cards.issuer_code(c['challenge_id']))
        r=m.execute(alice,q['id'],c['challenge_id']);assert r['state']=='settled'
        assert m.execute(alice,q['id'],c['challenge_id'])==r
        f=FundingRequests(m);q=f.prepare(alice,ref(),ids[0],ref(),'deposit',25000)
        c=cards.begin(alice,ref(),card_id=ids[0],amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,c['challenge_id'],cards.issuer_code(c['challenge_id']))
        funding=f.confirm(alice,q['id'],c['challenge_id']);assert funding['state']=='confirmed' and not funding['payment_authority']
        after=bank.audit();assert sum(after['balances'].values())==before['total'] and after['p2p_events']==1
        return {'scope':'local_virtual_bank_only','before':before,'after':after,'transfer':r,'funding_request':funding,'postgres_settlement_tested':False}

if __name__=='__main__':print(json.dumps(run(),indent=2))
