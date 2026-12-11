"""Opt-in private staging routes; no real card data or issuer-code endpoint."""
from fastapi import Request
from pydantic import Field, StrictInt
from .api import _Base
from .cards import require_user
from .identity import assert_membership

PREFIX = '/v3/cards/bank'

class Link(_Base):
    fixture: str = Field(min_length=1,max_length=32)
    request_id: str = Field(min_length=36,max_length=36)

class Authentication(_Base):
    request_id: str = Field(min_length=36,max_length=36)
    operation_ref: str = Field(min_length=36,max_length=36)
    amount: StrictInt = Field(gt=0,le=100_000_000)

class OTP(_Base):
    code: str = Field(pattern=r'^[0-9]{6}$')


def mount_bank_card_routes(app, processor, verifier, store):
    def run(request, action, *args, mfa=False, **kwargs):
        p=request.state.principal
        require_user(p)
        if mfa:
            verifier.require_mfa(p.identity)
        # Hold current IdP membership/session lock through the nonfinancial change.
        with processor._connect() as conn, conn.transaction():
            assert_membership(conn,p)
            return action(p,*args,**kwargs)

    @app.get(PREFIX)
    def directory(request: Request):
        return run(request,store.directory)

    @app.post(PREFIX+'/link')
    def link(request: Request,data: Link):
        return run(request,store.begin,data.request_id,fixture=data.fixture,mfa=True)

    @app.get(PREFIX+'/challenges/{cid}')
    def status(request: Request,cid: str):
        return run(request,store.status,cid)

    @app.post(PREFIX+'/challenges/{cid}/confirm')
    def confirm(request: Request,cid: str,data: OTP):
        return run(request,store.confirm,cid,data.code,mfa=True)

    @app.post(PREFIX+'/challenges/{cid}/cancel')
    def cancel(request: Request,cid: str,data: _Base):
        return run(request,store.cancel,cid)

    @app.post(PREFIX+'/{cid}/authenticate')
    def authenticate(request: Request,cid: str,data: Authentication):
        return run(request,store.begin,data.request_id,card_id=cid,amount=data.amount,operation_ref=data.operation_ref,mfa=True)

    @app.post(PREFIX+'/{cid}/primary')
    def primary(request: Request,cid: str,data: _Base):
        return run(request,store.primary,cid,mfa=True)

    @app.post(PREFIX+'/{cid}/revoke')
    def revoke(request: Request,cid: str,data: _Base):
        return run(request,store.revoke,cid,mfa=True)
