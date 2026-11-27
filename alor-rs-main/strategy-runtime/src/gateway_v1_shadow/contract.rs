//! Versioned reader-side wire types. Field order matters for native V1 hashes;
//! runtime BarEvent serializes `close`, whereas gateway wire BarEvent uses `c`.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{hash, is_hash, local, StreamRow};
use crate::{BarEvent, DataOrigin};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionCalendar {
    pub weekday_end: NaiveTime,
    pub weekend_end: Option<NaiveTime>,
    pub overrides: BTreeMap<NaiveDate, Option<NaiveTime>>,
}
impl SessionCalendar {
    pub fn terminal_label(&self, date: NaiveDate) -> Option<i64> {
        let end = self.overrides.get(&date).copied().unwrap_or_else(|| {
            if date.weekday().num_days_from_monday() >= 5 {
                self.weekend_end
            } else {
                Some(self.weekday_end)
            }
        })?;
        Some(date.and_time(end).and_utc().timestamp() - 10800 - 600)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TerminalPolicy {
    pub enabled: bool,
    pub first_live_session: NaiveDate,
    pub grace_seconds: i64,
    pub max_lateness_seconds: i64,
    pub max_heartbeat_age_seconds: i64,
    pub max_clock_step_seconds: i64,
    pub symbols: BTreeMap<String, SessionCalendar>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RequiredWindow {
    pub start: NaiveTime,
    pub end: NaiveTime,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CoveragePolicy {
    pub ordinary_gap_recovery_seconds: i64,
    pub weekday: Vec<RequiredWindow>,
    pub weekend: Vec<RequiredWindow>,
    pub overrides: BTreeMap<NaiveDate, Vec<RequiredWindow>>,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_retained_prefix")]
    pub recovery_scope: RecoveryScope,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryScope {
    #[default]
    RetainedPrefix,
    CurrentSession,
}
impl RecoveryScope {
    fn is_retained_prefix(&self) -> bool {
        *self == Self::RetainedPrefix
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub publisher: String,
    pub symbol: String,
    pub command_consumer_group: String,
    pub binary_sha256: String,
    pub target_manifest_sha256: String,
    pub terminal: TerminalPolicy,
    pub coverage: CoveragePolicy,
}
impl Binding {
    pub fn bars_key(&self) -> String {
        format!("{}.bars", self.publisher)
    }
    pub fn health_key(&self) -> String {
        format!("{}.health", self.publisher)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.publisher.starts_with("gateway_v1.")
                && self.publisher.len() <= 128
                && self
                    .publisher
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && matches!(self.symbol.as_str(), "USDRUBF" | "IMOEXF")
                && self
                    .command_consumer_group
                    .starts_with(&format!("{}.", self.publisher))
                && self.command_consumer_group.len() <= 256
                && is_hash(&self.binary_sha256)
                && is_hash(&self.target_manifest_sha256),
            "V1 binding identity"
        );
        let t = &self.terminal;
        ensure!(
            t.enabled
                && t.symbols.len() == 1
                && t.symbols.contains_key(&self.symbol)
                && (5..=30).contains(&t.grace_seconds)
                && (30..=90).contains(&t.max_lateness_seconds)
                && t.grace_seconds < t.max_lateness_seconds
                && (1..=60).contains(&t.max_heartbeat_age_seconds)
                && (1..=5).contains(&t.max_clock_step_seconds),
            "V1 terminal policy"
        );
        let c = &self.coverage;
        ensure!(
            (1..=300).contains(&c.ordinary_gap_recovery_seconds)
                && c.overrides.len() <= 64
                && !c.weekday.is_empty(),
            "V1 coverage policy"
        );
        let calendar = &t.symbols[&self.symbol];
        ensure!(calendar.overrides.len() <= 64, "V1 calendar budget");
        for end in std::iter::once(Some(calendar.weekday_end))
            .chain(std::iter::once(calendar.weekend_end))
            .chain(calendar.overrides.values().copied())
            .flatten()
        {
            ensure!(on_grid(end) && end > NaiveTime::MIN, "V1 end grid");
        }
        for windows in std::iter::once(&c.weekday)
            .chain(std::iter::once(&c.weekend))
            .chain(c.overrides.values())
        {
            ensure!(windows.len() <= 8, "V1 window budget");
            let mut last = None;
            for w in windows {
                ensure!(
                    w.start < w.end
                        && on_grid(w.start)
                        && on_grid(w.end)
                        && last.is_none_or(|end| w.start >= end),
                    "V1 window grid/order"
                );
                last = Some(w.end);
            }
        }
        Ok(())
    }
    pub fn labels(&self, day: NaiveDate) -> Result<Vec<i64>> {
        let Some(terminal) = self.terminal.symbols[&self.symbol].terminal_label(day) else {
            return Ok(vec![]);
        };
        let windows = self.coverage.overrides.get(&day).unwrap_or_else(|| {
            if day.weekday().num_days_from_monday() >= 5 {
                &self.coverage.weekend
            } else {
                &self.coverage.weekday
            }
        });
        let mut result = vec![];
        for w in windows {
            let mut label = day.and_time(w.start).and_utc().timestamp() - 10800;
            let end = day.and_time(w.end).and_utc().timestamp() - 10800;
            ensure!(end <= terminal + 600, "V1 coverage/calendar disagreement");
            while label < end {
                result.push(label);
                label += 600;
            }
        }
        Ok(result)
    }
    pub(crate) fn verify_pins(&self, canary: &str, terminal: &str, coverage: &str) -> Result<()> {
        ensure!(
            canary.len() <= 64 * 1024 && terminal.len() <= 64 * 1024 && coverage.len() <= 64 * 1024,
            "V1 pin budget"
        );
        let a: Value = serde_json::from_str(canary)?;
        ensure!(
            a == serde_json::json!({"version":"gateway_v1_canary","publisher":self.publisher,
            "bars":self.bars_key(),"commands":format!("{}.commands",self.publisher),
            "consumer_group":self.command_consumer_group}),
            "V1 canary identity changed"
        );
        let t: Value = serde_json::from_str(terminal)?;
        ensure!(
            t == serde_json::json!({"artifact_sha256":self.binary_sha256,"policy":self.terminal}),
            "V1 artifact/policy changed"
        );
        let c: CoveragePolicy = serde_json::from_str(coverage)?;
        ensure!(c == self.coverage, "V1 coverage changed");
        Ok(())
    }
}
fn on_grid(t: NaiveTime) -> bool {
    t.signed_duration_since(NaiveTime::MIN).num_seconds() % 600 == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct GatewayBar {
    pub symbol: String,
    pub close_time_utc: i64,
    pub o: f64,
    pub h: f64,
    pub l: f64,
    pub c: f64,
    pub v: f64,
    pub origin: DataOrigin,
}
impl GatewayBar {
    pub fn model_bar(&self) -> BarEvent {
        BarEvent {
            symbol: self.symbol.clone(),
            close_time_utc: self.close_time_utc,
            o: self.o,
            h: self.h,
            l: self.l,
            close: self.c,
            v: self.v,
            origin: self.origin.clone(),
        }
    }
    fn validate(&self, symbol: &str) -> Result<()> {
        ensure!(
            self.symbol == symbol
                && self.close_time_utc > 0
                && self.close_time_utc % 600 == 0
                && self.origin != DataOrigin::Replay
                && [self.o, self.h, self.l, self.c, self.v]
                    .iter()
                    .all(|v| v.is_finite())
                && self.l > 0.
                && self.v >= 0.
                && self.l <= self.o
                && self.o <= self.h
                && self.l <= self.c
                && self.c <= self.h,
            "V1 bar identity/OHLCV"
        );
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Subscription {
    pub generation: u64,
    pub epoch: u64,
    pub guid: String,
    pub symbol: String,
    pub started_at_utc: i64,
    pub from_ts: i64,
    pub history_origin: DataOrigin,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub subscription: Subscription,
    pub sequence: u64,
    pub received_at_utc: i64,
    pub provenance: String,
    pub is_bar: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Recovery {
    pub epoch: u64,
    pub generation: u64,
    pub acked: bool,
    pub md_recovery_complete: bool,
    pub required_from_utc: i64,
    pub requested_from_utc: i64,
    pub range_truncated: bool,
    pub required_through_utc: i64,
    pub missing_labels: Vec<i64>,
    pub irreversible_missing_labels: Vec<i64>,
    pub producer_sequence: u64,
    pub publication_queue_drained: bool,
}
impl Recovery {
    pub fn complete_for(&self, receipt: &Receipt, through: i64) -> bool {
        self.acked
            && self.md_recovery_complete
            && self.publication_queue_drained
            && !self.range_truncated
            && self.missing_labels.is_empty()
            && self.irreversible_missing_labels.is_empty()
            && self.epoch == receipt.subscription.epoch
            && self.generation == receipt.subscription.generation
            && self.producer_sequence >= receipt.sequence
            && self.required_from_utc <= through
            && self.required_through_utc == through
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    pub md_contract: String,
    pub kind: String,
    pub receipt: Receipt,
    pub terminal_policy_sha256: String,
    pub coverage_policy_sha256: String,
    pub first_received_at_utc: i64,
    pub last_received_at_utc: i64,
    pub observation_cutoff_utc: i64,
    pub recovery: Recovery,
    pub ordinary_gap_recovery_seconds: i64,
    pub collection_quality: String,
    pub forward_terminal: bool,
    pub terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_deadline_utc: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Evidence {
    pub version: String,
    pub observation: Observation,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BarEnvelope {
    pub schema_version: u16,
    pub msg_type: String,
    pub source: String,
    pub ts_utc: i64,
    pub payload: GatewayBar,
    pub gateway_evidence: Evidence,
}
impl BarEnvelope {
    pub fn parse(binding: &Binding, row: &StreamRow, now: i64) -> Result<Self> {
        row.validate_size()?;
        ensure!(row.sha256.is_none(), "V1 bar fields");
        let e: Self = serde_json::from_str(&row.payload)?;
        let b = &e.payload;
        b.validate(&binding.symbol)?;
        let o = &e.gateway_evidence.observation;
        let r = &o.receipt;
        let s = &r.subscription;
        let date = local(b.close_time_utc)?.date();
        let terminal = date >= binding.terminal.first_live_session
            && binding.terminal.symbols[&binding.symbol].terminal_label(date)
                == Some(b.close_time_utc);
        ensure!(
            e.schema_version == 1
                && e.msg_type == "bar"
                && e.source == binding.publisher
                && e.gateway_evidence.version == "gateway_v1"
                && o.md_contract == "gateway_v1_r1"
                && matches!(
                    o.kind.as_str(),
                    "next_timestamp_or_closed_history" | "session_boundary_ws"
                )
                && row.id
                    == format!(
                        "{}-0",
                        b.close_time_utc
                            .checked_mul(1000)
                            .context("V1 label overflow")?
                    )
                && o.terminal_policy_sha256 == hash(&binding.terminal)?
                && o.coverage_policy_sha256 == hash(&binding.coverage)?
                && o.ordinary_gap_recovery_seconds
                    == binding.coverage.ordinary_gap_recovery_seconds,
            "V1 envelope identity/contract"
        );
        ensure!(
            s.generation > 0
                && s.epoch > 0
                && !s.guid.is_empty()
                && s.guid.len() <= 256
                && s.symbol == b.symbol
                && s.started_at_utc > 0
                && s.started_at_utc <= r.received_at_utc
                && s.from_ts >= 0
                && s.history_origin != DataOrigin::Live
                && s.history_origin != DataOrigin::Replay
                && r.is_bar
                && r.sequence > 0
                && b.close_time_utc <= o.first_received_at_utc
                && o.first_received_at_utc <= o.last_received_at_utc
                && o.first_received_at_utc <= r.received_at_utc
                && r.received_at_utc <= o.last_received_at_utc
                && o.last_received_at_utc <= o.observation_cutoff_utc
                && b.close_time_utc + 600 <= o.observation_cutoff_utc
                && o.observation_cutoff_utc <= e.ts_utc
                && e.ts_utc <= now,
            "V1 receipt clocks/subscription"
        );
        let origin = match r.provenance.as_str() {
            "forward" => DataOrigin::Live,
            "bootstrap" => DataOrigin::History,
            "recovery" | "ambiguous" => DataOrigin::HistoryGap,
            _ => anyhow::bail!("V1 unknown/nonbar provenance"),
        };
        ensure!(
            b.origin == origin
                && o.terminal == terminal
                && o.publication_deadline_utc
                    == terminal
                        .then_some(b.close_time_utc + 600 + binding.terminal.max_lateness_seconds)
                && o.collection_quality
                    == if o.recovery.md_recovery_complete {
                        "complete"
                    } else {
                        "diagnostic_gap"
                    }
                && o.recovery.missing_labels.len() <= 4096
                && o.recovery.irreversible_missing_labels.len() <= 4096,
            "V1 origin/terminal/quality"
        );
        if origin == DataOrigin::Live {
            ensure!(
                o.first_received_at_utc >= s.started_at_utc
                    && b.close_time_utc > s.started_at_utc.div_euclid(600) * 600,
                "V1 forward bar was not observed for a full interval"
            );
        }
        ensure!(
            !o.forward_terminal
                || (terminal
                    && origin == DataOrigin::Live
                    && o.recovery.complete_for(r, b.close_time_utc)),
            "V1 unproven forward terminal"
        );
        Ok(e)
    }
    pub fn canonical_hash(&self) -> Result<String> {
        // Native gateway hashes (typed GatewayBar, observation JSON Value).
        hash(&(
            &self.payload,
            serde_json::to_value(&self.gateway_evidence.observation)?,
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum TerminalStatus {
    Timely,
    Late,
    Missing,
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    pub version: String,
    pub source: String,
    pub symbol: String,
    pub session_date: NaiveDate,
    pub label: i64,
    pub canonical_id: Option<String>,
    pub canonical_sha256: Option<String>,
    pub canonical_observed: bool,
    pub receipt: Value,
    pub cutoff_utc: Option<i64>,
    pub confirmation_observed_at_utc: Option<i64>,
    pub observed_at_utc: i64,
    pub deadline_utc: i64,
    pub recovery: Option<Recovery>,
    pub status: TerminalStatus,
    pub reason: String,
}
impl Outcome {
    pub fn parse(binding: &Binding, row: &StreamRow, now: i64) -> Result<Self> {
        row.validate_size()?;
        let f: Self = serde_json::from_str(&row.payload)?;
        ensure!(
            f.version == "gateway_v1_terminal_outcome_r1"
                && f.source == binding.publisher
                && f.symbol == binding.symbol
                && f.session_date == local(f.label)?.date()
                && binding.terminal.symbols[&binding.symbol].terminal_label(f.session_date)
                    == Some(f.label)
                && f.deadline_utc == f.label + 600 + binding.terminal.max_lateness_seconds
                && f.reason.len() <= 128
                && f.observed_at_utc <= now
                && row.sha256.as_ref() == Some(&hash(&f)?),
            "V1 terminal fact identity/hash"
        );
        ensure!(
            f.canonical_id
                .as_ref()
                .is_none_or(|id| id == &format!("{}-0", f.label * 1000))
                && f.canonical_sha256.as_ref().is_none_or(|h| is_hash(h)),
            "V1 terminal canonical identity"
        );
        if f.status == TerminalStatus::Timely {
            let receipt: Receipt = serde_json::from_value(f.receipt.clone())?;
            let r = f.recovery.as_ref().context("V1 timely recovery absent")?;
            ensure!(
                f.canonical_observed
                    && f.canonical_id.is_some()
                    && f.canonical_sha256.is_some()
                    && f.cutoff_utc
                        .is_some_and(|t| t >= f.label + 600 && t <= f.deadline_utc)
                    && f.confirmation_observed_at_utc.is_some_and(|t| t
                        >= f.cutoff_utc.unwrap_or(i64::MAX)
                        && t <= f.deadline_utc)
                    && receipt.is_bar
                    && receipt.provenance == "forward"
                    && !receipt.subscription.guid.is_empty()
                    && receipt.subscription.symbol == binding.symbol
                    && receipt.received_at_utc <= f.cutoff_utc.unwrap_or(0)
                    && r.complete_for(&receipt, f.label),
                "V1 unproven timely outcome"
            );
        }
        Ok(f)
    }
}

pub(crate) fn audit_hash(binding: &Binding, row: &StreamRow, now: i64) -> Result<String> {
    row.validate_size()?;
    ensure!(row.sha256.is_none(), "V1 audit fields");
    let v: Value = serde_json::from_str(&row.payload)?;
    let original: Option<GatewayBar> = serde_json::from_value(v["original"].clone())?;
    let observed: GatewayBar = serde_json::from_value(v["observed"].clone())?;
    observed.validate(&binding.symbol)?;
    if let Some(b) = &original {
        b.validate(&binding.symbol)?;
        ensure!(
            b.close_time_utc == observed.close_time_utc,
            "V1 audit labels"
        );
    }
    let quote =
        |b: &GatewayBar| serde_json::json!([b.symbol, b.close_time_utc, b.o, b.h, b.l, b.c, b.v]);
    let id = hash(
        &serde_json::json!({"original":original.as_ref().map(quote),"observed":quote(&observed)}),
    )?;
    ensure!(
        v["version"] == "gateway_v1_audit"
            && v["canonical_rewritten"] == false
            && v["label"] == observed.close_time_utc
            && v["identity_sha256"] == id
            && v["received_at_utc"]
                .as_i64()
                .is_some_and(|t| t >= observed.close_time_utc && t <= now)
            && v["generation"].as_u64().is_some_and(|n| n > 0),
        "V1 audit fact identity"
    );
    Ok(id)
}

pub(crate) fn check_index(actual: &[String], expected: &BTreeSet<String>) -> Result<()> {
    ensure!(
        actual.len() == expected.len()
            && actual.iter().collect::<BTreeSet<_>>().len() == actual.len()
            && actual.iter().all(|s| expected.contains(s)),
        "V1 ledger/index mismatch"
    );
    Ok(())
}
