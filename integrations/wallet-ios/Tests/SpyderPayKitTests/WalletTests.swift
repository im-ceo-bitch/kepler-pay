import Foundation
import XCTest
@testable import SpyderPayKit
final class WalletTests:XCTestCase {
    let invoice="aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", merchant="bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", payer="cccccccc-cccc-4ccc-8ccc-cccccccccccc", card="dddddddd-dddd-4ddd-8ddd-dddddddddddd"
    func testHex() { XCTAssertEqual(Data(strictHex:"00abff"),Data([0,171,255])); XCTAssertNil(Data(strictHex:"0A")); XCTAssertNil(Data(strictHex:"a")) }
    func preview() throws -> InvoicePreview {let data=try JSONSerialization.data(withJSONObject:["id":invoice,"merchant_account":merchant,"expires_at":ISO8601DateFormatter().string(from:Date().addingTimeInterval(60)),"currency":"UZS","amount":5000,"sandbox":true,"requires_payment_approval":true]);return try JSONDecoder().decode(InvoicePreview.self,from:data)}
    func testPaymentIntentAndReceipt() throws { let p=try PaymentIntent(preview:preview(),payer:payer);try p.validate();let good=Receipt(id:invoice,state:"paid",merchant_account:merchant,payer_account:payer,payment_journal:card,amount:5000,refunded_total:0,currency:"UZS",real_money:false);try p.verify(good); XCTAssertThrowsError(try p.verify(Receipt(id:invoice,state:"paid",merchant_account:merchant,payer_account:payer,payment_journal:card,amount:5001,refunded_total:0,currency:"UZS",real_money:false))) }
    func testHTTPSOnly() { XCTAssertThrowsError(try WalletAPI(origin:URL(string:"http://example.com")!,token:{"a.b.c"}));XCTAssertThrowsError(try WalletAPI(origin:URL(string:"https://user@example.com")!,token:{"a.b.c"})) }
    func challenge() throws -> CardChallenge {let pub=Data([4])+Data(repeating:1,count:64);let date=Date().addingTimeInterval(60);let fields:[Any]=["spyderpay-card-proof-v1-prelicense",invoice,"tenant","owner","session","invoice_preview",card,pub.lowerHex,"nonce",invoice,merchant,5000,"UZS",Int(date.timeIntervalSince1970)];let data=try JSONSerialization.data(withJSONObject:fields);return CardChallenge(challenge_id:invoice,card_id:card,message_hex:data.lowerHex,expires_at:ISO8601DateFormatter().string(from:date),algorithm:"ECDSA-P256-SHA256-DER",sandbox:true,payment_authority:false)}
    func testCardIntentBinding() async throws {let c=FakeCard();let ch=try challenge();do {_ = try await CardProtocol.sign(ch,expected:.invoice(id:invoice,merchant:merchant,amount:5001),on:c);XCTFail("must reject")}catch{XCTAssertEqual(error as? WalletError,.mismatch)};let first=await c.commands;XCTAssertEqual(first,[]);let sig=try await CardProtocol.sign(ch,expected:.invoice(id:invoice,merchant:merchant,amount:5000),on:c);XCTAssertEqual(sig.first,0x30);let cmds=await c.commands;XCTAssertEqual(cmds.first,0x20);XCTAssertEqual(cmds.last,0x32)}
}
actor FakeCard:CardChannel {var commands:[UInt8]=[];func exchange(_ c:CardCommand) async throws -> Data {commands.append(c.instruction);switch c.instruction {case 0x20:return Data([4])+Data(repeating:1,count:64);case 0x32:return Data([0x30,6,2,1,1,2,1,1]);default:return Data()}}}

extension WalletTests {
    func testActivityRejectsRealMoneyAndCrossAccount() throws {
        let base: [String:Any] = ["account_id":payer,"currency":"UZS","real_money":false,"has_more":false,"activity":[["journal_id":card,"kind":"merchant_payment","created_at":"2026-11-24T00:00:00Z","currency":"UZS","amount":-5000,"invoice_id":invoice]]]
        func decode(_ d:[String:Any]) throws -> ActivityPage { try JSONDecoder().decode(ActivityPage.self,from:JSONSerialization.data(withJSONObject:d)) }
        let valid = try decode(base); try valid.validate(account:payer)
        XCTAssertThrowsError(try valid.validate(account:merchant))
        var changed = base; changed["real_money"] = true
        XCTAssertThrowsError(try decode(changed).validate(account:payer))
        changed = base; let item = (base["activity"] as! [[String:Any]])[0]; changed["activity"] = [item,item]
        XCTAssertThrowsError(try decode(changed).validate(account:payer))
    }
}
extension WalletTests {
    func testResolutionBinding() throws {
        let intent = try PaymentIntent(preview:preview(),payer:payer)
        let base:[String:Any] = ["invoice_id":invoice,"payer_account":payer,"merchant_account":merchant,"amount":5000,"currency":"UZS","state":"not_paid_final","real_money":false]
        func decode(_ d:[String:Any]) throws -> PaymentResolution { try JSONDecoder().decode(PaymentResolution.self,from:JSONSerialization.data(withJSONObject:d)) }
        try decode(base).validate(intent)
        var wrong=base;wrong["state"]="committed";XCTAssertThrowsError(try decode(wrong).validate(intent))
        wrong=base;wrong["amount"]=5001;XCTAssertThrowsError(try decode(wrong).validate(intent))
    }
}
extension WalletTests {
    func testAccountDirectoryFailClosed() throws {
        let base:[String:Any] = ["role":"customer","currency":"UZS","sandbox":true,"real_money":false,"has_more":false,"accounts":[["id":payer,"kind":"customer","currency":"UZS","status":"frozen","balance":0]]]
        func decode(_ d:[String:Any]) throws -> AccountDirectory {try JSONDecoder().decode(AccountDirectory.self,from:JSONSerialization.data(withJSONObject:d))}
        try decode(base).validate()
        for (key,value):(String,Any) in [("has_more",true),("real_money",true),("sandbox",false),("role","merchant")] {var bad=base;bad[key]=value;XCTAssertThrowsError(try decode(bad).validate())}
        var bad=base;let account=(base["accounts"] as! [[String:Any]])[0];bad["accounts"]=[account,account];XCTAssertThrowsError(try decode(bad).validate())
    }
}
extension WalletTests {
    func testTransferIntentAndResolutionBinding() throws {
        let t=try TransferIntent(source:payer,target:merchant,amount:5000)
        try t.validate()
        XCTAssertThrowsError(try TransferIntent(source:payer,target:payer,amount:1))
        XCTAssertThrowsError(try TransferIntent(source:payer,target:merchant,amount:0))
        let base:[String:Any]=["source":payer,"target":merchant,"amount":5000,"currency":"UZS","state":"committed","real_money":false,"journal_id":card]
        func decode(_ d:[String:Any]) throws -> TransferResolution {try JSONDecoder().decode(TransferResolution.self,from:JSONSerialization.data(withJSONObject:d))}
        try decode(base).validate(t)
        var bad=base;bad["target"]=invoice;XCTAssertThrowsError(try decode(bad).validate(t))
        bad=base;bad["state"]="cancelled";XCTAssertThrowsError(try decode(bad).validate(t))
        bad.removeValue(forKey:"journal_id");try decode(bad).validate(t)
    }
}
extension WalletTests {
    func testOAuthCallbackOnlyExactStateRedirectAndIssuer() throws {
        let redirect="com.spyder.wallet.pay://oauth/callback",issuer="https://identity.example",state="test-state"
        func code(_ url:String) throws -> String {try OAuthCallback.code(from:URL(string:url)!,redirect:redirect,state:state,issuer:issuer)}
        XCTAssertEqual(try code(redirect+"?state=test-state&code=a%2Bb%2Fc"),"a+b/c")
        for bad in [redirect+"?state=wrong&code=x",redirect+"?state=test-state&code=x&code=y",redirect+"?state=test-state&code=x&iss=https%3A%2F%2Fother.example",redirect+"?state=test-state&code=x&iss",redirect+"?state=test-state&code=x&error=access_denied",redirect+"?state=test-state&code=x#fragment",redirect+"?state=test-state&code=a%0Ab", "com.spyder.wallet.pay://other/callback?state=test-state&code=x","com.spyder.wallet.pay://oauth/other?state=test-state&code=x"] {XCTAssertThrowsError(try code(bad))}
    }
}

extension WalletTests {
    func testBankChallengeRejectsPaymentAuthorityAndChangedAmount() throws {
        let base:[String:Any] = ["challenge_id":invoice,"request_id":merchant,"card_id":card,"purpose":"authenticate","state":"pending","currency":"UZS","method":"simulated_3ds_challenge","operation_ref":payer,"amount":25000,"expires_at":1800000000,"attempts_remaining":5,"sandbox":true,"payment_authority":false]
        func decode(_ data:[String:Any]) throws -> SandboxBankCardChallenge {try JSONDecoder().decode(SandboxBankCardChallenge.self,from:JSONSerialization.data(withJSONObject:data))}
        let original=try decode(base);try original.validate()
        var changed=base;changed["payment_authority"]=true;XCTAssertThrowsError(try decode(changed).validate())
        changed=base;changed["amount"]=25001;XCTAssertThrowsError(try decode(changed).matches(original))
    }
    func testBankDirectoryRequiresOnePrimary() throws {
        let item:[String:Any] = ["id":card,"brand":"UZCARD","last4":"0001","state":"active","currency":"UZS","primary":true,"sandbox":true,"payment_authority":false]
        func decode(_ item:[String:Any]) throws -> SandboxBankCardDirectory {try JSONDecoder().decode(SandboxBankCardDirectory.self,from:JSONSerialization.data(withJSONObject:["cards":[item],"available":[],"sandbox":true,"payment_authority":false]))}
        try decode(item).validate();var bad=item;bad["primary"]=false;XCTAssertThrowsError(try decode(bad).validate())
    }
}

extension WalletTests {
    func testSandboxP2PValidation() throws {
        let base:[String:Any]=["id":invoice,"request_id":merchant,"source_card":card,"target_card":payer,"state":"pending","currency":"UZS","ledger":"virtual_bank","amount":100000,"fee":500,"total":100500,"created":1800000000,"expires":1800000300,"sandbox":true,"real_money":false]
        func decode(_ d:[String:Any]) throws -> SandboxP2P {try JSONDecoder().decode(SandboxP2P.self,from:JSONSerialization.data(withJSONObject:d))}
        let q=try decode(base);try q.validate()
        for (key,value):(String,Any) in [("fee",499),("total",100000),("real_money",true),("ledger","postgres"),("state","settled")] {var bad=base;bad[key]=value;XCTAssertThrowsError(try decode(bad).validate())}
        var bad=base;bad["target_card"]=invoice;XCTAssertThrowsError(try decode(bad).matches(q))
        var settled=base;settled["state"]="settled";settled["finalized"]=1800000020;try decode(settled).matches(q)
    }
    func testFundingConfirmedNotSettlement() throws {
        let base:[String:Any]=["id":invoice,"request_id":merchant,"card_id":card,"account":payer,"provider":"sandbox-bank","direction":"deposit","state":"confirmed","currency":"UZS","amount":25000,"created":1800000000,"expires":1800000300,"sandbox":true,"real_money":false,"payment_authority":false]
        func decode(_ d:[String:Any]) throws -> SandboxFunding {try JSONDecoder().decode(SandboxFunding.self,from:JSONSerialization.data(withJSONObject:d))}
        let q=try decode(base);try q.validate();XCTAssertNil(q.bank_state)
        var changed=base;changed["payment_authority"]=true;XCTAssertThrowsError(try decode(changed).validate())
        changed=base;changed["bank_state"]="settled";XCTAssertThrowsError(try decode(changed).validate());changed["bank_intent_id"]=card;try decode(changed).matches(q)
    }
}

extension WalletTests {
    func testSandboxCheckoutBinding() throws {
        let base:[String:Any]=["id":payer,"request_id":merchant,"invoice_id":invoice,"card_id":card,"merchant":"shop","state":"pending","currency":"UZS","ledger":"virtual_bank","amount":5000,"total":5000,"fee":0,"created":100,"expires":200,"sandbox":true,"real_money":false]
        func decode(_ d:[String:Any]) throws -> SandboxCheckout {try JSONDecoder().decode(SandboxCheckout.self,from:JSONSerialization.data(withJSONObject:d))}
        let q=try decode(base);try q.validate()
        for (k,v):(String,Any) in [("real_money",true),("ledger","postgres"),("merchant","other"),("amount",5001),("invoice_id",card),("state","paid")] {var bad=base;bad[k]=v;XCTAssertThrowsError(try decode(bad).matches(q))}
    }
    func testSandboxReceiptRejectsFiscalOrExcessRefund() throws {
        let base:[String:Any]=["id":payer,"request_id":merchant,"invoice_id":invoice,"card_id":card,"merchant":"shop","state":"paid","currency":"UZS","ledger":"virtual_bank","amount":5000,"total":5000,"fee":0,"created":100,"expires":200,"finalized":110,"sandbox":true,"real_money":false,"receipt_id":payer,"invoice_state":"paid","refunded_total":1000,"fiscal":false]
        func decode(_ d:[String:Any]) throws -> SandboxPaymentReceipt {try JSONDecoder().decode(SandboxPaymentReceipt.self,from:JSONSerialization.data(withJSONObject:d))}
        XCTAssertEqual(try decode(base).refunded_total,1000)
        for (k,v):(String,Any) in [("fiscal",true),("refunded_total",5001),("receipt_id",card),("invoice_state","refunded")] {var bad=base;bad[k]=v;XCTAssertThrowsError(try decode(bad))}
    }
}

extension WalletTests {
    func testSandboxMandateBinding() throws {
        let base:[String:Any]=["id":payer,"request_id":merchant,"offer_id":invoice,"card_id":card,"merchant":"shop","state":"active","currency":"UZS","ledger":"virtual_bank","cadence":"monthly","amount":100000,"max_runs":3,"max_total":300000,"paid_runs":0,"created":100,"approved":101,"first_due":200,"next_due":200,"ends":1000000,"retry_at":0,"sandbox":true,"real_money":false]
        func decode(_ d:[String:Any]) throws -> SandboxMandate {try JSONDecoder().decode(SandboxMandate.self,from:JSONSerialization.data(withJSONObject:d))}
        let q=try decode(base);try q.validate()
        for (k,v):(String,Any) in [("real_money",true),("max_total",400000),("merchant","other"),("cadence","weekly"),("first_due",201),("paid_runs",4)] {var bad=base;bad[k]=v;XCTAssertThrowsError(try decode(bad).matches(q))}
        var bad=base;bad.removeValue(forKey:"approved");XCTAssertThrowsError(try decode(bad).validate())
    }
    func testSandboxRecurringOfferValidation() throws {
        let base:[String:Any]=["id":invoice,"merchant":"shop","cadence":"monthly","currency":"UZS","ledger":"virtual_bank","amount":100000,"created":100,"sandbox":true,"real_money":false]
        func decode(_ d:[String:Any]) throws -> SandboxRecurringOffer {try JSONDecoder().decode(SandboxRecurringOffer.self,from:JSONSerialization.data(withJSONObject:d))}
        try decode(base).validate();var bad=base;bad["cadence"]="hourly";XCTAssertThrowsError(try decode(bad).validate());bad=base;bad["real_money"]=true;XCTAssertThrowsError(try decode(bad).validate())
    }
}

extension WalletTests {
    func testServiceAccountValidation() throws {
        let base:[String:Any]=["id":invoice,"merchant":"shop","service":"internet","name":"Internet","debt":120000,"saved":true,"created":100,"sandbox":true,"real_money":false,"currency":"UZS","ledger":"virtual_bank"]
        func decode(_ d:[String:Any]) throws -> SandboxServiceAccount {try JSONDecoder().decode(SandboxServiceAccount.self,from:JSONSerialization.data(withJSONObject:d))}
        let a=try decode(base);try a.validate();XCTAssertEqual(a.debt,120000)
        for (k,v):(String,Any) in [("debt",-1),("service","unknown"),("real_money",true),("ledger","postgres")] {var bad=base;bad[k]=v;XCTAssertThrowsError(try decode(bad).validate())}
    }
    func testCheckoutServiceBindingCannotChange() throws {
        let base:[String:Any]=["id":payer,"request_id":merchant,"invoice_id":invoice,"card_id":card,"merchant":"shop","state":"pending","currency":"UZS","ledger":"virtual_bank","amount":5000,"total":5000,"fee":0,"created":100,"expires":200,"sandbox":true,"real_money":false,"service_account_id":merchant,"service_code":"internet"]
        func decode(_ d:[String:Any]) throws -> SandboxCheckout {try JSONDecoder().decode(SandboxCheckout.self,from:JSONSerialization.data(withJSONObject:d))}
        let q=try decode(base);try q.validate()
        var bad=base;bad["service_account_id"]=invoice;XCTAssertThrowsError(try decode(bad).matches(q))
        bad=base;bad.removeValue(forKey:"service_code");XCTAssertThrowsError(try decode(bad).validate())
    }
}
