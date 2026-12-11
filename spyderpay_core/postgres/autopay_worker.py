"""One bounded scheduler tick; run periodically on the private single-node host.
Requires no current customer token, but checks both memberships and durable session
revocation under PostgreSQL locks on each execution. No external payment adapter.
"""
import os
import json
from spyderpay_core import release
from spyderpay_core.ledger import PaymentError
from .traffic_gate import require_open_for


def member_allowed(conn, identities):
    allowed=True
    for issuer,subject,tenant,owner,role,sid in sorted(identities,key=lambda x:x[:2]):
        row=conn.execute('SELECT tenant_id,owner_id,role,enabled FROM sp_lock_member(%s,%s)',(issuer,subject)).fetchone()
        if not row or not row['enabled'] or (row['tenant_id'],row['owner_id'],row['role'])!=(tenant,owner,role):allowed=False
        if sid is not None and conn.execute('SELECT 1 FROM sp_revoked_sessions WHERE issuer=%s AND external_sub=%s AND sid=%s',(issuer,subject,sid)).fetchone():allowed=False
    return allowed


def tick(processor,store,limit=20):
    counts={}
    for mid in store.due(limit):
        identities=store.identities(mid)
        try:
            with processor._connect() as conn,conn.transaction():
                allowed=member_allowed(conn,identities)
                require_open_for(conn,'sandbox_autopay')
                result=store.run_one(mid,membership_allowed=allowed)
        except PaymentError as e:
            if e.code!='financial_traffic_paused':raise
            result='gate_closed'
        counts[result]=counts.get(result,0)+1
    return counts


def main():
    if release.REAL_MONEY_ENABLED or os.getenv('SPYDERPAY_ENV')!='prelicense' or os.getenv('SPYDERPAY_HARDENED')=='yes' or any(os.getenv(k)!='yes' for k in ('SPYDERPAY_CARD_SANDBOX','SPYDERPAY_MOVEMENT_SANDBOX','SPYDERPAY_PAYMENT_SANDBOX','SPYDERPAY_AUTOPAY_SANDBOX')):
        raise SystemExit('autopay_worker_requires_private_sandbox')
    from .store import PgProcessor
    from .runtime_preflight import check_runtime
    from .bank_card_config import local_store
    from .money_movement_config import local_movement
    from spyderpay_core.sandbox.autopay import Autopay
    processor=PgProcessor(os.environ['SPYDERPAY_PG_DSN'])
    with processor._connect() as conn:check_runtime(conn)
    print(json.dumps(tick(processor,Autopay(local_movement(local_store()))),sort_keys=True))

if __name__=='__main__':main()
