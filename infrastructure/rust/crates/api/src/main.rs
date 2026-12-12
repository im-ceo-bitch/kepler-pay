#![forbid(unsafe_code)]

use spyderpay_api::{router, validate_config};
use spyderpay_storage::SchemaProbe;
use std::{env, process::ExitCode};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> ExitCode {
    if env::args().skip(1).eq(["--version"].map(String::from)) {
        println!("{}", spyderpay_api::release_identity("spyderpay-api"));
        return ExitCode::SUCCESS;
    }
    if env::args().len() != 1
        && env::var("SPYDERPAY_RUST_MODE").as_deref() != Ok("native-synthetic-only")
    {
        eprintln!("unexpected_arguments");
        return ExitCode::FAILURE;
    }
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
    if mode == "native-synthetic-only" {
        return native().await;
    }
    let address = env::var("SPYDERPAY_RUST_BIND").unwrap_or_else(|_| "127.0.0.1:8081".into());
    let address = validate_config(&mode, &address)?;
    let dsn = env::var("SPYDERPAY_RUST_PG_DSN").map_err(|_| "probe_dsn_required")?;
    let db = SchemaProbe::local(&dsn).map_err(|_| "invalid_probe_dsn")?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|_| "bind_failed")?;
    eprintln!("Rust shadow listening at {address}; payment traffic disabled");
    axum::serve(listener, router(db))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|_| "server_failed")
}

// systemd sends SIGTERM; Ctrl-C is retained for local execution.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            }
            Err(_) => { let _ = tokio::signal::ctrl_c().await; }
        }
    }
    #[cfg(not(unix))]
    { let _ = tokio::signal::ctrl_c().await; }
}

async fn native() -> Result<(), &'static str> {
    use spyderpay_api::{lab_api, native_api};
    use spyderpay_storage::native_ledger::{service_runtime::NativeRuntime, TestCustomer};
    let address = validate_config(
        "test",
        &env::var("SPYDERPAY_RUST_BIND").map_err(|_| "native_bind_required")?,
    )?;
    let dsn = env::var("SPYDERPAY_RUST_NATIVE_RUNTIME_DSN").map_err(|_| "native_dsn_required")?;
    let key = lab_api::parse_hex(
        &env::var("SPYDERPAY_NATIVE_BANK_KEY").map_err(|_| "native_key_required")?,
    )?;
    let runtime = NativeRuntime::local(&dsn, key).map_err(|_| "native_config_invalid")?;
    runtime.ready().await.map_err(|_| "native_not_ready")?;
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, who] if cmd == "issue-session" => {
            let customer = match who.as_str() {
                "alice" => TestCustomer::Alice,
                "bob" => TestCustomer::Bob,
                _ => return Err("invalid_fixture_customer"),
            };
            let token = runtime
                .issue_customer(customer, 3600)
                .await
                .map_err(|_| "issue_session_failed")?;
            // Operator console only: never send to a CI log or HTTP response.
            println!("{token}");
            Ok(())
        }
        [cmd, approval, source, target, amount, idem] if cmd == "issue-transfer-proof" => {
            let amount: i64 = amount.parse().map_err(|_| "invalid_amount")?;
            let proof = runtime.issue_transfer_proof(approval, source, target, amount, idem).await
                .map_err(|_| "issue_transfer_proof_failed")?;
            // Deliver only through a trusted local operator channel, not CI logs.
            println!("{proof}");
            Ok(())
        }
        [cmd, challenge, source, target, total] if cmd == "issue-p2p-code" => {
            let total: i64 = total.parse().map_err(|_| "invalid_amount")?;
            let code = runtime.issue_p2p_code(challenge, source, target, total).await
                .map_err(|_| "issue_p2p_code_failed")?;
            // Trusted local operator channel only; never send to CI logs.
            println!("{code}");
            Ok(())
        }
        [] => {
            let maintenance = match env::var("SPYDERPAY_NATIVE_MAINTENANCE") {
                Ok(v) if v == "synthetic-only" => true,
                Ok(v) if v == "off" => false,
                Err(env::VarError::NotPresent) => false,
                _ => return Err("invalid_native_maintenance_mode"),
            };
            let listener = TcpListener::bind(address).await.map_err(|_| "bind_failed")?;
            let state = native_api::NativeState::new(runtime);
            let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
            let worker = if maintenance {
                let worker_state = state.clone();
                let supervisor_state = state.clone();
                Some(tokio::spawn(async move {
                    // Also fail closed if the worker panics unexpectedly.
                    let result = tokio::spawn(async move { worker_state.maintenance_loop(stop_rx).await }).await;
                    match result {
                        Ok(Ok(())) => Ok(()),
                        _ => {
                            supervisor_state.stop();
                            eprintln!("Native maintenance stopped; reconciliation required");
                            Err("native_maintenance_failed")
                        }
                    }
                }))
            } else { None };
            eprintln!("Native synthetic-only runtime at {address}; v3 financial execution disabled");
            let shutdown_tx = stop_tx.clone();
            let result = axum::serve(listener, native_api::router(state.clone()))
                .with_graceful_shutdown(async move {
                    shutdown_signal().await;
                    let _ = shutdown_tx.send(true);
                })
                .await
                .map_err(|_| "native_server_failed");
            let _ = stop_tx.send(true);
            let worker_result = match worker {
                Some(task) => task.await.map_err(|_| "native_worker_join_failed").and_then(|r| r),
                None => Ok(()),
            };
            state.drain().await?;
            worker_result?;
            result
        }
        _ => Err("unexpected_native_arguments"),
    }
}
