"""Self-contained, offline bank-side acceptance run (not a PostgreSQL test)."""
import json
import secrets
from tempfile import TemporaryDirectory
from pathlib import Path
import uuid
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.postgres.rail_contract import RailInstruction
from spyderpay_core.postgres.partner_reconciliation import reconcile


def run():
    with TemporaryDirectory(prefix='spyder-virtual-bank-') as tmp:
        path = Path(tmp) / 'bank.db'
        key = secrets.token_bytes(32)
        bank = VirtualBank(path, 'sandbox-virtual', key, environment='test')
        before = bank.audit()
        results = []
        scenarios = [('deposit', 50_000, 'virtual-card-alice', 'settled', False),
                     ('withdrawal', 25_000, 'virtual-card-bob', 'settled', True),
                     ('deposit', 4_000_000, 'virtual-card-alice', 'failed', False)]
        for direction, amount, beneficiary, expected, lose in scenarios:
            i = RailInstruction(str(uuid.uuid4()), bank.provider, direction, amount, beneficiary)
            try:
                bank.simulate(i, lose_response=lose)
            except TimeoutError:
                if not lose or bank.lookup(i.idempotency_reference).state != 'accepted':
                    raise RuntimeError('recovery_failed') from None
            bank.submit(i)  # deliberate emulator-only duplicate delivery test, NOT worker retry policy
            raw, headers = bank.callback(i.idempotency_reference)
            ev = bank.verify_callback(raw, headers)
            if ev['status'] != expected:
                raise RuntimeError('unexpected_outcome')
            results.append({**{k: ev[k] for k in ('provider_ref', 'direction', 'amount', 'beneficiary_ref')}, 'state': expected})
        bank = VirtualBank(path, 'sandbox-virtual', key, environment='test')
        batch = bank.statement_batch()
        report = reconcile(bank.provider, 0, [batch], results)
        after = bank.audit()
        if not report['balanced'] or after['events'] != len(scenarios) or before['total'] != after['total']:
            raise RuntimeError('reconciliation_failed')
        return {'scope': 'local_bank_only', 'before': before, 'after': after,
                'scenarios': results, 'reconciliation': report}


if __name__ == '__main__':
    print(json.dumps(run(), indent=2))
