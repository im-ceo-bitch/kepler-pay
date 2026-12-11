"""Private recurring consent API; execution is server-side only."""
from typing import Literal
from fastapi import Request
from pydantic import Field, StrictInt
from .api import _Base
from .identity import assert_membership
from .traffic_gate import require_open_for
from .cards import require_user
from spyderpay_core.sandbox.payments import merchant
from spyderpay_core.sandbox.autopay import Autopay

PREFIX='/v3/sandbox/autopay'
Cadence=Literal['daily','weekly','monthly']

class Offer(_Base):
    request_id:str=Field(min_length=36,max_length=36)
    amount:StrictInt=Field(gt=0,le=1_000_000)
    cadence:Cadence

class Prepare(_Base):
    request_id:str=Field(min_length=36,max_length=36)
    offer_id:str=Field(min_length=36,max_length=36)
    card_id:str=Field(min_length=36,max_length=36)
    expected_merchant:str=Field(min_length=1,max_length=128)
    expected_amount:StrictInt=Field(gt=0,le=1_000_000)
    cadence:Cadence
    first_due:StrictInt
    ends:StrictInt
    max_runs:StrictInt=Field(ge=1,le=24)

class Approve(_Base):
    challenge_id:str=Field(min_length=36,max_length=36)


def mount_autopay_routes(app,processor,verifier,movement):
    store=Autopay(movement)
    def run(request,action,*args,seller=False,mfa=False,gate=False):
        p=request.state.principal
        if seller:merchant(p)
        else:require_user(p)
        if mfa:verifier.require_mfa(p.identity)
        with processor._connect() as conn,conn.transaction():
            assert_membership(conn,p)
            if gate:require_open_for(conn,'sandbox_autopay')
            return action(p,*args)

    @app.post(PREFIX+'/offers')
    def offer(request:Request,data:Offer):return run(request,store.offer,data.request_id,data.amount,data.cadence,seller=True,mfa=True)
    @app.get(PREFIX+'/offers/{oid}')
    def preview(request:Request,oid:str):return run(request,store.preview,oid)
    @app.post(PREFIX+'/mandates')
    def prepare(request:Request,data:Prepare):return run(request,store.prepare,data.request_id,data.offer_id,data.card_id,data.expected_merchant,data.expected_amount,data.cadence,data.first_due,data.ends,data.max_runs)
    @app.get(PREFIX+'/mandates')
    def list_mandates(request:Request):return run(request,store.list)
    @app.get(PREFIX+'/mandates/{mid}')
    def status(request:Request,mid:str):return run(request,store.status,mid)
    @app.post(PREFIX+'/mandates/{mid}/approve')
    def approve(request:Request,mid:str,data:Approve):return run(request,store.approve,mid,data.challenge_id,mfa=True,gate=True)
    @app.post(PREFIX+'/mandates/{mid}/pause')
    def pause(request:Request,mid:str,data:_Base):return run(request,store.change,mid,'pause')
    @app.post(PREFIX+'/mandates/{mid}/resume')
    def resume(request:Request,mid:str,data:_Base):return run(request,store.change,mid,'resume',mfa=True,gate=True)
    @app.post(PREFIX+'/mandates/{mid}/cancel')
    def cancel(request:Request,mid:str,data:_Base):return run(request,store.change,mid,'cancel')
    @app.get(PREFIX+'/mandates/{mid}/history')
    def history(request:Request,mid:str):return run(request,store.history,mid)
