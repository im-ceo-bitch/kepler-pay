"""Virtual-bank merchant settlement schema and independent balance replay."""
from spyderpay_core.ledger import PaymentError


def initialize(db):
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_merchants (
        tenant TEXT NOT NULL, owner TEXT NOT NULL, balance INTEGER NOT NULL CHECK(balance>=0),
        PRIMARY KEY(tenant,owner))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_invoices (
        id TEXT PRIMARY KEY, tenant TEXT NOT NULL, merchant TEXT NOT NULL, request_id TEXT NOT NULL,
        amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000), ttl INTEGER NOT NULL CHECK(ttl BETWEEN 1 AND 60),
        created INTEGER NOT NULL, expires INTEGER NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','paid','refunded','cancelled','expired')),
        UNIQUE(tenant,merchant,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_checkout (
        id TEXT PRIMARY KEY, invoice TEXT NOT NULL REFERENCES virtual_invoices(id), tenant TEXT NOT NULL,
        owner TEXT NOT NULL, session TEXT NOT NULL, request_id TEXT NOT NULL,
        card_id TEXT NOT NULL, source TEXT NOT NULL, amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
        created INTEGER NOT NULL, expires INTEGER NOT NULL, finalized INTEGER,
        state TEXT NOT NULL CHECK(state IN ('pending','paid','declined','expired','cancelled')),
        reason TEXT, challenge TEXT UNIQUE, UNIQUE(tenant,owner,request_id),
        CHECK((state='pending')=(finalized IS NULL)), CHECK(state<>'paid' OR challenge IS NOT NULL))''')
    db.execute("CREATE UNIQUE INDEX IF NOT EXISTS virtual_checkout_paid ON virtual_checkout(invoice) WHERE state='paid'")
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_payment_refunds (
        id TEXT PRIMARY KEY, invoice TEXT NOT NULL REFERENCES virtual_invoices(id), request_id TEXT NOT NULL,
        amount INTEGER NOT NULL CHECK(amount>0), created INTEGER NOT NULL, UNIQUE(invoice,request_id))''')


def replay(db, balances, refs):
    def fail():
        raise PaymentError('virtual_payment_invariant_failed',409)
    expected = {(r['tenant'],r['owner']):0 for r in db.execute('SELECT * FROM virtual_merchants')}
    for inv in db.execute('SELECT * FROM virtual_invoices'):
        key = (inv['tenant'],inv['merchant'])
        if key not in expected: fail()
        paid = db.execute("SELECT * FROM virtual_checkout WHERE invoice=? AND state='paid'",(inv['id'],)).fetchall()
        refunded = db.execute('SELECT coalesce(sum(amount),0) FROM virtual_payment_refunds WHERE invoice=?',(inv['id'],)).fetchone()[0]
        if inv['state'] not in ('paid','refunded'):
            if paid or refunded: fail()
            continue
        if len(paid)!=1: fail()
        p=paid[0]
        if p['tenant']!=inv['tenant'] or p['owner']==inv['merchant'] or p['amount']!=inv['amount'] or p['source'] not in refs or not 0<=refunded<=inv['amount'] or (inv['state']=='refunded')!=(refunded==inv['amount']): fail()
        delta=inv['amount']-refunded
        balances[refs[p['source']]]-=delta
        expected[key]+=delta
    # Orphan rows must never silently escape replay (SQLite legacy rail has FK checks off).
    if db.execute('SELECT 1 FROM virtual_checkout c LEFT JOIN virtual_invoices i ON i.id=c.invoice WHERE i.id IS NULL LIMIT 1').fetchone() or db.execute('SELECT 1 FROM virtual_payment_refunds r LEFT JOIN virtual_invoices i ON i.id=r.invoice WHERE i.id IS NULL LIMIT 1').fetchone(): fail()
    from .autopay_schema import replay as recurring_replay
    recurring_replay(db, balances, refs, expected)
    actual={(r['tenant'],r['owner']):r['balance'] for r in db.execute('SELECT * FROM virtual_merchants')}
    if actual!=expected: fail()
    return sum(actual.values())
