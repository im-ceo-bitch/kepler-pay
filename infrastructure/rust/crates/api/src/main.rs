#![forbid(unsafe_code)]

use spyderpay_api::{router, validate_config};
use spyderpay_storage::SchemaProbe;
use std::{env, process::ExitCode};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            eprintln!("Rust shadow refused/stopped: {code}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let mode = env::var("SPYDERPAY_RUST_MODE").map_err(|_| "test_mode_required")?;
    let address = env::var("SPYDERPAY_RUST_BIND").unwrap_or_else(|_| "127.0.0.1:8081".into());
    let address = validate_config(&mode, &address)?;
    let dsn = env::var("SPYDERPAY_RUST_PG_DSN").map_err(|_| "probe_dsn_required")?;
    let db = SchemaProbe::local(&dsn).map_err(|_| "invalid_probe_dsn")?;
    let listener = TcpListener::bind(address).await.map_err(|_| "bind_failed")?;
    eprintln!("Rust R06 shadow listening at {address}; payment traffic disabled");
    axum::serve(listener, router(db))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|_| "server_failed")
}
