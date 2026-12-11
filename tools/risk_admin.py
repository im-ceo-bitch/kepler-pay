"""Local private sandbox operator CLI. Requires trusted OS account, not HTTP."""
import argparse
import json
import os
from spyderpay_core import release
from spyderpay_core.postgres.bank_card_config import local_store
from spyderpay_core.postgres.money_movement_config import local_movement


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action',choices=['status','pause','resume','freeze','unfreeze'])
    parser.add_argument('--fixture',default='')
    parser.add_argument('--ticket',default='')
    args=parser.parse_args()
    if release.REAL_MONEY_ENABLED or os.getenv('SPYDERPAY_ENV')!='prelicense' or os.getenv('SPYDERPAY_HARDENED')=='yes':
        raise SystemExit('risk_admin_requires_private_sandbox')
    if args.action=='status' and (args.fixture or args.ticket):parser.error('status takes no additional arguments')
    bank=local_movement(local_store()).bank
    result=bank.risk_status() if args.action=='status' else bank.risk_control(args.action,args.fixture,args.ticket)
    print(json.dumps(result,sort_keys=True))


if __name__=='__main__':main()
