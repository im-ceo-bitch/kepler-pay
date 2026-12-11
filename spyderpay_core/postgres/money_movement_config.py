"""Single-node, private sandbox only. No live credentials or external API."""
import os
import stat
from pathlib import Path
from .virtual_bank import VirtualBank
from spyderpay_core.sandbox.money_movement import MoneyMovement


def local_movement(cards):
    if cards is None or os.getenv('SPYDERPAY_MOVEMENT_SANDBOX') != 'yes':
        raise ValueError('movement_requires_card_sandbox')
    path=Path(os.environ['SPYDERPAY_VIRTUAL_BANK_DB'])
    if not path.is_absolute() or path.resolve()==cards.path.resolve() or not path.parent.is_dir():
        raise ValueError('invalid_virtual_bank_path')
    if (path.resolve().parent / 'RESTORE_DRILL_ONLY').exists():
        raise ValueError('restore_drill_cannot_be_activated')
    fd=os.open(path,os.O_CREAT|os.O_RDWR|os.O_NOFOLLOW,0o600)
    try:
        info=os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077 or info.st_nlink!=1:
            raise ValueError('virtual_bank_requires_private_file')
    finally:os.close(fd)
    bank=VirtualBank(path,os.environ['SPYDERPAY_VIRTUAL_BANK_PROVIDER'],bytes.fromhex(os.environ['SPYDERPAY_VIRTUAL_BANK_KEY_HEX']),environment='sandbox')
    return MoneyMovement(cards,bank)
