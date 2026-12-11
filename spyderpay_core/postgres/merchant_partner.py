"""Private B2B checkout API: create/status only; never authorize a debit.

An enrolled service subject must own the merchant account. One order reference
maps to one immutable invoice, including across key rotation and lost responses.
"""
import hashlib
import json
import re
from dataclasses import replace
from fastapi import Request
from pydantic import Field, StrictInt
from spyderpay_core.ledger import PaymentError
from .api import _Base
from .store import _id, _amount

ORDER = re.compile(r'[A-Za-z0-9][A-Za-z0-9._:-]{0,95}')
PREFIX = 'partner-order:'
ROLE = frozenset({'merchant_partner'})


def order_key(account, order):
    if not isinstance(order, str) or not ORDER.fullmatch(order):
        raise PaymentError('invalid_partner_order', 422)
    return PREFIX + hashlib.sha256(json.dumps([_id(account), order], separators=(',', ':')).encode()).hexdigest()


def merchant(p):
    if p.identity is not None or p.roles != ROLE:
        raise PaymentError('merchant_partner_required', 403)
    # Internal scoped delegation ONLY to invoice create/read; no refund or pay.
    return replace(p, roles=frozenset({'merchant'}))


def public_status(invoice, order):
    return {'order_id': order, 'invoice_id': str(invoice['id']),
            'amount': invoice['amount'], 'currency': 'UZS',
            'state': invoice['state'], 'expires_at': invoice['expires_at'],
            'refunded_total': invoice['refunded_total'],
            'sandbox': True, 'real_money': False}


class PartnerOrders:
    def __init__(self, processor): self.processor = processor

    def create(self, p, account, order, amount, ttl):
        m = merchant(p)
        account = _id(account)
        key = order_key(account, order)
        result = self.processor.create_invoice(m, account, _amount(amount), key, ttl)
        return self.status(p, account, order, expected_invoice=result['id'])

    def status(self, p, account, order, *, expected_invoice=None):
        m = merchant(p)
        account = _id(account)
        key = order_key(account, order)
        actor = json.dumps([m.tenant_id, m.subject], separators=(',', ':'))
        with self.processor._connect() as conn, conn.transaction():
            row = conn.execute('''SELECT i.result FROM sp_idempotency i
                JOIN sp_accounts a ON a.id=%s AND a.tenant_id=%s
                    AND a.owner_id=%s AND a.kind='merchant'
                WHERE i.actor=%s AND i.idem_key=%s AND i.result IS NOT NULL''',
                (account, m.tenant_id, m.subject, actor, key)).fetchone()
        result = row['result'] if row else None
        if not isinstance(result, dict) or result.get('merchant_account') != account or not result.get('id'):
            raise PaymentError('partner_order_not_found', 404)
        if expected_invoice is not None and result['id'] != expected_invoice:
            raise PaymentError('partner_order_conflict', 409)
        inv = self.processor.invoice(m, result['id'])
        if inv['merchant_account'] != account:
            raise PaymentError('partner_order_not_found', 404)
        return public_status(inv, order)


class Lookup(_Base):
    merchant_account: str = Field(min_length=36, max_length=36)
    order_id: str = Field(min_length=1, max_length=96)


class Create(Lookup):
    amount: StrictInt = Field(gt=0)
    ttl_minutes: StrictInt = Field(default=15, ge=1, le=60)


def mount_partner_routes(app, processor):
    orders = PartnerOrders(processor)

    @app.post('/v3/partner/orders/create')
    def partner_create(request: Request, data: Create):
        return orders.create(request.state.principal, data.merchant_account, data.order_id, data.amount, data.ttl_minutes)

    @app.post('/v3/partner/orders/status')
    def partner_status(request: Request, data: Lookup):
        return orders.status(request.state.principal, data.merchant_account, data.order_id)
