//! Shared pre-license domain primitives and isolated R02 reference ledger.
#![forbid(unsafe_code)]
pub mod banking;
pub mod cards_payments;
pub mod ledger;

pub const API_VERSION: u8 = 3;
pub const SCHEMA_VERSION: i32 = 9;
pub const REAL_MONEY_ENABLED: bool = false;
pub const MAX_AMOUNT_UZS: i64 = 100_000_000;

/// Whole UZS, matching Python's PostgreSQL reference contract (not minor units).
/// This bound is a test policy, not a bank-approved tariff or limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaymentAmount(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidAmount;

impl TryFrom<i64> for PaymentAmount {
    type Error = InvalidAmount;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        if (1..=MAX_AMOUNT_UZS).contains(&value) {
            Ok(Self(value))
        } else {
            Err(InvalidAmount)
        }
    }
}

impl PaymentAmount {
    pub fn whole_uzs(self) -> i64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amount_boundaries_match_reference() {
        for n in [i64::MIN, -1, 0, MAX_AMOUNT_UZS + 1, i64::MAX] {
            assert_eq!(PaymentAmount::try_from(n), Err(InvalidAmount));
        }
        for n in [1, 100, MAX_AMOUNT_UZS] {
            assert_eq!(PaymentAmount::try_from(n).unwrap().whole_uzs(), n);
        }
    }
}
