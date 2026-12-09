//! Separately admitted numerical shadow only. No broker or Runtime constructor.
use std::{
    env,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use serde::de::DeserializeOwned;
use serde_json::json;
use sha2::{Digest, Sha256};
use strategy_runtime::gateway_v1_shadow::pair::{ModelAdmission, PairPlan, PairWorker};
use strategy_runtime::gateway_v1_shadow::RevisionAdmissionPolicy;

fn read_json<T: DeserializeOwned>(path: &str) -> Result<T> {
    let mut raw = vec![];
    File::open(path)?
        .take(64 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 64 * 1024, "V1 pair configuration byte budget");
    Ok(serde_json::from_slice(&raw)?)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    if let Err(error) = run().await {
        eprintln!(
            "{}",
            json!({"event":"v1_pair_local_hold",
            "error_sha256":format!("{:x}", Sha256::digest(format!("{error:#}"))),
            "retain_generation":true,"order_emission_allowed":false})
        );
        anyhow::bail!("V1 numerical worker stopped; retain generation for review");
    }
    Ok(())
}
async fn run() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() == 5 && matches!(args[1].as_str(), "create" | "resume"),
        "usage: gateway_v1_shadow_pair create|resume PLAN.json ADMISSION.json GENERATION"
    );
    ensure!(
        ["ALOR_REFRESH_TOKEN", "REFRESH_TOKEN", "ALOR_ACCESS_TOKEN"]
            .iter()
            .all(|k| env::var_os(k).is_none()),
        "broker credentials forbidden in V1 pair environment"
    );
    let plan: PairPlan = read_json(&args[2])?;
    let independent_usd = matches!(&plan.model, strategy_runtime::shadow_reaction::Config::Usdrubf { settings }
        if settings.mr_horizon == 4 && settings.bo_wait == 4);
    let admission: ModelAdmission = read_json(&args[3])?;
    let revision_option = env::var_os("ALOR_SHADOW_REVISION_ADMISSION_POLICY");
    let revision_policy = RevisionAdmissionPolicy::parse(
        revision_option
            .as_ref()
            .map(|v| v.to_str().context("revision policy must be UTF-8"))
            .transpose()?,
    )?;
    // Parse the connection before creating files. Credentials are never printed.
    let client = redis::Client::open(
        env::var("GATEWAY_V1_SHADOW_REDIS_URL")
            .context("dedicated read-only GATEWAY_V1_SHADOW_REDIS_URL required")?,
    )?;
    let mut worker = if args[1] == "create" {
        PairWorker::create(Path::new(&args[4]), plan, admission)?
    } else {
        PairWorker::open(Path::new(&args[4]), plan, admission)?
    };
    if independent_usd {
        worker.enable_independent_admission()?;
    }
    if revision_policy.as_observed() {
        worker.enable_as_observed_revision_audit()?;
    }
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
                _ => worker.transport_pause(),
            }
        }
        if let Some(c) = &mut connection {
            if !worker.poll(c).await? {
                connection = None;
            }
        }
        let status = worker.tick()?;
        let value = json!({"source":worker.input_status(),"model":status});
        if last_status.as_ref() != Some(&value) || last_print.elapsed() >= Duration::from_secs(60) {
            println!(
                "{}",
                json!({"event":"v1_pair_status","at_utc":chrono::Utc::now().timestamp(),
                "status":value,"order_emission_allowed":false})
            );
            last_status = Some(value);
            last_print = Instant::now();
        }
        // Completing the observation budget never stops the market-data source
        // and never authorizes promotion. This worker remains read-only.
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
