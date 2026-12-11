import os
from pathlib import Path
import secrets
from concurrent.futures import ThreadPoolExecutor
import pytest
from spyderpay_core.ledger import PaymentError
from test_money_movement_v17 import lab, prepare, challenge, user
from tools.sandbox_recovery import backup,restore
from spyderpay_core.postgres.virtual_bank import TOTAL
from spyderpay_core.postgres.bank_card_config import local_store
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.postgres.virtual_bank import VirtualBank

@pytest.fixture
def snapshot(lab,tmp_path):
    m,*_=lab
    q=prepare(lab);c=challenge(m,q)
    assert m.execute(user(),q['id'],c)['state']=='settled'
    m.bank.risk_control('pause',ticket='DRILL-1')
    os.chmod(m.bank.path,0o600)
    tmp_path.chmod(0o700)
    key=secrets.token_bytes(32)
    source=tmp_path/'backup';dest=tmp_path/'restored'
    result=backup(m,source,key,offline=True)
    return m,source,dest,key,result['manifest_sha256'],q,c

def test_restore_preserves_money_and_idempotency(snapshot):
    m,s,d,k,h,q,c=snapshot
    before=m.bank.audit();r=restore(s,d,k,m.cards.key,m.bank.key,h)
    assert r['audit']==before and r['risk']['paused'] and not r['activation_allowed']
    restored=MoneyMovement(BankCards(d/'cards.db',m.cards.key,environment='sandbox'),VirtualBank(d/'bank.db',m.bank.provider,m.bank.key,environment='sandbox'))
    assert restored.status(user(),q['id'])==m.status(user(),q['id'])
    assert restored.execute(user(),q['id'],c)['state']=='settled'
    assert restored.bank.audit()==before and sum(before['balances'].values())==TOTAL
    assert (d/'RESTORE_DRILL_ONLY').is_file()
    assert m.bank.audit()==before

@pytest.mark.parametrize('fault',['file','manifest','signature','anchor','card_key','bank_key','extra','permission'])
def test_reject_restore(snapshot,fault):
    m,s,d,k,h,*_=snapshot;ck=m.cards.key;bk=m.bank.key
    if fault=='file':
        with (s/'bank.db').open('ab') as f:f.write(b'bad')
    elif fault=='manifest':(s/'manifest.json').write_bytes(b'{}')
    elif fault=='signature':(s/'manifest.hmac').write_text('0'*64)
    elif fault=='anchor':h='0'*64
    elif fault=='card_key':ck=secrets.token_bytes(32)
    elif fault=='bank_key':bk=secrets.token_bytes(32)
    elif fault=='extra':(s/'extra').touch()
    elif fault=='permission':(s/'bank.db').chmod(0o644)
    with pytest.raises((ValueError, PaymentError)):
        restore(s,d,k,ck,bk,h)
    assert not d.exists()
    assert m.bank.audit()['balances']['virtual-alice']==3399500


def test_no_overwrite(snapshot):
    m,s,d,k,h,*_=snapshot;d.mkdir();(d/'keep').write_text('keep')
    with pytest.raises(FileExistsError):restore(s,d,k,m.cards.key,m.bank.key,h)
    assert (d/'keep').read_text()=='keep'


def test_no_backup_without_pause_or_confirmation(lab,tmp_path):
    m,*_=lab;tmp_path.chmod(0o700);os.chmod(m.bank.path,0o600)
    d=tmp_path/'backup';k=secrets.token_bytes(32)
    with pytest.raises(ValueError,match='offline'):backup(m,d,k)
    with pytest.raises(ValueError,match='pause'):backup(m,d,k,offline=True)
    assert not d.exists()


def test_no_reuse_of_backup_key(lab,tmp_path):
    m,*_=lab
    with pytest.raises(ValueError,match='separate_backup'):backup(m,tmp_path/'backup',m.bank.key,offline=True)


def test_drill_blocked_in_runtime(snapshot,monkeypatch):
    m,s,d,k,h,*_=snapshot;restore(s,d,k,m.cards.key,m.bank.key,h)
    monkeypatch.setenv('SPYDERPAY_CARD_SANDBOX','yes');monkeypatch.setenv('SPYDERPAY_CARD_SANDBOX_DB',str(d/'cards.db'));monkeypatch.setenv('SPYDERPAY_CARD_SANDBOX_KEY_HEX',m.cards.key.hex())
    with pytest.raises(ValueError,match='restore_drill'):local_store()


def test_concurrent_replay_after_restore(snapshot):
    m,s,d,k,h,q,c=snapshot;restore(s,d,k,m.cards.key,m.bank.key,h)
    restored=MoneyMovement(BankCards(d/'cards.db',m.cards.key,environment='sandbox'),VirtualBank(d/'bank.db',m.bank.provider,m.bank.key,environment='sandbox'))
    before=restored.bank.audit()
    with ThreadPoolExecutor(8) as pool:
        result=list(pool.map(lambda _:restored.execute(user(),q['id'],c),range(32)))
    assert all(x['state']=='settled' for x in result) and restored.bank.audit()==before


def test_foundation_acceptance():
    from tools.foundation_lab import run
    r=run();assert set(r['checks'].values())=={'passed'}
    assert r['recovery_concurrency']['requests']==64
    assert r['recovery_concurrency']['unique_transfers']==4
    assert not r['commercial_production_approved']
