//! V1-facing, local numerical component session. Not a model admission, campaign
//! scheduler, Strategy, Runtime, broker client or order publisher.
use std::{collections::BTreeMap, path::Path};

use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{
    adapter::pair_inputs::{InputCache, LedgerView, ReadWitness},
    hash, Adapter, ReaderPlan, RevisionAudit, SessionInputAudit,
};
use crate::{
    ri_context::{
        runner::storage::{LogRecord, TransactionLog},
        ReceiptBarrier,
    },
    shadow_calendar::{ArtifactPin, Calendar, SessionKind},
    shadow_component_context::{self as context, Arm, Evidence, FrozenComponents, Request},
    shadow_component_reaction::{BoGate, Engine},
    shadow_session_context::{Barrier, Receipt},
    DataOrigin,
};

pub const MODEL_SHA256: &str = "a469365d54844879ed63108bc99d45be18ace95d261627b57a94ceb1a4c18135";
const VERSION: &str = "gateway_v1_imo_component_session_r0";
const ARMS: [Arm; 3] = [Arm::ImoAa, Arm::ImoAb, Arm::ImoAbOi];

mod oi;
use oi::Decision as OiDecision;
pub mod campaign;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub reader: ReaderPlan,
    pub date: NaiveDate,
    pub calendar_json: String,
    pub calendar_pin: ArtifactPin,
    pub model_sha256: String,
    pub max_execution_lag_seconds: u16,
}
impl Plan {
    pub fn fingerprint(&self) -> Result<String> {
        hash(&(VERSION, self))
    }
    pub fn validate(&self) -> Result<Calendar> {
        self.reader.validate()?;
        ensure!(
            self.reader.binding.symbol == "IMOEXF"
                && self.model_sha256 == MODEL_SHA256
                && self.calendar_json.len() <= 256 * 1024
                && self.date >= self.reader.first_prospective_session
                && !self.reader.excluded_dates.contains(&self.date)
                && self.date.weekday().num_days_from_monday() < 5
                && (1..=300).contains(&self.max_execution_lag_seconds)
                && i64::from(self.max_execution_lag_seconds)
                    <= self.reader.max_ordinary_model_lateness_seconds,
            "V1 component identity/execution budget"
        );
        let cal = Calendar::from_json(self.calendar_json.as_bytes(), &self.calendar_pin)?;
        ensure!(
            self.calendar_pin.symbol == "IMOEXF"
                && cal.horizon().0 <= self.date
                && self.date <= cal.horizon().1
                && cal.session(self.date).kind == SessionKind::Regular
                && self.date >= self.reader.binding.terminal.first_live_session,
            "V1 component dated regular session required"
        );
        let mut day = cal.horizon().0;
        while day <= self.date {
            let session = cal.session(day);
            let mut required = cal.expected_labels_utc(day);
            if session.kind == SessionKind::Dsvd {
                // 09:50 is eligible context if present, never a required source bin.
                required.remove(0);
            }
            ensure!(
                session.kind != SessionKind::Unknown
                    && self.reader.binding.labels(day)? == required,
                "V1 component source/calendar coverage differs on {day}"
            );
            day = day.succ_opt().context("component calendar overflow")?;
        }
        ensure!(
            cal.session(self.date).context_open_minute == Some(420)
                && cal.session(self.date).close_minute == Some(1430),
            "V1 component frozen 07:00..23:50 session required"
        );
        Ok(cal)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "quality", rename_all = "snake_case", deny_unknown_fields)]
pub enum Quality {
    Waiting,
    Active,
    Incomplete { reason: String },
    Clean,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub arm: Arm,
    pub kind: String,
    pub payload: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub transaction: u64,
    pub outbox_id: String,
    pub quality: Quality,
    pub finalized: bool,
    pub states: Option<[Value; 3]>,
    pub frozen: Option<[Value; 3]>,
    pub records: Vec<Record>,
    pub oi_input_valid: bool,
    pub oi_allows_new_bo: bool,
    pub oi_status: String,
    pub order_emission_allowed: bool,
    pub operational_admission_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_audit: Option<RevisionAudit>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Freeze {
        read: ReadWitness,
        barrier: ReceiptBarrier,
        oi: OiDecision,
        #[serde(default, skip_serializing_if = "DependencyMask::is_legacy")]
        dependency_mask: DependencyMask,
    },
    FreezeAsObservedWithRevisionAuditV1 {
        read: ReadWitness,
        barrier: ReceiptBarrier,
        oi: OiDecision,
        dependency_mask: DependencyMask,
    },
    Observe {
        read: ReadWitness,
    },
    Incomplete {
        view: LedgerView,
        reason: String,
    },
    Finalize {
        view: LedgerView,
        read: Option<ReadWitness>,
    },
    /// Only the campaign may select this after a separately sealed timely proof.
    FinalizeAfterSealedProof {
        view: LedgerView,
    },
}

/// Freeze-local versioning preserves the bytes and replay of pre-patch WALs.
#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum DependencyMask {
    #[default]
    ExpectedCalendarV0,
    CanonicalSourceIdsV1,
}
impl DependencyMask {
    fn is_legacy(&self) -> bool {
        *self == Self::ExpectedCalendarV0
    }
    fn select(
        self,
        cal: &Calendar,
        contexts: &[FrozenComponents],
        cache: &InputCache,
    ) -> Result<BTreeMap<i64, u8>> {
        let mut fields = BTreeMap::new();
        for component in contexts.iter().flat_map(|f| [&f.mr, &f.bo]) {
            for (previous, anchor) in [(true, &component.previous), (false, &component.previous2)] {
                let Some(anchor) = anchor else { continue };
                match self {
                    Self::ExpectedCalendarV0 => {
                        if previous {
                            for label in cal.expected_labels_utc(anchor.anchor.session_date) {
                                *fields.entry(label).or_default() |= 0b00110;
                            }
                        }
                    }
                    Self::CanonicalSourceIdsV1 => {
                        ensure!(
                            !anchor.source_ids.is_empty()
                                && anchor.source_ids.len() == anchor.anchor.source_sequences.len(),
                            "V1 component frozen canonical identities missing"
                        );
                        for (id, &sequence) in anchor
                            .source_ids
                            .iter()
                            .zip(&anchor.anchor.source_sequences)
                        {
                            let input = cache.input(sequence)?;
                            ensure!(
                                &input.source_id == id,
                                "V1 component frozen canonical identity differs"
                            );
                            if previous {
                                *fields.entry(input.bar.close_time_utc).or_default() |= 0b00110;
                            }
                        }
                        let last = cache.input(*anchor.anchor.source_sequences.last().unwrap())?;
                        ensure!(
                            last.bar.close_time_utc == anchor.anchor.last_bar_utc,
                            "V1 component frozen closing identity differs"
                        );
                    }
                }
                *fields.entry(anchor.anchor.last_bar_utc).or_default() |= 0b01000;
            }
        }
        Ok(fields)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transaction {
    index: u64,
    previous_sha256: String,
    at_utc: i64,
    operation: Operation,
    output: Output,
    checkpoints: Option<[String; 3]>,
}
impl LogRecord for Transaction {
    fn index(&self) -> u64 {
        self.index
    }
    fn previous_sha256(&self) -> &str {
        &self.previous_sha256
    }
}

#[derive(Clone)]
struct State {
    contexts: Option<[FrozenComponents; 3]>,
    engines: Option<[Engine; 3]>,
    selected_fields: BTreeMap<i64, u8>,
    quality: Quality,
    finalized: bool,
    next_slot: usize,
    clock_floor: i64,
    oi_valid: bool,
    oi_allows: bool,
    oi_status: String,
    input_audit: Option<SessionInputAudit>,
    revision_audit: Option<RevisionAudit>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            contexts: None,
            engines: None,
            selected_fields: BTreeMap::new(),
            quality: Quality::Waiting,
            finalized: false,
            next_slot: 0,
            clock_floor: 0,
            oi_valid: false,
            oi_allows: false,
            oi_status: "not_frozen".into(),
            input_audit: None,
            revision_audit: None,
        }
    }
}
impl State {
    fn checkpoints(&self) -> Result<Option<[String; 3]>> {
        self.engines
            .as_ref()
            .map(|e| {
                Ok([
                    String::from_utf8(e[0].checkpoint_bytes()?)?,
                    String::from_utf8(e[1].checkpoint_bytes()?)?,
                    String::from_utf8(e[2].checkpoint_bytes()?)?,
                ])
            })
            .transpose()
    }
    fn incomplete(&mut self, reason: &str) {
        if matches!(self.quality, Quality::Waiting | Quality::Active) {
            self.quality = Quality::Incomplete {
                reason: reason.into(),
            };
        }
    }
    fn check_revisions(&mut self, adapter: &Adapter, view: &LedgerView, cutoff: i64) -> Result<()> {
        if self.revision_audit.is_some() {
            self.revision_audit = Some(RevisionAudit::observed(
                adapter,
                &self.selected_fields,
                view.source_transaction,
                false,
            )?);
            return Ok(());
        }
        if !adapter
            .revisions_at(&self.selected_fields, view.source_transaction, cutoff)?
            .is_empty()
        {
            self.incomplete("selected_context_hlc_revision");
        }
        Ok(())
    }
    fn apply(
        &mut self,
        plan: &Plan,
        cal: &Calendar,
        adapter: &Adapter,
        cache: &InputCache,
        op: &Operation,
        (at, index): (i64, u64),
    ) -> Result<Output> {
        ensure!(
            hash(adapter.plan())? == hash(&plan.reader)?
                && at >= self.clock_floor
                && at <= adapter.read_clock()
                && !self.finalized,
            "V1 component source/clock/finalized mismatch"
        );
        let (cutoff, close) = cal.bounds_utc(plan.date).context("component bounds")?;
        let labels = cal.expected_labels_utc(plan.date);
        let mut frozen = None;
        let mut records = vec![];
        match op {
            Operation::Freeze {
                read,
                barrier,
                oi,
                dependency_mask,
            }
            | Operation::FreezeAsObservedWithRevisionAuditV1 {
                read,
                barrier,
                oi,
                dependency_mask,
            } => {
                let as_observed =
                    matches!(op, Operation::FreezeAsObservedWithRevisionAuditV1 { .. });
                ensure!(
                    !as_observed || *dependency_mask == DependencyMask::CanonicalSourceIdsV1,
                    "as-observed IMO Freeze requires canonical dependency masks"
                );
                adapter.verify_read(cache, read, at)?;
                adapter.verify_pair_cutoff(barrier)?;
                ensure!(
                    self.quality == Quality::Waiting
                        && read.started >= cutoff
                        && read.health_at >= cutoff
                        && cutoff <= at
                        && at < cutoff + 600
                        && barrier.through_utc == cutoff
                        && barrier.attested_at_utc <= at
                        && barrier.last_sequence <= read.ledger.through_sequence,
                    "V1 component late/unattested cutoff"
                );
                let receipts: Vec<_> = cache
                    .inputs
                    .iter()
                    .take(barrier.last_sequence as usize)
                    .map(|input| {
                        let mut bar = input.bar.model_bar();
                        // Recovery remains historical context, never a forward Live input.
                        // The original envelope/origin and all clocks stay in the V1 WAL.
                        if bar.origin == DataOrigin::HistoryGap {
                            bar.origin = DataOrigin::History;
                        }
                        Receipt {
                            sequence: input.sequence,
                            source_id: input.source_id.clone(),
                            bar,
                            received_at_utc: Some(input.collector_received_at_utc),
                            durable_at_utc: Some(input.collector_durable_at_utc),
                        }
                    })
                    .collect();
                let stream = format!("v1.components.{}", plan.reader.generation);
                let projection = Barrier {
                    receipt_stream: stream.clone(),
                    through_utc: cutoff,
                    last_sequence: receipts.len() as u64,
                    ingress_sha256: context::prefix_sha256(&receipts)?,
                    attested_at_utc: barrier.attested_at_utc,
                };
                let build = |arm| {
                    context::freeze(
                        cal,
                        Request {
                            arm,
                            model_sha256: plan.model_sha256.clone(),
                            receipt_stream: stream.clone(),
                            evidence: Evidence::DeclaredAsObserved,
                        },
                        plan.date,
                        at,
                        &receipts,
                        &projection,
                    )
                };
                let contexts = [build(ARMS[0])?, build(ARMS[1])?, build(ARMS[2])?];
                self.selected_fields = dependency_mask.select(cal, &contexts, cache)?;
                if as_observed {
                    self.revision_audit = Some(RevisionAudit::observed(
                        adapter,
                        &self.selected_fields,
                        read.ledger.source_transaction,
                        false,
                    )?);
                }
                self.quality = Quality::Active;
                self.check_revisions(adapter, &read.ledger, cutoff)?;
                if !contexts.iter().all(|c| c.dependency_ready) {
                    self.incomplete("component_context_not_ready");
                }
                (self.oi_valid, self.oi_allows, self.oi_status) = oi.evaluate(plan, cal)?;
                if self.quality == Quality::Active {
                    self.engines = Some([
                        Engine::new(contexts[0].clone(), BoGate::Off)?,
                        Engine::new(contexts[1].clone(), BoGate::Off)?,
                        Engine::new(
                            contexts[2].clone(),
                            BoGate::observed(&contexts[2], self.oi_allows, hash(oi)?)?,
                        )?,
                    ]);
                }
                frozen = Some([
                    serde_json::to_value(&contexts[0])?,
                    serde_json::to_value(&contexts[1])?,
                    serde_json::to_value(&contexts[2])?,
                ]);
                self.contexts = Some(contexts);
                self.input_audit = SessionInputAudit::new(&plan.reader);
            }
            Operation::Observe { read } => {
                adapter.verify_read(cache, read, at)?;
                ensure!(self.contexts.is_some(), "V1 component context not frozen");
                self.check_revisions(adapter, &read.ledger, cutoff)?;
                let fingerprint = plan.fingerprint()?;
                for _ in 0..16 {
                    if self.quality != Quality::Active || self.next_slot == labels.len() {
                        break;
                    }
                    let label = labels[self.next_slot];
                    let budget = if self.next_slot + 1 == labels.len() {
                        plan.reader.max_terminal_model_lateness_seconds
                    } else {
                        i64::from(plan.max_execution_lag_seconds)
                    };
                    if at < label + 600 {
                        break;
                    }
                    if at > label + 600 + budget {
                        self.incomplete("model_input_deadline");
                        break;
                    }
                    let Some(input) = cache
                        .inputs
                        .iter()
                        .take(read.ledger.through_sequence as usize)
                        .find(|i| i.bar.close_time_utc == label)
                    else {
                        break;
                    };
                    let Some(bar) = input.numerical_candidate(&plan.reader) else {
                        self.incomplete("model_input_not_prospective");
                        break;
                    };
                    let engines = self
                        .engines
                        .as_mut()
                        .context("V1 component engines absent")?;
                    for (arm, engine) in ARMS.iter().zip(engines) {
                        let old = [engine.events().len(), engine.trades().len()];
                        engine.observe(bar.clone(), at)?;
                        for (kind, start, values) in [
                            ("event", old[0], serde_json::to_value(engine.events())?),
                            ("trade", old[1], serde_json::to_value(engine.trades())?),
                        ] {
                            for (n, payload) in values
                                .as_array()
                                .context("component records")?
                                .iter()
                                .enumerate()
                                .skip(start)
                            {
                                records.push(Record {
                                    id: hash(&(&fingerprint, arm, kind, n))?,
                                    arm: *arm,
                                    kind: kind.into(),
                                    payload: payload.clone(),
                                });
                            }
                        }
                    }
                    if let Some(audit) = &mut self.input_audit {
                        audit.record(input, read, at)?;
                    }
                    self.next_slot += 1;
                }
            }
            Operation::Incomplete { view, reason } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(
                    reason == "freeze_deadline" && at >= cutoff + 600
                        || reason == "source_not_ready"
                            && at
                                > labels.get(self.next_slot).copied().unwrap_or(close)
                                    + 600
                                    + i64::from(plan.max_execution_lag_seconds),
                    "V1 component unjustified deadline failure"
                );
                self.check_revisions(adapter, view, cutoff)?;
                self.incomplete(reason);
            }
            Operation::Finalize { view, read } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(at >= close, "V1 component early Finalize");
                self.check_revisions(adapter, view, cutoff)?;
                if let Some(read) = read {
                    adapter.verify_read(cache, read, at)?;
                    ensure!(
                        &read.ledger == view,
                        "V1 component Finalize frontier mismatch"
                    );
                }
                if self.quality == Quality::Active
                    && self.next_slot == labels.len()
                    && read.is_some()
                    && adapter.timely_terminal_at(plan.date, view.source_transaction)
                    && self
                        .engines
                        .as_ref()
                        .is_some_and(|e| e.iter().all(Engine::is_complete))
                {
                    self.quality = Quality::Clean;
                } else {
                    self.incomplete("eod_not_qualified");
                }
                self.finalized = true;
            }
            Operation::FinalizeAfterSealedProof { view } => {
                adapter.verify_view(cache, view, at)?;
                ensure!(at >= close, "V1 component early sealed Finalize");
                self.check_revisions(adapter, view, cutoff)?;
                if self.quality == Quality::Active
                    && self.next_slot == labels.len()
                    && adapter.timely_terminal_at(plan.date, view.source_transaction)
                    && self
                        .engines
                        .as_ref()
                        .is_some_and(|e| e.iter().all(Engine::is_complete))
                {
                    self.quality = Quality::Clean;
                } else {
                    self.incomplete("eod_not_qualified");
                }
                self.finalized = true;
            }
        }
        self.clock_floor = at;
        if let Some(audit) = &mut self.revision_audit {
            audit.finish(self.finalized && self.quality == Quality::Clean);
        }
        Ok(Output {
            transaction: index,
            outbox_id: hash(&(plan.fingerprint()?, index))?,
            quality: self.quality.clone(),
            finalized: self.finalized,
            frozen,
            records,
            states: self
                .engines
                .as_ref()
                .map(|e| {
                    Ok::<_, anyhow::Error>([
                        serde_json::to_value(e[0].state())?,
                        serde_json::to_value(e[1].state())?,
                        serde_json::to_value(e[2].state())?,
                    ])
                })
                .transpose()?,
            oi_input_valid: self.oi_valid,
            oi_allows_new_bo: self.oi_allows,
            oi_status: self.oi_status.clone(),
            order_emission_allowed: false,
            operational_admission_required: true,
            input_audit: self.input_audit.clone(),
            revision_audit: self.revision_audit.clone(),
        })
    }
}

/// Local numerical core only. A separately reviewed campaign/admission worker
/// must own its lifecycle; no executable or automatic deployment is added here.
pub struct Session {
    plan: Plan,
    calendar: Calendar,
    log: TransactionLog<Transaction>,
    state: State,
    clock: fn() -> i64,
}
#[derive(Debug, Serialize)]
pub struct Status {
    pub date: NaiveDate,
    pub committed_transactions: u64,
    pub observed_model_bars: usize,
    pub quality: Quality,
    pub finalized: bool,
    pub oi_input_valid: bool,
    pub oi_allows_new_bo: bool,
    pub oi_status: String,
    pub operational_clean_proven: bool,
    pub order_emission_allowed: bool,
    pub operational_admission_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_audit: Option<SessionInputAudit>,
}
impl Session {
    pub fn status(&self) -> Status {
        Status {
            date: self.plan.date,
            committed_transactions: self.log.count(),
            observed_model_bars: self.state.next_slot,
            quality: self.state.quality.clone(),
            finalized: self.state.finalized,
            oi_input_valid: self.state.oi_valid,
            oi_allows_new_bo: self.state.oi_allows,
            oi_status: self.state.oi_status.clone(),
            operational_clean_proven: false,
            order_emission_allowed: false,
            operational_admission_required: true,
            input_audit: self.state.input_audit.clone(),
        }
    }
    pub fn create(root: &Path, plan: Plan) -> Result<Self> {
        Self::create_with_clock(root, plan, || Utc::now().timestamp())
    }
    fn create_with_clock(root: &Path, plan: Plan, clock: fn() -> i64) -> Result<Self> {
        let calendar = plan.validate()?;
        ensure!(
            clock() < calendar.bounds_utc(plan.date).unwrap().0,
            "create V1 component session before cutoff"
        );
        let log = TransactionLog::create(root, &json!({"version":VERSION,"plan":plan}))?;
        Ok(Self {
            plan,
            calendar,
            log,
            state: State::default(),
            clock,
        })
    }
    pub fn open(root: &Path, plan: Plan, source: &Adapter) -> Result<Self> {
        Self::open_with_clock(root, plan, source, || Utc::now().timestamp())
    }
    fn open_with_clock(
        root: &Path,
        plan: Plan,
        source: &Adapter,
        clock: fn() -> i64,
    ) -> Result<Self> {
        let calendar = plan.validate()?;
        ensure!(
            hash(source.plan())? == hash(&plan.reader)?,
            "V1 component source changed"
        );
        let (log, txs) =
            TransactionLog::<Transaction>::open(root, &json!({"version":VERSION,"plan":plan}))?;
        let mut result = Self {
            plan,
            calendar,
            log,
            state: State::default(),
            clock,
        };
        let cache = source.pair_cache()?;
        for tx in txs {
            ensure!(tx.at_utc <= clock(), "future V1 component transaction");
            let output = result.state.apply(
                &result.plan,
                &result.calendar,
                source,
                &cache,
                &tx.operation,
                (tx.at_utc, tx.index),
            )?;
            ensure!(
                output == tx.output && result.state.checkpoints()? == tx.checkpoints,
                "V1 component original-prefix/checkpoint replay differs"
            );
        }
        Ok(result)
    }
    fn commit(&mut self, source: &Adapter, cache: &InputCache, op: Operation) -> Result<Output> {
        self.log.healthy()?;
        let mut staged = self.state.clone();
        let result = (|| {
            let at = (self.clock)();
            let output = staged.apply(
                &self.plan,
                &self.calendar,
                source,
                cache,
                &op,
                (at, self.log.count() + 1),
            )?;
            self.log.append(&Transaction {
                index: self.log.count() + 1,
                previous_sha256: self.log.head().into(),
                at_utc: at,
                operation: op,
                output: output.clone(),
                checkpoints: staged.checkpoints()?,
            })?;
            Ok(output)
        })();
        match result {
            Ok(output) => {
                self.state = staged;
                Ok(output)
            }
            Err(error) => Err(self.log.fail(error)),
        }
    }
    /// Requires a fresh verified post-cutoff poll. OI is captured exactly once.
    pub fn freeze(&mut self, source: &mut Adapter, oi_root: Option<&Path>) -> Result<Output> {
        self.log.healthy()?;
        ensure!(
            self.state.quality == Quality::Waiting,
            "V1 component already frozen"
        );
        let now = (self.clock)();
        let cutoff = self.calendar.bounds_utc(self.plan.date).unwrap().0;
        ensure!(
            cutoff <= now && now < cutoff + 600,
            "V1 component freeze window closed"
        );
        let barrier = source.pair_cutoff(cutoff, now)?;
        let cache = source.pair_cache()?;
        let read = source
            .pair_read(&cache, now)?
            .context("V1 component source not ready")?;
        let oi = OiDecision::capture(&self.plan, &self.calendar, oi_root);
        self.commit(
            source,
            &cache,
            Operation::Freeze {
                read,
                barrier,
                oi,
                dependency_mask: DependencyMask::CanonicalSourceIdsV1,
            },
        )
    }
    /// Transport PAUSE is recoverable; a missed numerical deadline marks only
    /// this session incomplete. It never grants stale bars forward provenance.
    pub fn tick(&mut self, source: &Adapter) -> Result<Option<Output>> {
        self.log.healthy()?;
        if self.state.finalized {
            return Ok(None);
        }
        let now = (self.clock)();
        let (cutoff, close) = self.calendar.bounds_utc(self.plan.date).unwrap();
        let cache = source.pair_cache()?;
        let view = source.ledger_view(&cache)?;
        let read = source.pair_read(&cache, now)?;
        let op = if self.state.quality == Quality::Waiting {
            if now < cutoff + 600 {
                return Ok(None);
            }
            Operation::Incomplete {
                view,
                reason: "freeze_deadline".into(),
            }
        } else if now > close + self.plan.reader.max_terminal_model_lateness_seconds
            || now >= close
                && self.state.next_slot == self.calendar.expected_labels_utc(self.plan.date).len()
                && source.timely_terminal_at(self.plan.date, view.source_transaction)
        {
            Operation::Finalize { view, read }
        } else if self.state.quality != Quality::Active {
            return Ok(None);
        } else if let Some(read) = read {
            let labels = self.calendar.expected_labels_utc(self.plan.date);
            let Some(&label) = labels.get(self.state.next_slot) else {
                return Ok(None);
            };
            let budget = if self.state.next_slot + 1 == labels.len() {
                self.plan.reader.max_terminal_model_lateness_seconds
            } else {
                i64::from(self.plan.max_execution_lag_seconds)
            };
            if now < label + 600
                || now <= label + 600 + budget
                    && !cache
                        .inputs
                        .iter()
                        .take(read.ledger.through_sequence as usize)
                        .any(|i| i.bar.close_time_utc == label)
            {
                return Ok(None);
            }
            Operation::Observe { read }
        } else {
            let label = self
                .calendar
                .expected_labels_utc(self.plan.date)
                .get(self.state.next_slot)
                .copied()
                .unwrap_or(close);
            if now <= label + 600 + i64::from(self.plan.max_execution_lag_seconds) {
                return Ok(None);
            }
            Operation::Incomplete {
                view,
                reason: "source_not_ready".into(),
            }
        };
        self.commit(source, &cache, op).map(Some)
    }
    pub fn committed_output(&self, index: u64) -> Result<Output> {
        Ok(self.log.read(index)?.output)
    }
}

#[cfg(test)]
mod tests;
