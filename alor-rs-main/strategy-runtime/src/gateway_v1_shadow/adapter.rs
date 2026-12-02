use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use anyhow::{ensure, Context, Result};
use chrono::{Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    contract::{self, BarEnvelope, Outcome, TerminalStatus},
    hash,
    input_admission::OrdinaryRecovery,
    local, Binding, GatewayBar, InputAdmissionPolicy, StreamRow,
};
use crate::{
    ri_context::{
        ingress::{IngressIdentity, RiIngressJournal},
        runner::storage::{self, LogRecord, TransactionLog},
    },
    BarEvent, DataOrigin,
};

const VERSION: &str = "gateway_v1_shadow_reader_r0";
#[path = "component_inputs.rs"]
pub(super) mod component_inputs;
#[path = "pair_inputs.rs"]
pub(super) mod pair_inputs;
pub(crate) const MAX_BARS: usize = 4096;
pub(crate) const MAX_AUDITS: usize = 2048;
pub(crate) const MAX_OUTCOMES: usize = 4096;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReaderPlan {
    pub generation: String,
    pub binding: Binding,
    pub first_label_utc: i64,
    pub first_prospective_session: NaiveDate,
    pub excluded_dates: BTreeSet<NaiveDate>,
    pub max_health_age_seconds: i64,
    pub max_queue_age_seconds: i64,
    pub max_ordinary_model_lateness_seconds: i64,
    pub max_terminal_model_lateness_seconds: i64,
    #[serde(default, skip_serializing_if = "InputAdmissionPolicy::is_default")]
    pub input_admission_policy: InputAdmissionPolicy,
}
impl ReaderPlan {
    pub fn validate(&self) -> Result<()> {
        self.binding.validate()?;
        local(self.first_label_utc)?;
        ensure!(
            !self.generation.is_empty()
                && self.generation.len() <= 128
                && self
                    .generation
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && self.first_label_utc > 0
                && self.first_label_utc % 600 == 0
                && self.first_label_utc.checked_mul(1000).is_some()
                && self.excluded_dates.len() <= 256
                && (1..=45).contains(&self.max_health_age_seconds)
                && (1..=120).contains(&self.max_queue_age_seconds)
                && (1..=360).contains(&self.max_ordinary_model_lateness_seconds)
                && (1..=120).contains(&self.max_terminal_model_lateness_seconds),
            "V1 reader plan/budgets"
        );
        Ok(())
    }
    fn ingress(&self) -> IngressIdentity {
        IngressIdentity {
            generation: self.generation.clone(),
            symbol: self.binding.symbol.clone(),
            source_stream: self.binding.bars_key(),
            receipt_stream: format!("v1.accepted.{}", self.generation),
        }
    }
}

/// One atomic read-only Redis snapshot. Original source evidence is never
/// replaced by Redis IDs, collector wall time or inferred publication receipts.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub canary_identity: String,
    pub terminal_identity: String,
    pub coverage_identity: String,
    pub bars: Vec<StreamRow>,
    pub audits: Vec<StreamRow>,
    pub audit_index: Vec<String>,
    pub outcomes: Vec<StreamRow>,
    pub outcome_index: Vec<String>,
    pub health: Option<StreamRow>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", content = "reason", rename_all = "snake_case")]
pub enum SourceState {
    Ready,
    Paused(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct AcceptedInput {
    pub sequence: u64,
    pub source_id: String,
    pub raw_envelope_sha256: String,
    pub canonical_sha256: String,
    pub bar: GatewayBar,
    pub original_received_at_utc: i64,
    pub source_published_at_utc: i64,
    pub collector_received_at_utc: i64,
    pub collector_durable_at_utc: i64,
    pub forward_complete: bool,
    pub terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) ordinary_recovery: Option<OrdinaryRecovery>,
}
impl AcceptedInput {
    /// A numerical handoff candidate, NOT model admission or a broker intent.
    /// Frozen-session/context/source gates still belong to the model driver.
    pub fn numerical_candidate(&self, plan: &ReaderPlan) -> Option<BarEvent> {
        let date = local(self.bar.close_time_utc).ok()?.date();
        let budget = if self.terminal {
            plan.max_terminal_model_lateness_seconds
        } else {
            plan.max_ordinary_model_lateness_seconds
        };
        let recovered = plan.input_admission_policy == InputAdmissionPolicy::TimelyOrdinaryRecovery
            && !self.terminal
            && self.ordinary_recovery.is_some();
        if !(self.forward_complete || recovered)
            || date < plan.first_prospective_session
            || date.weekday().num_days_from_monday() >= 5
            || plan.excluded_dates.contains(&date)
            || !plan
                .binding
                .labels(date)
                .ok()?
                .contains(&self.bar.close_time_utc)
            || self.collector_received_at_utc - self.source_published_at_utc
                > plan.max_queue_age_seconds
            || self.collector_durable_at_utc - self.collector_received_at_utc
                > plan.max_queue_age_seconds
            || self.collector_durable_at_utc > self.bar.close_time_utc + 600 + budget
        {
            return None;
        }
        let mut bar = self.bar.model_bar();
        bar.origin = DataOrigin::Replay;
        Some(bar)
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "quality", rename_all = "snake_case")]
pub enum DayQuality {
    ExcludedDiagnostic,
    NonModelDay,
    Diagnostic,
    AwaitingEod,
    Incomplete { missing_labels: Vec<i64> },
    AwaitingTerminalFact,
    TerminalNotTimely,
    InputNotProspective,
    CompleteInputCandidate,
}
#[derive(Debug, Serialize)]
pub struct ReaderStatus {
    pub generation: String,
    pub state: SourceState,
    pub accepted_bars: usize,
    pub revision_facts: usize,
    pub terminal_facts: usize,
    pub last_label_utc: Option<i64>,
    pub committed_transactions: u64,
    pub transaction_bytes: u64,
    pub order_emission_allowed: bool,
    pub model_admitted: bool,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Header {
    version: String,
    plan: ReaderPlan,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transaction {
    index: u64,
    previous_sha256: String,
    observed_at_utc: i64,
    bars: Vec<StreamRow>,
    audits: Vec<StreamRow>,
    outcomes: Vec<StreamRow>,
    source_state: SourceState,
    source_instance: Option<String>,
}
impl LogRecord for Transaction {
    fn index(&self) -> u64 {
        self.index
    }
    fn previous_sha256(&self) -> &str {
        &self.previous_sha256
    }
}
#[derive(Clone, Default)]
struct State {
    bars: BTreeMap<i64, (StreamRow, BarEnvelope)>,
    audits: BTreeMap<String, StreamRow>,
    outcomes: BTreeMap<String, (StreamRow, Outcome)>,
    last_state: Option<SourceState>,
    source_instance: Option<String>,
    last_clock: Option<i64>,
    bar_transactions: BTreeMap<i64, u64>,
    audit_transactions: BTreeMap<String, u64>,
    outcome_transactions: BTreeMap<String, u64>,
}
impl State {
    fn apply(&mut self, plan: &ReaderPlan, tx: &Transaction) -> Result<()> {
        ensure!(
            self.last_clock.is_none_or(|n| tx.observed_at_utc >= n),
            "V1 reader clock regression"
        );
        for row in &tx.bars {
            let e = BarEnvelope::parse(&plan.binding, row, tx.observed_at_utc)?;
            let label = e.payload.close_time_utc;
            ensure!(
                label >= plan.first_label_utc
                    && self
                        .bars
                        .last_key_value()
                        .is_none_or(|(old, _)| *old < label),
                "V1 non-advancing canonical input"
            );
            self.bars.insert(label, (row.clone(), e));
            self.bar_transactions.insert(label, tx.index);
        }
        for row in &tx.audits {
            let id = contract::audit_hash(&plan.binding, row, tx.observed_at_utc)?;
            self.audit_transactions.insert(id.clone(), tx.index);
            let audit: Value = serde_json::from_str(&row.payload)?;
            let original: Option<GatewayBar> = serde_json::from_value(audit["original"].clone())?;
            if let Some(original) = original {
                if let Some((_, accepted)) = self.bars.get(&original.close_time_utc) {
                    ensure!(
                        original == accepted.payload,
                        "V1 audit/canonical original mismatch"
                    );
                }
            }
            ensure!(
                self.audits.insert(id, row.clone()).is_none(),
                "V1 repeated audit fact"
            );
        }
        for row in &tx.outcomes {
            let f = Outcome::parse(&plan.binding, row, tx.observed_at_utc)?;
            self.outcome_transactions.insert(hash(&f)?, tx.index);
            if f.canonical_observed && f.label >= plan.first_label_utc {
                let (_, bar) = self
                    .bars
                    .get(&f.label)
                    .context("V1 terminal canonical input absent")?;
                ensure!(
                    f.canonical_sha256.as_ref() == Some(&bar.canonical_hash()?),
                    "V1 outcome/canonical hash mismatch"
                );
            }
            for (_, old) in self
                .outcomes
                .values()
                .filter(|(_, old)| old.session_date == f.session_date)
            {
                ensure!(
                    !old.canonical_observed
                        || !f.canonical_observed
                        || old.canonical_sha256 == f.canonical_sha256,
                    "V1 conflicting terminal facts"
                );
            }
            ensure!(
                self.outcomes.insert(hash(&f)?, (row.clone(), f)).is_none(),
                "V1 repeated terminal fact"
            );
        }
        ensure!(
            self.bars.len() <= 12000
                && self.audits.len() <= MAX_AUDITS
                && self.outcomes.len() <= MAX_OUTCOMES,
            "V1 generation capacity; explicit rotation required"
        );
        self.last_clock = Some(tx.observed_at_utc);
        self.last_state = Some(tx.source_state.clone());
        self.source_instance.clone_from(&tx.source_instance);
        Ok(())
    }
}

pub struct Adapter {
    plan: ReaderPlan,
    log: TransactionLog<Transaction>,
    journal: RiIngressJournal,
    data: State,
    current_state: SourceState,
    clock: fn() -> i64,
    last_read: Option<pair_inputs::ReadCheckpoint>,
}
impl Adapter {
    pub fn create(root: &Path, plan: ReaderPlan) -> Result<Self> {
        Self::create_with_clock(root, plan, || Utc::now().timestamp())
    }
    pub(crate) fn create_with_clock(
        root: &Path,
        plan: ReaderPlan,
        clock: fn() -> i64,
    ) -> Result<Self> {
        plan.validate()?;
        ensure!(
            root.is_absolute()
                && root.parent().context("V1 reader parent")?.canonicalize()?
                    == root.parent().unwrap(),
            "V1 reader requires canonical absolute parent"
        );
        fs::create_dir(root).context("V1 reader generation must be NEW")?;
        storage::sync_parent(root)?;
        let log = TransactionLog::create(
            &root.join("source"),
            &Header {
                version: VERSION.into(),
                plan: plan.clone(),
            },
        )?;
        let journal =
            RiIngressJournal::create_with_clock(&root.join("accepted"), plan.ingress(), clock)?;
        Ok(Self {
            plan,
            log,
            journal,
            data: State::default(),
            current_state: SourceState::Paused("awaiting_poll".into()),
            clock,
            last_read: None,
        })
    }
    pub fn open(root: &Path, plan: ReaderPlan) -> Result<Self> {
        Self::open_with_clock(root, plan, || Utc::now().timestamp())
    }
    pub(crate) fn open_with_clock(
        root: &Path,
        plan: ReaderPlan,
        clock: fn() -> i64,
    ) -> Result<Self> {
        plan.validate()?;
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "V1 reader canonical root"
        );
        let names: BTreeSet<_> = fs::read_dir(root)?
            .map(|e| Ok(e?.file_name()))
            .collect::<Result<_>>()?;
        ensure!(
            names
                == ["source", "accepted"]
                    .map(std::ffi::OsString::from)
                    .into_iter()
                    .collect(),
            "V1 unknown generation files"
        );
        let (log, records) = TransactionLog::<Transaction>::open(
            &root.join("source"),
            &Header {
                version: VERSION.into(),
                plan: plan.clone(),
            },
        )?;
        let journal =
            RiIngressJournal::open_with_clock(&root.join("accepted"), &plan.ingress(), clock)?;
        let mut data = State::default();
        for tx in records {
            data.apply(&plan, &tx)?;
        }
        ensure!(
            data.last_clock.is_none_or(|t| t <= clock()),
            "V1 restart clock regression"
        );
        let mut result = Self {
            plan,
            log,
            journal,
            data,
            current_state: SourceState::Paused("awaiting_prefix_revalidation".into()),
            clock,
            last_read: None,
        };
        // A crash between the source HEAD and accepted-input fsync never gets a
        // backdated receipt: append() samples the current clock for missing rows.
        result.reconcile()?;
        Ok(result)
    }
    pub fn plan(&self) -> &ReaderPlan {
        &self.plan
    }
    pub fn status(&self) -> ReaderStatus {
        ReaderStatus {
            generation: self.plan.generation.clone(),
            state: self.current_state.clone(),
            accepted_bars: self.data.bars.len(),
            revision_facts: self.data.audits.len(),
            terminal_facts: self.data.outcomes.len(),
            last_label_utc: self.data.bars.last_key_value().map(|(l, _)| *l),
            committed_transactions: self.log.count(),
            transaction_bytes: self.log.bytes(),
            order_emission_allowed: false,
            model_admitted: false,
        }
    }
    pub fn transport_pause(&mut self) {
        self.last_read = None;
        self.current_state = SourceState::Paused("transport_unavailable".into());
    }
    pub(crate) fn integrity_hold(&mut self, error: anyhow::Error) -> anyhow::Error {
        self.last_read = None;
        self.current_state = SourceState::Paused("integrity_hold".into());
        self.log.fail(error)
    }
    fn reconcile(&mut self) -> Result<()> {
        let old = self
            .journal
            .identified_input_prefix(self.journal.last_sequence())?;
        ensure!(
            old.len() <= self.data.bars.len(),
            "V1 accepted input exceeds verified source WAL"
        );
        for ((id, input), (row, bar)) in old.iter().zip(self.data.bars.values()) {
            ensure!(
                id == &row.id && input.bar == bar.payload.model_bar(),
                "V1 accepted/source WAL mismatch"
            );
        }
        for (row, bar) in self.data.bars.values().skip(old.len()) {
            let receipt = self
                .journal
                .append(&row.id, &serde_json::to_string(&bar.payload.model_bar())?)?;
            receipt.input?;
        }
        Ok(())
    }
    pub fn accept(&mut self, snapshot: Snapshot) -> Result<ReaderStatus> {
        self.accept_started(snapshot, (self.clock)())
    }
    pub(crate) fn read_clock(&self) -> i64 {
        (self.clock)()
    }
    pub(crate) fn accept_started(
        &mut self,
        snapshot: Snapshot,
        started: i64,
    ) -> Result<ReaderStatus> {
        self.log.healthy()?;
        self.last_read = None;
        ensure!(started <= (self.clock)(), "V1 future read start");
        let health_at = snapshot
            .health
            .as_ref()
            .and_then(|r| serde_json::from_str::<Value>(&r.payload).ok())
            .and_then(|v| v["ts_utc"].as_i64());
        let result = self.prepare(snapshot);
        match result {
            Ok((next, tx)) => {
                if let Some(tx) = tx {
                    self.log.append(&tx).map_err(|e| self.log.fail(e))?;
                    self.data = next;
                    self.reconcile().map_err(|e| self.log.fail(e))?;
                }
                self.current_state = self
                    .data
                    .last_state
                    .clone()
                    .unwrap_or_else(|| SourceState::Paused("awaiting_poll".into()));
                self.last_read = Some(pair_inputs::ReadCheckpoint {
                    started,
                    completed: (self.clock)(),
                    health_at,
                });
                Ok(self.status())
            }
            Err(error) => {
                self.current_state = SourceState::Paused("integrity_hold".into());
                Err(self.log.fail(error))
            }
        }
    }
    fn prepare(&self, snapshot: Snapshot) -> Result<(State, Option<Transaction>)> {
        let now = (self.clock)();
        ensure!(
            self.data.last_clock.is_none_or(|t| now >= t),
            "V1 reader clock regression"
        );
        ensure!(
            snapshot.bars.len() <= MAX_BARS
                && snapshot.audits.len() <= MAX_AUDITS
                && snapshot.outcomes.len() <= MAX_OUTCOMES,
            "V1 snapshot row budget"
        );
        self.plan.binding.verify_pins(
            &snapshot.canary_identity,
            &snapshot.terminal_identity,
            &snapshot.coverage_identity,
        )?;
        let mut bars = vec![];
        let mut last = None;
        let mut retained = BTreeSet::new();
        for row in snapshot.bars {
            let e = BarEnvelope::parse(&self.plan.binding, &row, now)?;
            let label = e.payload.close_time_utc;
            ensure!(
                label >= self.plan.first_label_utc && last.is_none_or(|l| label > l),
                "V1 snapshot order/boundary"
            );
            last = Some(label);
            retained.insert(label);
            if let Some((old, _)) = self.data.bars.get(&label) {
                ensure!(old == &row, "V1 canonical prefix changed");
            } else {
                ensure!(
                    self.data
                        .bars
                        .last_key_value()
                        .is_none_or(|(old, _)| label > *old),
                    "V1 insertion behind accepted prefix"
                );
                bars.push(row);
            }
        }
        if let Some((&cursor, _)) = self.data.bars.last_key_value() {
            ensure!(
                retained.contains(&cursor),
                "V1 resume cursor missing/trimmed"
            );
            let first = *retained.first().unwrap();
            ensure!(
                self.data
                    .bars
                    .range(first..=cursor)
                    .all(|(label, _)| retained.contains(label)),
                "V1 hole inside accepted prefix"
            );
        } else if let Some(first) = retained.first() {
            ensure!(
                *first == self.plan.first_label_utc,
                "V1 initial prefix boundary missing"
            );
        }
        let mut audits = vec![];
        let mut audit_ids = BTreeSet::new();
        check_row_order(&snapshot.audits)?;
        for row in snapshot.audits {
            let id = contract::audit_hash(&self.plan.binding, &row, now)?;
            ensure!(audit_ids.insert(id.clone()), "V1 duplicate audit index");
            if let Some(old) = self.data.audits.get(&id) {
                ensure!(old == &row, "V1 audit rewritten");
            } else {
                audits.push(row);
            }
        }
        contract::check_index(&snapshot.audit_index, &audit_ids)?;
        ensure!(
            self.data.audits.keys().all(|id| audit_ids.contains(id)),
            "V1 audit history disappeared"
        );
        let mut outcomes = vec![];
        let mut outcome_ids = BTreeSet::new();
        check_row_order(&snapshot.outcomes)?;
        for row in snapshot.outcomes {
            let id = hash(&Outcome::parse(&self.plan.binding, &row, now)?)?;
            ensure!(
                outcome_ids.insert(id.clone()),
                "V1 duplicate terminal index"
            );
            if let Some((old, _)) = self.data.outcomes.get(&id) {
                ensure!(old == &row, "V1 outcome rewritten");
            } else {
                outcomes.push(row);
            }
        }
        contract::check_index(&snapshot.outcome_index, &outcome_ids)?;
        ensure!(
            self.data.outcomes.keys().all(|id| outcome_ids.contains(id)),
            "V1 terminal history disappeared"
        );
        let (mut source_state, source_instance) = self.health(snapshot.health, now)?;
        if self.data.bars.is_empty() && bars.is_empty() {
            source_state = SourceState::Paused("awaiting_initial_prefix".into());
        }
        if bars.is_empty()
            && audits.is_empty()
            && outcomes.is_empty()
            && self.data.last_state.as_ref() == Some(&source_state)
            && self.data.source_instance == source_instance
        {
            return Ok((self.data.clone(), None));
        }
        let tx = Transaction {
            index: self.log.count() + 1,
            previous_sha256: self.log.head().into(),
            observed_at_utc: now,
            bars,
            audits,
            outcomes,
            source_state,
            source_instance,
        };
        let mut next = self.data.clone();
        next.apply(&self.plan, &tx)?;
        Ok((next, Some(tx)))
    }
    fn health(&self, row: Option<StreamRow>, now: i64) -> Result<(SourceState, Option<String>)> {
        let paused =
            |reason: &str, id: Option<String>| Ok((SourceState::Paused(reason.into()), id));
        let Some(row) = row else {
            return paused("health_missing", None);
        };
        row.validate_size()?;
        let e: Value = serde_json::from_str(&row.payload)?;
        ensure!(
            e["schema_version"] == 1
                && e["msg_type"] == "health"
                && e["source"] == self.plan.binding.publisher,
            "V1 health identity"
        );
        let ts = e["ts_utc"].as_i64().context("V1 health clock absent")?;
        ensure!(ts <= now, "V1 future health");
        let h = &e["payload"];
        let id = h["gateway_instance_id"].as_str().map(str::to_string);
        ensure!(
            id.as_ref()
                .is_some_and(|id| !id.is_empty() && id.len() <= 128),
            "V1 health instance absent"
        );
        let v = &h["gateway_v1"];
        ensure!(
            v["publication_failed"].as_bool() == Some(false),
            "V1 publication integrity hold"
        );
        if now - ts > self.plan.max_health_age_seconds {
            return paused("health_stale", id);
        }
        if h["ws_connected"] != true {
            return paused("ws_disconnected", id);
        }
        let desired = h["desired_subscriptions_count"]
            .as_u64()
            .context("V1 subscription count absent")?;
        if desired == 0 || h["active_subscriptions_count"].as_u64() != Some(desired) {
            return paused("subscriptions_not_acked", id);
        }
        if v["md_recovery_complete"] != true
            || v["recovery_range_truncated"] != false
            || v["missing_required_count"].as_u64() != Some(0)
        {
            return paused("md_recovery_incomplete", id);
        }
        Ok((SourceState::Ready, id))
    }
    pub fn inputs(&self) -> Result<Vec<AcceptedInput>> {
        self.log.healthy()?;
        let receipts = self
            .journal
            .identified_input_prefix(self.journal.last_sequence())?;
        ensure!(
            receipts.len() == self.data.bars.len(),
            "V1 uncommitted accepted inputs"
        );
        receipts
            .into_iter()
            .zip(self.data.bars.values())
            .map(|((id, input), (row, e))| {
                let o = &e.gateway_evidence.observation;
                Ok(AcceptedInput {
                    sequence: input.sequence,
                    source_id: id,
                    raw_envelope_sha256: super::bytes_hash(row.payload.as_bytes()),
                    canonical_sha256: e.canonical_hash()?,
                    bar: e.payload.clone(),
                    original_received_at_utc: o.receipt.received_at_utc,
                    source_published_at_utc: e.ts_utc,
                    collector_received_at_utc: input.received_at_utc.context("V1 local receipt")?,
                    collector_durable_at_utc: input.durable_at_utc.context("V1 local commit")?,
                    forward_complete: e.payload.origin == DataOrigin::Live
                        && o.recovery
                            .complete_for(&o.receipt, e.payload.close_time_utc)
                        && (!o.terminal || o.forward_terminal),
                    terminal: o.terminal,
                    ordinary_recovery: (self.plan.input_admission_policy
                        == InputAdmissionPolicy::TimelyOrdinaryRecovery
                        && !o.terminal
                        && e.payload.origin == DataOrigin::HistoryGap
                        && o.receipt.provenance == "recovery"
                        && o.collection_quality == "complete"
                        && o.recovery
                            .complete_for(&o.receipt, e.payload.close_time_utc))
                    .then_some(OrdinaryRecovery {
                        subscription_epoch: o.receipt.subscription.epoch,
                        subscription_generation: o.receipt.subscription.generation,
                    }),
                })
            })
            .collect()
    }
    /// Audit never rewrites accepted inputs. The future model driver supplies
    /// its selected anchor labels and actual consumed OHLCV bit mask explicitly.
    pub fn context_revision_conflicts(
        &self,
        labels: &BTreeSet<i64>,
        fields: u8,
    ) -> Result<Vec<i64>> {
        ensure!(
            (1..=31).contains(&fields),
            "V1 consumed-field mask required"
        );
        let mut conflicts = BTreeSet::new();
        for row in self.data.audits.values() {
            let v: Value = serde_json::from_str(&row.payload)?;
            let label = v["label"].as_i64().context("V1 audit label")?;
            if !labels.contains(&label) {
                continue;
            }
            let changed = match &v["original"] {
                Value::Null => 31,
                old => {
                    let a: GatewayBar = serde_json::from_value(old.clone())?;
                    let b: GatewayBar = serde_json::from_value(v["observed"].clone())?;
                    [a.o != b.o, a.h != b.h, a.l != b.l, a.c != b.c, a.v != b.v]
                        .into_iter()
                        .enumerate()
                        .fold(0, |m, (n, c)| m | (u8::from(c) << n))
                }
            };
            if changed & fields != 0 {
                conflicts.insert(label);
            }
        }
        Ok(conflicts.into_iter().collect())
    }
    pub fn day_quality(&self, day: NaiveDate) -> Result<DayQuality> {
        self.log.healthy()?;
        if self.plan.excluded_dates.contains(&day) {
            return Ok(DayQuality::ExcludedDiagnostic);
        }
        if day.weekday().num_days_from_monday() >= 5 {
            return Ok(DayQuality::NonModelDay);
        }
        if day < self.plan.first_prospective_session {
            return Ok(DayQuality::Diagnostic);
        }
        let labels = self.plan.binding.labels(day)?;
        let Some(last) = labels.last() else {
            return Ok(DayQuality::NonModelDay);
        };
        if (self.clock)() < last + 600 + self.plan.binding.terminal.max_lateness_seconds {
            return Ok(DayQuality::AwaitingEod);
        }
        let missing: Vec<_> = labels
            .iter()
            .filter(|l| !self.data.bars.contains_key(l))
            .copied()
            .collect();
        if !missing.is_empty() {
            return Ok(DayQuality::Incomplete {
                missing_labels: missing,
            });
        }
        let rank = |s: &TerminalStatus| match s {
            TerminalStatus::Timely => 3,
            TerminalStatus::Late => 2,
            TerminalStatus::Unknown => 1,
            TerminalStatus::Missing => 0,
        };
        let fact = self
            .data
            .outcomes
            .values()
            .map(|(_, f)| f)
            .filter(|f| f.session_date == day)
            .max_by_key(|f| (rank(&f.status), f.observed_at_utc));
        let Some(fact) = fact else {
            return Ok(DayQuality::AwaitingTerminalFact);
        };
        if fact.status != TerminalStatus::Timely {
            return Ok(DayQuality::TerminalNotTimely);
        }
        let candidates: BTreeSet<_> = self
            .inputs()?
            .into_iter()
            .filter(|i| i.numerical_candidate(&self.plan).is_some())
            .map(|i| i.bar.close_time_utc)
            .collect();
        if !labels.iter().all(|l| candidates.contains(l)) {
            return Ok(DayQuality::InputNotProspective);
        }
        Ok(DayQuality::CompleteInputCandidate)
    }
}

fn check_row_order(rows: &[StreamRow]) -> Result<()> {
    let mut previous = None;
    for row in rows {
        let id = crate::ri_context::ingress::redis_source::stream_id(&row.id)?;
        ensure!(
            previous.is_none_or(|old| id > old),
            "V1 ledger stream order"
        );
        previous = Some(id);
    }
    Ok(())
}
