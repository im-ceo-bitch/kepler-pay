"""Private service catalogue and billing; existing engines execute payments."""
from typing import Literal
from fastapi import Request
from pydantic import Field, StrictInt, StrictBool
from .api import _Base
from .identity import assert_membership
from .traffic_gate import require_open_for
from .cards import require_user
from spyderpay_core.sandbox.payments import merchant
from spyderpay_core.sandbox.services import Services
PREFIX='/v3/sandbox/services'
class Provision(_Base):
    request_id:str=Field(min_length=36,max_length=36)
    service:Literal['mobile','internet','electricity','gas','water','government','education']
    customer:str=Field(min_length=1,max_length=96)
class Bill(_Base):
    request_id:str=Field(min_length=36,max_length=36)
    amount:StrictInt=Field(gt=0,le=1_000_000)
class Offer(Bill):
    cadence:Literal['daily','weekly','monthly']
class Template(_Base):
    saved:StrictBool

def mount_services_routes(app,processor,verifier,movement):
    store=Services(movement)
    def run(request,action,*args,seller=False,mfa=False,gate=False):
        p=request.state.principal
        if seller:merchant(p)
        else:require_user(p)
        if mfa:verifier.require_mfa(p.identity)
        with processor._connect() as conn,conn.transaction():
            assert_membership(conn,p)
            if gate:require_open_for(conn,'sandbox_services')
            return action(p,*args)
    @app.get(PREFIX+'/catalog')
    def catalog(request:Request):return run(request,store.catalog)
    @app.get(PREFIX+'/accounts')
    def accounts(request:Request):return run(request,store.accounts)
    @app.get(PREFIX+'/accounts/{aid}')
    def account(request:Request,aid:str):return run(request,store.account,aid)
    @app.post(PREFIX+'/accounts/{aid}/template')
    def template(request:Request,aid:str,data:Template):return run(request,store.save,aid,data.saved)
    @app.post(PREFIX+'/accounts/{aid}/invoice')
    def invoice(request:Request,aid:str,data:Bill):return run(request,store.invoice,aid,data.request_id,data.amount,gate=True)
    @app.get(PREFIX+'/accounts/{aid}/offers')
    def offers(request:Request,aid:str):return run(request,store.offers,aid)
    @app.post(PREFIX+'/merchant/accounts')
    def provision(request:Request,data:Provision):return run(request,store.provision,data.request_id,data.service,data.customer,seller=True,mfa=True,gate=True)
    @app.post(PREFIX+'/merchant/accounts/{aid}/bills')
    def bill(request:Request,aid:str,data:Bill):return run(request,store.bill,aid,data.request_id,data.amount,seller=True,mfa=True,gate=True)
    @app.post(PREFIX+'/merchant/accounts/{aid}/offers')
    def offer(request:Request,aid:str,data:Offer):return run(request,store.offer,aid,data.request_id,data.amount,data.cadence,seller=True,mfa=True,gate=True)
