//! Unified synthetic runtime. No OIDC, external provider or production MFA.
//! Only a compliance-checked, separately authorized account transfer may move money over this interface.
use super::{
    bank::{payment::business::NativeBusiness, BankError, BankScope},
    security::{FixtureRole, NativeSecurity},
    *,
};

#[derive(Clone)]
pub struct NativeRuntime {
    pub(super) security: NativeSecurity,
    business: NativeBusiness,
}
#[derive(Clone, Copy)]
pub enum View {
    Cards,
    Services,
    ServiceAccounts,
    BankActivity,
}
/// Explicit customer-facing subset. No command here can post a ledger debit.
#[derive(Clone, Copy)]
pub enum FinancialAction<'a> {
    BankChallenge(&'a str, bool),
    BankOperation(&'a str, bool),
    CardBalance(&'a str),
    Offer(&'a str, bool),
    PaymentStatus(&'a str, bool),
    Receipt(&'a str),
    Mandates,
    History(&'a str),
    Restrict(&'a str, bool, bool),
    ServiceAccount(&'a str),
    SaveService(&'a str, bool),
    PrepareP2p { request: &'a str, source: &'a str, target: &'a str, amount: i64 },
    PreparePayment { request: &'a str, offer: &'a str, card: &'a str, merchant: &'a str, amount: i64, cadence: &'a str, schedule: Option<(i64, i64, i32)> },
    ServiceInvoice { id: &'a str, request: &'a str, amount: i64 },
}
impl NativeRuntime {
    pub fn local(dsn: &str, key: [u8; 32]) -> Result<Self, BankError> {
        Ok(Self {
            security: NativeSecurity::runtime_fixture(dsn)?,
            business: NativeBusiness::runtime(dsn, key)?,
        })
    }
    /// Operator console only. No HTTP issuer or compliance administration.
    pub async fn issue_customer(&self, customer: TestCustomer, ttl: i64) -> Result<String, Error> {
        self.security
            .issue_fixture(
                match customer {
                    TestCustomer::Alice => FixtureRole::Alice,
                    TestCustomer::Bob => FixtureRole::Bob,
                },
                ttl,
            )
            .await
    }
    pub async fn ready(&self) -> Result<(), BankError> {
        let result = self.security.ledger.reconcile().await?;
        if result["ok"] != true {
            return Err(Error::Corrupt.into());
        }
        // Validate schema and bank key, not just the TCP connection.
        let mut tx = self.security.ledger.begin(true).await?;
        let tables:bool=sqlx::query_scalar("SELECT to_regclass('public.sp_native_transfer_approvals') IS NOT NULL AND to_regclass('public.sp_native_security_sessions') IS NOT NULL AND to_regclass('public.sp_native_pay_intents') IS NOT NULL AND to_regclass('public.sp_native_service_debt') IS NOT NULL AND to_regclass('public.sp_native_business_events') IS NOT NULL").fetch_one(&mut *tx).await?;
        tx.rollback().await?;
        if !tables {
            return Err(Error::Config.into());
        }
        self.business
            .payment()
            .bank()
            .directory(&BankScope::fixture(
                TestCustomer::Alice,
                "runtime-probe-01",
            )?)
            .await?;
        Ok(())
    }
    /// Background metadata maintenance and independent ledger reconciliation.
    /// Active mandates are reported, never charged by this runtime.
    pub async fn maintenance(&self) -> Result<Value, BankError> {
        let report = self.security.ledger.reconcile().await?;
        if report["ok"] != true {
            return Err(Error::Corrupt.into());
        }
        self.business.payment().expire_runtime_metadata().await
    }
    pub async fn accounts(&self, token: &str) -> Result<Value, Error> {
        let mut tx = self.security.ledger.begin(false).await?;
        let (_, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let customer = role.customer()?;
        let rows:Vec<String>=sqlx::query_scalar("SELECT jsonb_build_object('id',id,'kind',kind,'currency',currency,'status',status,'balance',balance)::text FROM sp_accounts WHERE tenant_id=$1 AND owner_id=$2 AND kind='customer' ORDER BY created_at,id LIMIT 101").bind(TENANT).bind(customer.subject()).fetch_all(&mut *tx).await?;
        let more = rows.len() > 100;
        let values = rows
            .into_iter()
            .take(100)
            .map(|s| serde_json::from_str::<Value>(&s).map_err(|_| Error::Corrupt))
            .collect::<Result<Vec<_>, _>>()?;
        tx.rollback().await?;
        Ok(
            json!({"accounts":values,"has_more":more,"role":"customer","currency":"UZS","sandbox":true,"real_money":false}),
        )
    }
    pub async fn view(&self, token: &str, view: View) -> Result<Value, BankError> {
        // Hold the session row lock until the separate bounded bank read completes.
        // Bank reads can expire metadata, but cannot post money. Do not use this
        // adapter for financial writes: those need in-transaction authorization.
        let mut tx = self.security.ledger.begin(false).await?;
        let (id, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let scope = BankScope::fixture(role.customer()?, &id)?;
        let mut value = match view {
            View::Cards => self.business.payment().bank().directory(&scope).await?,
            View::Services => self.business.catalog(),
            View::ServiceAccounts => self.business.accounts(&scope).await?,
            View::BankActivity => self.business.payment().bank().activity(&scope).await?,
        };
        tx.rollback().await?;
        value["sandbox"] = json!(true);
        value["real_money"] = json!(false);
        Ok(value)
    }
    pub async fn financial(&self, token: &str, action: FinancialAction<'_>) -> Result<Value, BankError> {
        // Serialize revocation with the bounded metadata operation. The inner
        // bank transaction never posts money on this path.
        let mut tx = self.security.ledger.begin(false).await?;
        let (id, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let scope = BankScope::fixture(role.customer()?, &id)?;
        let payment = self.business.payment();
        let bank = payment.bank();
        let result = match action {
            FinancialAction::BankChallenge(id, cancel) => bank.challenge_status(&scope, id, cancel).await,
            FinancialAction::BankOperation(id, cancel) => bank.operation_status(&scope, id, cancel).await,
            FinancialAction::CardBalance(id) => bank.balance(&scope, id).await,
            FinancialAction::Offer(id, recurring) => payment.scoped_preview(&scope, id, recurring).await,
            FinancialAction::PaymentStatus(id, recurring) => payment.typed_status(&scope, id, recurring).await,
            FinancialAction::Receipt(id) => payment.receipt(&scope, id).await,
            FinancialAction::Mandates => payment.mandates(&scope).await,
            FinancialAction::History(id) => payment.history(&scope, id).await,
            FinancialAction::Restrict(id, recurring, pause) => payment.restrict(&scope, id, recurring, pause).await,
            FinancialAction::ServiceAccount(id) => self.business.account(&scope, id).await,
            FinancialAction::SaveService(id, saved) => self.business.save(&scope, id, saved).await,
            FinancialAction::PrepareP2p { request, source, target, amount } => bank.prepare(&scope, request, source, target, amount).await,
            FinancialAction::PreparePayment { request, offer, card, merchant, amount, cadence, schedule } => payment.prepare(&scope, request, offer, card, merchant, amount, cadence, schedule).await,
            FinancialAction::ServiceInvoice { id, request, amount } => self.business.service_offer(&scope, id, request, amount).await,
        };
        let mut value = result?;
        tx.rollback().await?;
        value["sandbox"] = json!(true);
        value["real_money"] = json!(false);
        Ok(value)
    }
    pub async fn revoke(&self, token: &str) -> Result<(), Error> {
        self.security.revoke_self(token).await
    }
    /// Native synthetic P2P only. No external bank or OIDC authority.
    pub async fn begin_p2p_auth(&self, token: &str, op: &str, request: &str) -> Result<Value, BankError> {
        let mut tx = self.security.ledger.begin(false).await?;
        let (id, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let scope = BankScope::fixture(role.customer()?, &id)?;
        let value = self.business.payment().bank().begin_auth(&scope, request, op).await?;
        tx.rollback().await?;
        Ok(value)
    }
    pub async fn confirm_p2p_auth(&self, token: &str, challenge: &str, code: &str) -> Result<Value, BankError> {
        let mut tx = self.security.ledger.begin(false).await?;
        let (id, role) = NativeSecurity::authenticate(&mut tx, token).await?;
        let scope = BankScope::fixture(role.customer()?, &id)?;
        let value = self.business.payment().bank().confirm(&scope, challenge, code).await?;
        tx.rollback().await?;
        Ok(value)
    }
    pub async fn execute_p2p(&self, token: &str, op: &str, challenge: &str) -> Result<Value, BankError> {
        self.business.payment().bank().execute_runtime(token, op, challenge).await
    }
    /// Local trusted operator reviews both cards and the full debit including fee.
    pub async fn issue_p2p_code(&self, challenge: &str, source: &str, target: &str, total: i64) -> Result<String, BankError> {
        self.business.payment().bank().runtime_p2p_code(challenge, source, target, total).await
    }
}
