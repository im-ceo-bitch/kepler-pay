//! Single database connection policy for the isolated Rust test contours.
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
    PgPool,
};
use std::{str::FromStr, time::Duration};

#[derive(Clone, Copy)]
pub(crate) enum Database {
    Probe,
    Reference,
    Runtime,
    HttpTest,
    NativeLedger,
    NativeBank,
    NativePayment,
    NativeBusiness,
    NativeSecurity,
    NativeRuntime,
}
impl Database {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Probe => "spyderpay_test",
            Self::Reference => "spyderpay_rust_lab",
            Self::Runtime => "spyderpay_rust_runtime",
            Self::HttpTest => "spyderpay_rust_runtime_http",
            Self::NativeLedger => "spyderpay_rust_native_ledger",
            Self::NativeBank => "spyderpay_rust_native_bank",
            Self::NativePayment => "spyderpay_rust_native_payment",
            Self::NativeBusiness => "spyderpay_rust_native_business",
            Self::NativeSecurity => "spyderpay_rust_native_security",
            Self::NativeRuntime => "spyderpay_rust_native_runtime",
        }
    }
    fn role(self) -> &'static str {
        match self {
            Self::Probe => "spyder_rust_probe",
            Self::Reference => "spyder_rust_lab",
            Self::Runtime | Self::HttpTest => "spyder_rust_runtime",
            Self::NativeLedger
            | Self::NativeBank
            | Self::NativePayment
            | Self::NativeBusiness
            | Self::NativeSecurity
            | Self::NativeRuntime => "spyder_rust_native_ledger",
        }
    }
    fn options(self, dsn: &str) -> Result<PgConnectOptions, ()> {
        // Require an explicit user, host and database. Never inherit them from
        // PGHOST/PGDATABASE/PGUSER or accept URI query options/Unix sockets.
        let uri = dsn
            .strip_prefix("postgresql://")
            .or_else(|| dsn.strip_prefix("postgres://"))
            .ok_or(())?;
        if dsn.contains('?') || dsn.contains('#') || dsn.chars().any(char::is_whitespace) {
            return Err(());
        }
        let (authority, database) = uri.rsplit_once('/').ok_or(())?;
        if database != self.name() {
            return Err(());
        }
        let (credentials, host) = authority.rsplit_once('@').ok_or(())?;
        if credentials.split(':').next() != Some(self.role())
            || credentials.contains('@')
            || credentials.contains('/')
        {
            return Err(());
        }
        let valid_host = ["127.0.0.1", "[::1]"].iter().any(|prefix| {
            host == *prefix
                || host
                    .strip_prefix(*prefix)
                    .and_then(|s| s.strip_prefix(':'))
                    .is_some_and(|port| {
                        !port.is_empty()
                            && port.bytes().all(|b| b.is_ascii_digit())
                            && port.parse::<u16>().is_ok_and(|p| p != 0)
                    })
        });
        if !valid_host {
            return Err(());
        }
        let options = PgConnectOptions::from_str(dsn).map_err(|_| ())?;
        let options = if host == "127.0.0.1" || host == "[::1]" {
            options.port(5432)
        } else {
            options
        };
        if !matches!(options.get_host(), "127.0.0.1" | "::1")
            || options.get_socket().is_some()
            || options.get_options().is_some()
            || options.get_database() != Some(self.name())
            || options.get_username() != self.role()
        {
            return Err(());
        }
        Ok(options.ssl_mode(PgSslMode::Disable))
    }
    pub(crate) fn pool(self, dsn: &str) -> Result<PgPool, ()> {
        let (max, timeout) = match self {
            Self::Probe => (2, 2),
            _ => (4, 3),
        };
        Ok(PgPoolOptions::new()
            .max_connections(max)
            .acquire_timeout(Duration::from_secs(timeout))
            .connect_lazy_with(self.options(dsn)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_authority_and_database_are_required() {
        for contour in [
            Database::Probe,
            Database::Reference,
            Database::Runtime,
            Database::HttpTest,
            Database::NativeLedger,
            Database::NativeBank,
            Database::NativePayment,
            Database::NativeBusiness,
            Database::NativeSecurity,
            Database::NativeRuntime,
        ] {
            let good = format!(
                "postgresql://{}:test@127.0.0.1:5432/{}",
                contour.role(),
                contour.name()
            );
            assert!(contour.options(&good).is_ok());
            for invalid in [
                good.replace("127.0.0.1", "localhost"),
                good.replace("127.0.0.1", "192.0.2.1"),
                good.replace(":5432", ":0"),
                good.replace(":5432", ":65536"),
                good.replace(contour.name(), "production"),
                format!("{good}?host=127.0.0.1"),
                good.replace(contour.role(), "postgres"),
                format!("postgresql:///{}", contour.name()),
                good.replace("127.0.0.1:5432", ""),
            ] {
                assert!(
                    contour.options(&invalid).is_err(),
                    "accepted invalid test URI"
                );
            }
        }
        assert!(Database::Runtime
            .options("postgres://spyder_rust_runtime@127.0.0.1/spyderpay_rust_runtime_http")
            .is_err());
        assert!(Database::HttpTest
            .options("postgres://spyder_rust_runtime@127.0.0.1/spyderpay_rust_runtime")
            .is_err());
    }
}
