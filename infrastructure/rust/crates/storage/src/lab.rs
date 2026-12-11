//! R02 append-only experiment in a separate disposable PostgreSQL database.
//! Never connect to sp_accounts/sp_postings or use from the HTTP server.
use crate::config::Database;
use spyderpay_domain::{
    banking::Outcome,
    ledger::{Command, Error, Lab, Snapshot},
};
use sqlx::{PgPool, Postgres, Transaction};

const MAX_EVENTS: usize = 10_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabError {
    Config,
    Storage,
    Corrupt,
    Domain(Error),
}
impl From<Error> for LabError {
    fn from(e: Error) -> Self {
        Self::Domain(e)
    }
}
impl From<sqlx::Error> for LabError {
    fn from(_: sqlx::Error) -> Self {
        Self::Storage
    }
}

#[derive(Clone)]
pub struct LabStore {
    pool: PgPool,
}
impl LabStore {
    pub fn local(dsn: &str) -> Result<Self, LabError> {
        let pool = Database::Reference
            .pool(dsn)
            .map_err(|_| LabError::Config)?;
        Ok(Self { pool })
    }
    async fn begin(&self) -> Result<Transaction<'_, Postgres>, LabError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SET LOCAL lock_timeout = '3s'")
            .execute(&mut *tx)
            .await?;
        let (name, role, standby): (String, String, bool) = sqlx::query_as(
            "SELECT current_database()::text,current_user::text,pg_catalog.pg_is_in_recovery()",
        )
        .fetch_one(&mut *tx)
        .await?;
        if name != "spyderpay_rust_lab" || role != "spyder_rust_lab" || standby {
            return Err(LabError::Config);
        }
        // All writers and readers use the singleton lock; no unlocked mutation API.
        let marker: Option<i32> =
            sqlx::query_scalar("SELECT version FROM rust_lab.guard WHERE id=1 FOR UPDATE")
                .fetch_optional(&mut *tx)
                .await?;
        if marker != Some(1) {
            return Err(LabError::Config);
        }
        Ok(tx)
    }
    async fn replay(tx: &mut Transaction<'_, Postgres>) -> Result<Lab, LabError> {
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "SELECT seq,command,outcome FROM rust_lab.events ORDER BY seq LIMIT 10001",
        )
        .fetch_all(&mut **tx)
        .await?;
        if rows.len() > MAX_EVENTS {
            return Err(LabError::Corrupt);
        }
        let mut lab = Lab::new()?;
        for (index, (seq, command, outcome)) in rows.into_iter().enumerate() {
            if seq != (index + 1) as i64 {
                return Err(LabError::Corrupt);
            }
            let cmd: Command = serde_json::from_str(&command).map_err(|_| LabError::Corrupt)?;
            let expected: Outcome =
                serde_json::from_str(&outcome).map_err(|_| LabError::Corrupt)?;
            let count = lab.command_count();
            if lab.apply(&cmd).map_err(|_| LabError::Corrupt)? != expected
                || lab.command_count() != count + 1
            {
                return Err(LabError::Corrupt);
            }
        }
        lab.snapshot().map_err(|_| LabError::Corrupt)?;
        Ok(lab)
    }
    /// The event row contains the operation and final result. Replay reconstructs
    /// both balanced postings together. No external call or partial credit exists.
    /// If commit response is lost, retry the SAME command/reference only.
    pub async fn apply(&self, cmd: &Command) -> Result<Outcome, LabError> {
        let mut tx = self.begin().await?;
        let mut lab = Self::replay(&mut tx).await?;
        let before = lab.command_count();
        let result = lab.apply(cmd)?;
        lab.snapshot()?;
        if lab.command_count() != before {
            if before >= MAX_EVENTS {
                return Err(Error::Capacity.into());
            }
            let command = serde_json::to_string(cmd).map_err(|_| LabError::Corrupt)?;
            let outcome = serde_json::to_string(&result).map_err(|_| LabError::Corrupt)?;
            sqlx::query("INSERT INTO rust_lab.events(seq,command,outcome) VALUES($1,$2,$3)")
                .bind((before + 1) as i64)
                .bind(command)
                .bind(outcome)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(result)
    }
    pub async fn snapshot(&self) -> Result<Snapshot, LabError> {
        let mut tx = self.begin().await?;
        let snap = Self::replay(&mut tx).await?.snapshot()?;
        tx.rollback().await?;
        Ok(snap)
    }
    pub async fn lookup(&self, reference: &str) -> Result<Option<Outcome>, LabError> {
        let mut tx = self.begin().await?;
        let outcome = Self::replay(&mut tx).await?.lookup(reference);
        tx.rollback().await?;
        Ok(outcome)
    }
}
