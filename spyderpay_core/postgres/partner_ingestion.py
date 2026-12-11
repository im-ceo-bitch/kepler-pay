"""Connect verified sandbox evidence to existing durable review workflows.
No settlement or credit authority. Run callback and statement ingestion under
separate service principals, processes and independently provisioned keys.
"""
import hashlib
from .banking import Banking, authorize_role, provider
from .clearing import Clearing
from .sandbox_rail import canonical
from spyderpay_core.ledger import PaymentError


def evidence_key(channel, provider_id, reference):
    return 'rail-evidence:' + hashlib.sha256(canonical([channel,provider_id,reference])).hexdigest()


class CallbackIngress:
    def __init__(self, processor, principal, rail, *, tenant_id, provider_id):
        authorize_role(principal,'bank_callback')
        if principal.tenant_id!=tenant_id or rail.provider!=provider(provider_id):
            raise PaymentError('rail_scope_mismatch',403)
        self.bank,self.principal,self.rail=Banking(processor),principal,rail

    def ingest(self, raw, headers):
        ev=self.rail.verify_callback(raw,headers)
        if ev['provider']!=self.rail.provider:raise PaymentError('rail_scope_mismatch',403)
        return self.bank.evidence(self.principal,'callback',ev['provider'],ev['event_ref'],ev['provider_ref'],ev['direction'],ev['amount'],ev['beneficiary_ref'],ev['status'],ev['payload_digest'],evidence_key('callback',ev['provider'],ev['event_ref']))


class StatementIngress:
    def __init__(self, processor, principal, rail, *, tenant_id, provider_id):
        authorize_role(principal,'bank_statement')
        if principal.tenant_id!=tenant_id or rail.provider!=provider(provider_id):
            raise PaymentError('rail_scope_mismatch',403)
        self.clearing,self.principal,self.rail=Clearing(processor),principal,rail

    def ingest_next(self,cursor=None):
        batch=self.rail.statement_batch(cursor)
        if batch is None:return {'cursor':cursor,'imported':False}
        if batch['provider']!=self.rail.provider:raise PaymentError('rail_scope_mismatch',403)
        result=self.clearing.ingest(self.principal,batch['provider'],batch['batch_ref'],batch['opening'],batch['closing'],batch['credits'],batch['debits'],batch['rows'],evidence_key('statement',batch['provider'],batch['batch_ref']))
        # Caller persists this cursor only after successful commit. Retrying from
        # the previous cursor must return the same immutable batch from provider.
        return {'cursor':batch['cursor'],'imported':True,'result':result,'review_required':True}
