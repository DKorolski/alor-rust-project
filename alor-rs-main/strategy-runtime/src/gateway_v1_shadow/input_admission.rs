//! Model-input opt-in only; original Gateway V1 envelopes remain immutable.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::{adapter::pair_inputs::ReadWitness, AcceptedInput, ReaderPlan};

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InputAdmissionPolicy {
    #[default]
    ForwardOnly,
    TimelyOrdinaryRecovery,
}
impl InputAdmissionPolicy {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::ForwardOnly
    }
}

/// Constructed only from a fully validated, complete ordinary recovery envelope.
#[derive(Clone, Debug, Serialize)]
pub(super) struct OrdinaryRecovery {
    pub subscription_epoch: u64,
    pub subscription_generation: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InputContinuity {
    ForwardOnly,
    TimelyRecovered,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveryAdmission {
    pub sequence: u64,
    pub label_utc: i64,
    pub source_id: String,
    pub raw_envelope_sha256: String,
    pub canonical_sha256: String,
    pub origin: String,
    pub provenance: String,
    pub subscription_epoch: u64,
    pub subscription_generation: u64,
    pub original_received_at_utc: i64,
    pub source_published_at_utc: i64,
    pub collector_received_at_utc: i64,
    pub collector_durable_at_utc: i64,
    pub decision_at_utc: i64,
    pub source_transaction: u64,
    pub through_sequence: u64,
    pub verified_prefix_sha256: String,
}

/// Session quality/clean credit is separate: this describes accepted inputs only.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionInputAudit {
    pub policy: InputAdmissionPolicy,
    pub continuity: InputContinuity,
    pub forward_inputs: usize,
    pub recovered_inputs: Vec<RecoveryAdmission>,
    pub last_model_label_utc: Option<i64>,
}
impl SessionInputAudit {
    pub(super) fn new(plan: &ReaderPlan) -> Option<Self> {
        (plan.input_admission_policy == InputAdmissionPolicy::TimelyOrdinaryRecovery).then_some(
            Self {
                policy: plan.input_admission_policy,
                continuity: InputContinuity::ForwardOnly,
                forward_inputs: 0,
                recovered_inputs: vec![],
                last_model_label_utc: None,
            },
        )
    }
    pub(super) fn record(
        &mut self,
        input: &AcceptedInput,
        read: &ReadWitness,
        at: i64,
    ) -> Result<()> {
        ensure!(
            self.last_model_label_utc
                .is_none_or(|last| last < input.bar.close_time_utc)
                && input.sequence <= read.ledger.through_sequence
                && input.collector_durable_at_utc <= at,
            "V1 duplicate/non-durable model input audit"
        );
        if input.forward_complete {
            self.forward_inputs += 1;
        } else {
            let proof = input
                .ordinary_recovery
                .as_ref()
                .context("V1 recovery proof absent")?;
            self.continuity = InputContinuity::TimelyRecovered;
            self.recovered_inputs.push(RecoveryAdmission {
                sequence: input.sequence,
                label_utc: input.bar.close_time_utc,
                source_id: input.source_id.clone(),
                raw_envelope_sha256: input.raw_envelope_sha256.clone(),
                canonical_sha256: input.canonical_sha256.clone(),
                origin: "history_gap".into(),
                provenance: "recovery".into(),
                subscription_epoch: proof.subscription_epoch,
                subscription_generation: proof.subscription_generation,
                original_received_at_utc: input.original_received_at_utc,
                source_published_at_utc: input.source_published_at_utc,
                collector_received_at_utc: input.collector_received_at_utc,
                collector_durable_at_utc: input.collector_durable_at_utc,
                decision_at_utc: at,
                source_transaction: read.ledger.source_transaction,
                through_sequence: read.ledger.through_sequence,
                verified_prefix_sha256: read.ledger.prefix_sha256.clone(),
            });
        }
        self.last_model_label_utc = Some(input.bar.close_time_utc);
        Ok(())
    }
}
