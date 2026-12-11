//! Read-only PostgreSQL schema probe. Never runs migrations or accesses balances.
#![forbid(unsafe_code)]
pub mod lab;
pub mod checkpoint;
pub mod runtime;
mod projection;

use spyderpay_domain::SCHEMA_VERSION;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::PgPool;
use std::{str::FromStr, time::Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeError {
    InvalidConfig,
    Unavailable,
    IncompatibleSchema,
}

#[derive(Clone)]
pub struct SchemaProbe {
    pool: PgPool,
}

impl SchemaProbe {
    /// Connect lazily; the DSN is never included in errors or health responses.
    /// Only loopback test databases, with a dedicated probe login, are supported.
    pub fn local(dsn: &str) -> Result<Self, ProbeError> {
        if !(dsn.starts_with("postgres://") || dsn.starts_with("postgresql://"))
            || dsn.contains('?')
            || dsn.contains('#')
        {
            return Err(ProbeError::InvalidConfig);
        }
        let options = PgConnectOptions::from_str(dsn).map_err(|_| ProbeError::InvalidConfig)?;
        if !matches!(options.get_host(), "127.0.0.1" | "::1")
            || options.get_socket().is_some()
            || options.get_options().is_some()
            || options.get_database() != Some("spyderpay_test")
            || options.get_username() != "spyder_rust_probe"
        {
            return Err(ProbeError::InvalidConfig);
        }
        let options = options.ssl_mode(PgSslMode::Disable);
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_secs(2))
            .connect_lazy_with(options);
        Ok(Self { pool })
    }

    pub async fn check(&self) -> Result<(), ProbeError> {
        tokio::time::timeout(Duration::from_secs(3), self.check_inner())
            .await
            .map_err(|_| ProbeError::Unavailable)?
    }

    async fn check_inner(&self) -> Result<(), ProbeError> {
        let mut tx = self.pool.begin().await.map_err(|_| ProbeError::Unavailable)?;
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx).await.map_err(|_| ProbeError::Unavailable)?;
        let (version, standby): (Option<i32>, bool) = sqlx::query_as(
            "SELECT max(version), pg_catalog.pg_is_in_recovery() FROM public.sp_schema_version",
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ProbeError::Unavailable)?;
        tx.rollback().await.map_err(|_| ProbeError::Unavailable)?;
        validate_schema(version, standby)
    }
}

fn validate_schema(version: Option<i32>, standby: bool) -> Result<(), ProbeError> {
    if version == Some(SCHEMA_VERSION) && !standby {
        Ok(())
    } else {
        Err(ProbeError::IncompatibleSchema)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_must_match_and_not_be_standby() {
        assert_eq!(validate_schema(Some(9), false), Ok(()));
        for v in [None, Some(8), Some(10)] {
            assert_eq!(validate_schema(v, false), Err(ProbeError::IncompatibleSchema));
        }
        assert_eq!(validate_schema(Some(9), true), Err(ProbeError::IncompatibleSchema));
    }

    #[tokio::test]
    async fn rejects_non_local_or_wrong_database_and_role() {
        for dsn in [
            "not a dsn",
            "postgres://spyder_rust_probe@192.0.2.1/spyderpay_test",
            "postgres://spyder_rust_probe@127.0.0.1/production",
            "postgres://postgres@127.0.0.1/spyderpay_test",
        ] {
            assert!(matches!(SchemaProbe::local(dsn), Err(ProbeError::InvalidConfig)));
        }
        assert!(SchemaProbe::local("postgres://spyder_rust_probe@127.0.0.1/spyderpay_test").is_ok());
    }
}
