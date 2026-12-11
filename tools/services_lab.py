"""Offline manual and recurring bill payment scenario. No external providers."""
import json
import secrets
import tempfile
import time
from pathlib import Path
from dataclasses import replace
from types import SimpleNamespace
from unittest.mock import patch
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.services import Services
from spyderpay_core.sandbox.payments import Payments
from spyderpay_core.sandbox.autopay import Autopay,DAY
from tools.money_movement_lab import ref


def run():
    with tempfile.TemporaryDirectory(prefix='spider-services-') as tmp:
        root=Path(tmp);cards=BankCards(root/'cards.db',secrets.token_bytes(32),environment='sandbox')
        bank=VirtualBank(root/'bank.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        alice=Principal('demo','tenant-demo','alice',frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject='alice',sid='demo'))
        seller=replace(alice,subject='internet-demo',identity=SimpleNamespace(issuer='https://id.test',subject='internet-demo',sid='shop-demo'),roles=frozenset({'merchant'}))
        cards.provision('virtual-card-alice',alice.tenant_id,alice.subject)
        ch=cards.begin(alice,ref(),fixture='virtual-card-alice');cid=cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))['card_id']
        m=MoneyMovement(cards,bank);s=Services(m);p=Payments(m);a=Autopay(m)
        aid=s.provision(seller,ref(),'internet','alice')['id'];s.bill(seller,aid,ref(),200000);s.save(alice,aid,True)
        before=s.account(alice,aid);i=s.invoice(alice,aid,ref(),100000);q=p.prepare(alice,ref(),i['id'],cid,i['merchant'],i['amount'])
        ch=cards.begin(alice,ref(),card_id=cid,amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']));assert p.execute(alice,q['id'],ch['challenge_id'])['state']=='paid'
        after=s.account(alice,aid);p.refund(seller,i['id'],ref(),20000);refund=s.account(alice,aid)
        o=s.offer(seller,aid,ref(),120000,'daily');first=int(time.time())+120;q=a.prepare(alice,ref(),o['id'],cid,o['merchant'],o['amount'],o['cadence'],first,first+2*DAY,2)
        ch=cards.begin(alice,ref(),card_id=cid,amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']));a.approve(alice,q['id'],ch['challenge_id'])
        with patch('spyderpay_core.sandbox.autopay.time.time',return_value=first):assert a.run_one(q['id'],membership_allowed=True)=='paid'
        with patch('spyderpay_core.sandbox.autopay.time.time',return_value=first+DAY):assert a.run_one(q['id'],membership_allowed=True)=='paused';status=a.status(alice,q['id'])
        end=s.account(alice,aid);audit=bank.audit()
        assert [x['debt'] for x in (before,after,refund,end)]==[200000,100000,120000,0]
        assert sum(audit['balances'].values())==audit['total'] and audit['balances']['virtual-merchant-total']==200000
        return {'scope':'local_virtual_bank_only','debt_initial':before['debt'],'debt_after_manual':after['debt'],'debt_after_refund':refund['debt'],'debt_after_autopay':end['debt'],'mandate_state':status['state'],'mandate_reason':status['reason'],'audit':audit}
if __name__=='__main__':print(json.dumps(run(),indent=2))
