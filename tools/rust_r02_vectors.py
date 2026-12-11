"""Generate deterministic R02 comparison vector from the Python reference.
No network, production, secrets or persistent data. UUIDs are synthetic.
"""
import json
from tempfile import TemporaryDirectory
from pathlib import Path
from spyderpay_core.ledger import Ledger
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.postgres.rail_contract import RailInstruction


def run():
    wallet=Ledger()
    alice=wallet.create_account('Alice','customer','create-alice-001')['id']
    bob=wallet.create_account('Bob','customer','create-bob-0001')['id']
    merchant=wallet.create_account('Merchant','merchant','create-merchant')['id']
    wallet.sandbox_credit(alice,3_500_000,'fund-alice-0001')
    wallet.sandbox_credit(bob,1_500_000,'fund-bob-000001')
    cmds=[]
    for amount,k in [(100_000,'wallet-demo-001'),(100_000,'wallet-demo-001'),(25_000,'wallet-demo-002')]:
        wallet.transfer(alice,bob,amount,k)
        cmds.append({'command':{'type':'wallet_transfer','actor':'virtual-alice','key':k,'source':'wallet-alice','target':'wallet-bob','amount':amount},'expected':'settled'})
    wallet_result={name:wallet.account(aid)['balance'] for name,aid in [('wallet-alice',alice),('wallet-bob',bob),('wallet-merchant',merchant),('wallet-clearing','sandbox:clearing')]}
    with TemporaryDirectory() as tmp:
        bank=VirtualBank(Path(tmp)/'virtual.db','sandbox-virtual',b'x'*32,environment='test')
        for n,direction,amount,beneficiary in [(1,'deposit',50_000,'virtual-card-alice'),(2,'withdrawal',25_000,'virtual-card-bob'),(1,'deposit',50_000,'virtual-card-alice'),(3,'deposit',4_000_000,'virtual-card-alice')]:
            i=RailInstruction(f'00000000-0000-4000-8000-{n:012d}',bank.provider,direction,amount,beneficiary)
            bank.submit(i)
            raw,headers=bank.callback(i.idempotency_reference)
            ev=bank.verify_callback(raw,headers)
            cmds.append({'command':{'type':'bank','instruction':{'tenant':'tenant-rust-lab','provider':bank.provider,'reference':i.idempotency_reference,'direction':direction,'amount':amount,'beneficiary':beneficiary}},'expected':ev['status']})
        bank_result=bank.audit()['balances']
    return {'operations':cmds,'wallet':wallet_result,'bank':bank_result}

if __name__=='__main__':
    print(json.dumps(run(),indent=2,sort_keys=True))
