//! Prospective USD-only branch admission. Shared input ownership is unchanged.
use super::*;
use crate::gateway_v1_shadow::{AcceptedInput, InputContinuity};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BranchEconomics {
    pub mr_rounds: usize,
    pub bo_rounds: usize,
    pub entry_events: usize,
    pub exit_events: usize,
    pub terminal_suppressions: usize,
    pub gross_points: f64,
    pub gross_rub: f64,
    pub fees_rub: f64,
    pub net_rub: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BranchOutput {
    pub arm: usize,
    pub policy: Policy,
    pub admitted: bool,
    pub quality: SessionQuality,
    pub observed_model_bars: usize,
    pub terminal_proof_known: bool,
    pub trace: Option<Value>,
    pub frozen_if_not_admitted: Option<Frozen>,
    pub economics: Option<BranchEconomics>,
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_audit: Option<RevisionAudit>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BranchCounters {
    pub session_attempts: usize,
    pub admitted_sessions: usize,
    pub not_admitted_sessions: usize,
    pub incomplete_sessions: usize,
    pub clean_sessions: usize,
    pub forward_only_clean_sessions: usize,
    pub timely_recovered_clean_sessions: usize,
    pub legacy_paired_attempts: usize,
    pub independent_attempts: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BranchStatus {
    pub arm: usize,
    pub policy: Policy,
    pub admitted: bool,
    pub quality: SessionQuality,
    pub observed_model_bars: usize,
    pub terminal_proof_known: bool,
    pub input_audit: Option<SessionInputAudit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_audit: Option<RevisionAudit>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BranchRevisionFlag {
    pub id: String,
    pub date: NaiveDate,
    pub arm: usize,
    pub class: String,
    pub audit_sha256: String,
    pub label_utc: i64,
    pub original_received_at_utc: i64,
    pub source_transaction: u64,
    pub changed_fields: u8,
    pub canonical_rewrite: bool,
    pub economic_rewrite: bool,
}

#[derive(Clone)]
struct Branch {
    frozen: Frozen,
    selected: BTreeMap<i64, u8>,
    session: Option<NumericalSession>,
    quality: SessionQuality,
    next_slot: usize,
    proof_known: bool,
    audit: Option<SessionInputAudit>,
    revision_audit: Option<RevisionAudit>,
}

#[derive(Clone)]
pub(super) struct IndependentDay {
    branches: [Branch; 2],
}

fn policy(arm: usize) -> Policy {
    if arm == 0 {
        Policy::WeekdayOnly
    } else {
        Policy::WeekendContextNoTrades
    }
}

pub(super) fn common_quality(branches: &[BranchOutput; 2]) -> SessionQuality {
    if branches.iter().all(|b| b.quality == SessionQuality::Clean) {
        SessionQuality::Clean
    } else if branches.iter().any(|b| b.quality == SessionQuality::Active) {
        SessionQuality::Active
    } else if branches
        .iter()
        .all(|b| matches!(b.quality, SessionQuality::NotAdmitted { .. }))
    {
        SessionQuality::NotAdmitted {
            reason: "all_branches_not_admitted".into(),
        }
    } else {
        SessionQuality::Incomplete {
            reason: "not_common_clean".into(),
            label: None,
        }
    }
}

fn selected(frozen: &Frozen, cache: &InputCache, offset: u64) -> Result<BTreeMap<i64, u8>> {
    let mut result = BTreeMap::new();
    for (previous, anchor) in [(true, &frozen.previous), (false, &frozen.previous2)] {
        let Some(anchor) = anchor else { continue };
        for &sequence in &anchor.source_sequences {
            let fields = if previous { 6 } else { 0 }
                | if Some(&sequence) == anchor.source_sequences.last() {
                    8
                } else {
                    0
                };
            if fields != 0 {
                *result
                    .entry(cache.input(sequence + offset)?.bar.close_time_utc)
                    .or_default() |= fields;
            }
        }
    }
    Ok(result)
}

fn economics(state: &Value) -> Result<BranchEconomics> {
    let model = &state["model"]["state"];
    let trades = model["trades"]
        .as_array()
        .context("USD independent trade shape")?;
    let events = model["events"]
        .as_array()
        .context("USD independent event shape")?;
    let sum = |field: &str| -> Result<f64> {
        trades
            .iter()
            .map(|t| t[field].as_f64().context("USD independent economic field"))
            .sum()
    };
    Ok(BranchEconomics {
        mr_rounds: trades.iter().filter(|t| t["component"] == "MR").count(),
        bo_rounds: trades.iter().filter(|t| t["component"] == "BO").count(),
        entry_events: events.iter().filter(|e| e["role"] == "entry").count(),
        exit_events: events.iter().filter(|e| e["role"] == "exit").count(),
        terminal_suppressions: events
            .iter()
            .filter(|e| e["role"] == "entry_suppressed_terminal")
            .count(),
        gross_points: sum("gross_points")?,
        gross_rub: sum("gross_rub")?,
        fees_rub: sum("fees_rub")?,
        net_rub: sum("net_rub")?,
    })
}

impl Branch {
    fn incomplete(&mut self, reason: &str, label: Option<i64>) {
        if self.quality == SessionQuality::Active {
            self.quality = SessionQuality::Incomplete {
                reason: reason.into(),
                label,
            };
        }
    }
    fn output(&self, arm: usize) -> Result<BranchOutput> {
        let state = self
            .session
            .as_ref()
            .map(NumericalSession::state)
            .transpose()?;
        Ok(BranchOutput {
            arm,
            policy: policy(arm),
            admitted: self.session.is_some(),
            quality: self.quality.clone(),
            observed_model_bars: self.next_slot,
            terminal_proof_known: self.proof_known,
            trace: state.as_ref().map(trace).transpose()?,
            frozen_if_not_admitted: state.is_none().then(|| self.frozen.clone()),
            economics: state.as_ref().map(economics).transpose()?,
            input_audit: self.audit.clone(),
            revision_audit: self.revision_audit.clone(),
        })
    }
}

impl IndependentDay {
    pub(super) fn as_observed(&self) -> bool {
        self.branches.iter().all(|b| b.revision_audit.is_some())
    }
    pub(super) fn refresh_revision_audit(
        &mut self,
        adapter: &Adapter,
        source_tx: u64,
    ) -> Result<()> {
        for branch in &mut self.branches {
            if branch.revision_audit.is_some() {
                branch.revision_audit = Some(RevisionAudit::observed(
                    adapter,
                    &branch.selected,
                    source_tx,
                    false,
                )?);
            }
        }
        Ok(())
    }
    pub(super) fn statuses(&self) -> [BranchStatus; 2] {
        [0, 1].map(|arm| {
            let b = &self.branches[arm];
            BranchStatus {
                arm,
                policy: policy(arm),
                admitted: b.session.is_some(),
                quality: b.quality.clone(),
                observed_model_bars: b.next_slot,
                terminal_proof_known: b.proof_known,
                input_audit: b.audit.clone(),
                revision_audit: b.revision_audit.clone(),
            }
        })
    }
    pub(super) fn states(&self) -> Result<Option<[Value; 2]>> {
        match (&self.branches[0].session, &self.branches[1].session) {
            (Some(a), Some(b)) => Ok(Some([a.state()?, b.state()?])),
            _ => Ok(None),
        }
    }
    pub(super) fn outputs(&self) -> Result<[BranchOutput; 2]> {
        Ok([self.branches[0].output(0)?, self.branches[1].output(1)?])
    }
    pub(super) fn selected(&self) -> [BTreeMap<i64, u8>; 2] {
        [
            self.branches[0].selected.clone(),
            self.branches[1].selected.clone(),
        ]
    }
    pub(super) fn witness(&self) -> Result<Value> {
        let witnesses: Vec<_> = self
            .branches
            .iter()
            .map(|b| {
                let mut value = json!({"frozen":b.frozen,"selected":b.selected,"quality":b.quality,
                "next_slot":b.next_slot,"proof_known":b.proof_known,"input_audit":b.audit,
                "state":b.session.as_ref().map(NumericalSession::state).transpose()?});
                if let Some(audit) = &b.revision_audit {
                    value["revision_audit"] = serde_json::to_value(audit)?;
                }
                Ok::<_, anyhow::Error>(value)
            })
            .collect::<Result<_>>()?;
        Ok(json!(witnesses))
    }
    pub(super) fn running_quality(&self) -> SessionQuality {
        if self
            .branches
            .iter()
            .any(|b| b.quality == SessionQuality::Active)
        {
            SessionQuality::Active
        } else if self
            .branches
            .iter()
            .all(|b| matches!(b.quality, SessionQuality::NotAdmitted { .. }))
        {
            SessionQuality::NotAdmitted {
                reason: "all_branches_not_admitted".into(),
            }
        } else {
            SessionQuality::Incomplete {
                reason: "no_active_branches".into(),
                label: None,
            }
        }
    }
    pub(super) fn incomplete_all(&mut self, reason: &str, label: Option<i64>) {
        for branch in &mut self.branches {
            branch.incomplete(reason, label);
        }
    }
    pub(super) fn has_context_conflict(
        &self,
        adapter: &Adapter,
        source_tx: u64,
        cutoff: i64,
    ) -> Result<bool> {
        for branch in &self.branches {
            if branch.revision_audit.is_none()
                && branch.quality == SessionQuality::Active
                && !adapter
                    .revisions_at(&branch.selected, source_tx, cutoff)?
                    .is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(super) fn invalidate_context(
        &mut self,
        adapter: &Adapter,
        source_tx: u64,
        cutoff: i64,
    ) -> Result<bool> {
        let mut changed = false;
        for branch in &mut self.branches {
            if branch.revision_audit.is_none()
                && branch.quality == SessionQuality::Active
                && !adapter
                    .revisions_at(&branch.selected, source_tx, cutoff)?
                    .is_empty()
            {
                branch.incomplete("late_selected_context_revision", None);
                changed = true;
            }
        }
        Ok(changed)
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe(
        &mut self,
        plan: &PairPlan,
        adapter: &Adapter,
        date: NaiveDate,
        input: &AcceptedInput,
        read: &ReadWitness,
        bar: crate::BarEvent,
        at: i64,
        slot: usize,
    ) -> Result<Vec<ModelRecord>> {
        let mut records = vec![];
        for (arm, branch) in self.branches.iter_mut().enumerate() {
            if branch.quality != SessionQuality::Active {
                continue;
            }
            ensure!(
                branch.next_slot == slot,
                "USD independent branch skipped a slot"
            );
            let engine = branch
                .session
                .as_mut()
                .context("USD admitted branch missing engine")?;
            let before = engine.state()?;
            engine.observe(bar.clone(), at)?;
            let after = engine.state()?;
            for kind in ["events", "trades"] {
                let old = before["model"]["state"][kind]
                    .as_array()
                    .context("USD old branch records")?;
                let new = after["model"]["state"][kind]
                    .as_array()
                    .context("USD new branch records")?;
                ensure!(
                    new.starts_with(old),
                    "USD independent record history rewritten"
                );
                for (index, payload) in new.iter().enumerate().skip(old.len()) {
                    records.push(ModelRecord {
                        id: hash(&(plan.fingerprint()?, date, arm, kind, index))?,
                        arm,
                        kind: kind.into(),
                        payload: payload.clone(),
                    });
                }
            }
            if let Some(audit) = &mut branch.audit {
                audit.record(input, read, at)?;
            }
            if branch.revision_audit.is_some() {
                branch.revision_audit = Some(RevisionAudit::observed(
                    adapter,
                    &branch.selected,
                    read.ledger.source_transaction,
                    false,
                )?);
            }
            branch.next_slot += 1;
        }
        Ok(records)
    }
    pub(super) fn note_terminal_proof(&mut self) {
        for branch in &mut self.branches {
            if branch.quality == SessionQuality::Active && branch.next_slot == DAY_BARS {
                branch.proof_known = true;
            }
        }
    }
    pub(super) fn finalize(
        &self,
        adapter: &Adapter,
        source_tx: u64,
        cutoff: i64,
    ) -> Result<[BranchOutput; 2]> {
        let mut outputs = self.outputs()?;
        for (branch, output) in self.branches.iter().zip(&mut outputs) {
            if branch.quality != SessionQuality::Active {
                continue;
            }
            let conflict = branch.revision_audit.is_none()
                && !adapter
                    .revisions_at(&branch.selected, source_tx, cutoff)?
                    .is_empty();
            let complete = !conflict
                && branch.next_slot == DAY_BARS
                && branch.proof_known
                && adapter.timely_terminal_at(branch.frozen.session_date, source_tx)
                && branch
                    .session
                    .as_ref()
                    .is_some_and(|s| s.complete().is_ok());
            output.quality = if conflict {
                SessionQuality::Incomplete {
                    reason: "late_selected_context_revision".into(),
                    label: None,
                }
            } else if complete {
                SessionQuality::Clean
            } else {
                SessionQuality::Incomplete {
                    reason: "eod_not_proven_complete".into(),
                    label: None,
                }
            };
            if branch.revision_audit.is_some() {
                output.revision_audit = Some(RevisionAudit::observed(
                    adapter,
                    &branch.selected,
                    source_tx,
                    output.quality == SessionQuality::Clean,
                )?);
            }
        }
        Ok(outputs)
    }
}

pub(super) fn skipped_outputs(reason: &str) -> [BranchOutput; 2] {
    [0, 1].map(|arm| BranchOutput {
        arm,
        policy: policy(arm),
        admitted: false,
        quality: SessionQuality::NotAdmitted {
            reason: reason.into(),
        },
        observed_model_bars: 0,
        terminal_proof_known: false,
        trace: None,
        frozen_if_not_admitted: None,
        economics: None,
        input_audit: None,
        revision_audit: None,
    })
}

impl State {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn freeze_independent(
        &mut self,
        plan: &PairPlan,
        adapter: &Adapter,
        cache: &InputCache,
        date: NaiveDate,
        barrier: &ReceiptBarrier,
        read: &ReadWitness,
        at: i64,
        revision_policy: RevisionAdmissionPolicy,
    ) -> Result<()> {
        ensure!(
            matches!(&plan.model, Config::Usdrubf { settings } if settings.mr_horizon == 4),
            "Independent admission requires the frozen USD H4/W4 profile"
        );
        adapter.verify_read(cache, read, at)?;
        adapter.verify_pair_cutoff(barrier)?;
        let cutoff = plan.cutoff(date);
        ensure!(
            self.active.is_none()
                && date == self.next_day
                && plan.trading(date)
                && !self.completed(plan)
                && read.started >= cutoff
                && read.health_at >= cutoff
                && barrier.through_utc == cutoff
                && barrier.last_sequence == self.ingested
                && barrier.attested_at_utc <= at
                && !self.initial_bootstrap_late,
            "USD independent missing cutoff/admission witness"
        );
        let stores = self
            .stores
            .as_mut()
            .context("USD independent missing bootstrap")?;
        ensure!(
            stores[0].ingress_sha256()? == stores[1].ingress_sha256()?,
            "USD branch input prefixes differ"
        );
        let projection = Barrier {
            receipt_stream: stores[0].identity().receipt_stream.clone(),
            through_utc: cutoff,
            last_sequence: self.ingested - self.source_offset,
            ingress_sha256: stores[0].ingress_sha256()?,
            attested_at_utc: barrier.attested_at_utc,
        };
        let frozen = [
            stores[0].freeze(date, at, &projection)?,
            stores[1].freeze(date, at, &projection)?,
        ];
        let expected = plan.preceding_regulars(date)?;
        let current_regulars = frozen[0].previous.as_ref().map(|a| a.session_date)
            == Some(expected[0])
            && frozen[0].previous2.as_ref().map(|a| a.session_date) == Some(expected[1]);
        let mut branches = Vec::new();
        let mut union = BTreeMap::new();
        for (arm, frozen) in frozen.into_iter().enumerate() {
            let selected = selected(&frozen, cache, self.source_offset)?;
            for (&label, &fields) in &selected {
                *union.entry(label).or_default() |= fields;
            }
            let ready = frozen.ready() && (arm != 0 || current_regulars);
            let conflict = !revision_policy.as_observed()
                && !adapter
                    .revisions_at(&selected, read.ledger.source_transaction, cutoff)?
                    .is_empty();
            let quality = if !ready {
                SessionQuality::NotAdmitted {
                    reason: if arm == 0 && !current_regulars {
                        "expected_regular_context_not_ready"
                    } else {
                        "anchors_not_ready"
                    }
                    .into(),
                }
            } else if conflict {
                SessionQuality::NotAdmitted {
                    reason: "selected_context_revision".into(),
                }
            } else {
                SessionQuality::Active
            };
            let session = if quality == SessionQuality::Active {
                Some(NumericalSession::new(
                    &stores[arm],
                    date,
                    plan.model.clone(),
                )?)
            } else {
                None
            };
            let revision_audit = if revision_policy.as_observed() {
                Some(RevisionAudit::observed(
                    adapter,
                    &selected,
                    read.ledger.source_transaction,
                    false,
                )?)
            } else {
                None
            };
            branches.push(Branch {
                frozen,
                selected,
                session,
                quality,
                next_slot: 0,
                proof_known: false,
                audit: SessionInputAudit::new(&plan.reader),
                revision_audit,
            });
        }
        let branches = IndependentDay {
            branches: branches
                .try_into()
                .map_err(|_| anyhow::anyhow!("USD branch count"))?,
        };
        self.active = Some(Day {
            date,
            sessions: None,
            next_slot: 0,
            quality: branches.running_quality(),
            selected: union,
            proof_known: false,
            input_audit: SessionInputAudit::new(&plan.reader),
            independent: Some(branches),
        });
        Ok(())
    }

    pub(super) fn branch_counters(&self) -> Option<[BranchCounters; 2]> {
        if self.independent_contexts.is_empty()
            && !self.summaries.values().any(|s| s.branches.is_some())
            && self.active.as_ref().is_none_or(|d| d.independent.is_none())
        {
            return None;
        }
        Some([0, 1].map(|arm| {
            let mut result = BranchCounters::default();
            for day in self.summaries.values() {
                result.session_attempts += 1;
                let (quality, admitted, audit) = if let Some(branches) = &day.branches {
                    result.independent_attempts += 1;
                    let b = &branches[arm];
                    (&b.quality, b.admitted, b.input_audit.as_ref())
                } else {
                    result.legacy_paired_attempts += 1;
                    (&day.quality, day.traces.is_some(), day.input_audit.as_ref())
                };
                result.admitted_sessions += usize::from(admitted);
                match quality {
                    SessionQuality::NotAdmitted { .. } => result.not_admitted_sessions += 1,
                    SessionQuality::Incomplete { .. } => result.incomplete_sessions += 1,
                    SessionQuality::Clean => {
                        result.clean_sessions += 1;
                        if audit.is_some_and(|a| a.continuity == InputContinuity::TimelyRecovered) {
                            result.timely_recovered_clean_sessions += 1;
                        } else {
                            result.forward_only_clean_sessions += 1;
                        }
                    }
                    SessionQuality::Active => {}
                }
            }
            result
        }))
    }

    pub(super) fn revision_flags(
        &self,
        plan: &PairPlan,
        adapter: &Adapter,
        view: &LedgerView,
    ) -> Result<Vec<BranchRevisionFlag>> {
        let mut contexts = self.independent_contexts.clone();
        if let Some(day) = &self.active {
            if let Some(branches) = &day.independent {
                contexts.insert(day.date, branches.selected());
            }
        }
        let mut result = vec![];
        for (date, masks) in contexts {
            for (arm, mask) in masks.iter().enumerate() {
                for revision in adapter.component_revisions(mask, view.source_transaction)? {
                    let id = hash(&(plan.fingerprint()?, date, arm, &revision.audit_sha256))?;
                    if self.independent_flags.contains_key(&id) {
                        continue;
                    }
                    result.push(BranchRevisionFlag {
                        id,
                        date,
                        arm,
                        class: if revision.received_at_utc < plan.cutoff(date) {
                            "pre_cutoff_consumed_revision"
                        } else {
                            "post_cutoff_consumed_revision"
                        }
                        .into(),
                        audit_sha256: revision.audit_sha256,
                        label_utc: revision.label_utc,
                        original_received_at_utc: revision.received_at_utc,
                        source_transaction: revision.source_transaction,
                        changed_fields: revision.changed_fields,
                        canonical_rewrite: false,
                        economic_rewrite: false,
                    });
                }
            }
        }
        result.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(result)
    }

    pub(super) fn uses_as_observed(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|d| d.independent.as_ref())
            .is_some_and(IndependentDay::as_observed)
            || self.summaries.values().any(|d| {
                d.branches
                    .as_ref()
                    .is_some_and(|b| b.iter().any(|b| b.revision_audit.is_some()))
            })
    }

    pub(super) fn revision_analytics(&self) -> Option<RevisionAnalytics> {
        if !self.uses_as_observed() {
            return None;
        }
        let mut result = RevisionAnalytics::new();
        for (date, summary) in &self.summaries {
            let Some(branches) = summary
                .branches
                .as_ref()
                .filter(|b| b.iter().any(|b| b.revision_audit.is_some()))
            else {
                result.historical_strict_or_unfrozen_sessions += 1;
                continue;
            };
            let mut revised = false;
            for b in branches {
                let affected = b
                    .revision_audit
                    .as_ref()
                    .is_some_and(|a| a.selected_context_revision_count > 0)
                    || self
                        .independent_flags
                        .values()
                        .any(|f| f.date == *date && f.arm == b.arm);
                revised |= affected;
                let arm = result.arms.entry(format!("{:?}", b.policy)).or_default();
                arm.record(*date, b.quality == SessionQuality::Clean, affected);
                if let Some(economics) = &b.economics {
                    arm.record_net_x1_rub(
                        b.quality == SessionQuality::Clean,
                        affected,
                        economics.net_rub,
                    );
                }
            }
            result
                .price_common
                .record(*date, summary.quality == SessionQuality::Clean, revised);
        }
        Some(result)
    }
}
