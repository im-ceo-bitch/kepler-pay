import {test} from 'node:test';
import assert from 'node:assert/strict';
import {PartnerClient,signature} from './partner.mjs';
const secret=Buffer.from(Array.from({length:32},(_,i)=>i));
const config={origin:'https://sandbox.example.test',keyId:'merchant-demo',secret,ca:'test-ca',cert:'test-cert',key:'test-key',environment:'sandbox'};
test('Python sign_v3 interoperability vector',()=>{
  assert.equal(signature(secret,'merchant-demo','/v3/partner/orders/status',Buffer.from('{}'),'1800000000','abcdefghijklmnopqrstuvwxyz'),'aa5fa96a5fe72f5c73c173bfbc7334a27360856d828b77e56776c82aa47ca7b1');
});
test('reject live, plain HTTP and missing client certificate',()=>{
  for(const patch of [{environment:'production'},{origin:'http://sandbox.example.test'},{cert:null},{origin:'https://user@sandbox.example.test'}])assert.throws(()=>new PartnerClient({...config,...patch}));
});
test('reject invalid order inputs before network',()=>{
  const client=new PartnerClient(config);const account='11111111-1111-4111-8111-111111111111';
  assert.throws(()=>client.createOrder(account,'order',1.5));assert.throws(()=>client.createOrder(account,'order',100,61));assert.throws(()=>client.orderStatus(account,'../bad'));assert.throws(()=>client.orderStatus('bad','order'));
});
import {verifyBusinessEvent} from './partner.mjs';
test('business event Python interoperability and tamper detection',()=>{
  const e={desk_id:'11111111-1111-4111-8111-111111111111',seq:1,order_id:'demo-1',invoice_id:'22222222-2222-4222-8222-222222222222',kind:'invoice.paid',state:'paid',amount:150000,refunded_total:0,created:1800000000,currency:'UZS',sandbox:true,real_money:false,ledger:'virtual_bank',signature:'df5d347e08d4c4f4d74600dd93b65e483f0fab4cd3e86efe9cd8d9364841afea'};
  assert.equal(verifyBusinessEvent(secret,e),true);
  for(const patch of [{amount:150001},{state:'pending'},{sandbox:false},{seq:2},{desk_id:e.invoice_id},{signature:'0'.repeat(64)}])assert.equal(verifyBusinessEvent(secret,{...e,...patch}),false);
});
test('invalid business calls are rejected before network',()=>{
  const c=new PartnerClient(config),d='11111111-1111-4111-8111-111111111111';
  assert.throws(()=>c.createBusinessOrder(d,'order',1000001));assert.throws(()=>c.businessOrderStatus('bad','order'));assert.throws(()=>c.businessEvents(d,-1));assert.throws(()=>c.businessEvents(d,0,21));
});
import {consumeBusinessEvents} from './business-events.mjs';
test('event consumer does not acknowledge failed callback',async()=>{
  const client={businessEvents:async()=>({events:[{seq:2},{seq:5}],next_cursor:5})};const committed=[];
  await assert.rejects(()=>consumeBusinessEvents(client,'desk',0,async(e,c)=>{if(e.seq===5)throw Error('retry');committed.push(c.next_cursor);}),/retry/);
  assert.deepEqual(committed,[2]);
  const cursor=await consumeBusinessEvents({businessEvents:async()=>({events:[{seq:5}],next_cursor:5})},'desk',2,async(e,c)=>committed.push(c.next_cursor));assert.equal(cursor,5);assert.deepEqual(committed,[2,5]);
});
