"""Private local issuer tool. Never use real card details. No public OTP endpoint."""
import argparse
import secrets
import tempfile
import uuid
from pathlib import Path
from types import SimpleNamespace
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.postgres.store import Principal


from spyderpay_core.postgres.bank_card_config import local_store


def demo():
    with tempfile.TemporaryDirectory() as d:
        s=BankCards(Path(d)/'cards.sqlite',secrets.token_bytes(32),environment='sandbox')
        p=Principal('demo','tenant-demo','alice',frozenset({'customer'}),SimpleNamespace(issuer='https://id.example.test',subject='demo-alice',sid='demo-session'))
        for fixture in ('virtual-card-alice','virtual-card-bob'):
            s.provision(fixture,p.tenant_id,p.subject)
            c=s.begin(p,str(uuid.uuid4()),fixture=fixture)
            assert s.confirm(p,c['challenge_id'],s.issuer_code(c['challenge_id']))['state']=='verified'
        cards=s.directory(p)['cards']; assert len(cards)==2 and cards[0]['primary']
        s.primary(p,cards[1]['id'])
        c=s.begin(p,str(uuid.uuid4()),card_id=cards[1]['id'],amount=25000,operation_ref=str(uuid.uuid4()))
        result=s.confirm(p,c['challenge_id'],s.issuer_code(c['challenge_id']))
        assert result['state']=='verified' and not result['payment_authority']
        s.revoke(p,cards[1]['id']); assert len(s.directory(p)['cards'])==1 and s.directory(p)['cards'][0]['primary']
        print('PASS: 2 links, primary switch, simulated authentication, revoke; no money moved')


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    sub=parser.add_subparsers(dest='command',required=True)
    sub.add_parser('demo')
    p=sub.add_parser('provision'); p.add_argument('fixture'); p.add_argument('tenant'); p.add_argument('owner')
    p=sub.add_parser('issuer-code'); p.add_argument('challenge_id')
    args=parser.parse_args()
    if args.command=='demo': demo(); return
    s=local_store()
    if args.command=='provision': s.provision(args.fixture,args.tenant,args.owner); print('Fixture assigned')
    else: print(s.issuer_code(args.challenge_id))  # Explicit private terminal; never send to logs.

if __name__=='__main__': main()
