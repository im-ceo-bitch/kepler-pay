//! T02: normalized, append-only SQL projection of the private CardLab ledger.
//! Called only while holding the existing runtime head row lock. The signed
//! checkpoint, journal and head are committed together; no second money rail.
use crate::runtime::RuntimeError;
use spyderpay_domain::ledger::LedgerProjection;
use sqlx::{Postgres, Transaction};
use std::collections::BTreeMap;
const MAX_ENTRIES: usize = 30_000;

async fn read(tx: &mut Transaction<'_, Postgres>) -> Result<LedgerProjection, RuntimeError> {
    let accounts: Vec<(String, i64)> =
        sqlx::query_as("SELECT id,balance FROM rust_runtime.balances ORDER BY id LIMIT 10001")
            .fetch_all(&mut **tx)
            .await?;
    if accounts.len() > 10_000 {
        return Err(RuntimeError::Corrupt);
    }
    let balances: BTreeMap<String, i64> = accounts.into_iter().collect();
    let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
        "SELECT seq,source,target,amount FROM rust_runtime.journals ORDER BY seq LIMIT 30001",
    )
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() > MAX_ENTRIES {
        return Err(RuntimeError::Corrupt);
    }
    let mut entries = Vec::with_capacity(rows.len());
    for (i, (seq, source, target, amount)) in rows.into_iter().enumerate() {
        if seq != (i + 1) as i64 {
            return Err(RuntimeError::Corrupt);
        }
        entries.push((source, target, amount));
    }
    Ok(LedgerProjection { balances, entries })
}

pub(crate) async fn verify(
    tx: &mut Transaction<'_, Postgres>,
    expected: &LedgerProjection,
) -> Result<(), RuntimeError> {
    if &read(tx).await? != expected {
        return Err(RuntimeError::Corrupt);
    }
    Ok(())
}

pub(crate) async fn append(
    tx: &mut Transaction<'_, Postgres>,
    expected: &LedgerProjection,
    initial: bool,
) -> Result<(), RuntimeError> {
    if expected.entries.len() > MAX_ENTRIES {
        return Err(RuntimeError::Capacity);
    }
    let prior = read(tx).await?;
    if initial {
        if !prior.balances.is_empty() || !prior.entries.is_empty() {
            return Err(RuntimeError::Corrupt);
        }
        for id in expected.balances.keys() {
            sqlx::query("INSERT INTO rust_runtime.accounts(id) VALUES($1)")
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
    } else if !prior.balances.keys().eq(expected.balances.keys()) {
        return Err(RuntimeError::Corrupt);
    }
    // Existing entries cannot be replaced even if their net balance is unchanged.
    if !expected.entries.starts_with(&prior.entries) {
        return Err(RuntimeError::Corrupt);
    }
    for (i, (source, target, amount)) in expected
        .entries
        .iter()
        .enumerate()
        .skip(prior.entries.len())
    {
        sqlx::query(
            "INSERT INTO rust_runtime.journals(seq,source,target,amount) VALUES($1,$2,$3,$4)",
        )
        .bind((i + 1) as i64)
        .bind(source)
        .bind(target)
        .bind(*amount)
        .execute(&mut **tx)
        .await?;
    }
    verify(tx, expected).await
}
