"""Offline B2B order -> card payment -> refund -> event stream + report."""
import json
import secrets
import tempfile
from pathlib import Path
from dataclasses import replace
from types import SimpleNamespace
from spyderpay_core.postgres.store import Principal
from spyderpay_core.postgres.virtual_bank import VirtualBank,TOTAL
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.business import Business
from tools.money_movement_lab import ref

def run():
    with tempfile.TemporaryDirectory(prefix='spider-business-') as tmp:
        root=Path(tmp);cards=BankCards(root/'cards.db',secrets.token_bytes(32),environment='sandbox');bank=VirtualBank(root/'bank.db','sandbox-virtual',secrets.token_bytes(32),environment='sandbox')
        alice=Principal('demo','tenant-demo','alice',frozenset({'customer'}),SimpleNamespace(issuer='https://id.test',subject='alice',sid='demo'))
        seller=replace(alice,subject='demo-shop',identity=SimpleNamespace(issuer='https://id.test',subject='demo-shop',sid='shop'),roles=frozenset({'merchant'}))
        partner=replace(seller,subject='demo-partner',identity=None,roles=frozenset({'merchant_partner'}))
        cards.provision('virtual-card-alice',alice.tenant_id,alice.subject);ch=cards.begin(alice,ref(),fixture='virtual-card-alice');cid=cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']))['card_id']
        m=MoneyMovement(cards,bank);b=Business(m);b.profile(seller,'Test Business');sid=b.create_store(seller,ref(),'Test site')['id'];did=b.create_desk(seller,sid,ref(),'Web desk')['id'];b.grant(seller,did,partner.subject,True)
        o=b.order(partner,did,'demo-order-001',250000,partner=True);i=b.pay.preview(alice,o['invoice_id']);q=b.pay.prepare(alice,ref(),i['id'],cid,i['merchant'],i['amount']);ch=cards.begin(alice,ref(),card_id=cid,amount=q['amount'],operation_ref=q['id']);cards.confirm(alice,ch['challenge_id'],cards.issuer_code(ch['challenge_id']));assert b.pay.execute(alice,q['id'],ch['challenge_id'])['state']=='paid'
        b.pay.refund(seller,i['id'],ref(),50000);report=b.report(seller,did);events=b.events(partner,did,partner=True)['events'];audit=bank.audit()
        assert (report['gross'],report['refunded'],report['net'])==(250000,50000,200000) and audit['total']==TOTAL and audit['balances']['virtual-merchant-total']==200000
        return {'scope':'local_virtual_bank_only','report':report,'event_types':[e['kind'] for e in events],'audit':audit}
if __name__=='__main__':print(json.dumps(run(),indent=2))
