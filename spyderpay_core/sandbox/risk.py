"""Sandbox-only risk controls and authenticated operator/decision journal."""
import hashlib
import hmac
import json
import time
from spyderpay_core.ledger import PaymentError

DAILY_VOLUME=3_000_000
DAILY_COUNT=20
FIXTURES=('virtual-card-alice','virtual-card-bob')
ZERO='0'*64


def mac(key,*parts):
    return hmac.new(key,b'virtual-risk-v1\0'+json.dumps(parts,separators=(',',':')).encode(),hashlib.sha256).hexdigest()


def initialize(db,key):
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_risk_log (
        seq INTEGER PRIMARY KEY, created INTEGER NOT NULL, channel TEXT NOT NULL,
        ref TEXT NOT NULL, fixture TEXT NOT NULL, amount INTEGER NOT NULL,
        decision TEXT NOT NULL, previous TEXT NOT NULL, signature TEXT NOT NULL)''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_risk_head (
        id INTEGER PRIMARY KEY CHECK(id=1), seq INTEGER NOT NULL,
        signature TEXT NOT NULL, seal TEXT NOT NULL)''')
    if not db.execute('SELECT 1 FROM virtual_risk_head').fetchone():
        if db.execute('SELECT 1 FROM virtual_risk_log LIMIT 1').fetchone():
            raise PaymentError('risk_journal_integrity',409)
        db.execute('INSERT INTO virtual_risk_head VALUES(1,0,?,?)',(ZERO,mac(key,'head',0,ZERO)))
    verify(db,key)


def verify(db,key):
    head=db.execute('SELECT * FROM virtual_risk_head WHERE id=1').fetchone()
    seq,previous=0,ZERO
    paused=False; frozen=set()
    for row in db.execute('SELECT * FROM virtual_risk_log ORDER BY seq'):
        seq+=1
        fields=tuple(row[k] for k in ('seq','created','channel','ref','fixture','amount','decision','previous'))
        if row['seq']!=seq or row['previous']!=previous or not hmac.compare_digest(row['signature'],mac(key,'event',*fields)):
            raise PaymentError('risk_journal_integrity',409)
        previous=row['signature']
        if row['channel']=='pause':paused=True
        elif row['channel']=='resume':paused=False
        elif row['channel']=='freeze':frozen.add(row['fixture'])
        elif row['channel']=='unfreeze':frozen.discard(row['fixture'])
    if not head or head['seq']!=seq or head['signature']!=previous or not hmac.compare_digest(head['seal'],mac(key,'head',seq,previous)):
        raise PaymentError('risk_journal_integrity',409)
    return {'paused':paused,'frozen':sorted(frozen),'sequence':seq,'checkpoint':previous}


def record(db,key,channel,ref,fixture,amount,decision,now):
    state=verify(db,key)
    seq=state['sequence']+1; previous=state['checkpoint']
    fields=(seq,now,channel,ref,fixture,amount,decision,previous)
    signature=mac(key,'event',*fields)
    db.execute('INSERT INTO virtual_risk_log VALUES(?,?,?,?,?,?,?,?,?)',(*fields,signature))
    db.execute('UPDATE virtual_risk_head SET seq=?,signature=?,seal=? WHERE id=1',(seq,signature,mac(key,'head',seq,signature)))


def control(db,key,action,fixture='',ticket=''):
    if action not in ('pause','resume','freeze','unfreeze') or (action in ('freeze','unfreeze') and fixture not in FIXTURES) or (action in ('pause','resume') and fixture!=''):
        raise ValueError('invalid_risk_control')
    if not isinstance(ticket,str) or not 1<=len(ticket)<=64 or not ticket.isascii() or not all(c.isalnum() or c in '-_.' for c in ticket):
        raise ValueError('incident_ticket_required')
    record(db,key,action,ticket,fixture,0,'operator',int(time.time()))
    return verify(db,key)


def stats(db,fixture,now):
    # Historical bank deposits before v22 lack timestamps; only new ones count.
    cutoff=now-86400
    rows=[db.execute("SELECT coalesce(sum(amount+fee),0),count(*) FROM virtual_p2p WHERE source=? AND state='settled' AND finalized>?",(fixture,cutoff)).fetchone(),
          db.execute("SELECT coalesce(sum(amount),0),count(*) FROM virtual_checkout WHERE source=? AND state='paid' AND finalized>?",(fixture,cutoff)).fetchone(),
          db.execute("SELECT coalesce(sum(r.amount),0),count(*) FROM virtual_recurring_runs r JOIN virtual_mandates m ON m.id=r.mandate WHERE m.source=? AND r.state='paid' AND r.created>?",(fixture,cutoff)).fetchone(),
          db.execute("SELECT coalesce(sum(amount),0),count(*) FROM virtual_risk_log WHERE fixture=? AND channel='deposit' AND decision='settled' AND created>?",(fixture,cutoff)).fetchone()]
    return sum(r[0] for r in rows),sum(r[1] for r in rows)


def evaluate(db,key,fixture,amount,now,*,outgoing=True,limits=True):
    state=verify(db,key)
    if state['paused']:return 'risk_global_pause'
    if outgoing and fixture in state['frozen']:return 'risk_card_frozen'
    if outgoing and limits:
        volume,count=stats(db,fixture,now)
        if volume+amount>DAILY_VOLUME:return 'risk_daily_volume'
        if count>=DAILY_COUNT:return 'risk_daily_count'
    return None
