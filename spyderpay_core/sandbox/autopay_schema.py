"""Recurring sandbox events share the virtual bank's atomic balance journal."""
from spyderpay_core.ledger import PaymentError


def initialize(db):
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_recurring_offers (
        id TEXT PRIMARY KEY, tenant TEXT NOT NULL, merchant TEXT NOT NULL, request_id TEXT NOT NULL,
        issuer TEXT NOT NULL, subject TEXT NOT NULL, amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
        cadence TEXT NOT NULL CHECK(cadence IN ('daily','weekly','monthly')), created INTEGER NOT NULL,
        UNIQUE(tenant,merchant,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_mandates (
        id TEXT PRIMARY KEY, tenant TEXT NOT NULL, owner TEXT NOT NULL, request_id TEXT NOT NULL,
        issuer TEXT NOT NULL, subject TEXT NOT NULL, sid TEXT NOT NULL, session TEXT NOT NULL,
        offer TEXT NOT NULL REFERENCES virtual_recurring_offers(id), card_id TEXT NOT NULL, source TEXT NOT NULL,
        amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000), cadence TEXT NOT NULL,
        first_due INTEGER NOT NULL, next_due INTEGER NOT NULL, ends INTEGER NOT NULL,
        max_runs INTEGER NOT NULL CHECK(max_runs BETWEEN 1 AND 24), created INTEGER NOT NULL,
        approved INTEGER, challenge TEXT UNIQUE, consent_mac TEXT, state TEXT NOT NULL CHECK(state IN ('pending','active','paused','cancelled','completed','expired')),
        reason TEXT, retry_at INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 2),
        UNIQUE(tenant,owner,request_id), CHECK(first_due<=next_due AND first_due<=ends),
        CHECK(state NOT IN ('active','paused','completed') OR (approved IS NOT NULL AND consent_mac IS NOT NULL)))''')
    db.execute('CREATE INDEX IF NOT EXISTS virtual_mandate_due ON virtual_mandates(state,next_due,retry_at)')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_recurring_runs (
        id TEXT PRIMARY KEY, mandate TEXT NOT NULL REFERENCES virtual_mandates(id), due INTEGER NOT NULL,
        attempt INTEGER NOT NULL CHECK(attempt BETWEEN 1 AND 3), amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
        created INTEGER NOT NULL, state TEXT NOT NULL CHECK(state IN ('paid','declined')), reason TEXT,
        UNIQUE(mandate,due,attempt))''')
    db.execute("CREATE UNIQUE INDEX IF NOT EXISTS virtual_recurring_paid ON virtual_recurring_runs(mandate,due) WHERE state='paid'")


def replay(db, balances, refs, merchants):
    def fail(): raise PaymentError('virtual_autopay_invariant_failed',409)
    for r in db.execute('''SELECT r.*, m.tenant,m.owner,m.source,m.amount AS authorized,m.approved,m.first_due,m.ends,m.max_runs,
        o.merchant,o.tenant AS offer_tenant,o.amount AS offer_amount FROM virtual_recurring_runs r
        LEFT JOIN virtual_mandates m ON m.id=r.mandate LEFT JOIN virtual_recurring_offers o ON o.id=m.offer'''):
        key=(r['tenant'],r['merchant'])
        if (r['approved'] is None or r['tenant']!=r['offer_tenant'] or r['owner']==r['merchant'] or key not in merchants
                or r['source'] not in refs or r['amount']!=r['authorized'] or r['amount']!=r['offer_amount']
                or not r['first_due']<=r['due']<=r['ends'] or not r['approved']<=r['created']<=r['ends'] or r['created']<r['due']): fail()
        if r['state']=='paid':
            if r['reason'] is not None: fail()
            balances[refs[r['source']]]-=r['amount']; merchants[key]+=r['amount']
    if db.execute('''SELECT 1 FROM virtual_mandates m WHERE (SELECT count(*) FROM virtual_recurring_runs r WHERE r.mandate=m.id AND r.state='paid')>m.max_runs LIMIT 1''').fetchone(): fail()
