//! Paired numerical worker over the owned V1 input WAL. Never a Strategy,
//! Runtime, Intent publisher or broker client. Normal bad days are data, not
//! process failures; integrity/storage faults remain sticky local HOLDs.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    adapter::pair_inputs::{InputCache, LedgerView, ReadWitness},
    hash, is_hash, local, Adapter, ReaderPlan, RevisionAdmissionPolicy, RevisionAnalytics,
    RevisionAudit, SessionInputAudit,
};
use crate::{
    ri_context::{
        runner::storage::{self, LogRecord, TransactionLog},
        ReceiptBarrier,
    },
    shadow_reaction::{Config, NumericalSession, Sleeve},
    shadow_session_context::{Barrier, Frozen, Identity, Policy, Receipt, Store},
};

const VERSION: &str = "gateway_v1_shadow_pair_r2a";
const ADMISSION_VERSION: &str = "gateway_v1_paired_numerical_admission_r2a";
const DAY_BARS: usize = 101;

mod worker;
pub use worker::PairWorker;
mod independent;
use independent::IndependentDay;
pub use independent::{BranchCounters, BranchOutput, BranchRevisionFlag, BranchStatus};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairPlan {
    pub reader: ReaderPlan,
    pub model: Config,
    pub model_config_sha256: String,
    pub first_session: NaiveDate,
    pub max_clean_sessions: u16,
    pub max_session_attempts: u16,
}
impl PairPlan {
    pub fn fingerprint(&self) -> Result<String> {
        hash(&(VERSION, self))
    }
    pub fn validate(&self) -> Result<()> {
        self.reader.validate()?;
        self.model.profile()?;
        ensure!(
            is_hash(&self.model_config_sha256)
                && self.model.fingerprint()? == self.model_config_sha256
                && self.first_session == self.reader.first_prospective_session
                && self.trading(self.first_session)
                && self.first_session >= self.reader.binding.terminal.first_live_session
                && (1..=60).contains(&self.max_clean_sessions)
                && self.max_session_attempts >= self.max_clean_sessions
                && self.max_session_attempts <= 120,
            "V1 pair model identity/calendar/budget"
        );
        match &self.model {
            Config::Imoexf { sleeve, costs } => ensure!(
                self.reader.binding.symbol == "IMOEXF"
                    && matches!(sleeve, Sleeve::Combo)
                    && costs.point_value_rub == 10.
                    && costs.tick_value_rub == 5.
                    && costs.rate_per_component_per_side == 0.00006575119054451348
                    && costs.components == 2,
                "V1 pair requires frozen IMOEXF combo costs"
            ),
            Config::Usdrubf { settings } => ensure!(
                self.reader.binding.symbol == "USDRUBF"
                    && settings.context_hour == 7
                    && settings.clock_hour == 7
                    && settings.bo_wait == 4
                    && matches!(settings.mr_horizon, 3 | 4)
                    && settings.mr_start_delay == 0,
                "V1 pair requires approved USD H3/W4 or H4/W4"
            ),
        }
        let b = &self.reader.binding;
        let calendar = &b.terminal.symbols[&b.symbol];
        ensure!(self.reader.max_terminal_model_lateness_seconds >= b.terminal.max_lateness_seconds
            && calendar.weekday_end == time(23,50) && calendar.weekend_end == Some(time(19,0))
            && b.coverage.weekday.len()==1 && b.coverage.weekday[0].start==time(7,0)
            && b.coverage.weekday[0].end==time(23,50) && b.coverage.weekend.len()==1
            && b.coverage.weekend[0].start==time(10,0) && b.coverage.weekend[0].end==time(19,0),
            "V1 pair needs reviewed weekday and DSVD terminal/coverage; weekday-only canary is insufficient");
        Ok(())
    }
    fn trading(&self, d: NaiveDate) -> bool {
        d.weekday().num_days_from_monday() < 5 && !self.reader.excluded_dates.contains(&d)
    }
    fn cutoff(&self, d: NaiveDate) -> i64 {
        d.and_hms_opt(7, 0, 0).unwrap().and_utc().timestamp() - 10800
    }
    fn next(&self, mut d: NaiveDate) -> Result<NaiveDate> {
        for _ in 0..370 {
            d = d.succ_opt().context("V1 pair calendar overflow")?;
            if self.trading(d) {
                return Ok(d);
            }
        }
        anyhow::bail!("V1 pair calendar has no next session")
    }
    fn bootstrap_start(&self, d: NaiveDate) -> Result<i64> {
        let mut day = d;
        let mut found = 0;
        for _ in 0..32 {
            day = day.pred_opt().context("V1 pair calendar underflow")?;
            if self.trading(day) {
                found += 1;
                if found == 2 {
                    return Ok(self.cutoff(day));
                }
            }
        }
        anyhow::bail!("V1 pair two regular anchors unavailable")
    }
    fn preceding_regulars(&self, mut d: NaiveDate) -> Result<[NaiveDate; 2]> {
        let mut dates = vec![];
        for _ in 0..370 {
            d = d.pred_opt().context("V1 pair calendar underflow")?;
            if self.trading(d) {
                dates.push(d);
                if dates.len() == 2 {
                    return Ok([dates[0], dates[1]]);
                }
            }
        }
        anyhow::bail!("V1 pair expected regular context unavailable")
    }
    fn identities(&self) -> Result<[Identity; 2]> {
        let a = Identity {
            profile: self.model.profile()?,
            symbol: self.reader.binding.symbol.clone(),
            model_config_sha256: self.model_config_sha256.clone(),
            receipt_stream: format!("v1.pair.{}", self.reader.generation),
            policy: Policy::WeekdayOnly,
            excluded_dates: self.reader.excluded_dates.clone(),
        };
        a.validate()?;
        let mut b = a.clone();
        b.policy = Policy::WeekendContextNoTrades;
        Ok([a, b])
    }
}
fn time(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModelAdmission {
    pub version: String,
    pub plan_sha256: String,
    pub issued_at_utc: i64,
    pub authorized_by: String,
    pub numerical_shadow_authorized: bool,
    pub order_emission_allowed: bool,
}
impl ModelAdmission {
    fn validate(&self, plan: &PairPlan) -> Result<()> {
        ensure!(
            self.version == ADMISSION_VERSION
                && self.plan_sha256 == plan.fingerprint()?
                && self.numerical_shadow_authorized
                && !self.order_emission_allowed
                && !self.authorized_by.is_empty()
                && self.authorized_by.len() <= 128
                && self.issued_at_utc > 0
                && self.issued_at_utc < plan.cutoff(plan.first_session),
            "V1 pair requires separate exact-plan numerical-only admission"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "quality", rename_all = "snake_case")]
pub enum SessionQuality {
    Active,
    Clean,
    Incomplete { reason: String, label: Option<i64> },
    NotAdmitted { reason: String },
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModelRecord {
    pub id: String,
    pub arm: usize,
    pub kind: String,
    pub payload: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PairOutput {
    pub transaction: u64,
    pub outbox_id: String,
    pub session_date: Option<NaiveDate>,
    pub quality: Option<SessionQuality>,
    pub traces: Option<[Value; 2]>,
    pub records: Vec<ModelRecord>,
    pub order_emission_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branches: Option<[BranchOutput; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branch_revision_flags: Vec<BranchRevisionFlag>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PublishedOutput {
    pub output: PairOutput,
    pub model_payload_durable_observed_at_utc: i64,
    pub recovered_unsealed: bool,
    pub economic_comparison_requires_final_clean_day: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DaySummary {
    pub date: NaiveDate,
    pub quality: SessionQuality,
    pub traces: Option<[Value; 2]>,
    pub economic_comparison_eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branches: Option<[BranchOutput; 2]>,
}
#[derive(Clone, Debug, Serialize)]
pub struct PairStatus {
    pub next_session: NaiveDate,
    pub active_session: Option<NaiveDate>,
    pub quality: Option<SessionQuality>,
    pub observed_model_bars: usize,
    pub clean_sessions: usize,
    pub session_attempts: usize,
    pub completed: bool,
    pub committed_transactions: u64,
    pub order_emission_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branches: Option<[BranchStatus; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_counters: Option<[BranchCounters; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_revision_flags: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision_analytics: Option<RevisionAnalytics>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Header {
    version: String,
    plan: Value,
    admission: ModelAdmission,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Operation {
    Bootstrap {
        day: NaiveDate,
        first: u64,
        through: u64,
        read: ReadWitness,
    },
    Ingest {
        through: u64,
        view: LedgerView,
    },
    Freeze {
        day: NaiveDate,
        barrier: ReceiptBarrier,
        read: ReadWitness,
    },
    FreezeIndependentBranchesV1 {
        day: NaiveDate,
        barrier: ReceiptBarrier,
        read: ReadWitness,
    },
    FreezeAsObservedWithRevisionAuditV1 {
        day: NaiveDate,
        barrier: ReceiptBarrier,
        read: ReadWitness,
    },
    BranchContextRevisionsV1 {
        view: LedgerView,
    },
    BranchRevisionAuditV1 {
        view: LedgerView,
        flags: Vec<BranchRevisionFlag>,
    },
    Observe {
        sequence: u64,
        read: ReadWitness,
    },
    TerminalProof {
        read: ReadWitness,
    },
    Incomplete {
        reason: String,
        label: Option<i64>,
    },
    Skip {
        day: NaiveDate,
        reason: String,
    },
    SkipIndependentBranchesV1 {
        day: NaiveDate,
        reason: String,
    },
    Finalize {
        view: LedgerView,
    },
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Transaction {
    index: u64,
    previous_sha256: String,
    processed_at_utc: i64,
    operation: Operation,
    output: PairOutput,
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
#[derive(Clone, Serialize, Deserialize)]
struct Seal {
    index: u64,
    previous_sha256: String,
    transaction_sha256: String,
    observed_durable_at_utc: i64,
    recovered_unsealed: bool,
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
    sessions: Option<[NumericalSession; 2]>,
    next_slot: usize,
    quality: SessionQuality,
    selected: BTreeMap<i64, u8>,
    proof_known: bool,
    input_audit: Option<SessionInputAudit>,
    independent: Option<IndependentDay>,
}
impl Day {
    fn states(&self) -> Result<Option<[Value; 2]>> {
        if let Some(day) = &self.independent {
            return day.states();
        }
        self.sessions
            .as_ref()
            .map(|s| Ok([s[0].state()?, s[1].state()?]))
            .transpose()
    }
    fn traces(&self) -> Result<Option<[Value; 2]>> {
        self.states()?
            .map(|s| Ok([trace(&s[0])?, trace(&s[1])?]))
            .transpose()
    }
    fn incomplete(&mut self, reason: &str, label: Option<i64>) {
        if let Some(day) = &mut self.independent {
            day.incomplete_all(reason, label);
            self.quality = day.running_quality();
            return;
        }
        if self.quality == SessionQuality::Active {
            self.quality = SessionQuality::Incomplete {
                reason: reason.into(),
                label,
            };
        }
    }
}
fn trace(state: &Value) -> Result<Value> {
    let mut model = state["model"]["state"].clone();
    let m = model.as_object_mut().context("V1 pair model trace shape")?;
    let trades = m.remove("trades").context("V1 pair trades absent")?;
    let events = m.remove("events").context("V1 pair events absent")?;
    Ok(
        json!({"identity":state["identity"],"frozen":state["frozen"],"bars_processed":state["bars_processed"],
        "model":model,"trades_count":trades.as_array().context("V1 pair trades shape")?.len(),
        "events_count":events.as_array().context("V1 pair events shape")?.len(),"full_state_sha256":hash(state)?}),
    )
}
fn records(
    plan: &PairPlan,
    day: NaiveDate,
    before: &[Value; 2],
    after: &[Value; 2],
) -> Result<Vec<ModelRecord>> {
    let mut result = vec![];
    for arm in 0..2 {
        for kind in ["events", "trades"] {
            let a = before[arm]["model"]["state"][kind]
                .as_array()
                .context("V1 pair prior records")?;
            let b = after[arm]["model"]["state"][kind]
                .as_array()
                .context("V1 pair new records")?;
            ensure!(b.starts_with(a), "V1 pair model record history rewritten");
            for (index, payload) in b.iter().enumerate().skip(a.len()) {
                result.push(ModelRecord {
                    id: hash(&(plan.fingerprint()?, day, arm, kind, index))?,
                    arm,
                    kind: kind.into(),
                    payload: payload.clone(),
                });
            }
        }
    }
    Ok(result)
}

#[derive(Clone)]
struct State {
    stores: Option<[Store; 2]>,
    source_offset: u64,
    ingested: u64,
    next_day: NaiveDate,
    active: Option<Day>,
    summaries: BTreeMap<NaiveDate, DaySummary>,
    clock_floor: i64,
    initial_bootstrap_late: bool,
    independent_contexts: BTreeMap<NaiveDate, [BTreeMap<i64, u8>; 2]>,
    independent_flags: BTreeMap<String, BranchRevisionFlag>,
}
impl State {
    fn new(plan: &PairPlan) -> Self {
        Self {
            stores: None,
            source_offset: 0,
            ingested: 0,
            next_day: plan.first_session,
            active: None,
            summaries: BTreeMap::new(),
            clock_floor: 0,
            initial_bootstrap_late: false,
            independent_contexts: BTreeMap::new(),
            independent_flags: BTreeMap::new(),
        }
    }
    fn digest(&self) -> Result<String> {
        let contexts = self
            .stores
            .as_ref()
            .map(|s| {
                Ok::<_, anyhow::Error>([
                    hash(&s[0].checkpoint_bytes()?)?,
                    hash(&s[1].checkpoint_bytes()?)?,
                ])
            })
            .transpose()?;
        let day = self
            .active
            .as_ref()
            .map(|d| {
                Ok::<_, anyhow::Error>((
                    d.date,
                    d.next_slot,
                    &d.quality,
                    &d.selected,
                    d.proof_known,
                    d.states()?,
                ))
            })
            .transpose()?;
        let digest = hash(&(
            contexts,
            self.source_offset,
            self.ingested,
            self.next_day,
            day,
            &self.summaries,
            self.clock_floor,
            self.initial_bootstrap_late,
        ))?;
        // Preserve the exact legacy state digest when the opt-in is absent.
        let digest = match self.active.as_ref().and_then(|d| d.input_audit.as_ref()) {
            Some(audit) => hash(&(digest, audit)),
            None => Ok(digest),
        }?;
        let independent = self.active.as_ref().and_then(|d| d.independent.as_ref());
        if independent.is_some()
            || !self.independent_contexts.is_empty()
            || !self.independent_flags.is_empty()
        {
            hash(&(
                "independent_branches_v1",
                digest,
                independent.map(IndependentDay::witness).transpose()?,
                &self.independent_contexts,
                &self.independent_flags,
            ))
        } else {
            Ok(digest)
        }
    }
    fn projected(&self, cache: &InputCache, first: u64, through: u64) -> Result<Vec<Receipt>> {
        (first..=through)
            .map(|n| {
                let i = cache.input(n)?;
                Ok(Receipt {
                    sequence: n - self.source_offset,
                    source_id: i.source_id.clone(),
                    bar: i.bar.model_bar(),
                    received_at_utc: Some(i.collector_received_at_utc),
                    durable_at_utc: Some(i.collector_durable_at_utc),
                })
            })
            .collect()
    }
    fn clean(&self) -> usize {
        self.summaries
            .values()
            .filter(|s| s.quality == SessionQuality::Clean)
            .count()
    }
    fn completed(&self, p: &PairPlan) -> bool {
        self.clean() >= p.max_clean_sessions as usize
            || self.summaries.len() >= p.max_session_attempts as usize
    }
    fn apply(
        &mut self,
        plan: &PairPlan,
        adapter: &Adapter,
        cache: &InputCache,
        op: &Operation,
        at: i64,
        index: u64,
    ) -> Result<PairOutput> {
        ensure!(at >= self.clock_floor, "V1 pair model clock regression");
        let mut delta = vec![];
        let mut closed = None;
        let mut flags = vec![];
        match op {
            Operation::Bootstrap {
                day,
                first,
                through,
                read,
            } => {
                adapter.verify_read(cache, read, at)?;
                ensure!(
                    self.stores.is_none()
                        && *day == self.next_day
                        && *first > 0
                        && *through >= *first
                        && *through <= read.ledger.through_sequence
                        && at < plan.cutoff(*day),
                    "V1 pair bootstrap boundary"
                );
                self.source_offset = first - 1;
                let inputs = self.projected(cache, *first, *through)?;
                let ids = plan.identities()?;
                let mut stores = [Store::new(ids[0].clone())?, Store::new(ids[1].clone())?];
                for store in &mut stores {
                    store.bootstrap(&inputs, *day, at)?;
                }
                self.stores = Some(stores);
                self.ingested = *through;
            }
            Operation::Ingest { through, view } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(
                    *through > self.ingested && *through <= view.through_sequence,
                    "V1 pair non-advancing ingest"
                );
                let inputs = self.projected(cache, self.ingested + 1, *through)?;
                let stores = self
                    .stores
                    .as_mut()
                    .context("V1 pair ingest before bootstrap")?;
                for input in inputs {
                    for store in stores.iter_mut() {
                        store.ingest(input.clone(), at)?;
                    }
                }
                self.ingested = *through;
            }
            Operation::Freeze { day, barrier, read } => {
                adapter.verify_read(cache, read, at)?;
                adapter.verify_pair_cutoff(barrier)?;
                let cutoff = plan.cutoff(*day);
                ensure!(
                    self.active.is_none()
                        && *day == self.next_day
                        && plan.trading(*day)
                        && !self.completed(plan)
                        && read.started >= cutoff
                        && read.health_at >= cutoff
                        && barrier.through_utc == cutoff
                        && barrier.last_sequence == self.ingested
                        && barrier.attested_at_utc <= at
                        && !self.initial_bootstrap_late,
                    "V1 pair missing cutoff/paired admission"
                );
                let stores = self
                    .stores
                    .as_mut()
                    .context("V1 pair freeze before bootstrap")?;
                ensure!(
                    stores[0].ingress_sha256()? == stores[1].ingress_sha256()?,
                    "V1 pair contexts use different inputs"
                );
                let projected = Barrier {
                    receipt_stream: stores[0].identity().receipt_stream.clone(),
                    through_utc: cutoff,
                    last_sequence: self.ingested - self.source_offset,
                    ingress_sha256: stores[0].ingress_sha256()?,
                    attested_at_utc: barrier.attested_at_utc,
                };
                let frozen = [
                    stores[0].freeze(*day, at, &projected)?,
                    stores[1].freeze(*day, at, &projected)?,
                ];
                let expected = plan.preceding_regulars(*day)?;
                // Source Ready is not proof that the collector durably received
                // the latest regular closing context before this day's cutoff.
                let current_regulars = frozen[0].previous.as_ref().map(|a| a.session_date)
                    == Some(expected[0])
                    && frozen[0].previous2.as_ref().map(|a| a.session_date) == Some(expected[1]);
                let mut selected = BTreeMap::new();
                for f in &frozen {
                    for (previous, anchor) in [(true, &f.previous), (false, &f.previous2)] {
                        let Some(anchor) = anchor else { continue };
                        for &n in &anchor.source_sequences {
                            // Both frozen engines use previous H/L and final C,
                            // and only previous2 final C. Never prior O or V.
                            let fields = if previous { 2 | 4 } else { 0 }
                                | if Some(&n) == anchor.source_sequences.last() {
                                    8
                                } else {
                                    0
                                };
                            if fields != 0 {
                                *selected
                                    .entry(cache.input(n + self.source_offset)?.bar.close_time_utc)
                                    .or_insert(0) |= fields;
                            }
                        }
                    }
                }
                let ready = frozen.iter().all(Frozen::ready) && current_regulars;
                let conflicts =
                    adapter.revisions_at(&selected, read.ledger.source_transaction, cutoff)?;
                let sessions = if ready && conflicts.is_empty() {
                    Some([
                        NumericalSession::new(&stores[0], *day, plan.model.clone())?,
                        NumericalSession::new(&stores[1], *day, plan.model.clone())?,
                    ])
                } else {
                    None
                };
                self.active = Some(Day {
                    date: *day,
                    sessions,
                    next_slot: 0,
                    selected,
                    proof_known: false,
                    input_audit: SessionInputAudit::new(&plan.reader),
                    independent: None,
                    quality: if !ready {
                        SessionQuality::NotAdmitted {
                            reason: if !current_regulars {
                                "expected_regular_context_not_ready"
                            } else {
                                "anchors_not_ready"
                            }
                            .into(),
                        }
                    } else if !conflicts.is_empty() {
                        SessionQuality::NotAdmitted {
                            reason: "selected_context_revision".into(),
                        }
                    } else {
                        SessionQuality::Active
                    },
                });
            }
            Operation::FreezeIndependentBranchesV1 { day, barrier, read } => {
                self.freeze_independent(
                    plan,
                    adapter,
                    cache,
                    *day,
                    barrier,
                    read,
                    at,
                    RevisionAdmissionPolicy::StrictSelectedContextV0,
                )?;
            }
            Operation::FreezeAsObservedWithRevisionAuditV1 { day, barrier, read } => {
                self.freeze_independent(
                    plan,
                    adapter,
                    cache,
                    *day,
                    barrier,
                    read,
                    at,
                    RevisionAdmissionPolicy::AsObservedWithRevisionAudit,
                )?;
            }
            Operation::BranchContextRevisionsV1 { view } => {
                adapter.verify_view(cache, view, at)?;
                let day = self
                    .active
                    .as_mut()
                    .context("V1 independent revisions without day")?;
                let branches = day
                    .independent
                    .as_mut()
                    .context("V1 independent revisions on paired day")?;
                ensure!(
                    branches.invalidate_context(
                        adapter,
                        view.source_transaction,
                        plan.cutoff(day.date)
                    )?,
                    "V1 independent revision operation without active conflict"
                );
                day.quality = branches.running_quality();
            }
            Operation::BranchRevisionAuditV1 {
                view,
                flags: observed,
            } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(
                    !observed.is_empty()
                        && *observed == self.revision_flags(plan, adapter, view)?
                        && self.independent_flags.len() + observed.len() <= 4096,
                    "V1 independent revision audit differs or exceeds budget"
                );
                for flag in observed {
                    self.independent_flags.insert(flag.id.clone(), flag.clone());
                }
                if let Some(branches) = self.active.as_mut().and_then(|d| d.independent.as_mut()) {
                    branches.refresh_revision_audit(adapter, view.source_transaction)?;
                }
                flags = observed.clone();
            }
            Operation::Observe { sequence, read } => {
                adapter.verify_read(cache, read, at)?;
                let input = cache.input(*sequence)?;
                let d = self
                    .active
                    .as_mut()
                    .context("V1 pair observe outside session")?;
                let label = plan.cutoff(d.date) + d.next_slot as i64 * 600;
                let budget = if input.terminal {
                    plan.reader.max_terminal_model_lateness_seconds
                } else {
                    plan.reader.max_ordinary_model_lateness_seconds
                };
                ensure!(
                    d.quality == SessionQuality::Active
                        && d.next_slot < DAY_BARS
                        && input.bar.close_time_utc == label
                        && *sequence <= self.ingested
                        && *sequence <= read.ledger.through_sequence
                        && local(at)?.date() == d.date
                        && input.collector_durable_at_utc <= at
                        && at - input.collector_durable_at_utc <= plan.reader.max_queue_age_seconds
                        && at <= label + 600 + budget,
                    "V1 pair stale/skipped/noncanonical model input"
                );
                let bar = input
                    .numerical_candidate(&plan.reader)
                    .context("V1 pair input not prospective")?;
                if let Some(branches) = &mut d.independent {
                    delta = branches.observe(
                        plan,
                        adapter,
                        d.date,
                        input,
                        read,
                        bar,
                        at,
                        d.next_slot,
                    )?;
                } else {
                    let before = d.states()?.context("V1 pair models absent")?;
                    for session in d.sessions.as_mut().unwrap() {
                        session.observe(bar.clone(), at)?;
                    }
                    let after = d.states()?.unwrap();
                    delta = records(plan, d.date, &before, &after)?;
                }
                if let Some(audit) = &mut d.input_audit {
                    audit.record(input, read, at)?;
                }
                d.next_slot += 1;
            }
            Operation::TerminalProof { read } => {
                adapter.verify_read(cache, read, at)?;
                let d = self
                    .active
                    .as_mut()
                    .context("V1 pair terminal proof outside session")?;
                let terminal = plan.cutoff(d.date) + (DAY_BARS as i64 - 1) * 600;
                ensure!(
                    d.quality == SessionQuality::Active
                        && !d.proof_known
                        && d.next_slot == DAY_BARS
                        && adapter.timely_terminal_at(d.date, read.ledger.source_transaction)
                        && at <= terminal + 600 + plan.reader.max_terminal_model_lateness_seconds,
                    "V1 pair terminal proof unavailable/late"
                );
                d.proof_known = true;
                if let Some(branches) = &mut d.independent {
                    branches.note_terminal_proof();
                }
            }
            Operation::Incomplete { reason, label } => {
                ensure!(reason.len() <= 128, "V1 pair reason budget");
                self.active
                    .as_mut()
                    .context("V1 pair no active day")?
                    .incomplete(reason, *label);
            }
            Operation::Skip { day, reason }
            | Operation::SkipIndependentBranchesV1 { day, reason } => {
                ensure!(
                    self.active.is_none()
                        && *day == self.next_day
                        && at >= plan.cutoff(*day)
                        && reason.len() <= 128,
                    "V1 pair invalid skipped session"
                );
                closed = Some(DaySummary {
                    date: *day,
                    quality: SessionQuality::NotAdmitted {
                        reason: reason.clone(),
                    },
                    traces: None,
                    economic_comparison_eligible: false,
                    input_audit: None,
                    branches: matches!(op, Operation::SkipIndependentBranchesV1 { .. })
                        .then(|| independent::skipped_outputs(reason)),
                });
                self.next_day = plan.next(*day)?;
                self.initial_bootstrap_late = false;
            }
            Operation::Finalize { view } => {
                adapter.verify_view(cache, view, at)?;
                let d = self
                    .active
                    .as_ref()
                    .context("V1 pair finalize without day")?;
                let terminal = plan.cutoff(d.date) + (DAY_BARS as i64 - 1) * 600;
                ensure!(
                    at >= terminal + 600 + plan.reader.binding.terminal.max_lateness_seconds
                        || local(at)?.date() > d.date,
                    "V1 pair premature finalization"
                );
                // Finalize can run after restart or while transport is paused,
                // before the normal Ready-only loop checks newly durable audits.
                let context_conflict = !adapter
                    .revisions_at(&d.selected, view.source_transaction, plan.cutoff(d.date))?
                    .is_empty();
                let mut complete = !context_conflict
                    && d.quality == SessionQuality::Active
                    && d.next_slot == DAY_BARS
                    && d.proof_known
                    && adapter.timely_terminal_at(d.date, view.source_transaction)
                    && d.sessions
                        .as_ref()
                        .is_some_and(|s| s.iter().all(|s| s.complete().is_ok()));
                let mut quality = if d.quality == SessionQuality::Active && context_conflict {
                    SessionQuality::Incomplete {
                        reason: "late_selected_context_revision".into(),
                        label: None,
                    }
                } else if complete {
                    SessionQuality::Clean
                } else if d.quality == SessionQuality::Active {
                    SessionQuality::Incomplete {
                        reason: "eod_not_proven_complete".into(),
                        label: Some(terminal),
                    }
                } else {
                    d.quality.clone()
                };
                let branch_outputs = if let Some(branches) = &d.independent {
                    let outcomes =
                        branches.finalize(adapter, view.source_transaction, plan.cutoff(d.date))?;
                    complete = outcomes.iter().all(|b| b.quality == SessionQuality::Clean);
                    quality = independent::common_quality(&outcomes);
                    self.independent_contexts
                        .insert(d.date, branches.selected());
                    Some(outcomes)
                } else {
                    None
                };
                closed = Some(DaySummary {
                    date: d.date,
                    quality,
                    traces: if branch_outputs.is_some() {
                        None
                    } else {
                        d.traces()?
                    },
                    economic_comparison_eligible: complete,
                    input_audit: d.input_audit.clone(),
                    branches: branch_outputs,
                });
                self.next_day = plan.next(d.date)?;
                self.active = None;
            }
        }
        if let Some(summary) = &closed {
            ensure!(
                self.summaries
                    .insert(summary.date, summary.clone())
                    .is_none(),
                "V1 pair duplicate finalized day"
            );
        }
        self.clock_floor = at;
        Ok(PairOutput {
            transaction: index,
            outbox_id: hash(&(plan.fingerprint()?, index))?,
            session_date: closed
                .as_ref()
                .map(|s| s.date)
                .or_else(|| self.active.as_ref().map(|d| d.date)),
            quality: closed
                .as_ref()
                .map(|s| s.quality.clone())
                .or_else(|| self.active.as_ref().map(|d| d.quality.clone())),
            input_audit: closed
                .as_ref()
                .and_then(|s| s.input_audit.clone())
                .or_else(|| self.active.as_ref().and_then(|d| d.input_audit.clone())),
            traces: if let Some(s) = &closed {
                s.traces.clone()
            } else {
                self.active
                    .as_ref()
                    .filter(|d| d.independent.is_none())
                    .map(Day::traces)
                    .transpose()?
                    .flatten()
            },
            records: delta,
            order_emission_allowed: false,
            branches: closed.as_ref().and_then(|s| s.branches.clone()).or(self
                .active
                .as_ref()
                .and_then(|d| d.independent.as_ref())
                .map(IndependentDay::outputs)
                .transpose()?),
            branch_revision_flags: flags,
        })
    }
    fn note_seal(
        &mut self,
        plan: &PairPlan,
        tx: &Transaction,
        seal: &Seal,
        cache: &InputCache,
    ) -> Result<()> {
        ensure!(
            seal.observed_durable_at_utc >= tx.processed_at_utc
                && seal.observed_durable_at_utc >= self.clock_floor,
            "V1 pair seal clock regression"
        );
        match &tx.operation {
            Operation::Bootstrap { day, .. } => {
                self.initial_bootstrap_late = seal.observed_durable_at_utc >= plan.cutoff(*day);
            }
            Operation::Observe { sequence, .. } => {
                let i = cache.input(*sequence)?;
                let budget = if i.terminal {
                    plan.reader.max_terminal_model_lateness_seconds
                } else {
                    plan.reader.max_ordinary_model_lateness_seconds
                };
                if seal.recovered_unsealed
                    || seal.observed_durable_at_utc > i.bar.close_time_utc + 600 + budget
                    || seal.observed_durable_at_utc - i.collector_durable_at_utc
                        > plan.reader.max_queue_age_seconds
                {
                    self.active
                        .as_mut()
                        .context("V1 pair seal without day")?
                        .incomplete(
                            "model_durability_unproven_or_late",
                            Some(i.bar.close_time_utc),
                        );
                }
            }
            Operation::TerminalProof { .. } => {
                let d = self
                    .active
                    .as_mut()
                    .context("V1 pair proof seal without day")?;
                if seal.recovered_unsealed
                    || seal.observed_durable_at_utc
                        > plan.cutoff(d.date)
                            + DAY_BARS as i64 * 600
                            + plan.reader.max_terminal_model_lateness_seconds
                {
                    d.incomplete("terminal_proof_durability_unproven_or_late", None);
                }
            }
            _ => {}
        }
        self.clock_floor = seal.observed_durable_at_utc;
        Ok(())
    }
}

pub struct PairDriver {
    plan: PairPlan,
    log: TransactionLog<Transaction>,
    seals: TransactionLog<Seal>,
    state: State,
    clock: fn() -> i64,
    independent_future: bool,
    revision_future: RevisionAdmissionPolicy,
    independent_audit_scan: Option<(usize, usize, Option<NaiveDate>)>,
}
impl PairDriver {
    pub fn enable_as_observed_revision_audit(&mut self) -> Result<()> {
        self.enable_independent_admission()?;
        self.revision_future = RevisionAdmissionPolicy::AsObservedWithRevisionAudit;
        Ok(())
    }
    /// Only future USD H4/W4 Freeze/Skip operations select the new semantics.
    pub fn enable_independent_admission(&mut self) -> Result<()> {
        ensure!(
            matches!(&self.plan.model, Config::Usdrubf { settings }
            if settings.mr_horizon == 4 && settings.bo_wait == 4),
            "Independent admission is limited to the approved USD H4/W4 pair"
        );
        self.independent_future = true;
        Ok(())
    }
    fn skip_operation(&self, day: NaiveDate, reason: &str) -> Operation {
        if self.independent_future {
            Operation::SkipIndependentBranchesV1 {
                day,
                reason: reason.into(),
            }
        } else {
            Operation::Skip {
                day,
                reason: reason.into(),
            }
        }
    }
    fn audit_independent(&mut self, adapter: &Adapter, cache: &InputCache) -> Result<()> {
        let view = adapter.ledger_view(cache)?;
        let key = (
            adapter.component_audit_count_at(view.source_transaction),
            self.state.summaries.len(),
            self.state
                .active
                .as_ref()
                .filter(|d| d.independent.is_some())
                .map(|d| d.date),
        );
        if self.independent_audit_scan != Some(key) {
            let flags = self.state.revision_flags(&self.plan, adapter, &view)?;
            if !flags.is_empty() {
                self.commit(
                    adapter,
                    cache,
                    Operation::BranchRevisionAuditV1 { view, flags },
                )?;
            }
            self.independent_audit_scan = Some(key);
        }
        Ok(())
    }
    pub fn create(root: &Path, plan: PairPlan, admission: ModelAdmission) -> Result<Self> {
        Self::create_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn create_with_clock(
        root: &Path,
        plan: PairPlan,
        admission: ModelAdmission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        plan.validate()?;
        admission.validate(&plan)?;
        ensure!(
            clock() >= admission.issued_at_utc && clock() < plan.cutoff(plan.first_session),
            "V1 pair create must precede model cutoff; not a gateway restriction"
        );
        ensure!(
            root.is_absolute()
                && root.parent().context("V1 pair parent")?.canonicalize()?
                    == root.parent().unwrap(),
            "V1 pair canonical absolute parent"
        );
        fs::create_dir(root).context("V1 pair generation must be NEW")?;
        storage::sync_parent(root)?;
        let header = Header {
            version: VERSION.into(),
            plan: serde_json::to_value(&plan)?,
            admission,
        };
        let log = TransactionLog::create(&root.join("transactions"), &header)?;
        let seals = TransactionLog::create(&root.join("seals"), &header)?;
        Ok(Self {
            state: State::new(&plan),
            plan,
            log,
            seals,
            clock,
            independent_future: false,
            revision_future: RevisionAdmissionPolicy::StrictSelectedContextV0,
            independent_audit_scan: None,
        })
    }
    pub fn open(
        root: &Path,
        plan: PairPlan,
        admission: ModelAdmission,
        adapter: &Adapter,
    ) -> Result<Self> {
        Self::open_with_clock(root, plan, admission, adapter, || Utc::now().timestamp())
    }
    pub(crate) fn open_with_clock(
        root: &Path,
        plan: PairPlan,
        admission: ModelAdmission,
        adapter: &Adapter,
        clock: fn() -> i64,
    ) -> Result<Self> {
        plan.validate()?;
        admission.validate(&plan)?;
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "V1 pair canonical root"
        );
        let names: BTreeSet<_> = fs::read_dir(root)?
            .map(|e| Ok(e?.file_name()))
            .collect::<Result<_>>()?;
        ensure!(
            names
                == ["transactions", "seals"]
                    .map(std::ffi::OsString::from)
                    .into_iter()
                    .collect(),
            "V1 pair unknown generation files"
        );
        let header = Header {
            version: VERSION.into(),
            plan: serde_json::to_value(&plan)?,
            admission,
        };
        let (log, transactions) =
            TransactionLog::<Transaction>::open(&root.join("transactions"), &header)?;
        let (seals, stamps) = TransactionLog::<Seal>::open(&root.join("seals"), &header)?;
        ensure!(
            seals.count() <= log.count() && log.count() - seals.count() <= 1,
            "V1 pair unsealed interior transaction"
        );
        let cache = adapter.pair_cache()?;
        let mut result = Self {
            state: State::new(&plan),
            plan,
            log,
            seals,
            clock,
            independent_future: false,
            revision_future: RevisionAdmissionPolicy::StrictSelectedContextV0,
            independent_audit_scan: None,
        };
        for tx in transactions {
            let (next, actual) = result.prepare_at(
                adapter,
                &cache,
                tx.index,
                tx.previous_sha256.clone(),
                tx.operation.clone(),
                tx.processed_at_utc,
            )?;
            ensure!(
                actual == tx,
                "V1 pair reconstructed transaction differs; no flat fallback"
            );
            result.state = next;
            let seal = if let Some(s) = stamps.get(tx.index as usize - 1) {
                s.clone()
            } else {
                let seal = Seal {
                    index: tx.index,
                    previous_sha256: result.seals.head().into(),
                    transaction_sha256: hash(&tx)?,
                    observed_durable_at_utc: clock(),
                    recovered_unsealed: true,
                };
                result.seals.append(&seal)?;
                seal
            };
            ensure!(
                seal.transaction_sha256 == hash(&tx)?,
                "V1 pair seal/transaction mismatch"
            );
            result.state.note_seal(&result.plan, &tx, &seal, &cache)?;
        }
        ensure!(
            result.state.clock_floor <= clock(),
            "V1 pair restart clock regression"
        );
        Ok(result)
    }
    fn prepare(
        &self,
        adapter: &Adapter,
        cache: &InputCache,
        operation: Operation,
        at: i64,
    ) -> Result<(State, Transaction)> {
        self.prepare_at(
            adapter,
            cache,
            self.log.count() + 1,
            self.log.head().into(),
            operation,
            at,
        )
    }
    fn prepare_at(
        &self,
        adapter: &Adapter,
        cache: &InputCache,
        index: u64,
        previous_sha256: String,
        operation: Operation,
        at: i64,
    ) -> Result<(State, Transaction)> {
        ensure!(
            hash(adapter.plan())? == hash(&self.plan.reader)?,
            "V1 pair source plan changed"
        );
        let mut next = self.state.clone();
        let output = next.apply(&self.plan, adapter, cache, &operation, at, index)?;
        let tx = Transaction {
            index,
            previous_sha256,
            processed_at_utc: at,
            operation,
            output,
            state_sha256: next.digest()?,
        };
        Ok((next, tx))
    }
    fn commit(
        &mut self,
        adapter: &Adapter,
        cache: &InputCache,
        operation: Operation,
    ) -> Result<bool> {
        self.log.healthy()?;
        self.seals.healthy()?;
        let at = (self.clock)();
        ensure!(
            at >= self.state.clock_floor,
            "V1 pair commit clock regression"
        );
        if matches!(&operation, Operation::Bootstrap {day,..} if at >= self.plan.cutoff(*day)) {
            return Ok(false);
        }
        // A second can elapse between advance's eligibility check and commit.
        // Ordinary expiry is a PAUSE/incomplete day, not corrupted storage.
        let read = match &operation {
            Operation::Bootstrap { read, .. }
            | Operation::Freeze { read, .. }
            | Operation::FreezeIndependentBranchesV1 { read, .. }
            | Operation::FreezeAsObservedWithRevisionAuditV1 { read, .. }
            | Operation::Observe { read, .. }
            | Operation::TerminalProof { read } => Some(read),
            _ => None,
        };
        if let Some(read) = read {
            ensure!(read.completed <= at, "V1 pair commit read clock regression");
            if at - read.started > self.plan.reader.max_queue_age_seconds
                || at - read.health_at > self.plan.reader.max_health_age_seconds
                || adapter.pair_read(cache, at)?.is_none()
            {
                return Ok(false);
            }
        }
        let operation = match operation {
            Operation::Observe { sequence, read } => {
                let i = cache.input(sequence)?;
                let budget = if i.terminal {
                    self.plan.reader.max_terminal_model_lateness_seconds
                } else {
                    self.plan.reader.max_ordinary_model_lateness_seconds
                };
                if at > i.bar.close_time_utc + 600 + budget
                    || at - i.collector_durable_at_utc > self.plan.reader.max_queue_age_seconds
                {
                    Operation::Incomplete {
                        reason: "model_input_expired_before_commit".into(),
                        label: Some(i.bar.close_time_utc),
                    }
                } else {
                    Operation::Observe { sequence, read }
                }
            }
            Operation::TerminalProof { read } => {
                let d = self
                    .state
                    .active
                    .as_ref()
                    .context("V1 pair proof outside day")?;
                if at
                    > self.plan.cutoff(d.date)
                        + DAY_BARS as i64 * 600
                        + self.plan.reader.max_terminal_model_lateness_seconds
                {
                    Operation::Incomplete {
                        reason: "terminal_proof_expired_before_commit".into(),
                        label: None,
                    }
                } else {
                    Operation::TerminalProof { read }
                }
            }
            other => other,
        };
        let (next, tx) = self.prepare(adapter, cache, operation, at)?;
        self.log.append(&tx)?;
        self.state = next;
        let seal = Seal {
            index: tx.index,
            previous_sha256: self.seals.head().into(),
            transaction_sha256: hash(&tx)?,
            observed_durable_at_utc: (self.clock)(),
            recovered_unsealed: false,
        };
        self.seals.append(&seal)?;
        self.state.note_seal(&self.plan, &tx, &seal, cache)?;
        Ok(true)
    }
    fn ingest_to(&mut self, adapter: &Adapter, cache: &InputCache, through: u64) -> Result<()> {
        if through > self.state.ingested {
            self.commit(
                adapter,
                cache,
                Operation::Ingest {
                    through,
                    view: adapter.ledger_view(cache)?,
                },
            )?;
        }
        Ok(())
    }
    pub fn tick(&mut self, adapter: &mut Adapter) -> Result<PairStatus> {
        self.log.healthy()?;
        self.seals.healthy()?;
        let result = self.advance(adapter);
        if let Err(error) = result {
            return Err(self.log.fail(error));
        }
        Ok(self.status())
    }
    fn advance(&mut self, adapter: &mut Adapter) -> Result<()> {
        ensure!(
            self.revision_future.as_observed() || !self.state.uses_as_observed(),
            "as-observed revision policy cannot automatically downgrade after Freeze"
        );
        ensure!(
            hash(adapter.plan())? == hash(&self.plan.reader)?,
            "V1 pair source plan changed"
        );
        let cache = adapter.pair_cache()?;
        let now = (self.clock)();
        ensure!(now >= self.state.clock_floor, "V1 pair clock regression");
        self.audit_independent(adapter, &cache)?;
        if self.state.completed(&self.plan) {
            return Ok(());
        }
        if self.state.stores.is_none() {
            while now >= self.plan.cutoff(self.state.next_day) {
                self.commit(
                    adapter,
                    &cache,
                    self.skip_operation(
                        self.state.next_day,
                        "initial_context_not_prepared_before_cutoff",
                    ),
                )?;
                if self.state.completed(&self.plan) {
                    return Ok(());
                }
            }
            let Some(read) = adapter.pair_read(&cache, now)? else {
                return Ok(());
            };
            let start = self.plan.bootstrap_start(self.state.next_day)?;
            let selected: Vec<_> = cache
                .inputs
                .iter()
                .filter(|i| {
                    i.bar.close_time_utc >= start
                        && local(i.bar.close_time_utc).is_ok_and(|d| d.date() < self.state.next_day)
                })
                .collect();
            let (Some(first), Some(last)) = (selected.first(), selected.last()) else {
                return Ok(());
            };
            let op = Operation::Bootstrap {
                day: self.state.next_day,
                first: first.sequence,
                through: last.sequence,
                read,
            };
            // An incomplete initial context is a readiness state, not a corrupt WAL.
            if self.prepare(adapter, &cache, op.clone(), now).is_err() {
                return Ok(());
            }
            if !self.commit(adapter, &cache, op)? {
                return Ok(());
            }
        }
        if let Some(day) = &self.state.active {
            if local(now)?.date() > day.date {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Finalize {
                        view: adapter.ledger_view(&cache)?,
                    },
                )?;
            }
        }
        if self.state.completed(&self.plan) {
            return Ok(());
        }
        if self.state.active.is_none() {
            while local(now)?.date() > self.state.next_day
                || (self.state.initial_bootstrap_late
                    && now >= self.plan.cutoff(self.state.next_day))
            {
                self.commit(
                    adapter,
                    &cache,
                    self.skip_operation(
                        self.state.next_day,
                        "missed_session_or_late_initial_bootstrap",
                    ),
                )?;
                if self.state.completed(&self.plan) {
                    return Ok(());
                }
            }
            let cutoff = self.plan.cutoff(self.state.next_day);
            if now >= cutoff {
                let Some(read) = adapter.pair_read(&cache, now)? else {
                    return Ok(());
                };
                if read.started < cutoff || read.health_at < cutoff {
                    return Ok(());
                }
                let barrier = adapter.pair_cutoff(cutoff, now)?;
                self.ingest_to(adapter, &cache, barrier.last_sequence)?;
                let freeze = if self.revision_future.as_observed() {
                    Operation::FreezeAsObservedWithRevisionAuditV1 {
                        day: self.state.next_day,
                        barrier,
                        read,
                    }
                } else if self.independent_future {
                    Operation::FreezeIndependentBranchesV1 {
                        day: self.state.next_day,
                        barrier,
                        read,
                    }
                } else {
                    Operation::Freeze {
                        day: self.state.next_day,
                        barrier,
                        read,
                    }
                };
                self.commit(adapter, &cache, freeze)?;
                if self.state.active.is_none() {
                    return Ok(());
                }
            }
        }
        self.ingest_to(adapter, &cache, cache.inputs.len() as u64)?;
        while let Some(d) = &self.state.active {
            if d.quality != SessionQuality::Active {
                break;
            }
            let cutoff = self.plan.cutoff(d.date);
            if let Some(read) = adapter.pair_read(&cache, (self.clock)())? {
                if let Some(branches) = &d.independent {
                    if branches.has_context_conflict(
                        adapter,
                        read.ledger.source_transaction,
                        cutoff,
                    )? {
                        self.commit(
                            adapter,
                            &cache,
                            Operation::BranchContextRevisionsV1 { view: read.ledger },
                        )?;
                        continue;
                    }
                } else if !adapter
                    .revisions_at(&d.selected, read.ledger.source_transaction, cutoff)?
                    .is_empty()
                {
                    self.commit(
                        adapter,
                        &cache,
                        Operation::Incomplete {
                            reason: "late_selected_context_revision".into(),
                            label: None,
                        },
                    )?;
                    break;
                }
            }
            if d.next_slot == DAY_BARS {
                if !d.proof_known {
                    if let Some(read) = adapter.pair_read(&cache, (self.clock)())? {
                        if adapter.timely_terminal_at(d.date, read.ledger.source_transaction) {
                            let deadline = cutoff
                                + DAY_BARS as i64 * 600
                                + self.plan.reader.max_terminal_model_lateness_seconds;
                            if (self.clock)() <= deadline {
                                self.commit(adapter, &cache, Operation::TerminalProof { read })?;
                            } else {
                                self.commit(
                                    adapter,
                                    &cache,
                                    Operation::Incomplete {
                                        reason: "terminal_proof_arrived_late".into(),
                                        label: None,
                                    },
                                )?;
                            }
                        }
                    }
                }
                break;
            }
            let label = cutoff + d.next_slot as i64 * 600;
            let budget = if d.next_slot == DAY_BARS - 1 {
                self.plan.reader.max_terminal_model_lateness_seconds
            } else {
                self.plan.reader.max_ordinary_model_lateness_seconds
            };
            if (self.clock)() > label + 600 + budget {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Incomplete {
                        reason: "missing_or_late_model_bar".into(),
                        label: Some(label),
                    },
                )?;
                break;
            }
            let Some(read) = adapter.pair_read(&cache, (self.clock)())? else {
                break;
            };
            let Ok(pos) = cache
                .inputs
                .binary_search_by_key(&label, |i| i.bar.close_time_utc)
            else {
                break;
            };
            let i = &cache.inputs[pos];
            if i.collector_durable_at_utc > (self.clock)() {
                break;
            }
            if i.numerical_candidate(&self.plan.reader).is_none()
                || (self.clock)() - i.collector_durable_at_utc
                    > self.plan.reader.max_queue_age_seconds
            {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Incomplete {
                        reason: "input_or_model_queue_not_prospective".into(),
                        label: Some(label),
                    },
                )?;
                break;
            }
            if !self.commit(
                adapter,
                &cache,
                Operation::Observe {
                    sequence: i.sequence,
                    read,
                },
            )? {
                break;
            }
        }
        if let Some(day) = &self.state.active {
            let terminal = self.plan.cutoff(day.date) + (DAY_BARS as i64 - 1) * 600;
            if (self.clock)()
                >= terminal + 600 + self.plan.reader.max_terminal_model_lateness_seconds
            {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Finalize {
                        view: adapter.ledger_view(&cache)?,
                    },
                )?;
            }
        }
        Ok(())
    }
    pub fn status(&self) -> PairStatus {
        let branch_counters = self.state.branch_counters();
        let branch_revision_flags = branch_counters
            .as_ref()
            .map(|_| self.state.independent_flags.len());
        PairStatus {
            next_session: self.state.next_day,
            active_session: self.state.active.as_ref().map(|d| d.date),
            quality: self.state.active.as_ref().map(|d| d.quality.clone()),
            observed_model_bars: self.state.active.as_ref().map_or(0, |d| d.next_slot),
            clean_sessions: self.state.clean(),
            session_attempts: self.state.summaries.len(),
            completed: self.state.completed(&self.plan),
            committed_transactions: self.log.count(),
            order_emission_allowed: false,
            input_audit: self
                .state
                .active
                .as_ref()
                .and_then(|d| d.input_audit.clone()),
            branches: self
                .state
                .active
                .as_ref()
                .and_then(|d| d.independent.as_ref())
                .map(IndependentDay::statuses),
            branch_counters,
            branch_revision_flags,
            revision_analytics: self.state.revision_analytics(),
        }
    }
    pub fn summaries(&self) -> &BTreeMap<NaiveDate, DaySummary> {
        &self.state.summaries
    }
    pub fn states(&self) -> Result<Option<[Value; 2]>> {
        self.log.healthy()?;
        self.state
            .active
            .as_ref()
            .map(Day::states)
            .transpose()
            .map(Option::flatten)
    }
    pub fn committed_output(&self, index: u64) -> Result<PublishedOutput> {
        self.log.healthy()?;
        self.seals.healthy()?;
        let tx = self.log.read(index)?;
        let seal = self.seals.read(index)?;
        ensure!(
            seal.transaction_sha256 == hash(&tx)?,
            "V1 pair outbox seal mismatch"
        );
        Ok(PublishedOutput {
            output: tx.output,
            model_payload_durable_observed_at_utc: seal.observed_durable_at_utc,
            recovered_unsealed: seal.recovered_unsealed,
            economic_comparison_requires_final_clean_day: true,
        })
    }
}

#[cfg(test)]
mod tests;
