"""Private, persistent, synthetic bank fixture. No PANs, no external money.

Bank account movements and provider evidence commit in the same SQLite transaction.
The existing bank core must still review/settle through its normal evidence flow.
"""
from spyderpay_core import release
from spyderpay_core.ledger import PaymentError
from .sandbox_rail import SandboxRail
from .banking import reference
from spyderpay_core.sandbox import risk
import time

FIXTURES = (
    ('virtual-alice', 'virtual-card-alice', 'UZCARD', 3_500_000),
    ('virtual-bob', 'virtual-card-bob', 'HUMO', 1_500_000),
)
RESERVE = 10_000_000
TOTAL = RESERVE + sum(row[3] for row in FIXTURES)


class VirtualBank(SandboxRail):
    _kind = 'virtual-v1'

    def __init__(self, *args, **kwargs):
        if release.REAL_MONEY_ENABLED:
            raise ValueError('sandbox_only')
        super().__init__(*args, **kwargs)

    def _initialize(self, db):
        db.execute('''CREATE TABLE IF NOT EXISTS virtual_accounts (
            account_ref TEXT PRIMARY KEY, card_ref TEXT UNIQUE, brand TEXT,
            balance INTEGER NOT NULL CHECK(balance >= 0))''')
        db.execute('CREATE TABLE IF NOT EXISTS virtual_initialized (version INTEGER PRIMARY KEY CHECK(version=1))')
        if not db.execute('SELECT 1 FROM virtual_initialized').fetchone():
            db.executemany('INSERT INTO virtual_accounts VALUES (?,?,?,?)',
                           (*FIXTURES, ('virtual-reserve', None, None, RESERVE)))
            db.execute('INSERT INTO virtual_initialized VALUES (1)')
        db.execute("""CREATE TABLE IF NOT EXISTS virtual_p2p (
            id TEXT PRIMARY KEY, request_id TEXT NOT NULL, tenant TEXT NOT NULL,
            owner TEXT NOT NULL, session TEXT NOT NULL, recipient_owner TEXT NOT NULL,
            source_card TEXT NOT NULL, target_card TEXT NOT NULL, source TEXT NOT NULL,
            target TEXT NOT NULL, amount INTEGER NOT NULL CHECK(amount BETWEEN 1 AND 1000000),
            fee INTEGER NOT NULL CHECK(fee=(amount*50+9999)/10000),
            created INTEGER NOT NULL, expires INTEGER NOT NULL, finalized INTEGER,
            state TEXT NOT NULL CHECK(state IN ('pending','settled','declined','cancelled','expired')),
            reason TEXT, challenge TEXT UNIQUE, UNIQUE(tenant,owner,request_id),
            CHECK(source<>target), CHECK(owner<>recipient_owner),
            CHECK((state='pending' AND finalized IS NULL) OR (state<>'pending' AND finalized IS NOT NULL)),
            CHECK(state<>'settled' OR challenge IS NOT NULL))""")
        db.execute('CREATE INDEX IF NOT EXISTS virtual_p2p_outgoing ON virtual_p2p(source,finalized,state)')
        db.execute('CREATE TABLE IF NOT EXISTS virtual_p2p_fees (id INTEGER PRIMARY KEY CHECK(id=1), balance INTEGER NOT NULL CHECK(balance>=0))')
        db.execute('INSERT OR IGNORE INTO virtual_p2p_fees VALUES(1,0)')
        db.execute('CREATE TABLE IF NOT EXISTS virtual_p2p_binding (id INTEGER PRIMARY KEY CHECK(id=1), fingerprint TEXT NOT NULL)')
        from spyderpay_core.sandbox.payment_schema import initialize
        initialize(db)
        from spyderpay_core.sandbox.autopay_schema import initialize as initialize_autopay
        initialize_autopay(db)
        from spyderpay_core.sandbox.service_schema import initialize as initialize_services
        initialize_services(db)
        from spyderpay_core.sandbox.business import initialize as initialize_business
        initialize_business(db)
        risk.initialize(db,self.key)
        self._check(db)

    @staticmethod
    def _check(db):
        rows = db.execute('SELECT * FROM virtual_accounts').fetchall()
        expected = {r[0]: (r[1], r[2]) for r in (*FIXTURES, ('virtual-reserve', None, None, RESERVE))}
        actual = {r['account_ref']: (r['card_ref'], r['brand']) for r in rows}
        if actual != expected or sum(r['balance'] for r in rows) + db.execute('SELECT balance FROM virtual_p2p_fees WHERE id=1').fetchone()[0] + db.execute('SELECT coalesce(sum(balance),0) FROM virtual_merchants').fetchone()[0] != TOTAL:
            raise PaymentError('virtual_bank_invariant_failed', 409)
        # Check per-account balance against the independently stored event history.
        balances = {r[0]: r[3] for r in (*FIXTURES, ('virtual-reserve', None, None, RESERVE))}
        refs = {v: r[0] for r in FIXTURES for v in r[:2]}
        for row in db.execute("SELECT direction, amount, beneficiary FROM rail_events WHERE status='settled'"):
            account = refs.get(row['beneficiary'])
            if account is None:
                raise PaymentError('virtual_bank_invariant_failed', 409)
            delta = -row['amount'] if row['direction'] == 'deposit' else row['amount']
            balances[account] += delta
            balances['virtual-reserve'] -= delta
        fees = 0
        for row in db.execute("SELECT * FROM virtual_p2p WHERE state='settled'"):
            if row['source'] not in refs or row['target'] not in refs or row['source']==row['target'] or row['fee'] != (row['amount']*50+9999)//10000:
                raise PaymentError('virtual_bank_invariant_failed', 409)
            balances[refs[row['source']]] -= row['amount'] + row['fee']
            balances[refs[row['target']]] += row['amount']
            fees += row['fee']
        from spyderpay_core.sandbox.payment_schema import replay
        replay(db, balances, refs)
        from spyderpay_core.sandbox.service_schema import replay as service_replay
        service_replay(db)
        if fees != db.execute('SELECT balance FROM virtual_p2p_fees WHERE id=1').fetchone()[0] or any(r['balance'] != balances[r['account_ref']] for r in rows):
            raise PaymentError('virtual_bank_invariant_failed', 409)

    def _settle(self, db, instruction):
        self._check(db)
        ref = instruction.beneficiary_ref
        account = db.execute('SELECT * FROM virtual_accounts WHERE (account_ref=? OR card_ref=?) AND card_ref IS NOT NULL', (ref, ref)).fetchone()
        if account is None:
            return False
        now=int(time.time())
        reason=risk.evaluate(db,self.key,account['card_ref'],instruction.amount,now,outgoing=instruction.direction=='deposit')
        if reason:
            risk.record(db,self.key,instruction.direction,instruction.idempotency_reference,account['card_ref'],instruction.amount,reason,now)
            return False
        reserve = 'virtual-reserve' 
        customer = account['account_ref']
        source, target = (customer, reserve) if instruction.direction == 'deposit' else (reserve, customer)
        debit = db.execute('UPDATE virtual_accounts SET balance=balance-? WHERE account_ref=? AND balance>=?', (instruction.amount, source, instruction.amount))
        if debit.rowcount != 1:
            risk.record(db,self.key,instruction.direction,instruction.idempotency_reference,account['card_ref'],instruction.amount,'insufficient_funds',now)
            return False
        db.execute('UPDATE virtual_accounts SET balance=balance+? WHERE account_ref=?', (instruction.amount, target))
        risk.record(db,self.key,instruction.direction,instruction.idempotency_reference,account['card_ref'],instruction.amount,'settled',now)
        return True

    def risk_control(self,action,fixture='',ticket=''):
        with self._tx() as db:
            self._check(db)
            return risk.control(db,self.key,action,fixture,ticket)

    def risk_status(self):
        with self._tx() as db:
            return risk.verify(db,self.key) | {'sandbox':True,'real_money':False,'daily_volume':risk.DAILY_VOLUME,'daily_count':risk.DAILY_COUNT}

    def account(self, ref):
        ref = reference(ref)
        with self._tx() as db:
            self._check(db)
            row = db.execute('SELECT * FROM virtual_accounts WHERE (account_ref=? OR card_ref=?) AND card_ref IS NOT NULL', (ref, ref)).fetchone()
            if row is None:
                raise PaymentError('virtual_account_not_found', 404)
            return dict(row, currency='UZS', environment='sandbox')

    def audit(self):
        with self._tx() as db:
            risk.verify(db,self.key)
            self._check(db)
            rows = db.execute('SELECT account_ref,balance FROM virtual_accounts ORDER BY account_ref').fetchall()
            balances = {r['account_ref']: r['balance'] for r in rows}
            count = db.execute("SELECT count(*) FROM virtual_p2p WHERE state='settled'").fetchone()[0]
            result = {'environment': 'sandbox', 'total': TOTAL, 'balances': balances, 'events': db.execute('SELECT count(*) FROM rail_events').fetchone()[0]}
            if count:
                balances['virtual-p2p-fees'] = db.execute('SELECT balance FROM virtual_p2p_fees WHERE id=1').fetchone()[0]
                result['p2p_events'] = count
            payments = db.execute("SELECT count(*) FROM virtual_checkout WHERE state='paid'").fetchone()[0]
            recurring = db.execute("SELECT count(*) FROM virtual_recurring_runs WHERE state='paid'").fetchone()[0]
            if recurring:
                result['recurring_events'] = recurring
            if payments or recurring:
                balances['virtual-merchant-total'] = db.execute('SELECT coalesce(sum(balance),0) FROM virtual_merchants').fetchone()[0]
                result['payment_events'] = payments
                result['refund_events'] = db.execute('SELECT count(*) FROM virtual_payment_refunds').fetchone()[0]
            return result
