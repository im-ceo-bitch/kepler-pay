//! Unified synthetic runtime. No OIDC, external provider, production or MFA.
//! Only a compliance-checked account transfer may move money over this interface.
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
        let tables:bool=sqlx::query_scalar("SELECT to_regclass('public.sp_native_security_sessions') IS NOT NULL AND to_regclass('public.sp_native_pay_intents') IS NOT NULL AND to_regclass('public.sp_native_service_debt') IS NOT NULL AND to_regclass('public.sp_native_business_events') IS NOT NULL").fetch_one(&mut *tx).await?;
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
    pub async fn transfer(
        &self,
        token: &str,
        source: &str,
        target: &str,
        amount: i64,
        key: &str,
    ) -> Result<Value, Error> {
        self.security
            .transfer(token, source, target, amount, key)
            .await
    }
    pub async fn revoke(&self, token: &str) -> Result<(), Error> {
        self.security.revoke_self(token).await
    }
}
