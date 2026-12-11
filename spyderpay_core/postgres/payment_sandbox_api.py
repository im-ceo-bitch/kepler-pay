"""Private opt-in checkout. All financial mutations require MFA and open gate."""
from fastapi import Request
from pydantic import Field, StrictInt
from .api import _Base
from .identity import assert_membership
from .traffic_gate import require_open_for
from .cards import require_user
from spyderpay_core.sandbox.payments import Payments, merchant

PREFIX='/v3/sandbox/payments'

class Create(_Base):
    request_id: str=Field(min_length=36,max_length=36)
    amount: StrictInt=Field(gt=0,le=1_000_000)
    ttl: StrictInt=Field(default=15,ge=1,le=60)

class Prepare(_Base):
    request_id: str=Field(min_length=36,max_length=36)
    invoice_id: str=Field(min_length=36,max_length=36)
    card_id: str=Field(min_length=36,max_length=36)
    expected_merchant: str=Field(min_length=1,max_length=128)
    expected_amount: StrictInt=Field(gt=0,le=1_000_000)

class Execute(_Base):
    challenge_id: str=Field(min_length=36,max_length=36)

class Refund(_Base):
    request_id: str=Field(min_length=36,max_length=36)
    amount: StrictInt=Field(gt=0,le=1_000_000)


def mount_payment_routes(app,processor,verifier,movement):
    store=Payments(movement)
    def run(request,action,*args,seller=False,financial=False,mfa=False):
        p=request.state.principal
        if seller:merchant(p)
        else:require_user(p)
        if financial or mfa:verifier.require_mfa(p.identity)
        with processor._connect() as conn,conn.transaction():
            assert_membership(conn,p)
            if financial:require_open_for(conn,'sandbox_payment')
            return action(p,*args)

    @app.post(PREFIX+'/invoices')
    def create(request:Request,data:Create):return run(request,store.create,data.request_id,data.amount,data.ttl,seller=True,mfa=True)
    @app.get(PREFIX+'/invoices/{iid}')
    def status(request:Request,iid:str):return run(request,store.merchant_status,iid,seller=True)
    @app.post(PREFIX+'/invoices/{iid}/cancel')
    def cancel_invoice(request:Request,iid:str,data:_Base):return run(request,store.cancel_invoice,iid,seller=True,mfa=True)
    @app.get(PREFIX+'/invoices/{iid}/preview')
    def preview(request:Request,iid:str):return run(request,store.preview,iid)
    @app.post(PREFIX+'/checkout')
    def prepare(request:Request,data:Prepare):return run(request,store.prepare,data.request_id,data.invoice_id,data.card_id,data.expected_merchant,data.expected_amount)
    @app.get(PREFIX+'/checkout/{op}')
    def checkout(request:Request,op:str):return run(request,store.status,op)
    @app.post(PREFIX+'/checkout/{op}/execute')
    def execute(request:Request,op:str,data:Execute):return run(request,store.execute,op,data.challenge_id,financial=True)
    @app.post(PREFIX+'/checkout/{op}/cancel')
    def cancel(request:Request,op:str,data:_Base):return run(request,store.cancel,op)
    @app.get(PREFIX+'/checkout/{op}/receipt')
    def receipt(request:Request,op:str):return run(request,store.receipt,op)
    @app.post(PREFIX+'/invoices/{iid}/refund')
    def refund(request:Request,iid:str,data:Refund):return run(request,store.refund,iid,data.request_id,data.amount,seller=True,financial=True)
    @app.get(PREFIX+'/merchant/balance')
    def balance(request:Request):return run(request,store.merchant_balance,seller=True)
