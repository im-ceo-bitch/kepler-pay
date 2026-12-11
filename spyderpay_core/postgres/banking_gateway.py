"""Block 01: sandbox-only routing policy over the existing durable bank rail.

Trusted deployment configuration, not a public API. Routing is resolved BEFORE
consent/intent creation; the existing durable intent pins provider and reference.
Only the dispatch worker may submit after a durable claim. No ledger mutation,
network retry, automatic failover or production activation is provided here.
"""
from dataclasses import dataclass, field
from enum import Enum
from types import MappingProxyType
from .banking import provider, authorize_role
from .store import _identity, _amount, MAX_AMOUNT
from .rail_contract import BankRail, RailInstruction
from spyderpay_core.ledger import PaymentError
from spyderpay_core import release


class Capability(str, Enum):
    DEPOSIT = 'deposit'
    WITHDRAWAL = 'withdrawal'
    CARD_TOKENIZATION = 'card_tokenization'
    CARD_TRANSFER = 'card_transfer'
    MERCHANT_PAYMENT = 'merchant_payment'
    REFUND = 'refund'
    RECURRING = 'recurring'
    BILLER_PAYMENT = 'biller_payment'


# Future capabilities are reserved identifiers, not executable operations.
ACTIVE = frozenset({Capability.DEPOSIT, Capability.WITHDRAWAL})


@dataclass(frozen=True)
class Route:
    tenant_id: str
    provider_id: str
    adapter: BankRail = field(repr=False, compare=False)
    capabilities: frozenset[Capability] = ACTIVE
    priority: int = 100
    min_amount: int = 1
    max_amount: int = MAX_AMOUNT
    enabled: bool = True
    currency: str = 'UZS'
    environment: str = 'sandbox'

    def __post_init__(self):
        _identity(self.tenant_id)
        provider(self.provider_id)
        if self.environment != 'sandbox' or self.currency != 'UZS' or release.REAL_MONEY_ENABLED:
            raise ValueError('sandbox_uzs_only')
        if (type(self.capabilities) is not frozenset or not self.capabilities
                or any(type(c) is not Capability for c in self.capabilities)
                or not self.capabilities <= ACTIVE):
            raise ValueError('unsupported_gateway_capabilities')
        if type(self.priority) is not int or not 0 <= self.priority <= 10000 or type(self.enabled) is not bool:
            raise ValueError('invalid_route_policy')
        _amount(self.min_amount); _amount(self.max_amount)
        if self.min_amount > self.max_amount:
            raise ValueError('invalid_route_limits')
        if getattr(self.adapter, 'provider', None) != self.provider_id or any(
            not callable(getattr(self.adapter, method, None)) for method in
            ('submit', 'lookup', 'verify_callback', 'fetch_statement', 'statement_batch')
        ):
            raise ValueError('invalid_or_mismatched_adapter')

    def accepts(self, capability, amount):
        return self.enabled and capability in self.capabilities and self.min_amount <= amount <= self.max_amount


class BankingGateway:
    """Immutable route table; one provider binding per tenant, one adapter per route.

    Operator must keep provider_id bound to the same external account, namespace,
    credentials and statement stream for the entire lifetime of outstanding intents.
    Disable a route for new dispatches without removing its recovery/evidence access.
    """
    def __init__(self, routes):
        if release.REAL_MONEY_ENABLED:
            raise ValueError('sandbox_only')
        index = {}
        adapters = set()
        provider_ids = set()
        for route in routes:
            if not isinstance(route, Route):
                raise ValueError('invalid_gateway_route')
            key = (route.tenant_id, route.provider_id)
            if key in index or id(route.adapter) in adapters or route.provider_id in provider_ids:
                raise ValueError('duplicate_route_or_adapter')
            index[key] = route
            adapters.add(id(route.adapter))
            provider_ids.add(route.provider_id)
        self._routes = MappingProxyType(index)

    def _bound(self, tenant_id, provider_id):
        return self._routes.get((_identity(tenant_id), provider(provider_id)))

    def select(self, principal, capability, amount, *, provider_id=None, currency='UZS'):
        """Return provider ID BEFORE consent; never issue or authorize a payment."""
        authorize_role(principal, 'bank_ops')
        tenant = _identity(principal.tenant_id)
        _amount(amount)
        if type(capability) is not Capability or capability not in ACTIVE or currency != 'UZS':
            raise PaymentError('unsupported_gateway_operation', 422)
        if provider_id is not None:
            route = self._bound(tenant, provider_id)
            if route is not None and route.accepts(capability, amount):
                return route.provider_id
            raise PaymentError('gateway_route_unavailable', 409)
        candidates = [r for (t, _), r in self._routes.items() if t == tenant and r.accepts(capability, amount)]
        if not candidates:
            raise PaymentError('gateway_route_unavailable', 409)
        return min(candidates, key=lambda r: (r.priority, r.provider_id)).provider_id

    def create_intent(self, processor, principal, account, direction, provider_id,
                      amount, beneficiary_ref, consent_ref, idem):
        """Provider must already be selected and bound into consent. No rerouting."""
        if direction not in ('deposit', 'withdrawal') or provider_id is None:
            raise PaymentError('explicit_gateway_provider_required', 422)
        selected = self.select(principal, Capability(direction), amount, provider_id=provider_id)
        from .banking import Banking
        return Banking(processor).create(principal, account, direction, selected, amount,
                                         beneficiary_ref, consent_ref, idem)

    def dispatch_adapter(self, principal, instruction: RailInstruction):
        authorize_role(principal, 'bank_dispatch')
        if not isinstance(instruction, RailInstruction):
            raise PaymentError('invalid_rail_instruction', 422)
        route = self._bound(principal.tenant_id, instruction.provider)
        if route is None or not route.accepts(Capability(instruction.direction), instruction.amount):
            return None  # no network attempt, no alternate provider
        return route.adapter

    def recovery_adapter(self, principal, provider_id):
        authorize_role(principal, 'bank_dispatch')
        route = self._bound(principal.tenant_id, provider_id)
        return route.adapter if route is not None else None

    def callback_ingress(self, processor, principal, provider_id):
        authorize_role(principal, 'bank_callback')
        route = self._bound(principal.tenant_id, provider_id)
        if route is None:
            raise PaymentError('gateway_route_unavailable', 409)
        from .partner_ingestion import CallbackIngress
        return CallbackIngress(processor, principal, route.adapter, tenant_id=route.tenant_id, provider_id=route.provider_id)

    def statement_ingress(self, processor, principal, provider_id):
        authorize_role(principal, 'bank_statement')
        route = self._bound(principal.tenant_id, provider_id)
        if route is None:
            raise PaymentError('gateway_route_unavailable', 409)
        from .partner_ingestion import StatementIngress
        return StatementIngress(processor, principal, route.adapter, tenant_id=route.tenant_id, provider_id=route.provider_id)
