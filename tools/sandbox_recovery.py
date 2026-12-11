"""Private OFFLINE two-database backup and isolated restore drill.
Never restores an active instance or PostgreSQL. Keep plaintext snapshots on an
encrypted, access-controlled volume. Keys are external to the snapshot.
"""
import argparse
import hashlib
import hmac
import json
import os
from pathlib import Path
import shutil
import sqlite3
import stat
import time
from spyderpay_core import release
from spyderpay_core.postgres.virtual_bank import VirtualBank
from spyderpay_core.sandbox.bank_cards import BankCards
from spyderpay_core.sandbox.money_movement import MoneyMovement
from spyderpay_core.sandbox import risk

FILES = ('cards.db', 'bank.db')


def canonical(obj):
    return json.dumps(obj, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def digest(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f, 'sha256').hexdigest()


def sign(key, raw):
    if type(key) is not bytes or len(key) < 32:
        raise ValueError('backup_key_required')
    return hmac.new(key, b'spyderpay-offline-backup-v1\0'+raw, hashlib.sha256).hexdigest()


def private_file(path):
    s=path.lstat()
    if not stat.S_ISREG(s.st_mode) or s.st_mode & 0o077 or s.st_nlink != 1:
        raise ValueError('private_regular_file_required')


def private_dir(path):
    s=path.lstat()
    if not stat.S_ISDIR(s.st_mode) or s.st_mode & 0o077:
        raise ValueError('private_directory_required')


def check_db(db):
    if db.execute('PRAGMA integrity_check').fetchall() != [('ok',)] or db.execute('PRAGMA foreign_key_check').fetchone():
        raise ValueError('sqlite_integrity_failed')


def read_db(path):
    return sqlite3.connect(path.resolve().as_uri()+'?mode=ro', uri=True, timeout=5)


def copy_sqlite(source, target):
    private_file(source)
    fd=os.open(target, os.O_CREAT|os.O_EXCL|os.O_WRONLY|os.O_NOFOLLOW, 0o600)
    os.close(fd)
    from contextlib import closing
    with closing(read_db(source)) as src, closing(sqlite3.connect(target)) as dst:
        src.backup(dst)
        check_db(dst)
        dst.commit()
    with target.open('rb') as f: os.fsync(f.fileno())


def write_private(path, data):
    fd=os.open(path, os.O_CREAT|os.O_EXCL|os.O_WRONLY|os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, 'wb') as f:
        f.write(data); f.flush(); os.fsync(f.fileno())


def sync_dir(path):
    fd=os.open(path, os.O_RDONLY|os.O_DIRECTORY)
    try: os.fsync(fd)
    finally: os.close(fd)


def new_dir(path):
    path=Path(path)
    # No reuse, overwrite, symlink or creation inside a public parent.
    private_dir(path.parent)
    path.mkdir(mode=0o700)
    return path


def backup(movement, destination, key, *, offline=False):
    if offline is not True or release.REAL_MONEY_ENABLED:
        raise ValueError('offline_sandbox_confirmation_required')
    sign(key,b'')
    if key in (movement.cards.key,movement.bank.key): raise ValueError('separate_backup_key_required')
    destination=new_dir(destination)
    try:
        # Existing order: cards, then bank. Reserved locks exclude concurrent
        # writers during both copies; no cross-store online recovery claim.
        with movement.cards.tx(), movement.bank._tx() as db:
            movement._binding(db)
            state=risk.verify(db,movement.bank.key)
            if not state['paused']: raise ValueError('pause_bank_before_backup')
            copy_sqlite(movement.cards.path,destination/FILES[0])
            copy_sqlite(movement.bank.path,destination/FILES[1])
        manifest={'format':1,'scope':'offline_virtual_bank_only','version':release.VERSION,
                  'created':int(time.time()),'provider':movement.bank.provider,
                  'original_card_path':str(movement.cards.path.resolve()),
                  'risk_sequence':state['sequence'],
                  'files':{n:digest(destination/n) for n in FILES}}
        raw=canonical(manifest)
        write_private(destination/'manifest.json',raw)
        write_private(destination/'manifest.hmac',sign(key,raw).encode('ascii'))
        sync_dir(destination);sync_dir(destination.parent)
        return {'manifest_sha256':hashlib.sha256(raw).hexdigest(),'risk_sequence':state['sequence'],'real_money':False}
    except BaseException:
        shutil.rmtree(destination)
        raise


def restore(source,destination,key,card_key,bank_key,expected_digest):
    """Verify authenticated snapshot and drill only. No activation/rollback API."""
    if release.REAL_MONEY_ENABLED: raise ValueError('sandbox_only')
    if key in (card_key,bank_key): raise ValueError('separate_backup_key_required')
    source=Path(source);private_dir(source)
    if set(p.name for p in source.iterdir()) != set(FILES)|{'manifest.json','manifest.hmac'}:
        raise ValueError('unexpected_snapshot_files')
    for p in source.iterdir(): private_file(p)
    if (source/'manifest.json').stat().st_size>8192 or (source/'manifest.hmac').stat().st_size!=64:
        raise ValueError('invalid_manifest_size')
    raw=(source/'manifest.json').read_bytes()
    if not hmac.compare_digest(hashlib.sha256(raw).hexdigest(),expected_digest) or not hmac.compare_digest(sign(key,raw),(source/'manifest.hmac').read_text()):
        raise ValueError('snapshot_authentication_failed')
    manifest=json.loads(raw)
    if manifest.get('format')!=1 or manifest.get('scope')!='offline_virtual_bank_only' or manifest.get('version')!=release.VERSION or set(manifest.get('files',{}))!=set(FILES):
        raise ValueError('unsupported_snapshot')
    destination=new_dir(destination)
    try:
        for n in FILES:
            with (source/n).open('rb') as src:
                fd=os.open(destination/n,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
                with os.fdopen(fd,'wb') as dst:
                    shutil.copyfileobj(src,dst);dst.flush();os.fsync(dst.fileno())
            if not hmac.compare_digest(digest(destination/n),manifest['files'][n]): raise ValueError('snapshot_file_digest_mismatch')
            from contextlib import closing
            with closing(read_db(destination/n)) as db: check_db(db)
        cards=BankCards(destination/FILES[0],card_key,environment='sandbox')
        bank=VirtualBank(destination/FILES[1],manifest['provider'],bank_key,environment='sandbox')
        # Path binding can only be changed on the NEW authenticated copy, never
        # on the original. Retain emergency stop throughout the drill.
        old=cards.mac('p2p-binding-v1',manifest['original_card_path'],bank.provider)
        new=cards.mac('p2p-binding-v1',str(cards.path.resolve()),bank.provider)
        with bank._tx() as db:
            state=risk.verify(db,bank.key)
            if not state['paused'] or state['sequence']!=manifest['risk_sequence']:
                raise ValueError('snapshot_risk_mismatch')
            if db.execute('UPDATE virtual_p2p_binding SET fingerprint=? WHERE id=1 AND fingerprint=?',(new,old)).rowcount!=1:
                raise ValueError('snapshot_card_binding_mismatch')
        MoneyMovement(cards,bank)
        audit=bank.audit()
        # A drill is evidence only; do not configure an API or scheduler on it.
        write_private(destination/'RESTORE_DRILL_ONLY',b'Never activate; PostgreSQL not restored.\n')
        sync_dir(destination);sync_dir(destination.parent)
        return {'scope':'isolated_restore_drill','audit':audit,'risk':bank.risk_status(),'real_money':False,'activation_allowed':False}
    except BaseException:
        shutil.rmtree(destination)
        raise


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action',choices=['backup','restore-drill'])
    parser.add_argument('destination',type=Path)
    parser.add_argument('--source',type=Path)
    parser.add_argument('--expected-digest')
    parser.add_argument('--offline',action='store_true',help='API and workers stopped; isolated private test environment')
    a=parser.parse_args()
    if not a.offline or os.getenv('SPYDERPAY_ENV')!='prelicense' or os.getenv('SPYDERPAY_HARDENED')=='yes' or release.REAL_MONEY_ENABLED:
        parser.error('private offline sandbox required')
    key=bytes.fromhex(os.environ['SPYDERPAY_SANDBOX_BACKUP_KEY_HEX'])
    if a.action=='backup':
        if a.source or a.expected_digest:parser.error('backup takes only destination')
        from spyderpay_core.postgres.bank_card_config import local_store
        from spyderpay_core.postgres.money_movement_config import local_movement
        result=backup(local_movement(local_store()),a.destination,key,offline=True)
    else:
        if not a.source or not a.expected_digest:parser.error('source and externally retained digest required')
        result=restore(a.source,a.destination,key,bytes.fromhex(os.environ['SPYDERPAY_CARD_SANDBOX_KEY_HEX']),bytes.fromhex(os.environ['SPYDERPAY_VIRTUAL_BANK_KEY_HEX']),a.expected_digest)
    print(json.dumps(result,sort_keys=True))

if __name__=='__main__':main()
