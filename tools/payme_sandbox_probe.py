"""Opt-in external probe. Run only with publicly documented test cards."""
import argparse
import json
import uuid
from spyderpay_core.sandbox.payme import PaymeSandboxProbe, ProbeError


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--external-sandbox', action='store_true', required=True)
    parser.add_argument('operation', choices=('create', 'status'))
    parser.add_argument('--order-id')
    args = parser.parse_args()
    if args.operation == 'create' and args.order_id or args.operation == 'status' and not args.order_id:
        parser.error('create generates a new reference; status requires --order-id')
    probe = PaymeSandboxProbe(environment='sandbox')
    order_id = args.order_id or 'spyder-sandbox-' + uuid.uuid4().hex
    print('sandbox order:', order_id, flush=True)
    try:
        result = probe.create_checkout(order_id) if args.operation == 'create' else probe.status(order_id)
    except ProbeError as exc:
        print('Unconfirmed:', str(exc), '; use status with the existing reference, do not retry creation.')
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
