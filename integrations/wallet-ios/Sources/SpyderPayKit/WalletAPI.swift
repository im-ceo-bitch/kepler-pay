import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

public enum WalletError: Error, Equatable { case invalidInput, invalidResponse, http(Int), mismatch, unsupportedCard }
public struct Account: Decodable, Sendable { public let id, kind, currency, status: String; public let balance: Int64 }
public struct AccountDirectory: Decodable, Sendable {
    public let accounts: [Account]
    public let role, currency: String
    public let has_more, sandbox, real_money: Bool
    public func validate() throws {
        guard role == "customer",currency == "UZS",sandbox,!real_money,!has_more,
              accounts.count <= 100,Set(accounts.map(\.id)).count == accounts.count,
              accounts.allSatisfy({$0.kind == "customer" && $0.currency == "UZS" && ["active","frozen","closed"].contains($0.status) && (0...900_000_000_000_000_000).contains($0.balance) && UUID(uuidString:$0.id) != nil}) else {throw WalletError.invalidResponse}
    }
}

public struct InvoicePreview: Decodable, Sendable {
    public let id, merchant_account, expires_at, currency: String
    public let amount: Int64
    public let sandbox, requires_payment_approval: Bool
    public func validate() throws {
        guard UUID(uuidString:id) != nil, UUID(uuidString:merchant_account) != nil, amount > 0, amount <= 100_000_000, currency == "UZS", sandbox, requires_payment_approval else { throw WalletError.invalidResponse }
        let parser = ISO8601DateFormatter(); parser.formatOptions = [.withInternetDateTime,.withFractionalSeconds]
        let expiry = parser.date(from:expires_at) ?? ISO8601DateFormatter().date(from:expires_at)
        guard let expiry, expiry > Date() else { throw WalletError.invalidResponse }
    }
}
public struct Approval: Decodable, Sendable {
    public let approval_id, expires_at, state: String
    public let real_money: Bool
    public let operation: String?
    public let details: Details?
    public struct Details: Decodable, Sendable { public let invoice_id, merchant_account, currency: String; public let amount: Int64 }
}
public struct Receipt: Decodable, Sendable {
    public let id, state, merchant_account, payer_account, payment_journal: String
    public let amount: Int64
    public let refunded_total: Int64?
    public let currency: String?
    public let real_money: Bool?
}
public struct CardChallenge: Decodable, Sendable {
    public let challenge_id, card_id, message_hex, expires_at, algorithm: String
    public let sandbox, payment_authority: Bool
    public func message() throws -> Data {
        guard UUID(uuidString:challenge_id) != nil, UUID(uuidString:card_id) != nil, sandbox, !payment_authority, algorithm == "ECDSA-P256-SHA256-DER", message_hex.count <= 4096, let data = Data(strictHex:message_hex) else { throw WalletError.invalidResponse }
        let parser = ISO8601DateFormatter(); parser.formatOptions = [.withInternetDateTime,.withFractionalSeconds]
        guard let expiry = parser.date(from:expires_at) ?? ISO8601DateFormatter().date(from:expires_at), expiry > Date(), expiry.timeIntervalSinceNow <= 120 else { throw WalletError.invalidResponse }
        guard let fields = try JSONSerialization.jsonObject(with:data) as? [Any], fields.count == 14, fields[0] as? String == "spyderpay-card-proof-v1-prelicense", fields[1] as? String == challenge_id, fields[6] as? String == card_id else { throw WalletError.invalidResponse }
        return data
    }
}
public struct CardProof: Decodable, Sendable {
    public let card_id, state: String
    public let hardware_attested, requires_payment_approval: Bool?
}
public extension Data {
    init?(strictHex: String) {
        let bytes = Array(strictHex.utf8); guard bytes.count % 2 == 0 else { return nil }
        func digit(_ x: UInt8) -> UInt8? { if (48...57).contains(x) {return x-48}; if (97...102).contains(x) {return x-87}; return nil }
        var out = Data(); for i in stride(from:0,to:bytes.count,by:2) { guard let a = digit(bytes[i]), let b = digit(bytes[i+1]) else {return nil}; out.append(a*16+b) }; self=out
    }
    var lowerHex: String { map { String(format:"%02x",$0) }.joined() }
}
/// Never follows redirects or stores a bearer token in persistent URLSession storage.
private final class NoRedirect: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
}
public struct PaymentIntent: Codable, Sendable {
    public let invoice, merchant, payer, idempotency: String
    public let amount: Int64
    public init(preview: InvoicePreview, payer: String, reference: UUID = UUID()) throws {
        try preview.validate(); guard UUID(uuidString:payer) != nil else { throw WalletError.invalidInput }
        invoice=preview.id.lowercased(); merchant=preview.merchant_account.lowercased(); amount=preview.amount; self.payer=payer.lowercased(); idempotency="wallet-pay-"+reference.uuidString.lowercased()
    }
    public func validate() throws {
        guard [invoice,merchant,payer].allSatisfy({UUID(uuidString:$0) != nil}), amount>0, amount<=100_000_000, idempotency.hasPrefix("wallet-pay-"), UUID(uuidString:String(idempotency.dropFirst(11))) != nil else { throw WalletError.invalidInput }
    }
    public func verify(_ receipt: Receipt) throws {
        guard receipt.id.lowercased() == invoice.lowercased(), receipt.merchant_account.lowercased() == merchant.lowercased(), receipt.payer_account.lowercased() == payer.lowercased(), receipt.amount == amount, UUID(uuidString:receipt.payment_journal) != nil, ["paid","refunded"].contains(receipt.state), receipt.currency == nil || receipt.currency == "UZS", receipt.real_money != true, receipt.refunded_total.map({(0...amount).contains($0)}) ?? true else { throw WalletError.mismatch }
    }
}
public struct LedgerActivity: Decodable, Sendable, Identifiable {
    public let journal_id, kind, created_at, currency: String
    public let amount: Int64
    public let invoice_id: String?
    public var id: String { journal_id }
}
public struct ActivityPage: Decodable, Sendable {
    public let account_id, currency: String
    public let real_money, has_more: Bool
    public let activity: [LedgerActivity]
    public func validate(account: String) throws {
        guard account_id == account.lowercased(), currency == "UZS", !real_money,
              activity.count <= 50, Set(activity.map(\.id)).count == activity.count,
              activity.allSatisfy({ UUID(uuidString: $0.journal_id) != nil && $0.currency == "UZS" && $0.amount != 0 && (-900_000_000_000_000_000...900_000_000_000_000_000).contains($0.amount) && ($0.invoice_id.map { UUID(uuidString: $0) != nil } ?? true) })
        else { throw WalletError.invalidResponse }
    }
}
public struct RegisteredCard: Decodable, Sendable, Identifiable {
    public let id, created_at: String
    public let revoked_at: String?
}
public struct CardDirectory: Decodable, Sendable {
    public let cards: [RegisteredCard]
    public let sandbox, hardware_attested: Bool
}
public struct CardRevocation: Decodable, Sendable {
    public let card_id, state: String
    public let sandbox: Bool
}
public struct PaymentResolution: Decodable, Sendable {
    public let invoice_id, payer_account, merchant_account, currency, state: String
    public let amount: Int64
    public let real_money: Bool
    public let receipt: Receipt?
    public func validate(_ intent: PaymentIntent) throws {
        guard invoice_id == intent.invoice, payer_account == intent.payer, merchant_account == intent.merchant,
              amount == intent.amount, currency == "UZS", !real_money else {throw WalletError.mismatch}
        switch state {
        case "committed":
            guard let receipt, receipt.real_money == false, receipt.currency == "UZS", let refunded=receipt.refunded_total, (0...intent.amount).contains(refunded) else {throw WalletError.invalidResponse}
            try intent.verify(receipt)
        case "not_paid_final", "unresolved": guard receipt == nil else {throw WalletError.invalidResponse}
        default: throw WalletError.invalidResponse
        }
    }
}
public struct TransferIntent: Codable, Sendable {
    public let source, target, idempotency: String
    public let amount: Int64
    public init(source:String,target:String,amount:Int64,reference:UUID=UUID()) throws {
        self.source=source.lowercased();self.target=target.lowercased();self.amount=amount
        self.idempotency="wallet-transfer-"+reference.uuidString.lowercased();try validate()
    }
    public func validate() throws {
        guard UUID(uuidString:source) != nil,UUID(uuidString:target) != nil,source != target,
              source==source.lowercased(),target==target.lowercased(),(1...100_000_000).contains(amount),
              idempotency.hasPrefix("wallet-transfer-"),idempotency==idempotency.lowercased(),UUID(uuidString:String(idempotency.dropFirst(16))) != nil else {throw WalletError.invalidInput}
    }
}
public struct TransferApproval: Decodable, Sendable {
    public let approval_id, expires_at, state: String
    public let operation: String?
    public let real_money: Bool
    public let details: Details?
    public struct Details: Decodable, Sendable {public let source,target,currency:String;public let amount:Int64}
    public func validate(_ intent:TransferIntent) throws {
        guard UUID(uuidString:approval_id) != nil,state=="mfa_required",operation=="transfer",!real_money,
              details?.source==intent.source,details?.target==intent.target,details?.amount==intent.amount,details?.currency=="UZS" else {throw WalletError.mismatch}
    }
}
public struct TransferPosting: Decodable, Sendable {
    public let journal_id,source,target,currency:String
    public let amount:Int64
    public func validate(_ intent:TransferIntent) throws {
        guard UUID(uuidString:journal_id) != nil,source==intent.source,target==intent.target,amount==intent.amount,currency=="UZS" else {throw WalletError.mismatch}
    }
}
public struct TransferResolution: Decodable, Sendable {
    public let source,target,currency,state:String
    public let amount:Int64
    public let real_money:Bool
    public let journal_id:String?
    public func validate(_ intent:TransferIntent) throws {
        guard source==intent.source,target==intent.target,amount==intent.amount,currency=="UZS",!real_money else {throw WalletError.mismatch}
        if state=="committed" {guard let journal_id,UUID(uuidString:journal_id) != nil else {throw WalletError.invalidResponse}}
        else {guard ["unresolved","cancelled"].contains(state),journal_id==nil else {throw WalletError.invalidResponse}}
    }
}
public actor WalletAPI {
    public typealias TokenProvider = @Sendable () async throws -> String
    private let origin: URL, session: URLSession, token: TokenProvider
    public init(origin: URL, token: @escaping TokenProvider) throws {
        guard let c = URLComponents(url:origin,resolvingAgainstBaseURL:false), c.scheme == "https", c.host != nil, c.user == nil, c.password == nil, c.query == nil, c.fragment == nil, ["","/"].contains(c.path) else { throw WalletError.invalidInput }
        self.origin=origin; self.token=token
        let config = URLSessionConfiguration.ephemeral; config.urlCache=nil; config.httpCookieStorage=nil; config.urlCredentialStorage=nil; config.timeoutIntervalForRequest=10; config.timeoutIntervalForResource=15
        session=URLSession(configuration:config,delegate:NoRedirect(),delegateQueue:nil)
    }
    private func request<T:Decodable>(_ path: String, method: String="GET", body: [String:Any]?=nil, idem: String?=nil, approval: String?=nil) async throws -> T {
        guard let url=URL(string:path,relativeTo:origin)?.absoluteURL, url.host == origin.host, url.scheme == origin.scheme, url.port == origin.port else {throw WalletError.invalidInput}
        var r=URLRequest(url:url); r.httpMethod=method; r.cachePolicy = .reloadIgnoringLocalCacheData
        let t=try await token(); guard t.utf8.count<=8192, t.range(of:"^[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+$",options:.regularExpression) != nil else {throw WalletError.invalidInput}
        r.setValue("Bearer "+t,forHTTPHeaderField:"Authorization"); r.setValue("application/json",forHTTPHeaderField:"Accept")
        if let body {r.httpBody=try JSONSerialization.data(withJSONObject:body); r.setValue("application/json",forHTTPHeaderField:"Content-Type")}
        if let idem {r.setValue(idem,forHTTPHeaderField:"Idempotency-Key")}; if let approval {r.setValue(try id(approval),forHTTPHeaderField:"X-Spyder-Approval")}
        try Task.checkCancellation()
        let (data,response)=try await session.data(for:r); guard let http=response as? HTTPURLResponse else {throw WalletError.invalidResponse}; guard http.statusCode==200 else {throw WalletError.http(http.statusCode)}; guard data.count<=131072 else {throw WalletError.invalidResponse}
        return try JSONDecoder().decode(T.self,from:data)
    }
    private func id(_ s:String) throws -> String {guard UUID(uuidString:s) != nil else {throw WalletError.invalidInput};return s.lowercased()}
    public func accounts() async throws -> [Account] {
        let r:AccountDirectory=try await request("/v3/accounts");try r.validate();return r.accounts
    }
    public func preview(qr:String) async throws -> InvoicePreview {guard qr.count<=2048, qr.range(of:"^[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+$",options:.regularExpression) != nil else {throw WalletError.invalidInput};let p:InvoicePreview=try await request("/v3/pos/preview",method:"POST",body:["token":qr]);try p.validate();return p}
    /// Persist PaymentIntent before sending. Present amount/merchant for consent. Then invoke external IdP MFA.
    public func challenge(_ intent:PaymentIntent) async throws -> Approval {try intent.validate();let a:Approval=try await request("/v3/approvals",method:"POST",body:["operation":"pay_invoice","invoice_id":intent.invoice,"payer":intent.payer,"expected_amount":intent.amount,"expected_merchant":intent.merchant],idem:intent.idempotency);guard a.state=="mfa_required", !a.real_money, a.operation=="pay_invoice", a.details?.invoice_id==intent.invoice, a.details?.merchant_account==intent.merchant, a.details?.amount==intent.amount, a.details?.currency=="UZS", UUID(uuidString:a.approval_id) != nil else {throw WalletError.mismatch};return a}
    /// The token provider MUST now supply the fresh step-up token in the same IdP session.
    public func confirm(_ challenge:Approval) async throws -> Approval {guard challenge.state=="mfa_required", !challenge.real_money else {throw WalletError.invalidInput};let a:Approval=try await request("/v3/approvals/"+id(challenge.approval_id)+"/confirm",method:"POST",body:[:]);guard a.approval_id==challenge.approval_id,a.state=="confirmed",!a.real_money else {throw WalletError.mismatch};return a}
    public func pay(_ intent:PaymentIntent,confirmed:Approval) async throws -> Receipt {try intent.validate();guard confirmed.state=="confirmed",!confirmed.real_money else {throw WalletError.invalidInput};let r:Receipt=try await request("/v3/invoices/"+id(intent.invoice)+"/pay",method:"POST",body:["payer_account":intent.payer],idem:intent.idempotency,approval:confirmed.approval_id);try intent.verify(r);return r}
    /// After an uncertain POST, do NOT create another sale or intent. Query the original receipt first.
    public func recover(_ intent:PaymentIntent) async throws -> Receipt {try intent.validate();let r:Receipt=try await request("/v3/invoices/"+id(intent.invoice)+"/receipt");guard r.real_money==false,r.currency=="UZS" else {throw WalletError.invalidResponse};try intent.verify(r);return r}
    public func enroll(publicKey:Data) async throws -> CardChallenge {guard publicKey.count==65, publicKey.first==4 else {throw WalletError.invalidInput};let r:CardChallenge=try await request("/v3/cards/enroll",method:"POST",body:["public_key":publicKey.lowerHex]);_ = try r.message();return r}
    public func cardPreview(card:String,invoice:String) async throws -> CardChallenge {let r:CardChallenge=try await request("/v3/cards/"+id(card)+"/preview",method:"POST",body:["invoice_id":try id(invoice)]);guard r.card_id==card.lowercased() else {throw WalletError.mismatch};_ = try r.message();return r}
    public func proof(_ challenge:CardChallenge,signature:Data) async throws -> CardProof { _ = try challenge.message();guard (8...72).contains(signature.count),signature.first==0x30 else {throw WalletError.invalidInput};let r:CardProof=try await request("/v3/cards/challenges/"+id(challenge.challenge_id)+"/proof",method:"POST",body:["signature":signature.lowerHex]);guard r.card_id==challenge.card_id, ["enrolled","possession_verified"].contains(r.state),r.hardware_attested != true, r.state != "possession_verified" || r.requires_payment_approval==true else {throw WalletError.invalidResponse};return r }
    public func activity(account: String) async throws -> ActivityPage {
        let account = try id(account)
        let result: ActivityPage = try await request("/v3/accounts/"+account+"/activity")
        try result.validate(account:account); return result
    }
    public func receipt(invoice: String, payer: String) async throws -> Receipt {
        let r: Receipt = try await request("/v3/invoices/"+id(invoice)+"/receipt")
        guard r.id == invoice.lowercased(), r.payer_account == payer.lowercased(), r.real_money == false,
              r.currency == "UZS", ["paid","refunded"].contains(r.state), r.amount > 0,
              UUID(uuidString:r.payment_journal) != nil, UUID(uuidString:r.merchant_account) != nil,
              let refunded = r.refunded_total, (0...r.amount).contains(refunded) else {throw WalletError.mismatch}
        return r
    }
    public func cards() async throws -> CardDirectory {
        let r: CardDirectory = try await request("/v3/cards")
        guard r.sandbox, !r.hardware_attested, r.cards.count <= 100,
              Set(r.cards.map(\.id)).count == r.cards.count, r.cards.allSatisfy({UUID(uuidString:$0.id) != nil}) else {throw WalletError.invalidResponse}
        return r
    }
    public func revokeCard(_ card: String) async throws -> CardRevocation {
        let r:CardRevocation = try await request("/v3/cards/"+id(card)+"/revoke",method:"POST",body:[:])
        guard r.card_id == card.lowercased(), r.state == "revoked", r.sandbox else {throw WalletError.mismatch}; return r
    }

    public func resolve(_ intent: PaymentIntent) async throws -> PaymentResolution {
        try intent.validate()
        let r:PaymentResolution = try await request("/v3/invoices/"+id(intent.invoice)+"/resolution",method:"POST",body:["payer_account":intent.payer,"expected_merchant":intent.merchant,"expected_amount":intent.amount])
        try r.validate(intent); return r
    }

    public func transferChallenge(_ intent:TransferIntent) async throws -> TransferApproval {
        try intent.validate()
        let r:TransferApproval=try await request("/v3/approvals",method:"POST",body:["operation":"transfer","source":intent.source,"target":intent.target,"amount":intent.amount],idem:intent.idempotency)
        try r.validate(intent);return r
    }
    public func confirmTransfer(_ challenge:TransferApproval,intent:TransferIntent) async throws -> TransferApproval {
        try challenge.validate(intent)
        let r:TransferApproval=try await request("/v3/approvals/"+id(challenge.approval_id)+"/confirm",method:"POST",body:[:])
        guard r.approval_id==challenge.approval_id,r.state=="confirmed",!r.real_money else {throw WalletError.mismatch};return r
    }
    public func transfer(_ intent:TransferIntent,confirmed:TransferApproval) async throws -> TransferPosting {
        try intent.validate();guard confirmed.state=="confirmed",!confirmed.real_money else {throw WalletError.invalidInput}
        let r:TransferPosting=try await request("/v3/transfers",method:"POST",body:["source":intent.source,"target":intent.target,"amount":intent.amount],idem:intent.idempotency,approval:confirmed.approval_id)
        try r.validate(intent);return r
    }
    public func resolveTransfer(_ intent:TransferIntent,cancel:Bool=false) async throws -> TransferResolution {
        try intent.validate()
        let r:TransferResolution=try await request(cancel ? "/v3/transfers/cancel":"/v3/transfers/resolution",method:"POST",body:["source":intent.source,"target":intent.target,"amount":intent.amount,"idempotency":intent.idempotency])
        try r.validate(intent);return r
    }

}

// Bank cards are separate from the P-256 Spider Card protocol. Sandbox only.
public struct SandboxBankCard: Decodable, Sendable, Identifiable {
    public let id, brand, last4, state, currency: String
    public let primary, sandbox, payment_authority: Bool
    public func validate() throws {
        guard UUID(uuidString:id) != nil, ["UZCARD","HUMO"].contains(brand), last4.range(of:"^[0-9]{4}$",options:.regularExpression) != nil,
              ["active","revoked"].contains(state), state != "revoked" || !primary, currency == "UZS", sandbox, !payment_authority else {throw WalletError.invalidResponse}
    }
}
public struct SandboxCardFixture: Decodable, Sendable, Identifiable {
    public let fixture, brand, last4: String
    public var id:String { fixture }
    public func validate() throws {
        guard (fixture == "virtual-card-alice" && brand == "UZCARD" && last4 == "0001") || (fixture == "virtual-card-bob" && brand == "HUMO" && last4 == "0002") else {throw WalletError.invalidResponse}
    }
}
public struct SandboxBankCardDirectory: Decodable, Sendable {
    public let cards: [SandboxBankCard]
    public let available: [SandboxCardFixture]
    public let sandbox, payment_authority: Bool
    public func validate() throws {
        guard sandbox, !payment_authority, cards.count + available.count <= 2, Set(cards.map(\.id)).count == cards.count,
              Set(available.map(\.fixture)).count == available.count, cards.filter(\.primary).count == (cards.isEmpty ? 0 : 1), cards.allSatisfy({$0.state == "active"}) else {throw WalletError.invalidResponse}
        for card in cards {try card.validate()}; for fixture in available {try fixture.validate()}
    }
}
public struct SandboxBankCardChallenge: Decodable, Sendable {
    public let challenge_id, request_id, card_id, purpose, state, currency, method: String
    public let fixture, operation_ref: String?
    public let amount: Int64?
    public let expires_at: Int64
    public let attempts_remaining: Int
    public let sandbox, payment_authority: Bool
    public func validate() throws {
        guard [challenge_id,request_id,card_id].allSatisfy({UUID(uuidString:$0) != nil}), sandbox, !payment_authority, currency == "UZS", expires_at > 0,
              ["pending","verified","locked","expired","cancelled"].contains(state), (0...5).contains(attempts_remaining), (state == "locked") == (attempts_remaining == 0) else {throw WalletError.invalidResponse}
        if purpose == "link" {
            guard method == "sandbox_otp", let fixture, ["virtual-card-alice","virtual-card-bob"].contains(fixture), amount == nil, operation_ref == nil else {throw WalletError.invalidResponse}
        } else {
            guard purpose == "authenticate", method == "simulated_3ds_challenge", fixture == nil, let amount, (1...100_000_000).contains(amount), let operation_ref, UUID(uuidString:operation_ref) != nil else {throw WalletError.invalidResponse}
        }
    }
    public func matches(_ original:SandboxBankCardChallenge) throws {
        try validate(); try original.validate()
        guard challenge_id == original.challenge_id, card_id == original.card_id, request_id == original.request_id, purpose == original.purpose, fixture == original.fixture, operation_ref == original.operation_ref, amount == original.amount, expires_at == original.expires_at else {throw WalletError.mismatch}
    }
}
public extension WalletAPI {
    func bankCards() async throws -> SandboxBankCardDirectory {
        let r:SandboxBankCardDirectory=try await request("/v3/cards/bank"); try r.validate(); return r
    }
    /// Persist requestID until outcome is known. Reuse it to recover an uncertain POST.
    func beginBankCardLink(fixture:String, requestID:UUID) async throws -> SandboxBankCardChallenge {
        guard ["virtual-card-alice","virtual-card-bob"].contains(fixture) else {throw WalletError.invalidInput}
        let req=requestID.uuidString.lowercased()
        let r:SandboxBankCardChallenge=try await request("/v3/cards/bank/link",method:"POST",body:["fixture":fixture,"request_id":req]); try r.validate()
        guard r.purpose == "link", r.fixture == fixture, r.request_id == req else {throw WalletError.mismatch};return r
    }
    func beginBankCardAuthentication(card:String, amount:Int64, operation:UUID, requestID:UUID) async throws -> SandboxBankCardChallenge {
        let cid=try id(card), req=requestID.uuidString.lowercased(), op=operation.uuidString.lowercased()
        guard (1...100_000_000).contains(amount) else {throw WalletError.invalidInput}
        let r:SandboxBankCardChallenge=try await request("/v3/cards/bank/"+cid+"/authenticate",method:"POST",body:["request_id":req,"operation_ref":op,"amount":amount]);try r.validate()
        guard r.purpose == "authenticate",r.card_id == cid,r.request_id == req,r.operation_ref == op,r.amount == amount else {throw WalletError.mismatch};return r
    }
    func bankCardChallengeStatus(_ challenge:SandboxBankCardChallenge) async throws -> SandboxBankCardChallenge {
        try challenge.validate();let r:SandboxBankCardChallenge=try await request("/v3/cards/bank/challenges/"+id(challenge.challenge_id));try r.matches(challenge);return r
    }
    func confirmBankCard(_ challenge:SandboxBankCardChallenge, code:String) async throws -> SandboxBankCardChallenge {
        try challenge.validate();guard challenge.state == "pending",code.range(of:"^[0-9]{6}$",options:.regularExpression) != nil else {throw WalletError.invalidInput}
        let r:SandboxBankCardChallenge=try await request("/v3/cards/bank/challenges/"+id(challenge.challenge_id)+"/confirm",method:"POST",body:["code":code]);try r.matches(challenge);return r
    }
    func cancelBankCardChallenge(_ challenge:SandboxBankCardChallenge) async throws -> SandboxBankCardChallenge {
        try challenge.validate();let r:SandboxBankCardChallenge=try await request("/v3/cards/bank/challenges/"+id(challenge.challenge_id)+"/cancel",method:"POST",body:[:]);try r.matches(challenge);return r
    }
    func setPrimaryBankCard(_ card:String) async throws -> SandboxBankCard {
        let cid=try id(card);let r:SandboxBankCard=try await request("/v3/cards/bank/"+cid+"/primary",method:"POST",body:[:]);try r.validate()
        guard r.id == cid, r.primary, r.state == "active" else {throw WalletError.mismatch};return r
    }
    func revokeBankCard(_ card:String) async throws -> SandboxBankCard {
        let cid=try id(card);let r:SandboxBankCard=try await request("/v3/cards/bank/"+cid+"/revoke",method:"POST",body:[:]);try r.validate()
        guard r.id == cid, r.state == "revoked" else {throw WalletError.mismatch};return r
    }
}

// Local virtual-bank movement only. Confirmed funding is NOT settlement.
public struct SandboxP2P: Decodable, Sendable {
    public let id, request_id, source_card, target_card, state, currency, ledger: String
    public let amount, fee, total, created, expires: Int64
    public let finalized: Int64?
    public let reason: String?
    public let sandbox, real_money: Bool
    public func validate() throws {
        guard [id,request_id,source_card,target_card].allSatisfy({UUID(uuidString:$0) != nil}), source_card != target_card,
              sandbox, !real_money, currency == "UZS", ledger == "virtual_bank", (1...1_000_000).contains(amount),
              fee == (amount*50+9999)/10000, total == amount+fee, created > 0, expires > created,
              ["pending","settled","declined","cancelled","expired"].contains(state), (finalized == nil) == (state == "pending") else {throw WalletError.invalidResponse}
    }
    public func matches(_ original:SandboxP2P) throws {
        try validate(); try original.validate()
        guard id==original.id, request_id==original.request_id, source_card==original.source_card,target_card==original.target_card,amount==original.amount,fee==original.fee,total==original.total,created==original.created,expires==original.expires else {throw WalletError.mismatch}
    }
}
public struct SandboxCardBalance: Decodable,Sendable {
    public let card_id,currency:String
    public let balance:Int64
    public let sandbox,real_money:Bool
    public func validate(card:String) throws {
        guard card_id==card, UUID(uuidString:card_id) != nil,currency=="UZS",balance>=0,balance<=15_000_000,sandbox,!real_money else {throw WalletError.invalidResponse}
    }
}
public struct SandboxFunding: Decodable,Sendable {
    public let id,request_id,card_id,account,provider,direction,state,currency:String
    public let amount,created,expires:Int64
    public let sandbox,real_money,payment_authority:Bool
    public let bank_intent_id,bank_state:String?
    public func validate() throws {
        guard [id,request_id,card_id,account].allSatisfy({UUID(uuidString:$0) != nil}),provider.hasPrefix("sandbox-"),["deposit","withdrawal"].contains(direction),
              ["pending","confirmed","cancelled","expired"].contains(state),(1...1_000_000).contains(amount),created>0,expires>created,sandbox,!real_money,!payment_authority,currency=="UZS" else {throw WalletError.invalidResponse}
        if let bank_intent_id {guard UUID(uuidString:bank_intent_id) != nil,state=="confirmed",let bank_state,["created","authorized","submitted","unknown","settled","failed","cancelled"].contains(bank_state) else {throw WalletError.invalidResponse}}
        else if bank_state != nil {throw WalletError.invalidResponse}
    }
    public func matches(_ original:SandboxFunding) throws {
        try validate();try original.validate()
        guard id==original.id,request_id==original.request_id,card_id==original.card_id,account==original.account,provider==original.provider,direction==original.direction,amount==original.amount,created==original.created,expires==original.expires else {throw WalletError.mismatch}
    }
}
public struct SandboxMovementActivity:Decodable,Sendable {
    public struct Entry:Decodable,Sendable {
        public let operation:SandboxP2P
        public let direction:String
        public init(from decoder:Decoder) throws {
            operation=try SandboxP2P(from:decoder)
            let c=try decoder.container(keyedBy:Keys.self);direction=try c.decode(String.self,forKey:.direction)
            try operation.validate()
            guard direction=="outgoing" || (direction=="incoming" && operation.state=="settled") else {throw WalletError.invalidResponse}
        }
        enum Keys:String,CodingKey {case direction}
    }
    public let operations:[Entry]
    public let sandbox,real_money:Bool
    public func validate() throws {guard sandbox,!real_money,operations.count<=50,Set(operations.map(\.operation.id)).count==operations.count else {throw WalletError.invalidResponse}}
}
public extension WalletAPI {
    func prepareSandboxP2P(source:String,target:String,amount:Int64,requestID:UUID) async throws -> SandboxP2P {
        let s=try id(source), t=try id(target), req=requestID.uuidString.lowercased()
        guard s != t,(1...1_000_000).contains(amount) else {throw WalletError.invalidInput}
        let r:SandboxP2P=try await request("/v3/sandbox/movement/p2p",method:"POST",body:["source_card":s,"target_card":t,"amount":amount,"request_id":req]);try r.validate()
        guard r.source_card==s,r.target_card==t,r.amount==amount,r.request_id==req else {throw WalletError.mismatch};return r
    }
    func sandboxP2PStatus(_ q:SandboxP2P) async throws -> SandboxP2P {try q.validate();let r:SandboxP2P=try await request("/v3/sandbox/movement/p2p/"+id(q.id));try r.matches(q);return r}
    func executeSandboxP2P(_ q:SandboxP2P,challenge:SandboxBankCardChallenge) async throws -> SandboxP2P {
        try q.validate();try challenge.validate();guard challenge.state=="verified",challenge.card_id==q.source_card,challenge.operation_ref==q.id,challenge.amount==q.total else {throw WalletError.mismatch}
        let r:SandboxP2P=try await request("/v3/sandbox/movement/p2p/"+id(q.id)+"/execute",method:"POST",body:["challenge_id":challenge.challenge_id]);try r.matches(q);return r
    }
    func cancelSandboxP2P(_ q:SandboxP2P) async throws -> SandboxP2P {try q.validate();let r:SandboxP2P=try await request("/v3/sandbox/movement/p2p/"+id(q.id)+"/cancel",method:"POST",body:[:]);try r.matches(q);return r}
    func sandboxCardBalance(_ card:String) async throws -> SandboxCardBalance {let c=try id(card);let r:SandboxCardBalance=try await request("/v3/sandbox/movement/cards/"+c+"/balance");try r.validate(card:c);return r}
    func sandboxMovementActivity() async throws -> SandboxMovementActivity {let r:SandboxMovementActivity=try await request("/v3/sandbox/movement/activity");try r.validate();return r}
    func prepareSandboxFunding(card:String,account:String,direction:String,amount:Int64,requestID:UUID) async throws -> SandboxFunding {
        let c=try id(card),a=try id(account),req=requestID.uuidString.lowercased()
        guard ["deposit","withdrawal"].contains(direction),(1...1_000_000).contains(amount) else {throw WalletError.invalidInput}
        let r:SandboxFunding=try await request("/v3/sandbox/movement/funding",method:"POST",body:["card_id":c,"account":a,"direction":direction,"amount":amount,"request_id":req]);try r.validate()
        guard r.card_id==c,r.account==a,r.direction==direction,r.amount==amount,r.request_id==req else {throw WalletError.mismatch};return r
    }
    func confirmSandboxFunding(_ q:SandboxFunding,challenge:SandboxBankCardChallenge) async throws -> SandboxFunding {
        try q.validate();try challenge.validate();guard challenge.state=="verified",challenge.card_id==q.card_id,challenge.operation_ref==q.id,challenge.amount==q.amount else {throw WalletError.mismatch}
        let r:SandboxFunding=try await request("/v3/sandbox/movement/funding/"+id(q.id)+"/confirm",method:"POST",body:["challenge_id":challenge.challenge_id]);try r.matches(q);return r
    }
    func sandboxFundingStatus(_ q:SandboxFunding) async throws -> SandboxFunding {try q.validate();let r:SandboxFunding=try await request("/v3/sandbox/movement/funding/"+id(q.id));try r.matches(q);return r}
    func cancelSandboxFunding(_ q:SandboxFunding) async throws -> SandboxFunding {try q.validate();let r:SandboxFunding=try await request("/v3/sandbox/movement/funding/"+id(q.id)+"/cancel",method:"POST",body:[:]);try r.matches(q);return r}
}

// Private virtual-bank invoice checkout. Never interchangeable with wallet invoices.
public struct SandboxInvoice: Decodable, Sendable {
    public let id, merchant, state, currency, ledger, payment_link: String
    public let amount, created, expires, refunded_total: Int64
    public let sandbox, real_money: Bool
    public let service_account_id, service_code: String?
    public func validate() throws {
        try validateServiceBinding(service_account_id, service_code)
        guard UUID(uuidString:id) != nil, !merchant.isEmpty, currency == "UZS", ledger == "virtual_bank", sandbox, !real_money,
              payment_link == "spiderpay://sandbox/invoice/" + id, (1...1_000_000).contains(amount), created > 0, expires > created,
              ["pending","paid","refunded","cancelled","expired"].contains(state), (0...amount).contains(refunded_total),
              (state == "refunded") == (refunded_total == amount), refunded_total == 0 || ["paid","refunded"].contains(state) else {throw WalletError.invalidResponse}
    }
}
public struct SandboxCheckout: Decodable, Sendable {
    public let id, request_id, invoice_id, card_id, merchant, state, currency, ledger: String
    public let amount, total, fee, created, expires: Int64
    public let finalized: Int64?
    public let reason: String?
    public let sandbox, real_money: Bool
    public let service_account_id, service_code: String?
    public func validate() throws {
        try validateServiceBinding(service_account_id, service_code)
        guard [id,request_id,invoice_id,card_id].allSatisfy({UUID(uuidString:$0) != nil}), !merchant.isEmpty,
              sandbox, !real_money, currency == "UZS", ledger == "virtual_bank", (1...1_000_000).contains(amount),
              total == amount, fee == 0, created > 0, expires > created, ["pending","paid","declined","cancelled","expired"].contains(state),
              (finalized == nil) == (state == "pending") else {throw WalletError.invalidResponse}
    }
    public func matches(_ original: SandboxCheckout) throws {
        try validate();try original.validate()
        guard id==original.id, request_id==original.request_id, invoice_id==original.invoice_id, card_id==original.card_id, merchant==original.merchant, amount==original.amount, created==original.created, expires==original.expires, service_account_id==original.service_account_id, service_code==original.service_code else {throw WalletError.mismatch}
    }
}
public struct SandboxPaymentReceipt: Decodable, Sendable {
    public let checkout: SandboxCheckout
    public let receipt_id, invoice_state: String
    public let refunded_total: Int64
    public let fiscal: Bool
    enum Keys:String,CodingKey {case receipt_id,invoice_state,refunded_total,fiscal}
    public init(from decoder: Decoder) throws {
        checkout=try SandboxCheckout(from:decoder);try checkout.validate()
        let c=try decoder.container(keyedBy:Keys.self)
        receipt_id=try c.decode(String.self,forKey:.receipt_id);invoice_state=try c.decode(String.self,forKey:.invoice_state)
        refunded_total=try c.decode(Int64.self,forKey:.refunded_total);fiscal=try c.decode(Bool.self,forKey:.fiscal)
        guard checkout.state=="paid", receipt_id==checkout.id, !fiscal, ["paid","refunded"].contains(invoice_state), (0...checkout.amount).contains(refunded_total), (invoice_state=="refunded")==(refunded_total==checkout.amount) else {throw WalletError.invalidResponse}
    }
}
public extension WalletAPI {
    func previewSandboxInvoice(_ invoiceID:String) async throws -> SandboxInvoice {
        let i=try id(invoiceID);let r:SandboxInvoice=try await request("/v3/sandbox/payments/invoices/"+i+"/preview");try r.validate()
        guard r.id==i,r.state=="pending" else {throw WalletError.mismatch};return r
    }
    func prepareSandboxCheckout(invoice:SandboxInvoice,card:String,requestID:UUID) async throws -> SandboxCheckout {
        try invoice.validate();guard invoice.state=="pending" else {throw WalletError.invalidInput}
        let c=try id(card),req=requestID.uuidString.lowercased()
        let r:SandboxCheckout=try await request("/v3/sandbox/payments/checkout",method:"POST",body:["request_id":req,"invoice_id":invoice.id,"card_id":c,"expected_merchant":invoice.merchant,"expected_amount":invoice.amount]);try r.validate()
        guard r.request_id==req,r.invoice_id==invoice.id,r.card_id==c,r.merchant==invoice.merchant,r.amount==invoice.amount,r.service_account_id==invoice.service_account_id,r.service_code==invoice.service_code else {throw WalletError.mismatch};return r
    }
    func sandboxCheckoutStatus(_ q:SandboxCheckout) async throws -> SandboxCheckout {
        try q.validate();let r:SandboxCheckout=try await request("/v3/sandbox/payments/checkout/"+id(q.id));try r.matches(q);return r
    }
    func executeSandboxCheckout(_ q:SandboxCheckout,challenge:SandboxBankCardChallenge) async throws -> SandboxCheckout {
        try q.validate();try challenge.validate();guard challenge.state=="verified",challenge.card_id==q.card_id,challenge.operation_ref==q.id,challenge.amount==q.amount else {throw WalletError.mismatch}
        let r:SandboxCheckout=try await request("/v3/sandbox/payments/checkout/"+id(q.id)+"/execute",method:"POST",body:["challenge_id":challenge.challenge_id]);try r.matches(q);return r
    }
    func cancelSandboxCheckout(_ q:SandboxCheckout) async throws -> SandboxCheckout {
        try q.validate();let r:SandboxCheckout=try await request("/v3/sandbox/payments/checkout/"+id(q.id)+"/cancel",method:"POST",body:[:]);try r.matches(q);return r
    }
    func sandboxPaymentReceipt(_ q:SandboxCheckout) async throws -> SandboxPaymentReceipt {
        try q.validate();let r:SandboxPaymentReceipt=try await request("/v3/sandbox/payments/checkout/"+id(q.id)+"/receipt");try r.checkout.matches(q);return r
    }
}

// Bounded, fixed-price recurring mandates in the private virtual bank.
public struct SandboxRecurringOffer: Decodable, Sendable {
    public let id, merchant, cadence, currency, ledger: String
    public let amount, created: Int64
    public let sandbox, real_money: Bool
    public let service_account_id, service_code: String?
    public func validate() throws {
        try validateServiceBinding(service_account_id, service_code)
        guard UUID(uuidString:id) != nil, !merchant.isEmpty, ["daily","weekly","monthly"].contains(cadence),
              (1...1_000_000).contains(amount), created > 0, currency == "UZS", ledger == "virtual_bank", sandbox, !real_money else {throw WalletError.invalidResponse}
    }
}
public struct SandboxMandate: Decodable, Sendable {
    public let id, request_id, offer_id, card_id, merchant, cadence, state, currency, ledger: String
    public let amount, max_runs, max_total, paid_runs, first_due, next_due, ends, created, retry_at: Int64
    public let approved: Int64?
    public let reason: String?
    public let sandbox, real_money: Bool
    public let service_account_id, service_code: String?
    public func validate() throws {
        try validateServiceBinding(service_account_id, service_code)
        guard [id,request_id,offer_id,card_id].allSatisfy({UUID(uuidString:$0) != nil}), !merchant.isEmpty,
              ["daily","weekly","monthly"].contains(cadence), (1...1_000_000).contains(amount), (1...24).contains(max_runs),
              max_total == amount*max_runs, (0...max_runs).contains(paid_runs), created > 0, first_due > created, ends >= first_due,
              next_due >= first_due, retry_at >= 0, ["pending","active","paused","cancelled","completed","expired"].contains(state),
              approved != nil || !["active","paused","completed"].contains(state),
              approved.map({$0 >= created && $0 < first_due}) ?? true,
              currency == "UZS", ledger == "virtual_bank", sandbox, !real_money else {throw WalletError.invalidResponse}
    }
    public func matches(_ original: SandboxMandate) throws {
        try validate();try original.validate()
        guard id==original.id, request_id==original.request_id, offer_id==original.offer_id, card_id==original.card_id,
              merchant==original.merchant, cadence==original.cadence, amount==original.amount, first_due==original.first_due,
              ends==original.ends, max_runs==original.max_runs, created==original.created, service_account_id==original.service_account_id, service_code==original.service_code else {throw WalletError.mismatch}
    }
}
public struct SandboxMandateList: Decodable, Sendable {
    public let mandates: [SandboxMandate]
    public let sandbox, real_money: Bool
    public let currency, ledger: String
    public func validate() throws {
        guard sandbox,!real_money,currency=="UZS",ledger=="virtual_bank",mandates.count<=50, Set(mandates.map(\.id)).count==mandates.count else {throw WalletError.invalidResponse}
        for m in mandates {try m.validate()}
    }
}
public struct SandboxRecurringRun: Decodable, Sendable {
    public let id,state: String
    public let reason: String?
    public let due,attempt,amount,created: Int64
}
public struct SandboxRecurringHistory: Decodable, Sendable {
    public let runs:[SandboxRecurringRun]
    public let sandbox,real_money:Bool
    public let currency,ledger:String
    public func validate(_ mandate:SandboxMandate) throws {
        try mandate.validate()
        guard sandbox,!real_money,currency=="UZS",ledger=="virtual_bank",runs.count<=100,Set(runs.map(\.id)).count==runs.count else {throw WalletError.invalidResponse}
        for r in runs {
            guard UUID(uuidString:r.id) != nil,r.amount==mandate.amount,(1...3).contains(r.attempt),
                  r.due>=mandate.first_due,r.due<=mandate.ends,r.created>=r.due,r.created<=mandate.ends,
                  ["paid","declined"].contains(r.state),(r.reason==nil)==(r.state=="paid") else {throw WalletError.invalidResponse}
        }
        let paid=runs.filter{$0.state=="paid"}
        guard Set(paid.map(\.due)).count==paid.count,paid.count<=Int(mandate.max_runs) else {throw WalletError.invalidResponse}
    }
}
public extension WalletAPI {
    func previewSandboxRecurringOffer(_ offerID:String) async throws -> SandboxRecurringOffer {
        let o=try id(offerID);let r:SandboxRecurringOffer=try await request("/v3/sandbox/autopay/offers/"+o);try r.validate()
        guard r.id==o else {throw WalletError.mismatch};return r
    }
    func prepareSandboxMandate(offer:SandboxRecurringOffer,card:String,firstDue:Int64,ends:Int64,maxRuns:Int64,requestID:UUID) async throws -> SandboxMandate {
        try offer.validate();guard (1...24).contains(maxRuns),firstDue>0,ends>=firstDue else {throw WalletError.invalidInput}
        let c=try id(card),req=requestID.uuidString.lowercased()
        let r:SandboxMandate=try await request("/v3/sandbox/autopay/mandates",method:"POST",body:["request_id":req,"offer_id":offer.id,"card_id":c,"expected_merchant":offer.merchant,"expected_amount":offer.amount,"cadence":offer.cadence,"first_due":firstDue,"ends":ends,"max_runs":maxRuns]);try r.validate()
        guard r.request_id==req,r.offer_id==offer.id,r.card_id==c,r.merchant==offer.merchant,r.amount==offer.amount,r.cadence==offer.cadence,r.first_due==firstDue,r.ends==ends,r.max_runs==maxRuns,r.service_account_id==offer.service_account_id,r.service_code==offer.service_code else {throw WalletError.mismatch};return r
    }
    func approveSandboxMandate(_ q:SandboxMandate,challenge:SandboxBankCardChallenge) async throws -> SandboxMandate {
        try q.validate();try challenge.validate();guard challenge.state=="verified",challenge.card_id==q.card_id,challenge.operation_ref==q.id,challenge.amount==q.amount else {throw WalletError.mismatch}
        let r:SandboxMandate=try await request("/v3/sandbox/autopay/mandates/"+id(q.id)+"/approve",method:"POST",body:["challenge_id":challenge.challenge_id]);try r.matches(q);return r
    }
    func sandboxMandates() async throws -> SandboxMandateList {let r:SandboxMandateList=try await request("/v3/sandbox/autopay/mandates");try r.validate();return r}
    func sandboxMandateStatus(_ q:SandboxMandate) async throws -> SandboxMandate {try q.validate();let r:SandboxMandate=try await request("/v3/sandbox/autopay/mandates/"+id(q.id));try r.matches(q);return r}
    private func changeSandboxMandate(_ q:SandboxMandate,action:String) async throws -> SandboxMandate {
        try q.validate();let r:SandboxMandate=try await request("/v3/sandbox/autopay/mandates/"+id(q.id)+"/"+action,method:"POST",body:[:]);try r.matches(q);return r
    }
    func pauseSandboxMandate(_ q:SandboxMandate) async throws -> SandboxMandate {try await changeSandboxMandate(q,action:"pause")}
    func resumeSandboxMandate(_ q:SandboxMandate) async throws -> SandboxMandate {try await changeSandboxMandate(q,action:"resume")}
    func cancelSandboxMandate(_ q:SandboxMandate) async throws -> SandboxMandate {try await changeSandboxMandate(q,action:"cancel")}
    func sandboxMandateHistory(_ q:SandboxMandate) async throws -> SandboxRecurringHistory {try q.validate();let r:SandboxRecurringHistory=try await request("/v3/sandbox/autopay/mandates/"+id(q.id)+"/history");try r.validate(q);return r}
}

private let serviceCodes = ["mobile","internet","electricity","gas","water","government","education"]
private func validateServiceBinding(_ account:String?,_ code:String?) throws {
    if let account, let code {guard UUID(uuidString:account) != nil,serviceCodes.contains(code) else {throw WalletError.invalidResponse}}
    else if account != nil || code != nil {throw WalletError.invalidResponse}
}
public struct SandboxServiceItem: Decodable, Sendable {
    public let code,name,category,provider:String
    public let autopay:Bool
}
public struct SandboxServiceCatalog: Decodable, Sendable {
    public let services:[SandboxServiceItem]
    public let sandbox,real_money:Bool
    public let currency,ledger:String
    public func validate() throws {
        guard sandbox,!real_money,currency=="UZS",ledger=="virtual_bank", Set(services.map(\.code)).count==services.count,services.count<=7 else {throw WalletError.invalidResponse}
        for s in services {guard serviceCodes.contains(s.code),!s.name.isEmpty,s.provider=="virtual",s.autopay else {throw WalletError.invalidResponse}}
    }
}
public struct SandboxServiceAccount: Decodable, Sendable {
    public let id,merchant,service,name,currency,ledger:String
    public let debt,created:Int64
    public let saved,sandbox,real_money:Bool
    public func validate() throws {
        guard UUID(uuidString:id) != nil,serviceCodes.contains(service),!merchant.isEmpty,!name.isEmpty,created>0,debt>=0,sandbox,!real_money,currency=="UZS",ledger=="virtual_bank" else {throw WalletError.invalidResponse}
    }
}
public struct SandboxServiceAccounts: Decodable, Sendable {
    public let accounts:[SandboxServiceAccount]
    public let sandbox,real_money:Bool
    public let currency,ledger:String
    public func validate() throws {
        guard sandbox,!real_money,currency=="UZS",ledger=="virtual_bank",accounts.count<=100,Set(accounts.map(\.id)).count==accounts.count else {throw WalletError.invalidResponse}
        for a in accounts {try a.validate()}
    }
}
public struct SandboxServiceOffers: Decodable, Sendable {
    public let offers:[SandboxRecurringOffer]
    public let sandbox,real_money:Bool
    public let currency,ledger:String
    public func validate(_ a:SandboxServiceAccount) throws {
        try a.validate();guard sandbox,!real_money,currency=="UZS",ledger=="virtual_bank",offers.count<=50,Set(offers.map(\.id)).count==offers.count else {throw WalletError.invalidResponse}
        for o in offers {try o.validate();guard o.service_account_id==a.id,o.service_code==a.service,o.merchant==a.merchant else {throw WalletError.mismatch}}
    }
}
public extension WalletAPI {
    func sandboxServiceCatalog() async throws -> SandboxServiceCatalog {let r:SandboxServiceCatalog=try await request("/v3/sandbox/services/catalog");try r.validate();return r}
    func sandboxServiceAccounts() async throws -> SandboxServiceAccounts {let r:SandboxServiceAccounts=try await request("/v3/sandbox/services/accounts");try r.validate();return r}
    func sandboxServiceAccount(_ accountID:String) async throws -> SandboxServiceAccount {
        let a=try id(accountID);let r:SandboxServiceAccount=try await request("/v3/sandbox/services/accounts/"+a);try r.validate();guard r.id==a else {throw WalletError.mismatch};return r
    }
    func saveSandboxService(_ a:SandboxServiceAccount,saved:Bool) async throws -> SandboxServiceAccount {
        try a.validate();let r:SandboxServiceAccount=try await request("/v3/sandbox/services/accounts/"+id(a.id)+"/template",method:"POST",body:["saved":saved]);try r.validate();guard r.id==a.id,r.merchant==a.merchant,r.service==a.service,r.saved==saved else {throw WalletError.mismatch};return r
    }
    func sandboxServiceInvoice(_ a:SandboxServiceAccount,amount:Int64,requestID:UUID) async throws -> SandboxInvoice {
        try a.validate();guard (1...1_000_000).contains(amount) else {throw WalletError.invalidInput}
        let r:SandboxInvoice=try await request("/v3/sandbox/services/accounts/"+id(a.id)+"/invoice",method:"POST",body:["request_id":requestID.uuidString.lowercased(),"amount":amount]);try r.validate();guard r.service_account_id==a.id,r.service_code==a.service,r.merchant==a.merchant,r.amount==amount else {throw WalletError.mismatch};return r
    }
    func sandboxServiceOffers(_ a:SandboxServiceAccount) async throws -> SandboxServiceOffers {
        try a.validate();let r:SandboxServiceOffers=try await request("/v3/sandbox/services/accounts/"+id(a.id)+"/offers");try r.validate(a);return r
    }
}
