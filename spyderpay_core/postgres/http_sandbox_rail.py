"""Reference bilateral sandbox protocol, NOT an actual bank's API.
No ledger mutations. All ambiguous dispatch outcomes remain unknown.
"""
import hashlib
import hmac
import http.client
import json
import re
import secrets
import ssl
import time
from urllib.parse import urlsplit
from .banking import provider, reference
from .clearing import validate_batch
from .rail_contract import RailInstruction, DispatchResult
from .sandbox_rail import canonical
from spyderpay_core.ledger import PaymentError

MAX_RESPONSE = 262144
PATHS = {'submit':'/sandbox/v1/instructions', 'lookup':'/sandbox/v1/status', 'statement':'/sandbox/v1/statements'}


class SandboxHTTPS:
    """Fixed provisioned hostname, mutual TLS, no redirects/proxy/retries.
    Network ACL and DNS controls are additionally required at deployment.
    """
    def __init__(self, origin, *, approved_host, ca_file, cert_file, key_file, environment):
        u = urlsplit(origin)
        if (environment != 'sandbox' or not isinstance(approved_host,str)
                or not re.fullmatch(r'[a-z0-9-]+(?:\.[a-z0-9-]+)+', approved_host)
                or not any(x in ('sandbox','test','uat') or x.startswith(('sandbox-','test-','uat-')) for x in approved_host.split('.'))
                or u.scheme!='https' or u.netloc!=approved_host or u.path not in ('','/') or u.query or u.fragment):
            raise ValueError('explicit_sandbox_https_origin_required')
        if not all(isinstance(x,str) and x for x in (ca_file,cert_file,key_file)):
            raise ValueError('mutual_tls_files_required')
        self.host=approved_host
        self.context=ssl.create_default_context(cafile=ca_file)
        self.context.minimum_version=ssl.TLSVersion.TLSv1_2
        self.context.load_cert_chain(cert_file,key_file)

    def post(self,path,body,headers):
        if path not in PATHS.values() or not isinstance(body,bytes) or len(body)>16384:
            raise ValueError('invalid_partner_request')
        conn=http.client.HTTPSConnection(self.host,timeout=5,context=self.context)
        try:
            conn.request('POST',path,body=body,headers={**headers,'Content-Type':'application/json','Accept':'application/json','Connection':'close'})
            response=conn.getresponse()
            if response.status!=200 or response.getheader('Content-Type','').split(';')[0].strip().lower()!='application/json':
                raise ValueError('unconfirmed_partner_response')
            result=response.read(MAX_RESPONSE+1)
            headers=response.getheaders()
            if len(result)>MAX_RESPONSE or len({k.lower() for k,_ in headers})!=len(headers):
                raise ValueError('invalid_partner_response')
            return result,dict(headers)
        finally:
            conn.close()


def signature(key,channel,stamp,body):
    return hmac.new(key,canonical(['spyderpay-bank-sandbox-v1',channel,stamp,hashlib.sha256(body).hexdigest()]),hashlib.sha256).hexdigest()


def signed_headers(key,channel,body,now):
    stamp=str(now)
    return {'X-Rail-Timestamp':stamp,'X-Rail-Signature':signature(key,channel,stamp,body)}


def verify(key,channel,raw,headers,now):
    try:
        if not isinstance(raw,bytes) or len(raw)>MAX_RESPONSE:raise ValueError()
        norm={k.lower():v for k,v in headers.items()}
        if len(norm)!=len(headers):raise ValueError()
        stamp,sig=norm['x-rail-timestamp'],norm['x-rail-signature']
        if not re.fullmatch(r'[0-9]{10}',stamp) or not re.fullmatch(r'[0-9a-f]{64}',sig) or abs(now-int(stamp))>120:raise ValueError()
        if not hmac.compare_digest(sig,signature(key,channel,stamp,raw)):raise ValueError()
        obj=json.loads(raw)
        if not isinstance(obj,dict) or canonical(obj)!=raw:raise ValueError()
        return obj
    except (ValueError,TypeError,KeyError,AttributeError,RecursionError):
        raise PaymentError('invalid_rail_message',401) from None


class HttpSandboxRail:
    def __init__(self,provider_id,transport,*,request_key,response_key,callback_key,statement_key,environment,clock=None):
        keys=(request_key,response_key,callback_key,statement_key)
        if environment!='sandbox' or any(type(k) is not bytes or len(k)<32 for k in keys) or len(set(keys))!=4:
            raise ValueError('sandbox_and_independent_keys_required')
        self.provider=provider(provider_id)
        self.transport=transport
        self.request_key,self.response_key,self.callback_key,self.statement_key=keys
        self.clock=clock or (lambda:int(time.time()))

    def _call(self,channel,payload):
        request_id=secrets.token_hex(16)
        body=canonical({'provider':self.provider,'request_id':request_id,**payload})
        raw,headers=self.transport.post(PATHS[channel],body,signed_headers(self.request_key,'request:'+channel,body,self.clock()))
        obj=verify(self.statement_key if channel=='statement' else self.response_key,'response:'+channel,raw,headers,self.clock())
        if obj.pop('provider',None)!=self.provider or obj.pop('request_id',None)!=request_id:
            raise PaymentError('rail_response_binding_mismatch',409)
        return obj

    def _dispatch(self,channel,ref,payload):
        try:
            obj=self._call(channel,{'reference':ref,**payload})
            if set(obj)!={'reference','state'} or obj['reference']!=ref or obj['state'] not in ('accepted','unknown'):
                return DispatchResult(ref,'unknown')
            return DispatchResult(ref,obj['state'])
        except Exception:
            return DispatchResult(ref,'unknown')

    def submit(self,instruction):
        if not isinstance(instruction,RailInstruction) or instruction.provider!=self.provider:
            raise PaymentError('rail_instruction_mismatch',422)
        return self._dispatch('submit',instruction.idempotency_reference,{'instruction_digest':instruction.digest,'direction':instruction.direction,'amount':instruction.amount,'currency':instruction.currency,'beneficiary_ref':instruction.beneficiary_ref})

    def lookup(self,idempotency_reference):
        return self._dispatch('lookup',reference(idempotency_reference),{})

    def verify_callback(self,raw_body,headers):
        obj=verify(self.callback_key,'callback',raw_body,headers,self.clock())
        if obj.pop('provider',None)!=self.provider:raise PaymentError('rail_provider_mismatch',409)
        try:
            amount=obj['amount'] if obj['status']=='settled' else 0
            c,d=(amount,0) if obj['direction']=='deposit' else (0,amount)
            validate_batch(self.provider,'callback-validation',0,c-d,c,d,[obj])
        except (KeyError,TypeError):
            raise PaymentError('invalid_rail_callback',422) from None
        return {'provider':self.provider,**obj,'payload_digest':hashlib.sha256(raw_body).hexdigest()}

    def statement_batch(self,cursor=None):
        if cursor is not None:reference(cursor)
        obj=self._call('statement',{'cursor':cursor})
        if obj=={'previous_cursor':cursor,'batch':None}:return None
        if set(obj)!={'previous_cursor','batch'} or obj['previous_cursor']!=cursor or not isinstance(obj['batch'],dict):
            raise PaymentError('rail_statement_cursor_mismatch',409)
        b=obj['batch']
        if set(b)!={'batch_ref','opening','closing','credits','debits','rows','digest','cursor'} or reference(b['cursor'])==cursor:
            raise PaymentError('invalid_rail_statement',422)
        digest=validate_batch(self.provider,b['batch_ref'],b['opening'],b['closing'],b['credits'],b['debits'],b['rows'])
        if digest!=b['digest']:raise PaymentError('rail_statement_digest_mismatch',409)
        return {'provider':self.provider,'previous_cursor':cursor,**b}

    def fetch_statement(self,cursor):
        b=self.statement_batch(cursor)
        return (b['rows'],b['cursor']) if b else ([],cursor)
