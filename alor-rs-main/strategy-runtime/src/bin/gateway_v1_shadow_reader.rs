//! Source/input qualification only. No model runner, Runtime or broker route.
use std::{
    env,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use serde_json::json;
use strategy_runtime::gateway_v1_shadow::{redis_source, Adapter, ReaderPlan};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    if let Err(error) = run().await {
        use sha2::{Digest, Sha256};
        let detail = format!("{error:#}");
        let reason = failure_class(&detail);
        eprintln!(
            "{}",
            json!({"event":"v1_reader_integrity_hold","reason":reason,"error_sha256":format!("{:x}",Sha256::digest(detail)),
            "model_admitted":false,"order_emission_allowed":false})
        );
        anyhow::bail!("V1 reader stopped; retain generation for review");
    }
    Ok(())
}

fn failure_class(detail: &str) -> &'static str {
    for (needle, class) in [
        ("canonical prefix", "canonical_prefix_changed"),
        ("canary identity", "publisher_identity"),
        ("resume cursor", "source_cursor_missing"),
        ("initial prefix", "bootstrap_boundary"),
        ("behind accepted", "prefix_insertion"),
        ("ledger/index", "ledger_index"),
        ("ledger stream order", "ledger_order"),
        ("artifact/policy", "artifact_policy_changed"),
        ("coverage changed", "coverage_changed"),
        ("contract", "source_contract"),
        ("outcome", "terminal_fact"),
        ("terminal", "terminal_fact"),
        ("audit", "revision_integrity"),
        ("budget", "resource_budget"),
        ("capacity", "resource_budget"),
        ("clock", "clock_integrity"),
        ("NOPERM", "readonly_acl"),
    ] {
        if detail.contains(needle) {
            return class;
        }
    }
    "reader_error"
}

async fn run() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() == 4 && matches!(args[1].as_str(), "create" | "resume"),
        "usage: gateway_v1_shadow_reader create|resume PLAN.json NEW_OR_EXISTING_GENERATION"
    );
    ensure!(
        ["ALOR_REFRESH_TOKEN", "REFRESH_TOKEN", "ALOR_ACCESS_TOKEN"]
            .iter()
            .all(|k| env::var_os(k).is_none()),
        "broker credentials forbidden in V1 reader environment"
    );
    let mut raw = vec![];
    File::open(&args[2])?
        .take(64 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 64 * 1024, "V1 plan byte budget");
    let plan: ReaderPlan = serde_json::from_slice(&raw)?;
    plan.validate()?;
    let mut adapter = if args[1] == "create" {
        Adapter::create(Path::new(&args[3]), plan)?
    } else {
        Adapter::open(Path::new(&args[3]), plan)?
    };
    let client = redis::Client::open(
        env::var("GATEWAY_V1_SHADOW_REDIS_URL")
            .context("dedicated read-only GATEWAY_V1_SHADOW_REDIS_URL required")?,
    )?;
    let mut connection = None;
    let mut last_status = None;
    let mut last_print = Instant::now();
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        if connection.is_none() {
            match tokio::time::timeout(
                Duration::from_secs(10),
                client.get_multiplexed_async_connection(),
            )
            .await
            {
                Ok(Ok(c)) => connection = Some(c),
                _ => adapter.transport_pause(),
            }
        }
        if let Some(c) = &mut connection {
            if redis_source::poll(c, &mut adapter).await.is_err() {
                // Integrity failures make inputs() unavailable, unlike a normal
                // transport PAUSE. Never retry/erase a sticky local HOLD.
                adapter.inputs()?;
                connection = None;
            }
        }
        let status = serde_json::to_value(adapter.status())?;
        if last_status.as_ref() != Some(&status) || last_print.elapsed() >= Duration::from_secs(60)
        {
            println!(
                "{}",
                json!({"event":"v1_reader_status","at_utc":chrono::Utc::now().timestamp(),"status":status})
            );
            last_status = Some(status);
            last_print = Instant::now();
        }
        #[cfg(unix)]
        tokio::select! {
            _=terminate.recv()=>return Ok(()),
            _=tokio::signal::ctrl_c()=>return Ok(()),
            _=tokio::time::sleep(Duration::from_secs(5))=>{}
        }
        #[cfg(not(unix))]
        tokio::select! {
            _=tokio::signal::ctrl_c()=>return Ok(()),
            _=tokio::time::sleep(Duration::from_secs(5))=>{}
        }
    }
}
