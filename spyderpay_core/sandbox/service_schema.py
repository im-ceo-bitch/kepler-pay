"""Synthetic billing directory. Debt is derived, never a second money ledger."""
from spyderpay_core.ledger import PaymentError

CATALOG = {
    'mobile': ('Мобильная связь', 'communications'),
    'internet': ('Интернет', 'communications'),
    'electricity': ('Электричество', 'utilities'),
    'gas': ('Газ', 'utilities'),
    'water': ('Водоснабжение', 'utilities'),
    'government': ('Государственные услуги', 'public'),
    'education': ('Образовательные услуги', 'public'),
}


def initialize(db):
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_service_accounts (
      id TEXT PRIMARY KEY, tenant TEXT NOT NULL, merchant TEXT NOT NULL,
      owner TEXT NOT NULL, service TEXT NOT NULL, request_id TEXT NOT NULL,
      created INTEGER NOT NULL, UNIQUE(tenant,merchant,request_id),
      CHECK(owner<>merchant))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_service_bills (
      account TEXT NOT NULL, request_id TEXT NOT NULL, amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
      created INTEGER NOT NULL, PRIMARY KEY(account,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_service_invoices (
      invoice TEXT PRIMARY KEY, account TEXT NOT NULL, request_id TEXT NOT NULL,
      UNIQUE(account,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_service_offers (
      offer TEXT PRIMARY KEY, account TEXT NOT NULL, request_id TEXT NOT NULL,
      UNIQUE(account,request_id))''')
    db.execute('''CREATE TABLE IF NOT EXISTS virtual_service_templates (
      account TEXT PRIMARY KEY, created INTEGER NOT NULL)''')


def link(db, kind, ident):
    if kind == 'invoice':
        return db.execute('SELECT a.* FROM virtual_service_invoices l JOIN virtual_service_accounts a ON a.id=l.account WHERE l.invoice=?',(ident,)).fetchone()
    if kind == 'offer':
        return db.execute('SELECT a.* FROM virtual_service_offers l JOIN virtual_service_accounts a ON a.id=l.account WHERE l.offer=?',(ident,)).fetchone()
    raise ValueError('invalid_service_link')


def scope(db, kind, ident, tenant, owner):
    a=link(db,kind,ident)
    if a is not None and (a['tenant'],a['owner'])!=(tenant,owner):
        raise PaymentError('service_account_not_found',404)
    return a


def debt(db, account):
    billed=db.execute('SELECT coalesce(sum(amount),0) FROM virtual_service_bills WHERE account=?',(account,)).fetchone()[0]
    paid=db.execute('''SELECT coalesce(sum(i.amount),0) FROM virtual_service_invoices l JOIN virtual_invoices i ON i.id=l.invoice WHERE l.account=? AND i.state IN ('paid','refunded')''',(account,)).fetchone()[0]
    refunded=db.execute('''SELECT coalesce(sum(r.amount),0) FROM virtual_service_invoices l JOIN virtual_payment_refunds r ON r.invoice=l.invoice WHERE l.account=?''',(account,)).fetchone()[0]
    recurring=db.execute('''SELECT coalesce(sum(r.amount),0) FROM virtual_service_offers l JOIN virtual_mandates m ON m.offer=l.offer JOIN virtual_recurring_runs r ON r.mandate=m.id WHERE l.account=? AND r.state='paid' ''',(account,)).fetchone()[0]
    return billed-paid+refunded-recurring


def terms(db, kind, ident):
    a=link(db,kind,ident)
    return {} if a is None else {'service_account_id':a['id'],'service_code':a['service']}


def replay(db):
    def fail(): raise PaymentError('virtual_service_invariant_failed',409)
    for a in db.execute('SELECT * FROM virtual_service_accounts'):
        if a['service'] not in CATALOG or not 0<=debt(db,a['id']):fail()
    for table in ('virtual_service_bills','virtual_service_templates'):
        # fixed SQL strings, not user input
        query = ('SELECT 1 FROM virtual_service_bills l LEFT JOIN virtual_service_accounts a ON a.id=l.account WHERE a.id IS NULL' if table=='virtual_service_bills' else 'SELECT 1 FROM virtual_service_templates l LEFT JOIN virtual_service_accounts a ON a.id=l.account WHERE a.id IS NULL')
        if db.execute(query).fetchone():fail()
    if db.execute('''SELECT 1 FROM virtual_service_invoices l LEFT JOIN virtual_service_accounts a ON a.id=l.account LEFT JOIN virtual_invoices i ON i.id=l.invoice WHERE a.id IS NULL OR i.id IS NULL OR a.tenant<>i.tenant OR a.merchant<>i.merchant''').fetchone():fail()
    if db.execute('''SELECT 1 FROM virtual_service_offers l LEFT JOIN virtual_service_accounts a ON a.id=l.account LEFT JOIN virtual_recurring_offers o ON o.id=l.offer WHERE a.id IS NULL OR o.id IS NULL OR a.tenant<>o.tenant OR a.merchant<>o.merchant''').fetchone():fail()
    if db.execute('''SELECT 1 FROM virtual_service_invoices l JOIN virtual_service_accounts a ON a.id=l.account JOIN virtual_checkout c ON c.invoice=l.invoice WHERE c.owner<>a.owner OR c.tenant<>a.tenant''').fetchone():fail()
    if db.execute('''SELECT 1 FROM virtual_service_offers l JOIN virtual_service_accounts a ON a.id=l.account JOIN virtual_mandates m ON m.offer=l.offer WHERE m.owner<>a.owner OR m.tenant<>a.tenant''').fetchone():fail()
