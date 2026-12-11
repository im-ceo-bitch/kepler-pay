"""Reproduce normalized R03 financial vectors using the existing Python sandbox.
Only synthetic fixture IDs and balances are exported. No OTP, tokens or UUIDs.
"""
import json
from tools.money_movement_lab import run as movement
from tools.payment_lab import run as payment


def normalized(snapshot):
    balances = dict(snapshot['balances'])
    balances['virtual-merchant'] = balances.pop('virtual-merchant-total', 0)
    balances.setdefault('virtual-p2p-fees', 0)
    return balances


def run():
    m, p = movement(), payment()
    return {
        'transfer': {k: m['transfer'][k] for k in ('amount', 'fee', 'total', 'state')},
        'after_transfer': normalized(m['after']),
        'after_payment': normalized(p['after_payment']),
        'after_partial_refund': normalized(p['after_partial_refund']),
        'after_full_refund': normalized(p['after_full_refund']),
        'receipt_fiscal': p['receipt']['fiscal'],
        'refunded_total': p['receipt']['refunded_total'],
    }


if __name__ == '__main__':
    print(json.dumps(run(), indent=2, sort_keys=True))
