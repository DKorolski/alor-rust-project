//! Explicitly admitted numerical research worker. No trading runtime or orders.
use anyhow::{ensure, Context, Result};
use serde::de::DeserializeOwned;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::File,
    io::Read,
    path::Path,
    time::{Duration, Instant},
};
use strategy_runtime::gateway_v1_shadow::{
    components::campaign::{Admission, Plan, Worker},
    RevisionAdmissionPolicy, SourceState,
};

fn read_json<T: DeserializeOwned>(path: &str) -> Result<T> {
    let mut raw = vec![];
    File::open(path)?
        .take(512 * 1024 + 1)
        .read_to_end(&mut raw)?;
    ensure!(raw.len() <= 512 * 1024, "IMO configuration byte budget");
    Ok(serde_json::from_slice(&raw)?)
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    if let Err(error) = run().await {
        eprintln!(
            "{}",
            json!({"event":"v1_imo_campaign_local_hold",
            "error_sha256":format!("{:x}",Sha256::digest(format!("{error:#}"))),
            "retain_generation":true,"order_emission_allowed":false})
        );
        anyhow::bail!("IMO numerical worker stopped; retain generation for review");
    }
    Ok(())
}
async fn run() -> Result<()> {
    let started = Instant::now();
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() >= 3,
        "usage: gateway_v1_imo_components inspect PLAN | create|resume PLAN ADMISSION GENERATION"
    );
    ensure!(
        ["ALOR_REFRESH_TOKEN", "REFRESH_TOKEN", "ALOR_ACCESS_TOKEN"]
            .iter()
            .all(|k| env::var_os(k).is_none()),
        "broker credentials forbidden in IMO worker environment"
    );
    let plan: Plan = read_json(&args[2])?;
    plan.validate()?;
    if args[1] == "inspect" {
        ensure!(args.len() == 3, "inspect needs only a plan");
        println!(
            "{}",
            json!({"event":"v1_imo_campaign_plan","plan_sha256":plan.fingerprint()?,
            "model_passports":plan.model_passports()?,"model_admission":false,"order_emission_allowed":false})
        );
        return Ok(());
    }
    ensure!(
        args.len() == 5 && matches!(args[1].as_str(), "create" | "resume"),
        "explicit IMO create/resume required"
    );
    let admission: Admission = read_json(&args[3])?;
    let revision_option = env::var_os("ALOR_SHADOW_REVISION_ADMISSION_POLICY");
    let revision_policy = RevisionAdmissionPolicy::parse(
        revision_option
            .as_ref()
            .map(|v| v.to_str().context("revision policy must be UTF-8"))
            .transpose()?,
    )?;
    let client = redis::Client::open(
        env::var("GATEWAY_V1_SHADOW_REDIS_URL")
            .context("dedicated read-only GATEWAY_V1_SHADOW_REDIS_URL required")?,
    )?;
    let mut worker = if args[1] == "create" {
        Worker::create(Path::new(&args[4]), plan, admission)?
    } else {
        Worker::open(Path::new(&args[4]), plan, admission)?
    };
    if revision_policy.as_observed() {
        worker.enable_as_observed_revision_audit();
    }
    let mut connection = None;
    let mut last = None;
    let mut last_print = Instant::now();
    let mut first_ready = false;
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
        let source = worker.input_status();
        if !first_ready && source.state == SourceState::Ready {
            println!(
                "{}",
                json!({"event":"v1_imo_campaign_verified_ready_and_tick",
                "elapsed_seconds":started.elapsed().as_secs_f64(),"status":status,"source":source,
                "order_emission_allowed":false})
            );
            first_ready = true;
        }
        let value = json!({"source":source,"model":status});
        if last.as_ref() != Some(&value) || last_print.elapsed() >= Duration::from_secs(60) {
            println!(
                "{}",
                json!({"event":"v1_imo_campaign_status","at_utc":chrono::Utc::now().timestamp(),
                "status":value,"order_emission_allowed":false})
            );
            last = Some(value);
            last_print = Instant::now();
        }
        #[cfg(unix)]
        tokio::select! {_=terminate.recv()=>return Ok(()),_=tokio::signal::ctrl_c()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(5))=>{}}
        #[cfg(not(unix))]
        tokio::select! {_=tokio::signal::ctrl_c()=>return Ok(()),_=tokio::time::sleep(Duration::from_secs(5))=>{}}
    }
}
