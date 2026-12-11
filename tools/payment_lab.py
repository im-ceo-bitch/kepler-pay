"""Offline fixture checkout and refund acceptance, never an external payment."""
import json
import secrets
import tempfile
from pathlib import Path
from dataclasses import replace
from types import SimpleNamespace
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.payments import Payments
from tools.money_movement_lab import ref


def run():
    with tempfile.TemporaryDirectory(prefix='spider-payments-') as tmp:
        root=Path(tmp);cards=BankCards(root/'cards.db',secrets.token_bytes(32),environment='sandbox')
        bank=VirtualBank(root/'bank.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        alice=Principal('demo','tenant-demo','alice',frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject='alice',sid='demo'))
        seller=replace(alice,subject='shop',identity=SimpleNamespace(issuer='https://id.test',subject='shop',sid='shop-demo'),roles=frozenset({'merchant'}))
        cards.provision('virtual-card-alice',alice.tenant_id,alice.subject)
        c=cards.begin(alice,ref(),fixture='virtual-card-alice');cid=cards.confirm(alice,c['challenge_id'],cards.issuer_code(c['challenge_id']))['card_id']
        store=Payments(MoneyMovement(cards,bank));before=bank.audit()
        i=store.create(seller,ref(),150000);q=store.prepare(alice,ref(),i['id'],cid,i['merchant'],i['amount'])
        ch=cards.begin(alice,ref(),card_id=cid,amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))
        paid=store.execute(alice,q['id'],ch['challenge_id']);assert paid['state']=='paid'
        assert store.execute(alice,q['id'],ch['challenge_id'])==paid
        after_pay=bank.audit();assert after_pay['balances']['virtual-merchant-total']==150000
        r=store.refund(seller,i['id'],ref(),50000);after_partial=bank.audit();assert after_partial['balances']['virtual-merchant-total']==100000
        store.refund(seller,i['id'],ref(),100000);after_full=bank.audit();assert after_full['balances']['virtual-alice']==3500000
        for snap in (before,after_pay,after_partial,after_full):assert sum(snap['balances'].values())==snap['total']==before['total']
        return {'scope':'local_virtual_bank_only','before':before,'after_payment':after_pay,'after_partial_refund':after_partial,'after_full_refund':after_full,'receipt':store.receipt(alice,q['id']),'external_payment_tested':False}

if __name__=='__main__':print(json.dumps(run(),indent=2))
