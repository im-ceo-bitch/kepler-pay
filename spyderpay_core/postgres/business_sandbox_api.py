"""Private business API and token-only checkout preview."""
from html import escape
from fastapi import Request
from fastapi.responses import HTMLResponse
from pydantic import Field, StrictInt, StrictBool
from .api import _Base
from .identity import assert_membership
from .traffic_gate import require_open_for
from spyderpay_core.sandbox.business import Business, sign_event
from spyderpay_core.sandbox.payments import merchant
PREFIX='/v3/sandbox/business'
PARTNER_PREFIX='/v3/partner/sandbox/business'
CHECKOUT_PREFIX='/v3/sandbox/checkout/'
class Name(_Base):
    name:str=Field(min_length=1,max_length=80)
class Create(Name):
    request_id:str=Field(min_length=36,max_length=36)
class Enabled(_Base):
    active:StrictBool
class Grant(Enabled):
    subject:str=Field(min_length=1,max_length=128)
class Lookup(_Base):
    desk_id:str=Field(min_length=36,max_length=36)
    order_id:str=Field(min_length=1,max_length=96)
class Order(Lookup):
    amount:StrictInt=Field(gt=0,le=1000000)
    ttl_minutes:StrictInt=Field(default=15,ge=1,le=60)
class Events(_Base):
    desk_id:str=Field(min_length=36,max_length=36)
    after:StrictInt=Field(default=0,ge=0,le=2**53-1)
    limit:StrictInt=Field(default=20,ge=1,le=20)

def render_checkout(info):
    link=f'<p><a href="{escape(info["payment_link"],quote=True)}">Открыть Spider Pay</a></p>' if info['state']=='pending' else ''
    return HTMLResponse('<!doctype html><html lang="ru"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Spider Pay Sandbox</title></head><body><main><h1>Spider Pay — Sandbox</h1><p>Тестовый счёт. Реальные деньги не принимаются.</p><h2>'+escape(info['name'])+'</h2><p>'+f'{info["amount"]:,}'.replace(',',' ')+' UZS</p><p>'+escape(info['state'])+'</p>'+link+'<p>Подтверждение оплаты только в авторизованном приложении.</p></main></body></html>')

def mount_business_routes(app,processor,verifier,movement,credentials):
    store=Business(movement)
    def run(request,action,*args,mutate=False,partner=False,safe=False):
        p=request.state.principal
        if not partner:
            merchant(p)
            if mutate:verifier.require_mfa(p.identity)
        with processor._connect() as conn,conn.transaction():
            if not partner:assert_membership(conn,p)
            if mutate and not safe:require_open_for(conn,'sandbox_business')
            if partner:return action(p,*args,partner=True)
            return action(p,*args)
    @app.post(PREFIX+'/profile')
    def profile(request:Request,data:Name):return run(request,store.profile,data.name,mutate=True)
    @app.get(PREFIX+'/directory')
    def directory(request:Request):return run(request,store.directory)
    @app.post(PREFIX+'/stores')
    def create_store(request:Request,data:Create):return run(request,store.create_store,data.request_id,data.name,mutate=True)
    @app.post(PREFIX+'/stores/{sid}/desks')
    def create_desk(request:Request,sid:str,data:Create):return run(request,store.create_desk,sid,data.request_id,data.name,mutate=True)
    @app.post(PREFIX+'/desks/{did}/enable')
    def enable(request:Request,did:str,data:Enabled):return run(request,store.enable,did,data.active,mutate=True,safe=not data.active)
    @app.post(PREFIX+'/desks/{did}/grant')
    def grant(request:Request,did:str,data:Grant):return run(request,store.grant,did,data.subject,data.active,mutate=True,safe=not data.active)
    @app.post(PREFIX+'/orders/create')
    def order(request:Request,data:Order):return run(request,store.order,data.desk_id,data.order_id,data.amount,data.ttl_minutes,mutate=True)
    @app.post(PREFIX+'/orders/status')
    def status(request:Request,data:Lookup):return run(request,store.order,data.desk_id,data.order_id)
    @app.get(PREFIX+'/desks/{did}/report')
    def report(request:Request,did:str):return run(request,store.report,did)
    @app.post(PREFIX+'/events')
    def events(request:Request,data:Events):return run(request,store.events,data.desk_id,data.after,data.limit)
    @app.post(PARTNER_PREFIX+'/orders/create')
    def partner_order(request:Request,data:Order):return run(request,store.order,data.desk_id,data.order_id,data.amount,data.ttl_minutes,mutate=True,partner=True)
    @app.post(PARTNER_PREFIX+'/orders/status')
    def partner_status(request:Request,data:Lookup):return run(request,store.order,data.desk_id,data.order_id,partner=True)
    @app.post(PARTNER_PREFIX+'/events')
    def partner_events(request:Request,data:Events):
        result=run(request,store.events,data.desk_id,data.after,data.limit,partner=True)
        secret=credentials[request.state.principal.key_id].service.secret
        result['events']=[e|{'signature':sign_event(secret,e)} for e in result['events']]
        return result
    @app.get(CHECKOUT_PREFIX+'{token}',response_class=HTMLResponse)
    def checkout(token:str):return render_checkout(store.public_checkout(token))
