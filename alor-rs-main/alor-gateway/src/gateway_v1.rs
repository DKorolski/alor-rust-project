//! Opt-in full-gateway MD evidence. Not a strategy or broker execution contract.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    models::DataOrigin,
    terminal_bar::{Clock, TerminalPolicy},
};

pub mod outcome;
pub(crate) mod producer;
pub mod writer_lock;

pub fn local_date(ts: i64) -> Result<NaiveDate> {
    Ok(DateTime::from_timestamp(ts, 0)
        .context("invalid V1 timestamp")?
        .naive_utc()
        .checked_add_signed(Duration::hours(3))
        .context("V1 date overflow")?
        .date())
}

pub fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RequiredWindow {
    pub start: NaiveTime,
    pub end: NaiveTime,
}

/// Explicit readiness horizon; omitted legacy mode preserves native policy hashes.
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

/// Explicit required slots, not an inference that every market emits zero-volume bars.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoveragePolicy {
    #[serde(default = "ordinary_gap_recovery_seconds")]
    pub ordinary_gap_recovery_seconds: i64,
    pub weekday: Vec<RequiredWindow>,
    #[serde(default)]
    pub weekend: Vec<RequiredWindow>,
    #[serde(default)]
    pub overrides: BTreeMap<NaiveDate, Vec<RequiredWindow>>,
    #[serde(default, skip_serializing_if = "RecoveryScope::is_retained_prefix")]
    pub recovery_scope: RecoveryScope,
}

fn ordinary_gap_recovery_seconds() -> i64 {
    300
}

impl CoveragePolicy {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=300).contains(&self.ordinary_gap_recovery_seconds),
            "V1 ordinary gap recovery must be 1..300 seconds"
        );
        ensure!(self.overrides.len() <= 64, "V1 coverage override budget");
        for windows in std::iter::once(&self.weekday)
            .chain(std::iter::once(&self.weekend))
            .chain(self.overrides.values())
        {
            ensure!(windows.len() <= 8, "V1 required window budget");
            let mut previous_end = None;
            for window in windows {
                let on_grid = |time: NaiveTime| {
                    time.signed_duration_since(NaiveTime::MIN).num_seconds() % 600 == 0
                };
                ensure!(
                    window.start < window.end
                        && on_grid(window.start)
                        && on_grid(window.end)
                        && previous_end.is_none_or(|end| window.start >= end),
                    "invalid V1 required windows"
                );
                previous_end = Some(window.end);
            }
        }
        ensure!(
            !self.weekday.is_empty(),
            "reviewed V1 weekday coverage required"
        );
        Ok(())
    }

    pub fn labels(
        &self,
        policy: &TerminalPolicy,
        symbol: &str,
        from: i64,
        through: i64,
    ) -> Result<BTreeSet<i64>> {
        self.validate()?;
        if from > through {
            return Ok(BTreeSet::new());
        }
        ensure!(through - from <= 32 * 86400, "V1 recovery range budget");
        let calendar = policy
            .symbols
            .get(symbol)
            .context("V1 coverage instrument missing")?;
        let mut day = local_date(from)?;
        let last = local_date(through)?;
        let mut result = BTreeSet::new();
        while day <= last {
            if let Some(terminal) = calendar.terminal_label(day) {
                let windows = self.overrides.get(&day).unwrap_or_else(|| {
                    if day.weekday().num_days_from_monday() >= 5 {
                        &self.weekend
                    } else {
                        &self.weekday
                    }
                });
                for window in windows {
                    let mut label = day.and_time(window.start).and_utc().timestamp() - 10800;
                    let end = day.and_time(window.end).and_utc().timestamp() - 10800;
                    ensure!(
                        end <= terminal + 600,
                        "coverage exceeds reviewed terminal calendar"
                    );
                    while label < end {
                        if label >= from && label <= through {
                            result.insert(label);
                        }
                        ensure!(result.len() <= 4096, "V1 coverage slot budget");
                        label += 600;
                    }
                }
            }
            day = day.succ_opt().context("V1 calendar overflow")?;
        }
        Ok(result)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SubscriptionIdentity {
    pub generation: u64,
    pub epoch: u64,
    pub guid: String,
    pub symbol: String,
    pub started_at_utc: i64,
    pub from_ts: i64,
    pub history_origin: DataOrigin,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    Bootstrap,
    Recovery,
    Forward,
    Account,
    Ambiguous,
}

impl Provenance {
    pub fn origin(self) -> DataOrigin {
        match self {
            Self::Forward => DataOrigin::Live,
            Self::Bootstrap => DataOrigin::History,
            _ => DataOrigin::HistoryGap,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub subscription: SubscriptionIdentity,
    pub sequence: u64,
    pub received_at_utc: i64,
    pub provenance: Provenance,
    pub is_bar: bool,
}

#[derive(Clone, Debug)]
pub enum MdEvent {
    Started {
        subscription: SubscriptionIdentity,
        clock: Clock,
    },
    Ack {
        subscription: SubscriptionIdentity,
        clock: Clock,
    },
    Frame {
        value: Value,
        receipt: Receipt,
        clock: Clock,
    },
    Fence {
        subscription: SubscriptionIdentity,
        through_sequence: u64,
        last_rx_utc: i64,
        clock: Clock,
    },
    Disconnected {
        generation: u64,
    },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryEvidence {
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

pub(crate) struct Coverage {
    pub subscription: Option<SubscriptionIdentity>,
    pub acked: bool,
    pub connected: bool,
    pub last_sequence: u64,
    pub from: i64,
    pub seen: BTreeSet<i64>,
    pub irreversible: BTreeSet<i64>,
}

impl Coverage {
    pub fn new() -> Self {
        Self {
            subscription: None,
            acked: false,
            connected: false,
            last_sequence: 0,
            from: 0,
            seen: BTreeSet::new(),
            irreversible: BTreeSet::new(),
        }
    }

    pub fn start(&mut self, next: SubscriptionIdentity, head: Option<i64>) -> Result<()> {
        if let Some(old) = &self.subscription {
            ensure!(
                (next.generation, next.epoch) > (old.generation, old.epoch),
                "stale V1 subscription start"
            );
            if next.generation != old.generation {
                self.last_sequence = 0;
            }
        }
        // Publication head and actual coverage are deliberately different facts.
        self.from = if next.from_ts > 0 {
            next.from_ts
        } else {
            next.started_at_utc.div_euclid(600) * 600
        };
        if let Some(head) = head {
            self.from = self.from.min(head);
        }
        self.subscription = Some(next);
        self.acked = false;
        self.connected = true;
        Ok(())
    }

    pub fn matches(&self, identity: &SubscriptionIdentity) -> bool {
        self.subscription.as_ref() == Some(identity)
    }

    pub fn evidence(
        &self,
        policy: &CoveragePolicy,
        terminal: &TerminalPolicy,
        symbol: &str,
        through: i64,
        drained: bool,
    ) -> Result<RecoveryEvidence> {
        let current = self
            .subscription
            .as_ref()
            .context("V1 subscription not started")?;
        let required_from = if policy.recovery_scope == RecoveryScope::CurrentSession {
            let start = local_date(through)?
                .and_hms_opt(0, 0, 0)
                .context("V1 current-session date")?
                .and_utc()
                .timestamp()
                - 10800;
            self.from.max(start)
        } else {
            self.from
        };
        // Scope is an explicitly pinned policy, not a repair of the retained
        // prefix. Old gap observations/outcomes stay immutable and auditable.
        let from = required_from.max(through.saturating_sub(32 * 86400));
        let range_truncated = from > required_from;
        let required = policy.labels(terminal, symbol, from, through)?;
        let missing: Vec<_> = required.difference(&self.seen).copied().collect();
        Ok(RecoveryEvidence {
            epoch: current.epoch,
            generation: current.generation,
            acked: self.acked,
            md_recovery_complete: self.connected
                && self.acked
                && !range_truncated
                && missing.is_empty()
                && !self
                    .irreversible
                    .iter()
                    .any(|label| required.contains(label)),
            required_from_utc: from,
            requested_from_utc: self.from,
            range_truncated,
            required_through_utc: through,
            missing_labels: missing,
            irreversible_missing_labels: self
                .irreversible
                .iter()
                .filter(|label| required.contains(label))
                .copied()
                .collect(),
            producer_sequence: self.last_sequence,
            publication_queue_drained: drained,
        })
    }
}

#[cfg(test)]
mod tests;
