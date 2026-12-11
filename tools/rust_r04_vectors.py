"""Execute the original local Python scenarios; export only normalized results."""
import json
from tools.autopay_lab import run as autopay
from tools.services_lab import run as services
from tools.business_lab import run as business
from tools.rust_r03_vectors import normalized


def run():
    a, s, b = autopay(), services(), business()
    return {
        'autopay': {'balances': [normalized(x) for x in a['after_runs']],
                    'state': a['mandate']['state'], 'paid_runs': a['mandate']['paid_runs']},
        'services': {'debts': [s[k] for k in ('debt_initial', 'debt_after_manual', 'debt_after_refund', 'debt_after_autopay')],
                     'state': s['mandate_state'], 'reason': s['mandate_reason'], 'balances': normalized(s['audit'])},
        'business': {'report': {k: b['report'][k] for k in ('gross', 'refunded', 'net')},
                     'event_types': b['event_types'], 'balances': normalized(b['audit'])},
    }


if __name__ == '__main__':
    print(json.dumps(run(), indent=2, sort_keys=True))
