//! Separately admitted multi-session numerical campaign. The gateway, R2a and
//! frozen component kernels are not changed by this coordinator.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    hash, Adapter, Calendar, DependencyMask, InputCache, LedgerView, OiDecision,
    Operation as CoreOp, Output as CoreOutput, Plan as SessionPlan, Quality, ReadWitness,
    State as CoreState, ARMS, MODEL_SHA256,
};
use crate::{
    gateway_v1_shadow::{
        adapter::component_inputs::ComponentRevision, ReaderPlan, RevisionAnalytics, RevisionAudit,
        SessionInputAudit,
    },
    ri_context::runner::storage::{self, LogRecord, TransactionLog},
    shadow_calendar::{ArtifactPin, SessionKind},
    shadow_component_context::Arm,
};

const VERSION: &str = "gateway_v1_imo_component_campaign_r1";
pub const ADMISSION_VERSION: &str = "gateway_v1_imo_component_admission_r1";
const MAX_FLAGS: usize = 4096;

mod persistence;
mod worker;
pub use persistence::Driver;
pub use worker::Worker;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub reader: ReaderPlan,
    pub calendar_json: String,
    pub calendar_pin: ArtifactPin,
    pub model_sha256: String,
    pub first_session: NaiveDate,
    pub last_session: NaiveDate,
    pub max_clean_sessions: u16,
    pub max_session_attempts: u16,
    pub max_execution_lag_seconds: u16,
    pub qualified_oi_root: Option<PathBuf>,
}
impl Plan {
    pub fn fingerprint(&self) -> Result<String> {
        hash(&(VERSION, self))
    }
    fn session(&self, date: NaiveDate) -> SessionPlan {
        SessionPlan {
            reader: self.reader.clone(),
            date,
            calendar_json: self.calendar_json.clone(),
            calendar_pin: self.calendar_pin.clone(),
            model_sha256: self.model_sha256.clone(),
            max_execution_lag_seconds: self.max_execution_lag_seconds,
        }
    }
    pub fn validate(&self) -> Result<Calendar> {
        ensure!(
            self.first_session == self.reader.first_prospective_session
                && self.first_session <= self.last_session
                && (self.last_session - self.first_session).num_days() <= 180
                && (1..=60).contains(&self.max_clean_sessions)
                && self.max_clean_sessions <= self.max_session_attempts
                && self.max_session_attempts <= 120
                && self
                    .qualified_oi_root
                    .as_ref()
                    .is_none_or(|p| p.is_absolute()
                        && p.components().all(|c| matches!(
                            c,
                            std::path::Component::RootDir | std::path::Component::Normal(_)
                        ))),
            "IMO campaign dates/budget/OI root"
        );
        let cal = self.session(self.first_session).validate()?;
        ensure!(
            self.last_session <= cal.horizon().1,
            "IMO campaign exceeds dated calendar"
        );
        let dates = self.dates(&cal);
        ensure!(
            dates.first() == Some(&self.first_session)
                && dates.len() >= usize::from(self.max_session_attempts),
            "IMO campaign attempt/calendar capacity"
        );
        for date in dates {
            self.session(date).validate()?;
        }
        Ok(cal)
    }
    fn dates(&self, cal: &Calendar) -> Vec<NaiveDate> {
        let mut day = self.first_session;
        let mut result = vec![];
        while day <= self.last_session {
            if cal.session(day).kind == SessionKind::Regular
                && day.weekday().num_days_from_monday() < 5
                && !self.reader.excluded_dates.contains(&day)
            {
                result.push(day);
            }
            day = day.succ_opt().unwrap();
        }
        result
    }
    fn cutoff(&self, cal: &Calendar, day: NaiveDate) -> i64 {
        cal.bounds_utc(day).unwrap().0
    }
    pub fn model_passports(&self) -> Result<Vec<Value>> {
        let fp = self.fingerprint()?;
        Ok(ARMS.iter().map(|arm|json!({"version":"imo_component_passport_r1","arm":arm,
            "campaign_plan_sha256":fp,"symbol":"IMOEXF","timeframe":"10m",
            "model_sha256":MODEL_SHA256,
            "price_kernel_sha256":crate::gateway_v1_shadow::bytes_hash(include_bytes!("../../shadow_component_reaction.rs")),
            "context_kernel_sha256":crate::gateway_v1_shadow::bytes_hash(include_bytes!("../../shadow_component_context.rs")),
            "mr":{"variant":"author41_short","context":"A_regular","k":0.16,"take_k":0.020,"stop":0.58,
                "entry_window":"07:00..10:00 inclusive","force_exit_at_window_end":false,"time_exit":"20:00",
                "max_filled_entries":2,"take_semantics":"closed-bar condition","stop_semantics":"level touch, next-open fill",
                "breakeven":"bars_held > 20 and low <= entry; next-open fill"},
            "bo":{"variant":"hybrid_053_not_author42","context":if *arm==Arm::ImoAa {"A_regular"}else{"B_regular_dsvd"},
                "k":0.53,"wait_hours":3,"stop1":0.51,"stop2":0.35,"return_gate":0.025,
                "one_filled_entry_per_side":true,"signal_eod":"23:30","fill_eod":"23:40 next-open",
                "author_shadow_diagnostics_not_an_added_filter":true},
            "oi":{"gate_new_bo_only":*arm==Arm::ImoAbOi,"missing_blocks_price_arms":false,"one_time_daily_snapshot":true},
            "slot":"independent MR-first/no-overlap per arm","weekend_entries":false,"overnight":false,
            "quantity":1,"costs":{"point_value_rub":10.0,"per_leg":"1 + price * 10 * 0.000066 + 0.5 * 10",
                "net_x2_rub":"same one-contract gross PnL minus doubled friction; not quantity two"},
            "order_emission_allowed":false})).collect())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    pub version: String,
    pub plan_sha256: String,
    pub issued_at_utc: i64,
    pub authorized_by: String,
    pub numerical_shadow_authorized: bool,
    pub order_emission_allowed: bool,
}
impl Admission {
    fn validate(&self, p: &Plan, cal: &Calendar) -> Result<()> {
        ensure!(
            self.version == ADMISSION_VERSION
                && self.plan_sha256 == p.fingerprint()?
                && self.issued_at_utc > 0
                && self.issued_at_utc < p.cutoff(cal, p.first_session)
                && !self.authorized_by.trim().is_empty()
                && self.authorized_by.len() <= 128
                && self.numerical_shadow_authorized
                && !self.order_emission_allowed,
            "separate exact-plan numerical IMO admission required"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "quality", rename_all = "snake_case", deny_unknown_fields)]
pub enum DayQuality {
    Clean,
    Incomplete { reason: String },
    NotAdmitted { reason: String },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Economics {
    pub arm: Arm,
    pub mr_rounds: usize,
    pub bo_rounds: usize,
    pub gross_points: f64,
    pub net_x1_rub: f64,
    pub net_x2_rub: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub date: NaiveDate,
    pub quality: DayQuality,
    pub states: Option<[Value; 3]>,
    pub frozen_sha256: Option<String>,
    pub economics: Vec<Economics>,
    pub price_common_clean: bool,
    pub oi_common_clean: bool,
    pub oi_input_valid: bool,
    pub oi_status: String,
    pub observed_model_bars: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_audit: Option<RevisionAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arm_revision_audit: Option<[RevisionAudit; 3]>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnalyticalFlag {
    pub id: String,
    pub date: NaiveDate,
    pub class: String,
    pub audit_sha256: String,
    pub label_utc: i64,
    pub source_transaction: u64,
    pub original_received_at_utc: i64,
    pub canonical_rewrite: bool,
    pub economic_rewrite: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected_arms: Vec<Arm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_fields: Option<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Output {
    pub transaction: u64,
    pub outbox_id: String,
    pub date: Option<NaiveDate>,
    pub core: Option<CoreOutput>,
    pub summary: Option<Summary>,
    pub flags: Vec<AnalyticalFlag>,
    pub order_emission_allowed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PublishedOutput {
    pub output: Output,
    pub model_payload_durable_observed_at_utc: i64,
    pub recovered_unsealed: bool,
    pub records_eligible: bool,
    pub economic_comparison_requires_final_clean_day: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub active_session: Option<NaiveDate>,
    pub next_session: Option<NaiveDate>,
    pub quality: Option<Quality>,
    pub observed_model_bars: usize,
    pub price_common_clean_sessions: usize,
    pub oi_common_clean_sessions: usize,
    pub arm_clean_sessions: [usize; 3],
    pub session_attempts: usize,
    pub analytical_flags: usize,
    pub completed: bool,
    pub committed_transactions: u64,
    pub sealed_transactions: u64,
    pub order_emission_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_audit: Option<RevisionAudit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_analytics: Option<RevisionAnalytics>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Core {
        date: NaiveDate,
        op: CoreOp,
    },
    TerminalProof {
        date: NaiveDate,
        read: ReadWitness,
    },
    Skip {
        date: NaiveDate,
    },
    Audit {
        view: LedgerView,
        flags: Vec<AnalyticalFlag>,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transaction {
    index: u64,
    previous_sha256: String,
    at_utc: i64,
    operation: Operation,
    output: Output,
    state_sha256: String,
}
impl LogRecord for Transaction {
    fn index(&self) -> u64 {
        self.index
    }
    fn previous_sha256(&self) -> &str {
        &self.previous_sha256
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Seal {
    index: u64,
    previous_sha256: String,
    transaction_sha256: String,
    observed_durable_at_utc: i64,
    recovered_unsealed: bool,
    records_eligible: bool,
    quality_after: Option<Quality>,
    state_sha256: String,
}
impl LogRecord for Seal {
    fn index(&self) -> u64 {
        self.index
    }
    fn previous_sha256(&self) -> &str {
        &self.previous_sha256
    }
}
#[derive(Clone)]
struct Day {
    date: NaiveDate,
    core: CoreState,
    proof_known: bool,
}
#[derive(Clone, Serialize)]
struct Closed {
    summary: Summary,
    cutoff: i64,
    selected: BTreeMap<i64, u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_by_arm: Option<[BTreeMap<i64, u8>; 3]>,
}
#[derive(Clone, Default)]
struct State {
    active: Option<Day>,
    closed: BTreeMap<NaiveDate, Closed>,
    flags: BTreeMap<String, AnalyticalFlag>,
    clock_floor: i64,
}
struct Execution<'a> {
    plan: &'a Plan,
    cal: &'a Calendar,
    dates: &'a [NaiveDate],
    adapter: &'a Adapter,
    cache: &'a InputCache,
}
fn arm_masks(
    core: &CoreState,
    cal: &Calendar,
    cache: &InputCache,
) -> Result<[BTreeMap<i64, u8>; 3]> {
    let contexts = core
        .contexts
        .as_ref()
        .context("as-observed contexts absent")?;
    Ok([
        DependencyMask::CanonicalSourceIdsV1.select(
            cal,
            std::slice::from_ref(&contexts[0]),
            cache,
        )?,
        DependencyMask::CanonicalSourceIdsV1.select(
            cal,
            std::slice::from_ref(&contexts[1]),
            cache,
        )?,
        DependencyMask::CanonicalSourceIdsV1.select(
            cal,
            std::slice::from_ref(&contexts[2]),
            cache,
        )?,
    ])
}
impl State {
    fn uses_as_observed(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|d| d.core.revision_audit.is_some())
            || self
                .closed
                .values()
                .any(|d| d.summary.revision_audit.is_some())
    }
    fn revision_analytics(&self) -> Option<RevisionAnalytics> {
        if !self.uses_as_observed() {
            return None;
        }
        let mut result = RevisionAnalytics::new();
        result.oi_common = Some(Default::default());
        for (date, closed) in &self.closed {
            let Some(audits) = &closed.summary.arm_revision_audit else {
                result.historical_strict_or_unfrozen_sessions += 1;
                continue;
            };
            let mut revised = false;
            for (i, audit) in audits.iter().enumerate() {
                let affected = audit.selected_context_revision_count > 0
                    || self
                        .flags
                        .values()
                        .any(|f| f.date == *date && f.affected_arms.contains(&ARMS[i]));
                revised |= affected;
                let arm = result
                    .arms
                    .entry(["IMO_AA", "IMO_AB", "IMO_AB_OI"][i].into())
                    .or_default();
                arm.record(*date, audit.operational_clean, affected);
                if let Some(economics) = closed.summary.economics.get(i) {
                    arm.record_net_x1_rub(audit.operational_clean, affected, economics.net_x1_rub);
                }
            }
            result
                .price_common
                .record(*date, closed.summary.price_common_clean, revised);
            result.oi_common.as_mut().unwrap().record(
                *date,
                closed.summary.oi_common_clean,
                revised,
            );
        }
        Some(result)
    }
    fn clean(&self) -> usize {
        self.closed
            .values()
            .filter(|d| d.summary.price_common_clean)
            .count()
    }
    fn oi_clean(&self) -> usize {
        self.closed
            .values()
            .filter(|d| d.summary.oi_common_clean)
            .count()
    }
    fn completed(&self, p: &Plan, dates: &[NaiveDate]) -> bool {
        self.clean() >= usize::from(p.max_clean_sessions)
            || self.closed.len() >= usize::from(p.max_session_attempts)
            || self.closed.len() >= dates.len()
    }
    fn next(&self, dates: &[NaiveDate]) -> Option<NaiveDate> {
        dates.iter().find(|d| !self.closed.contains_key(d)).copied()
    }
    fn digest(&self) -> Result<String> {
        let active = self
            .active
            .as_ref()
            .map(|d| {
                Ok::<_, anyhow::Error>((
                    d.date,
                    d.proof_known,
                    &d.core.quality,
                    d.core.next_slot,
                    d.core.finalized,
                    d.core.clock_floor,
                    &d.core.selected_fields,
                    hash(&d.core.contexts)?,
                    d.core.checkpoints()?,
                    d.core.oi_valid,
                    d.core.oi_allows,
                    &d.core.oi_status,
                ))
            })
            .transpose()?;
        let digest = hash(&(active, &self.closed, &self.flags, self.clock_floor))?;
        let digest = match self
            .active
            .as_ref()
            .and_then(|d| d.core.input_audit.as_ref())
        {
            Some(audit) => hash(&(digest, audit)),
            None => Ok(digest),
        }?;
        match self
            .active
            .as_ref()
            .and_then(|d| d.core.revision_audit.as_ref())
        {
            Some(audit) => hash(&("as_observed_with_revision_audit", digest, audit)),
            None => Ok(digest),
        }
    }
    fn flags_at(
        &self,
        p: &Plan,
        adapter: &Adapter,
        view: &LedgerView,
        cal: &Calendar,
        cache: &InputCache,
    ) -> Result<Vec<AnalyticalFlag>> {
        let mut result = vec![];
        let fp = p.fingerprint()?;
        let mut contexts: Vec<_> = self
            .closed
            .iter()
            .map(|(date, closed)| {
                (
                    *date,
                    closed.cutoff,
                    closed.selected.clone(),
                    closed.selected_by_arm.clone(),
                )
            })
            .collect();
        if let Some(day) = self
            .active
            .as_ref()
            .filter(|d| d.core.revision_audit.is_some())
        {
            contexts.push((
                day.date,
                p.cutoff(cal, day.date),
                day.core.selected_fields.clone(),
                Some(arm_masks(&day.core, cal, cache)?),
            ));
        }
        for (date, cutoff, selected, masks) in contexts {
            for ComponentRevision {
                audit_sha256,
                label_utc,
                received_at_utc,
                source_transaction,
                changed_fields,
                ..
            } in adapter.component_revisions(&selected, view.source_transaction)?
            {
                let id = hash(&(&fp, date, &audit_sha256))?;
                if self.flags.contains_key(&id) {
                    continue;
                }
                result.push(AnalyticalFlag {
                    id,
                    date,
                    class: if received_at_utc < cutoff {
                        "late_discovered_pre_cutoff_consumed_revision"
                    } else {
                        "post_cutoff_consumed_revision"
                    }
                    .into(),
                    audit_sha256,
                    label_utc,
                    source_transaction,
                    original_received_at_utc: received_at_utc,
                    canonical_rewrite: false,
                    economic_rewrite: false,
                    affected_arms: masks
                        .as_ref()
                        .map(|masks| {
                            ARMS.iter()
                                .zip(masks)
                                .filter(|(_, mask)| {
                                    mask.get(&label_utc)
                                        .is_some_and(|fields| fields & changed_fields != 0)
                                })
                                .map(|(arm, _)| *arm)
                                .collect()
                        })
                        .unwrap_or_default(),
                    changed_fields: masks.as_ref().map(|_| changed_fields),
                });
            }
        }
        result.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(result)
    }
    fn apply(
        &mut self,
        execution: &Execution<'_>,
        op: &Operation,
        (at, index): (i64, u64),
    ) -> Result<Output> {
        let Execution {
            plan: p,
            cal,
            dates,
            adapter,
            cache,
        } = *execution;
        ensure!(
            at >= self.clock_floor
                && at <= adapter.read_clock()
                && hash(adapter.plan())? == hash(&p.reader)?,
            "IMO campaign source/clock mismatch"
        );
        let mut out = Output {
            transaction: index,
            outbox_id: hash(&(p.fingerprint()?, index))?,
            date: None,
            core: None,
            summary: None,
            flags: vec![],
            order_emission_allowed: false,
        };
        match op {
            Operation::Core { date, op } => {
                ensure!(
                    !self.completed(p, dates) && self.next(dates) == Some(*date),
                    "IMO campaign wrong active date"
                );
                if self.active.is_none() {
                    ensure!(
                        matches!(
                            op,
                            CoreOp::Freeze { .. }
                                | CoreOp::FreezeAsObservedWithRevisionAuditV1 { .. }
                        ),
                        "IMO campaign missing initial Freeze"
                    );
                    self.active = Some(Day {
                        date: *date,
                        core: CoreState::default(),
                        proof_known: false,
                    });
                }
                let day = self.active.as_mut().unwrap();
                ensure!(day.date == *date, "IMO campaign ownership changed");
                if matches!(op, CoreOp::FinalizeAfterSealedProof { .. }) {
                    ensure!(
                        day.proof_known,
                        "IMO campaign unsealed/unobserved terminal proof"
                    );
                }
                let core =
                    day.core
                        .apply(&p.session(*date), cal, adapter, cache, op, (at, index))?;
                out.date = Some(*date);
                out.core = Some(core);
                if day.core.finalized {
                    let eligible = day.core.quality == Quality::Clean && day.proof_known;
                    let quality = if eligible {
                        DayQuality::Clean
                    } else {
                        DayQuality::Incomplete {
                            reason: match &day.core.quality {
                                Quality::Incomplete { reason } => reason.clone(),
                                _ => "terminal_proof_not_sealed".into(),
                            },
                        }
                    };
                    let economics = day
                        .core
                        .engines
                        .as_ref()
                        .map(|engines| {
                            ARMS.iter()
                                .zip(engines)
                                .map(|(arm, e)| {
                                    use crate::shadow_component_reaction::Owner;
                                    Economics {
                                        arm: *arm,
                                        mr_rounds: e
                                            .trades()
                                            .iter()
                                            .filter(|t| t.component == Owner::Mr)
                                            .count(),
                                        bo_rounds: e
                                            .trades()
                                            .iter()
                                            .filter(|t| t.component == Owner::Bo)
                                            .count(),
                                        gross_points: e
                                            .trades()
                                            .iter()
                                            .map(|t| t.gross_points)
                                            .sum(),
                                        net_x1_rub: e.trades().iter().map(|t| t.net_x1_rub).sum(),
                                        net_x2_rub: e.trades().iter().map(|t| t.net_x2_rub).sum(),
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let masks = if day.core.revision_audit.is_some() {
                        Some(arm_masks(&day.core, cal, cache)?)
                    } else {
                        None
                    };
                    let arm_revision_audit = masks
                        .as_ref()
                        .map(|m| {
                            let source_tx = match op {
                                CoreOp::Finalize { view, .. }
                                | CoreOp::FinalizeAfterSealedProof { view } => {
                                    view.source_transaction
                                }
                                _ => unreachable!("finalized core operation"),
                            };
                            Ok::<_, anyhow::Error>([
                                RevisionAudit::observed(adapter, &m[0], source_tx, eligible)?,
                                RevisionAudit::observed(adapter, &m[1], source_tx, eligible)?,
                                RevisionAudit::observed(
                                    adapter,
                                    &m[2],
                                    source_tx,
                                    eligible && day.core.oi_valid,
                                )?,
                            ])
                        })
                        .transpose()?;
                    let summary = Summary {
                        date: *date,
                        quality,
                        states: out.core.as_ref().unwrap().states.clone(),
                        frozen_sha256: day.core.contexts.as_ref().map(hash).transpose()?,
                        economics,
                        price_common_clean: eligible,
                        oi_common_clean: eligible && day.core.oi_valid,
                        oi_input_valid: day.core.oi_valid,
                        oi_status: day.core.oi_status.clone(),
                        observed_model_bars: day.core.next_slot,
                        input_audit: day.core.input_audit.clone(),
                        revision_audit: day.core.revision_audit.clone().map(|mut audit| {
                            audit.finish(eligible);
                            audit
                        }),
                        arm_revision_audit,
                    };
                    self.closed.insert(
                        *date,
                        Closed {
                            summary: summary.clone(),
                            cutoff: p.cutoff(cal, *date),
                            selected: day.core.selected_fields.clone(),
                            selected_by_arm: masks,
                        },
                    );
                    out.summary = Some(summary);
                    self.active = None;
                }
            }
            Operation::TerminalProof { date, read } => {
                adapter.verify_read(cache, read, at)?;
                let day = self.active.as_mut().context("IMO proof without day")?;
                let close = cal.bounds_utc(*date).unwrap().1;
                ensure!(
                    day.date == *date
                        && !day.proof_known
                        && day.core.next_slot == cal.expected_labels_utc(*date).len()
                        && at <= close + p.reader.max_terminal_model_lateness_seconds
                        && adapter.timely_terminal_at(*date, read.ledger.source_transaction),
                    "IMO terminal proof invalid/late"
                );
                day.proof_known = true;
                out.date = Some(*date);
            }
            Operation::Skip { date } => {
                ensure!(
                    self.active.is_none()
                        && !self.completed(p, dates)
                        && self.next(dates) == Some(*date)
                        && at >= p.cutoff(cal, *date) + 600,
                    "IMO campaign premature/wrong skipped date"
                );
                let summary = Summary {
                    date: *date,
                    quality: DayQuality::NotAdmitted {
                        reason: "freeze_deadline".into(),
                    },
                    states: None,
                    frozen_sha256: None,
                    economics: vec![],
                    price_common_clean: false,
                    oi_common_clean: false,
                    oi_input_valid: false,
                    oi_status: "not_frozen".into(),
                    observed_model_bars: 0,
                    input_audit: None,
                    revision_audit: None,
                    arm_revision_audit: None,
                };
                self.closed.insert(
                    *date,
                    Closed {
                        summary: summary.clone(),
                        cutoff: p.cutoff(cal, *date),
                        selected: BTreeMap::new(),
                        selected_by_arm: None,
                    },
                );
                out.date = Some(*date);
                out.summary = Some(summary);
            }
            Operation::Audit { view, flags } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(
                    !flags.is_empty()
                        && flags == &self.flags_at(p, adapter, view, cal, cache)?
                        && self.flags.len() + flags.len() <= MAX_FLAGS,
                    "IMO analytical flag mismatch/budget"
                );
                for flag in flags {
                    self.flags.insert(flag.id.clone(), flag.clone());
                }
                if let Some(day) = self
                    .active
                    .as_mut()
                    .filter(|d| d.core.revision_audit.is_some())
                {
                    day.core
                        .check_revisions(adapter, view, p.cutoff(cal, day.date))?;
                }
                out.flags = flags.clone();
            }
        }
        self.clock_floor = at;
        Ok(out)
    }
    fn note_seal(
        &mut self,
        p: &Plan,
        cal: &Calendar,
        tx: &Transaction,
        durable: i64,
        recovered: bool,
        cache: &InputCache,
    ) -> Result<(bool, Option<Quality>)> {
        ensure!(
            durable >= tx.at_utc && durable >= self.clock_floor,
            "IMO seal clock regression"
        );
        let mut records_eligible = !recovered;
        if let Some(day) = &mut self.active {
            match &tx.operation {
                Operation::Core {
                    date,
                    op: CoreOp::Freeze { read, .. },
                }
                | Operation::Core {
                    date,
                    op: CoreOp::FreezeAsObservedWithRevisionAuditV1 { read, .. },
                } if recovered
                    || durable >= p.cutoff(cal, *date) + 600
                    || durable - read.started > p.reader.max_queue_age_seconds
                    || durable - read.health_at > p.reader.max_health_age_seconds =>
                {
                    day.core.incomplete("freeze_durability_unproven_or_late");
                    records_eligible = false;
                }
                Operation::Core {
                    date,
                    op: CoreOp::Observe { read },
                } => {
                    let current = tx
                        .output
                        .core
                        .as_ref()
                        .context("IMO observed output absent")?;
                    if let Some(states) = &current.states {
                        let n = states[0]["observed_bars"]
                            .as_u64()
                            .context("IMO observed trace")?
                            as usize;
                        if n > 0 {
                            let label = p.cutoff(cal, *date) + (n as i64 - 1) * 600;
                            let i = cache
                                .inputs
                                .iter()
                                .take(read.ledger.through_sequence as usize)
                                .find(|i| i.bar.close_time_utc == label)
                                .context("IMO sealed input absent")?;
                            let budget = if i.terminal {
                                p.reader.max_terminal_model_lateness_seconds
                            } else {
                                i64::from(p.max_execution_lag_seconds)
                            };
                            if recovered
                                || durable > label + 600 + budget
                                || durable - i.collector_durable_at_utc
                                    > p.reader.max_queue_age_seconds
                            {
                                day.core.incomplete("model_durability_unproven_or_late");
                                records_eligible = false;
                            }
                        }
                    }
                }
                Operation::TerminalProof { date, read }
                    if recovered
                        || durable
                            > cal.bounds_utc(*date).unwrap().1
                                + p.reader.max_terminal_model_lateness_seconds
                        || durable - read.started > p.reader.max_queue_age_seconds
                        || durable - read.health_at > p.reader.max_health_age_seconds =>
                {
                    day.proof_known = false;
                    day.core
                        .incomplete("terminal_proof_durability_unproven_or_late");
                    records_eligible = false;
                }
                _ => {}
            }
            day.core.clock_floor = durable;
            records_eligible &= day.core.quality == Quality::Active;
        }
        self.clock_floor = durable;
        Ok((
            records_eligible,
            self.active.as_ref().map(|d| d.core.quality.clone()),
        ))
    }
}

#[cfg(test)]
mod tests;
