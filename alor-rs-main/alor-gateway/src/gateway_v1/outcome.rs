use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{RecoveryEvidence, digest, local_date};
use crate::models::BarEvent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Timely,
    Late,
    Missing,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub label: i64,
    pub status: Status,
    pub reason: String,
    pub confirmation_observed_at_utc: Option<i64>,
    pub fact_sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub version: String,
    pub source: String,
    pub symbol: String,
    pub session_date: chrono::NaiveDate,
    pub label: i64,
    pub canonical_id: Option<String>,
    pub canonical_sha256: Option<String>,
    pub canonical_observed: bool,
    pub receipt: Value,
    pub cutoff_utc: Option<i64>,
    pub confirmation_observed_at_utc: Option<i64>,
    pub observed_at_utc: i64,
    pub deadline_utc: i64,
    pub recovery: Option<RecoveryEvidence>,
    pub status: Status,
    pub reason: String,
}

impl Outcome {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == "gateway_v1_terminal_outcome_r1"
                && self.source.starts_with("gateway_v1.")
                && self.label > 0
                && self.label % 600 == 0
                && self.session_date == local_date(self.label)?
                && (30..=90).contains(&(self.deadline_utc - self.label - 600))
                && self.reason.len() <= 128,
            "invalid terminal outcome identity/budget"
        );
        if let Some(id) = &self.canonical_id {
            ensure!(
                id == &format!("{}-0", self.label * 1000),
                "outcome canonical ID mismatch"
            );
        }
        if let Some(hash) = &self.canonical_sha256 {
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "outcome hash"
            );
        }
        if self.status == Status::Timely {
            let receipt: super::Receipt = serde_json::from_value(self.receipt.clone())?;
            let recovery = self
                .recovery
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("timely recovery missing"))?;
            ensure!(
                self.confirmation_observed_at_utc
                    .is_some_and(|ts| ts <= self.deadline_utc)
                    && self
                        .cutoff_utc
                        .is_some_and(|ts| ts >= self.label + 600 && ts <= self.deadline_utc)
                    && self.recovery.as_ref().is_some_and(|r| r.acked
                        && r.md_recovery_complete
                        && r.publication_queue_drained)
                    && self.canonical_observed
                    && self.canonical_id.is_some()
                    && self.canonical_sha256.is_some(),
                "unproven timely terminal outcome"
            );
            ensure!(
                receipt.is_bar
                    && receipt.provenance == super::Provenance::Forward
                    && !receipt.subscription.guid.is_empty()
                    && recovery.epoch > 0
                    && recovery.generation > 0
                    && recovery.required_from_utc <= self.label
                    && !recovery.range_truncated
                    && recovery.required_through_utc == self.label
                    && recovery.missing_labels.is_empty()
                    && recovery.irreversible_missing_labels.is_empty()
                    && recovery.producer_sequence >= receipt.sequence
                    && receipt.subscription.symbol == self.symbol
                    && receipt.subscription.epoch == recovery.epoch
                    && receipt.subscription.generation == recovery.generation
                    && receipt.received_at_utc <= self.cutoff_utc.unwrap()
                    && self.confirmation_observed_at_utc.unwrap() >= self.cutoff_utc.unwrap(),
                "timely receipt/epoch mismatch"
            );
        }
        Ok(())
    }
    pub fn id(&self) -> Result<String> {
        self.validate()?;
        digest(self)
    }
}

pub fn canonical_hash(bar: &BarEvent, evidence: &Value) -> Result<String> {
    digest(&(bar, evidence))
}

/// Immutable facts survive late readback; a later UNKNOWN never erases a known confirmation.
pub fn materialize(facts: &[Outcome]) -> Result<BTreeMap<chrono::NaiveDate, Outcome>> {
    let rank = |status| match status {
        Status::Timely => 3,
        Status::Late => 2,
        Status::Unknown => 1,
        Status::Missing => 0,
    };
    let mut result: BTreeMap<chrono::NaiveDate, Outcome> = BTreeMap::new();
    for fact in facts {
        fact.validate()?;
        if let Some(old) = result.get(&fact.session_date) {
            ensure!(
                old.source == fact.source && old.symbol == fact.symbol && old.label == fact.label,
                "outcome source/session conflict"
            );
            ensure!(
                !old.canonical_observed
                    || !fact.canonical_observed
                    || old.canonical_sha256 == fact.canonical_sha256,
                "terminal facts contradict immutable canonical row"
            );
            if rank(old.status) > rank(fact.status) {
                continue;
            }
            if rank(old.status) == rank(fact.status) && old.observed_at_utc >= fact.observed_at_utc
            {
                continue;
            }
        }
        result.insert(fact.session_date, fact.clone());
    }
    Ok(result)
}
