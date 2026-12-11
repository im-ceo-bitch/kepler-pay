"""Run an offline recurring-payment acceptance scenario using a controlled clock."""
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
from spyderpay_core.sandbox.autopay import Autopay, DAY
from tools.money_movement_lab import ref


def run():
    with tempfile.TemporaryDirectory(prefix='spider-autopay-') as tmp:
        root=Path(tmp);cards=BankCards(root/'cards.db',secrets.token_bytes(32),environment='sandbox')
        bank=VirtualBank(root/'bank.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        alice=Principal('demo','tenant-demo','alice',frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject='alice',sid='demo'))
        seller=replace(alice,subject='internet-demo',identity=SimpleNamespace(issuer='https://id.test',subject='internet-demo',sid='shop-demo'),roles=frozenset({'merchant'}))
        cards.provision('virtual-card-alice',alice.tenant_id,alice.subject)
        ch=cards.begin(alice,ref(),fixture='virtual-card-alice');cid=cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))['card_id']
        store=Autopay(MoneyMovement(cards,bank));before=bank.audit()
        o=store.offer(seller,ref(),120000,'weekly');first=int(time.time())+120
        q=store.prepare(alice,ref(),o['id'],cid,o['merchant'],o['amount'],o['cadence'],first,first+30*DAY,3)
        ch=cards.begin(alice,ref(),card_id=cid,amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']));store.approve(alice,q['id'],ch['challenge_id'])
        snapshots=[]
        for i in range(3):
            with patch('spyderpay_core.sandbox.autopay.time.time',return_value=first+i*7*DAY):
                assert store.run_one(q['id'],membership_allowed=True)=='paid'
                assert store.run_one(q['id'],membership_allowed=True)=='not_due'
                snapshots.append(bank.audit())
                status=store.status(alice,q['id']);history=store.history(alice,q['id'])
        assert status['state']=='completed' and status['paid_runs']==3
        for snap in [before,*snapshots]:assert sum(snap['balances'].values())==snap['total']==before['total']
        assert snapshots[-1]['balances']['virtual-alice']==3140000 and snapshots[-1]['balances']['virtual-merchant-total']==360000
        return {'scope':'local_virtual_bank_only','controlled_clock':True,'membership_check':'test_fixture','before':before,'after_runs':snapshots,'mandate':status,'history':history,'external_payment_tested':False}

if __name__=='__main__':print(json.dumps(run(),indent=2))
