//! R06 isolated, trusted sandbox state store. Not a customer API or live ledger.
//! The caller must use an independently trusted anchor when loading or committing.
use spyderpay_domain::cards_payments::{CardLab, Fault, recurring_business::RunResult, security::{Anchor, MAX_SNAPSHOT_BYTES}};
use sqlx::{postgres::{PgConnectOptions, PgPoolOptions, PgSslMode}, PgPool, Postgres, Transaction};
use std::{str::FromStr, time::Duration};

const MAX_GENERATION: u64 = 1000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeError { Config, Storage, Corrupt, Stale, Capacity, Domain(Fault) }
impl From<sqlx::Error> for RuntimeError { fn from(_: sqlx::Error) -> Self { Self::Storage } }
impl From<Fault> for RuntimeError { fn from(value: Fault) -> Self { Self::Domain(value) } }

#[derive(Clone)]
pub struct RuntimeStore { pool: PgPool }
impl RuntimeStore {
    pub fn local(dsn: &str) -> Result<Self, RuntimeError> {
        if !(dsn.starts_with("postgres://") || dsn.starts_with("postgresql://")) || dsn.contains('?') || dsn.contains('#') {
            return Err(RuntimeError::Config);
        }
        let opts = PgConnectOptions::from_str(dsn).map_err(|_| RuntimeError::Config)?;
        if !matches!(opts.get_host(), "127.0.0.1" | "::1") || opts.get_socket().is_some() || opts.get_options().is_some()
            || opts.get_database() != Some("spyderpay_rust_runtime") || opts.get_username() != "spyder_rust_runtime" {
            return Err(RuntimeError::Config);
        }
        Ok(Self { pool: PgPoolOptions::new().max_connections(4).acquire_timeout(Duration::from_secs(3))
            .connect_lazy_with(opts.ssl_mode(PgSslMode::Disable)) })
    }
    async fn begin(&self) -> Result<Transaction<'_, Postgres>, RuntimeError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL statement_timeout = '10s'").execute(&mut *tx).await?;
        sqlx::query("SET LOCAL lock_timeout = '5s'").execute(&mut *tx).await?;
        let (db, role, standby): (String, String, bool) = sqlx::query_as("SELECT current_database()::text,current_user::text,pg_catalog.pg_is_in_recovery()")
            .fetch_one(&mut *tx).await?;
        if db != "spyderpay_rust_runtime" || role != "spyder_rust_runtime" || standby { return Err(RuntimeError::Config); }
        Ok(tx)
    }
    async fn head(tx: &mut Transaction<'_, Postgres>) -> Result<Option<Anchor>, RuntimeError> {
        let (version, generation, digest): (i32, Option<i64>, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT version,generation,digest FROM rust_runtime.head WHERE id=1 FOR UPDATE")
            .fetch_optional(&mut **tx).await?.ok_or(RuntimeError::Config)?;
        if version != 1 { return Err(RuntimeError::Config); }
        match (generation, digest) {
            (None, None) => Ok(None),
            (Some(n), Some(d)) if n > 0 && n as u64 <= MAX_GENERATION => Ok(Some(Anchor {
                generation: n as u64, digest: d.try_into().map_err(|_| RuntimeError::Corrupt)?,
            })),
            _ => Err(RuntimeError::Corrupt),
        }
    }
    async fn read(tx: &mut Transaction<'_, Postgres>, key: &[u8;32], expected: Anchor) -> Result<CardLab, RuntimeError> {
        let bytes: Vec<u8> = sqlx::query_scalar("SELECT payload FROM rust_runtime.snapshots WHERE generation=$1 AND digest=$2")
            .bind(expected.generation as i64).bind(&expected.digest[..]).fetch_optional(&mut **tx).await?.ok_or(RuntimeError::Corrupt)?;
        if bytes.len() > MAX_SNAPSHOT_BYTES { return Err(RuntimeError::Corrupt); }
        CardLab::restore(&bytes, key, expected).map_err(|_| RuntimeError::Corrupt)
    }
    async fn append(tx: &mut Transaction<'_, Postgres>, lab: &CardLab, key: &[u8;32], previous: Option<Anchor>) -> Result<Anchor, RuntimeError> {
        if previous.is_some_and(|a| a.generation >= MAX_GENERATION) { return Err(RuntimeError::Capacity); }
        let (bytes, anchor) = lab.checkpoint(key, previous)?;
        sqlx::query("INSERT INTO rust_runtime.snapshots(generation,digest,payload) VALUES($1,$2,$3)")
            .bind(anchor.generation as i64).bind(&anchor.digest[..]).bind(bytes).execute(&mut **tx).await?;
        let n = sqlx::query("UPDATE rust_runtime.head SET generation=$1,digest=$2 WHERE id=1")
            .bind(anchor.generation as i64).bind(&anchor.digest[..]).execute(&mut **tx).await?.rows_affected();
        if n != 1 { return Err(RuntimeError::Corrupt); }
        Ok(anchor)
    }
    /// Explicit initialization only; never reset an existing state.
    pub async fn initialize(&self, key: &[u8;32], now: i64) -> Result<Anchor, RuntimeError> {
        let mut tx = self.begin().await?;
        if Self::head(&mut tx).await?.is_some() { return Err(RuntimeError::Stale); }
        let lab = CardLab::new(now)?;
        let anchor = Self::append(&mut tx, &lab, key, None).await?;
        tx.commit().await?;
        Ok(anchor)
    }
    /// The supplied anchor must be independently obtained, not selected from the database.
    pub async fn load(&self, key: &[u8;32], expected: Anchor) -> Result<CardLab, RuntimeError> {
        let mut tx = self.begin().await?;
        if Self::head(&mut tx).await? != Some(expected) { return Err(RuntimeError::Stale); }
        let lab = Self::read(&mut tx, key, expected).await?;
        tx.rollback().await?;
        Ok(lab)
    }
    /// Trusted fixture operation only; state always loaded inside the locked transaction.
    /// The caller must handle expected domain errors inside the callback (e.g. failed OTP)
    /// if their state changes should persist. No public HTTP handler may invoke this API.
    pub async fn mutate_lab<T>(&self, key: &[u8;32], expected: Anchor, operation: impl FnOnce(&mut CardLab) -> Result<T, Fault>) -> Result<(Anchor,T), RuntimeError> {
        let mut tx = self.begin().await?;
        if Self::head(&mut tx).await? != Some(expected) { return Err(RuntimeError::Stale); }
        let mut lab = Self::read(&mut tx, key, expected).await?;
        let result = operation(&mut lab)?;
        let anchor = Self::append(&mut tx, &lab, key, Some(expected)).await?;
        tx.commit().await?;
        Ok((anchor,result))
    }
    /// Run one batch with a trusted fixture membership lookup and supplied clock.
    /// Results are returned only after commit. If commit is ambiguous, STOP and reconcile;
    /// never select a new anchor or re-run automatically.
    pub async fn tick(&self, key: &[u8;32], expected: Anchor, now: i64, membership: impl FnMut(&str) -> bool)
        -> Result<(Anchor, Vec<(String,RunResult)>), RuntimeError> {
        let mut tx = self.begin().await?;
        if Self::head(&mut tx).await? != Some(expected) { return Err(RuntimeError::Stale); }
        let mut lab = Self::read(&mut tx, key, expected).await?;
        let results = lab.worker_tick(now, membership)?;
        let anchor = Self::append(&mut tx, &lab, key, Some(expected)).await?;
        tx.commit().await?;
        Ok((anchor, results))
    }
}
