/** Private merchant server-to-server SDK. Do not bundle in web/mobile clients. */
import { createHash, createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import { request } from 'node:https';
const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ORDER=/^[A-Za-z0-9][A-Za-z0-9._:-]{0,95}$/;
export function signature(secret,kid,path,body,stamp,nonce){
  const digest=createHash('sha256').update(body).digest('hex');
  return createHmac('sha256',secret).update(JSON.stringify(['spyderpay-s2s-v3',kid,'POST',path,digest,stamp,nonce,''])).digest('hex');
}
export class PartnerClient {
  #secret; #tls; #origin; #kid;
  constructor({origin,keyId,secret,ca,cert,key,environment}) {
    const u=new URL(origin);
    if(environment!=='sandbox'||u.protocol!=='https:'||u.username||u.password||u.pathname!=='/'||u.search||u.hash||!/^[A-Za-z0-9_.:-]{3,64}$/.test(keyId)||!Buffer.isBuffer(secret)||secret.length<32||!ca||!cert||!key)throw Error('invalid_sandbox_partner_config');
    this.#origin=u.origin;this.#kid=keyId;this.#secret=Buffer.from(secret);this.#tls={ca,cert,key,minVersion:'TLSv1.2',rejectUnauthorized:true};
  }
  #call(operation,account,order,extra={}) {
    if(typeof account!=='string'||!UUID.test(account)||typeof order!=='string'||!ORDER.test(order))throw Error('invalid_order');
    const path=`/v3/partner/orders/${operation}`;
    return this.#request(path,{merchant_account:account,order_id:order,...extra},result=>{
      if(result.order_id!==order||result.real_money!==false||result.sandbox!==true||!UUID.test(result.invoice_id)||result.currency!=='UZS'||!Number.isSafeInteger(result.amount)||!['pending','paid','refunded','cancelled'].includes(result.state)||(extra.amount!==undefined&&result.amount!==extra.amount))throw Error('invalid_partner_response');return result;
    });
  }
  #request(path,payload,validate) {
    const body=Buffer.from(JSON.stringify(payload));
    const stamp=String(Math.floor(Date.now()/1000));const nonce=randomBytes(24).toString('base64url');
    const headers={'Content-Type':'application/json','Content-Length':body.length,'X-Spyder-Key-Id':this.#kid,'X-Spyder-Timestamp':stamp,'X-Spyder-Nonce':nonce,'X-Spyder-Signature':signature(this.#secret,this.#kid,path,body,stamp,nonce)};
    return new Promise((resolve,reject)=>{
      const req=request(this.#origin+path,{...this.#tls,method:'POST',headers,agent:false,signal:AbortSignal.timeout(10000)},res=>{
        if(res.statusCode!==200){res.destroy();reject(Error(`partner_http_${res.statusCode}`));return;}
        const chunks=[];let size=0;
        res.on('data',part=>{size+=part.length;if(size>16384){res.destroy(Error('response_too_large'));return;}chunks.push(part);});
        res.on('error',reject);res.on('end',()=>{
          try{resolve(validate(JSON.parse(Buffer.concat(chunks))));}catch(e){reject(e);}
        });
      });req.on('error',reject);req.end(body);
    });
  }
  #businessOrder(operation,desk,order,extra={}) {
    if(typeof desk!=='string'||!UUID.test(desk)||typeof order!=='string'||!ORDER.test(order))throw Error('invalid_order');
    return this.#request(`/v3/partner/sandbox/business/orders/${operation}`,{desk_id:desk,order_id:order,...extra},r=>{
      if(r.desk_id!==desk||r.order_id!==order||!UUID.test(r.invoice_id)||!sandbox(r)||!Number.isSafeInteger(r.amount)||r.amount<1||r.amount>1000000||!Number.isSafeInteger(r.refunded_total)||r.refunded_total<0||r.refunded_total>r.amount||!['pending','paid','refunded','cancelled','expired'].includes(r.state)||!/^\/v3\/sandbox\/checkout\/[0-9a-f]{64}$/.test(r.checkout_path)||(extra.amount!==undefined&&r.amount!==extra.amount))throw Error('invalid_business_response');
      return r;
    });
  }
  createBusinessOrder(desk,order,amount,ttl=15){
    if(!Number.isSafeInteger(amount)||amount<1||amount>1000000||!Number.isInteger(ttl)||ttl<1||ttl>60)throw Error('invalid_order_amount');
    return this.#businessOrder('create',desk,order,{amount,ttl_minutes:ttl});
  }
  businessOrderStatus(desk,order){return this.#businessOrder('status',desk,order);}
  businessEvents(desk,after=0,limit=20){
    if(typeof desk!=='string'||!UUID.test(desk)||!Number.isSafeInteger(after)||after<0||!Number.isInteger(limit)||limit<1||limit>20)throw Error('invalid_event_cursor');
    return this.#request('/v3/partner/sandbox/business/events',{desk_id:desk,after,limit},r=>{
      if(!sandbox(r)||!Array.isArray(r.events)||r.events.length>limit)throw Error('invalid_events');
      let last=after;
      for(const e of r.events){if(e.desk_id!==desk||e.seq<=last||!verifyBusinessEvent(this.#secret,e))throw Error('invalid_event');last=e.seq;}
      if(r.next_cursor!==last)throw Error('invalid_cursor');return r;
    });
  }
  createOrder(account,order,amount,ttl=15){
    if(!Number.isSafeInteger(amount)||amount<1||amount>100000000||!Number.isInteger(ttl)||ttl<1||ttl>60)throw Error('invalid_order_amount');
    return this.#call('create',account,order,{amount,ttl_minutes:ttl});
  }
  orderStatus(account,order){return this.#call('status',account,order);}
}

function sandbox(r){return r&&r.sandbox===true&&r.real_money===false&&r.currency==='UZS'&&r.ledger==='virtual_bank';}
export function verifyBusinessEvent(secret,e){
  if(!sandbox(e)||!UUID.test(e.desk_id)||!UUID.test(e.invoice_id)||!ORDER.test(e.order_id)||!Number.isSafeInteger(e.seq)||e.seq<1||!Number.isSafeInteger(e.created)||e.created<0||!Number.isSafeInteger(e.amount)||e.amount<1||e.amount>1000000||!Number.isSafeInteger(e.refunded_total)||e.refunded_total<0||e.refunded_total>e.amount||!['invoice.created','invoice.paid','invoice.cancelled','invoice.expired','invoice.refund'].includes(e.kind)||!['pending','paid','cancelled','expired','refunded'].includes(e.state)||typeof e.signature!=='string'||!/^[0-9a-f]{64}$/.test(e.signature))return false;
  const body=JSON.stringify(['spiderpay-business-event-v1',e.desk_id,e.seq,e.order_id,e.invoice_id,e.kind,e.state,e.amount,e.refunded_total,e.created,'UZS',true,false]);
  return timingSafeEqual(Buffer.from(e.signature,'hex'),createHmac('sha256',secret).update(body).digest());
}
