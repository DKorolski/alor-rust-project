//! All Redis operations are read-only. Independent readers are broadcast via
//! XRANGE, not a shared consumer group; no ACK, trim or command keys are used.
use anyhow::{ensure, Context, Result};
use redis::{aio::MultiplexedConnection, streams::StreamRangeReply};

use super::{
    adapter::{MAX_AUDITS, MAX_BARS, MAX_OUTCOMES},
    Adapter, ReaderPlan, ReaderStatus, Snapshot, StreamRow,
};

type SnapshotReply = (
    Option<String>,
    Option<String>,
    Option<String>,
    StreamRangeReply,
    StreamRangeReply,
    Vec<String>,
    StreamRangeReply,
    Vec<String>,
    StreamRangeReply,
);

fn rows(reply: StreamRangeReply, outcome: bool) -> Result<Vec<StreamRow>> {
    reply
        .ids
        .into_iter()
        .map(|row| {
            ensure!(
                row.map.len() == if outcome { 2 } else { 1 },
                "V1 Redis stream fields"
            );
            Ok(StreamRow {
                id: row.id.clone(),
                payload: row.get("payload").context("V1 Redis payload absent")?,
                sha256: if outcome {
                    Some(row.get("sha256").context("V1 Redis fact hash absent")?)
                } else {
                    None
                },
            })
        })
        .collect()
}

pub async fn snapshot(
    connection: &mut MultiplexedConnection,
    plan: &ReaderPlan,
) -> Result<Snapshot> {
    plan.validate()?;
    let b = &plan.binding;
    let bars = b.bars_key();
    let mut read = redis::pipe();
    read.atomic()
        .cmd("GET")
        .arg(format!("{}.canary_identity", b.publisher))
        .cmd("GET")
        .arg(format!("{}.terminal_identity", b.publisher))
        .cmd("GET")
        .arg(format!("{}.coverage_identity", b.publisher))
        .cmd("XRANGE")
        .arg(&bars)
        .arg(format!("{}-0", plan.first_label_utc * 1000))
        .arg("+")
        .arg("COUNT")
        .arg(MAX_BARS + 1)
        .cmd("XRANGE")
        .arg(format!("{bars}.audit"))
        .arg("-")
        .arg("+")
        .arg("COUNT")
        .arg(MAX_AUDITS + 1)
        .cmd("SMEMBERS")
        .arg(format!("{bars}.audit_seen"))
        .cmd("XRANGE")
        .arg(format!("{bars}.terminal_outcomes"))
        .arg("-")
        .arg("+")
        .arg("COUNT")
        .arg(MAX_OUTCOMES + 1)
        .cmd("SMEMBERS")
        .arg(format!("{bars}.terminal_seen"))
        .cmd("XREVRANGE")
        .arg(b.health_key())
        .arg("+")
        .arg("-")
        .arg("COUNT")
        .arg(1);
    let (canary, terminal, coverage, bars, audits, audit_index, outcomes, outcome_index, health): SnapshotReply =
        read.query_async(connection).await?;
    ensure!(
        audit_index.len() <= MAX_AUDITS && outcome_index.len() <= MAX_OUTCOMES,
        "V1 Redis index budget"
    );
    Ok(Snapshot {
        canary_identity: canary.context("V1 canary identity missing")?,
        terminal_identity: terminal.context("V1 terminal identity missing")?,
        coverage_identity: coverage.context("V1 coverage identity missing")?,
        bars: rows(bars, false)?,
        audits: rows(audits, false)?,
        audit_index,
        outcomes: rows(outcomes, true)?,
        outcome_index,
        health: rows(health, false)?.pop(),
    })
}

pub async fn poll(
    connection: &mut MultiplexedConnection,
    adapter: &mut Adapter,
) -> Result<ReaderStatus> {
    let started = adapter.read_clock();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        snapshot(connection, adapter.plan()),
    )
    .await;
    match result {
        Ok(Ok(snapshot)) => adapter.accept_started(snapshot, started),
        Ok(Err(error)) => {
            if transient(&error) {
                adapter.transport_pause();
                Err(error)
            } else {
                Err(adapter.integrity_hold(error))
            }
        }
        Err(_) => {
            adapter.transport_pause();
            anyhow::bail!("V1 read-only poll timed out")
        }
    }
}

pub(super) fn transient(error: &anyhow::Error) -> bool {
    error.downcast_ref::<redis::RedisError>().is_some_and(|e| {
        e.is_io_error() || e.is_timeout() || e.kind() == redis::ErrorKind::BusyLoadingError
    })
}
