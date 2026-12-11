"""Isolated public Payme test merchant probe, never financial evidence.

No customer data, card data, configurable host or merchant credentials. A shared
public key cannot authenticate financial evidence. The hosted checkout is manual.
"""
import hashlib
import hmac
import http.client
import json
import re
import ssl
from urllib.parse import urlsplit
from spyderpay_core import release

HOST = 'pay.payme.uz'
MERCHANT = 4056281
# Publicly documented test fixture, NOT a private secret.
TEST_KEY = 'test'  # nosec B105
ORDER = re.compile(r'spyder-sandbox-[0-9a-f]{32}')
PATHS = ('/api/checkout/url', '/api/status/order_id')
AMOUNT = 1000  # fixed provider wire amount; no conversion into core balances


class ProbeError(Exception):
    pass


def signature(fields):
    values = [TEST_KEY]
    for name in sorted(fields):
        value = fields[name]
        if name in ('signature', 'response_signature_string') or value is None or value == '':
            continue
        if type(value) not in (str, int):
            raise ProbeError('invalid_signature_field')
        values.append(str(value))
    return hashlib.sha1('|'.join(values).encode('utf-8'), usedforsecurity=False).hexdigest()  # nosec B324 -- provider test protocol only


def _unique(pairs):
    result = {}
    for k, v in pairs:
        if k in result:
            raise ProbeError('duplicate_response_field')
        result[k] = v
    return result


def _post(path, fields):
    if path not in PATHS or release.REAL_MONEY_ENABLED:
        raise ProbeError('sandbox_only')
    context = ssl.create_default_context()
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    conn = http.client.HTTPSConnection(HOST, timeout=8, context=context)
    try:
        conn.request('POST', path, body=json.dumps({'request': fields}).encode(), headers={'Content-Type': 'application/json', 'Accept': 'application/json', 'Connection': 'close'})
        response = conn.getresponse()
        if response.status != 200 or response.getheader('Content-Type', '').split(';')[0].strip().lower() != 'application/json':
            raise ProbeError('unconfirmed_http_response')
        raw = response.read(65537)
        if len(raw) > 65536:
            raise ProbeError('oversized_response')
        return json.loads(raw, object_pairs_hook=_unique)
    except (OSError, http.client.HTTPException, ValueError, RecursionError):
        raise ProbeError('network_or_response_unknown') from None
    finally:
        conn.close()


class PaymeSandboxProbe:
    def __init__(self, *, environment, transport=None):
        if environment != 'sandbox' or release.REAL_MONEY_ENABLED:
            raise ProbeError('sandbox_only')
        self._transport = transport or _post

    def _request(self, path, order_id, **extra):
        if release.REAL_MONEY_ENABLED or not isinstance(order_id, str) or not ORDER.fullmatch(order_id):
            raise ProbeError('sandbox_order_required')
        fields = {'merchant_id': MERCHANT, 'order_id': order_id, 'version': '1.0.1', **extra}
        fields['signature'] = signature(fields)
        envelope = self._transport(path, fields)
        if type(envelope) is not dict or type(envelope.get('response')) is not dict:
            raise ProbeError('invalid_response')
        response = envelope['response']
        if response.get('response_status') != 'success':
            raise ProbeError('provider_rejected_or_unknown')
        return response

    def create_checkout(self, order_id):
        r = self._request(PATHS[0], order_id, currency='UZS', amount=AMOUNT,
                          order_desc='Spider Pay synthetic sandbox', lifetime=600)
        url = r.get('checkout_url')
        if not isinstance(url, str) or len(url) > 2048 or any(ord(c) <= 32 for c in url):
            raise ProbeError('invalid_checkout_url')
        try:
            u = urlsplit(url)
        except ValueError:
            raise ProbeError('invalid_checkout_url') from None
        if u.scheme != 'https' or u.netloc != HOST or not u.path.startswith('/merchants/') or u.fragment or '\\' in url:
            raise ProbeError('invalid_checkout_url')
        return {'order_id': order_id, 'checkout_url': url, 'environment': 'sandbox', 'financial_evidence': False}

    def status(self, order_id):
        r = self._request(PATHS[1], order_id)
        sig = r.get('signature')
        if not isinstance(sig, str) or not re.fullmatch('[0-9a-f]{40}', sig) or not hmac.compare_digest(sig, signature(r)):
            raise ProbeError('response_signature_mismatch')
        if (r.get('order_id') != order_id or str(r.get('merchant_id')) != str(MERCHANT)
                or r.get('currency') != 'UZS' or str(r.get('amount')) != str(AMOUNT)
                or r.get('tran_type') != 'purchase'):
            raise ProbeError('response_binding_mismatch')
        state = r.get('order_status')
        if state not in ('created', 'processing', 'approved', 'declined', 'expired', 'reversed'):
            state = 'unknown'
        return {'order_id': order_id, 'provider_status': state, 'environment': 'sandbox', 'financial_evidence': False}
