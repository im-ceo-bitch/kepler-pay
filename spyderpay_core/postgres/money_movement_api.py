"""Opt-in P2P test routes. Never mount in hardened runtime."""
from typing import Literal
from fastapi import Request
from pydantic import Field, StrictInt
from .api import _Base
from .identity import assert_membership
from .cards import require_user
from .traffic_gate import require_open_for
from spyderpay_core.sandbox.funding_requests import FundingRequests
from spyderpay_core.ledger import PaymentError

PREFIX='/v3/sandbox/movement'

class Prepare(_Base):
    request_id: str = Field(min_length=36,max_length=36)
    source_card: str = Field(min_length=36,max_length=36)
    target_card: str = Field(min_length=36,max_length=36)
    amount: StrictInt = Field(gt=0,le=1_000_000)

class Execute(_Base):
    challenge_id: str = Field(min_length=36,max_length=36)


class FundingPrepare(_Base):
    request_id: str = Field(min_length=36,max_length=36)
    card_id: str = Field(min_length=36,max_length=36)
    account: str = Field(min_length=36,max_length=36)
    direction: Literal['deposit','withdrawal']
    amount: StrictInt = Field(gt=0,le=1_000_000)


def mount_movement_routes(app,processor,verifier,movement):
    funding=FundingRequests(movement)
    def run(request,action,*args,mfa=False,financial=False,account=None):
        p=request.state.principal; require_user(p)
        if mfa: verifier.require_mfa(p.identity)
        with processor._connect() as conn,conn.transaction():
            assert_membership(conn,p)
            if financial:require_open_for(conn,'sandbox_movement')
            if account is not None:
                row=conn.execute("SELECT id FROM sp_accounts WHERE id=%s AND tenant_id=%s AND owner_id=%s AND kind='customer' AND status='active' FOR SHARE",(account,p.tenant_id,p.subject)).fetchone()
                if not row:raise PaymentError('account_not_found',404)
            return action(p,*args)

    @app.post(PREFIX+'/p2p')
    def prepare(request:Request,data:Prepare):
        return run(request,movement.prepare,data.request_id,data.source_card,data.target_card,data.amount)

    @app.get(PREFIX+'/p2p/{op}')
    def status(request:Request,op:str):return run(request,movement.status,op)

    @app.post(PREFIX+'/p2p/{op}/execute')
    def execute(request:Request,op:str,data:Execute):return run(request,movement.execute,op,data.challenge_id,mfa=True,financial=True)

    @app.post(PREFIX+'/p2p/{op}/cancel')
    def cancel(request:Request,op:str,data:_Base):return run(request,movement.cancel,op)

    @app.get(PREFIX+'/activity')
    def activity(request:Request):return run(request,movement.activity)

    @app.get(PREFIX+'/cards/{cid}/balance')
    def balance(request:Request,cid:str):return run(request,movement.balance,cid)

    @app.post(PREFIX+'/funding')
    def prepare_funding(request:Request,data:FundingPrepare):
        from spyderpay_core.sandbox.bank_cards import uid
        return run(request,funding.prepare,data.request_id,data.card_id,data.account,data.direction,data.amount,account=uid(data.account))

    @app.get(PREFIX+'/funding/{op}')
    def funding_status(request:Request,op:str):
        p=request.state.principal;require_user(p)
        with processor._connect() as conn,conn.transaction():
            assert_membership(conn,p)
            result=funding.status(p,op)
            row=conn.execute("SELECT i.id,i.state FROM sp_bank_intents i JOIN sp_accounts a ON a.id=i.account_id WHERE i.tenant_id=%s AND i.consent_ref=%s AND i.account_id=%s AND i.provider=%s AND i.direction=%s AND i.amount=%s AND a.owner_id=%s AND a.kind='customer'",(p.tenant_id,'funding-'+op,result['account'],result['provider'],result['direction'],result['amount'],p.subject)).fetchone()
            return {**result,'bank_intent_id':str(row['id']) if row else None,'bank_state':row['state'] if row else None}

    @app.post(PREFIX+'/funding/{op}/confirm')
    def funding_confirm(request:Request,op:str,data:Execute):return run(request,funding.confirm,op,data.challenge_id,mfa=True,financial=True)

    @app.post(PREFIX+'/funding/{op}/cancel')
    def funding_cancel(request:Request,op:str,data:_Base):return run(request,funding.cancel,op)

    @app.post(PREFIX+'/funding/{op}/attest')
    def funding_attest(request:Request,op:str,data:_Base):return funding.attest(processor,request.state.principal,op)
