"""Private card sandbox configuration (explicit operator opt-in)."""
import os
from pathlib import Path
from spyderpay_core.sandbox.bank_cards import BankCards

def local_store():
    # Explicit operator opt-in. Key provided by secret manager/environment, never ZIP.
    if os.environ.get('SPYDERPAY_CARD_SANDBOX') != 'yes':
        raise ValueError('card_sandbox_not_enabled')
    path = Path(os.environ['SPYDERPAY_CARD_SANDBOX_DB'])
    if not path.is_absolute():
        raise ValueError('absolute_card_sandbox_path_required')
    if (path.resolve().parent / 'RESTORE_DRILL_ONLY').exists():
        raise ValueError('restore_drill_cannot_be_activated')
    return BankCards(path, bytes.fromhex(os.environ['SPYDERPAY_CARD_SANDBOX_KEY_HEX']), environment='sandbox')

