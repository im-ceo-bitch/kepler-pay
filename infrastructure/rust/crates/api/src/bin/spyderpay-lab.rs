//! Explicit local laboratory entry point; the default shadow server is unchanged.
#![forbid(unsafe_code)]
use spyderpay_api::{
    lab_api::{self, LabState},
    validate_config,
};
use spyderpay_domain::banking::{Direction, Instruction};
use spyderpay_domain::cards_payments::security::Anchor;
use spyderpay_storage::runtime::RuntimeStore;
use std::{env, process::ExitCode, time::Duration};

fn var(name: &str) -> Result<String, &'static str> {
    env::var(name).map_err(|_| "required_lab_environment_missing")
}
fn secret(name: &str) -> Result<[u8; 32], &'static str> {
    let key = lab_api::parse_hex(&var(name)?)?;
    if key == [0; 32] {
        return Err("zero_secret");
    }
    Ok(key)
}
fn anchor() -> Result<Anchor, &'static str> {
    let generation = var("SPYDERPAY_LAB_GENERATION")?
        .parse::<u64>()
        .map_err(|_| "invalid_anchor")?;
    if generation == 0 {
        return Err("invalid_anchor");
    }
    Ok(Anchor {
        generation,
        digest: lab_api::parse_hex(&var("SPYDERPAY_LAB_DIGEST")?)?,
    })
}
async fn run() -> Result<(), &'static str> {
    if var("SPYDERPAY_RUST_LAB_MODE")? != "synthetic-only" {
        return Err("synthetic_mode_required");
    }
    let store =
        RuntimeStore::local(&var("SPYDERPAY_RUST_RUNTIME_DSN")?).map_err(|_| "invalid_lab_dsn")?;
    let key = secret("SPYDERPAY_LAB_KEY")?;
    let args: Vec<String> = env::args().skip(1).collect();
    match args.as_slice(){
        [cmd] if cmd=="initialize"=>{let a=store.initialize(&key,lab_api::now()?).await.map_err(|_|"initialize_failed_reconcile_required")?;lab_api::report_anchor(a);Ok(())},
        [cmd,id] if cmd=="issuer-code"=>{
            // Operator-only offline fixture console. Never forward to HTTP or logs.
            let mut lab=store.load(&key,anchor()?).await.map_err(|_|"lab_load_failed")?;
            lab.advance(lab_api::now()?).map_err(|_|"lab_clock_invalid")?;
            let code=lab.issuer_code(id).map_err(|_|"challenge_unavailable")?;
            println!("{code}");Ok(())
        },
        [cmd] if cmd=="serve"=>{
            let address=validate_config("test",&var("SPYDERPAY_LAB_BIND")?)?;
            let tokens=[secret("SPYDERPAY_LAB_ALICE_TOKEN")?,secret("SPYDERPAY_LAB_BOB_TOKEN")?,secret("SPYDERPAY_LAB_MERCHANT_TOKEN")?];
            let expires=var("SPYDERPAY_LAB_SESSION_EXPIRES")?.parse::<i64>().map_err(|_|"invalid_lab_session_expiry")?;
            let state=LabState::open(store,key,anchor()?,tokens,expires).await?;
            let listener=tokio::net::TcpListener::bind(address).await.map_err(|_|"bind_failed")?;
            eprintln!("Synthetic-only loopback lab at {address}; no customer traffic or real money");
            // Worker is opt-in and shares the same anchor lock as HTTP writes.
            let enabled=match env::var("SPYDERPAY_LAB_AUTOPAY"){Ok(v) if v=="synthetic-only"=>true,Ok(v) if v=="off"=>false,Err(env::VarError::NotPresent)=>false,_=>return Err("invalid_worker_mode")};
            let (stop_tx,mut stop_rx)=tokio::sync::watch::channel(false);
            let worker=if enabled {let s=state.clone();Some(tokio::spawn(async move{
                let mut timer=tokio::time::interval(Duration::from_secs(30));
                timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {tokio::select!{biased; _=stop_rx.changed()=>break, _=timer.tick()=>{
                    if let Err(e)=lab_api::worker_once(&s).await {eprintln!("{e}");break;}
                }}}
            }))}else{None};
            let result=axum::serve(listener,lab_api::router(state)).with_graceful_shutdown(async{let _=tokio::signal::ctrl_c().await;}).await.map_err(|_|"lab_server_failed");
            let _=stop_tx.send(true);if let Some(task)=worker{task.await.map_err(|_|"worker_join_failed")?;}result
        },
        [cmd,reason] if cmd=="pause" || cmd=="resume"=>{
            let a=anchor()?;let t=lab_api::now()?;
            let (next,())=store.mutate_lab(&key,a,|l|{l.advance(t)?;l.operator_pause(cmd=="pause",reason)}).await.map_err(|_|"operator_failed_reconcile_required")?;
            lab_api::report_anchor(next);Ok(())
        },
        [cmd,account,reason] if cmd=="freeze" || cmd=="unfreeze"=>{
            let a=anchor()?;let t=lab_api::now()?;
            let (next,())=store.mutate_lab(&key,a,|l|{l.advance(t)?;l.operator_freeze(account,cmd=="freeze",reason)}).await.map_err(|_|"operator_failed_reconcile_required")?;
            lab_api::report_anchor(next);Ok(())
        },
        [cmd,reference,direction,account,amount] if cmd=="bank-instruction"=>{
            let direction=match direction.as_str(){"deposit"=>Direction::Deposit,"withdrawal"=>Direction::Withdrawal,_=>return Err("invalid_direction")};
            let i=Instruction{tenant:"tenant-rust-lab".into(),provider:"sandbox-virtual".into(),reference:reference.clone(),direction,amount:amount.parse().map_err(|_|"invalid_amount")?,beneficiary:account.clone()};
            let a=anchor()?;let t=lab_api::now()?;
            let (next,record)=store.mutate_lab(&key,a,|l|{l.advance(t)?;match l.bank_instruction(&i){Ok(v)=>Ok(Ok(v)),Err(e @ spyderpay_domain::cards_payments::Fault::Locked)=>Ok(Err(e)),Err(e)=>Err(e)}}).await.map_err(|_|"bank_instruction_failed_reconcile_required")?;
            lab_api::report_anchor(next);
            let record=record.map_err(|_|"bank_instruction_blocked")?;
            println!("{}",serde_json::json!({"record":record,"sandbox":true,"real_money":false,"wallet_credit":false}));Ok(())
        },
        [cmd,reference] if cmd=="bank-status"=>{
            let l=store.load(&key,anchor()?).await.map_err(|_|"lab_load_failed")?;
            let r=l.bank_status(reference).ok_or("bank_reference_unknown")?;
            println!("{}",serde_json::json!({"record":r,"sandbox":true,"real_money":false}));Ok(())
        },
        [cmd] if cmd=="reconcile"=>{
            let p=store.reconcile(&key,anchor()?).await.map_err(|_|"reconciliation_failed")?;
            println!("{}",serde_json::json!({"balanced":true,"journal_entries":p.entries.len(),"balances":p.balances,"sandbox":true,"real_money":false}));Ok(())
        },
        [cmd] if cmd=="security-status"=>{
            let l=store.load(&key,anchor()?).await.map_err(|_|"lab_load_failed")?;
            let (paused,frozen)=l.security_status();let entries=l.security_audit().map_err(|_|"audit_failed")?.len();
            println!("{}",serde_json::json!({"paused":paused,"frozen_accounts":frozen,"audit_entries":entries,"sandbox":true,"real_money":false}));Ok(())
        },
        _=>Err("use_initialize_issuer_code_serve_pause_resume_freeze_unfreeze_bank_instruction_bank_status_reconcile_or_security_status"),
    }
}
#[tokio::main]
async fn main() -> ExitCode {
    if env::args().skip(1).eq(["--version"].map(String::from)) {
        println!("{}", spyderpay_api::release_identity("spyderpay-lab"));
        return ExitCode::SUCCESS;
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Lab refused: {e}");
            ExitCode::FAILURE
        }
    }
}
