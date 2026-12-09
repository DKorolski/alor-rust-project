//! Payload/HEAD then durable-time seal. No outbox before its matching seal.
use super::*;

pub struct Driver {
    plan: Plan,
    calendar: Calendar,
    dates: Vec<NaiveDate>,
    log: TransactionLog<Transaction>,
    seals: TransactionLog<Seal>,
    state: State,
    clock: fn() -> i64,
    flag_scan_cache: Option<(usize, usize, Option<NaiveDate>)>,
    as_observed_future: bool,
}
impl Driver {
    pub fn enable_as_observed_revision_audit(&mut self) {
        self.as_observed_future = true;
    }
    #[cfg(test)]
    pub(super) fn qualification_state(&self) -> &State {
        &self.state
    }
    #[cfg(test)]
    pub(super) fn qualification_commit(
        &mut self,
        adapter: &Adapter,
        cache: &InputCache,
        operation: Operation,
    ) -> Result<bool> {
        self.commit(adapter, cache, operation)
    }
    #[cfg(test)]
    pub(super) fn qualification_transaction(&self, index: u64) -> Result<Transaction> {
        self.log.read(index)
    }
    #[cfg(test)]
    pub(crate) fn qualification_contexts(
        &self,
    ) -> Option<[crate::shadow_component_context::FrozenComponents; 3]> {
        self.state.active.as_ref()?.core.contexts.clone()
    }
    pub fn create(root: &Path, plan: Plan, admission: Admission) -> Result<Self> {
        Self::create_with_clock(root, plan, admission, || Utc::now().timestamp())
    }
    pub(crate) fn create_with_clock(
        root: &Path,
        plan: Plan,
        admission: Admission,
        clock: fn() -> i64,
    ) -> Result<Self> {
        let calendar = plan.validate()?;
        admission.validate(&plan, &calendar)?;
        ensure!(
            admission.issued_at_utc <= clock()
                && clock() < plan.cutoff(&calendar, plan.first_session),
            "IMO model create must precede first cutoff; gateway unaffected"
        );
        ensure!(
            root.is_absolute()
                && root
                    .parent()
                    .context("IMO campaign parent")?
                    .canonicalize()?
                    == root.parent().unwrap(),
            "IMO campaign canonical absolute parent"
        );
        fs::create_dir(root).context("IMO campaign generation must be NEW")?;
        storage::sync_parent(root)?;
        let header = json!({"version":VERSION,"plan":plan,"admission":admission});
        let log = TransactionLog::create(&root.join("transactions"), &header)?;
        let seals = TransactionLog::create(&root.join("seals"), &header)?;
        let dates = plan.dates(&calendar);
        Ok(Self {
            plan,
            calendar,
            dates,
            log,
            seals,
            state: State::default(),
            clock,
            flag_scan_cache: None,
            as_observed_future: false,
        })
    }
    pub fn open(root: &Path, plan: Plan, admission: Admission, adapter: &Adapter) -> Result<Self> {
        Self::open_with_clock(root, plan, admission, adapter, || Utc::now().timestamp())
    }
    pub(crate) fn open_with_clock(
        root: &Path,
        plan: Plan,
        admission: Admission,
        adapter: &Adapter,
        clock: fn() -> i64,
    ) -> Result<Self> {
        let calendar = plan.validate()?;
        admission.validate(&plan, &calendar)?;
        ensure!(
            root.is_absolute() && root.canonicalize()? == root,
            "IMO canonical campaign root"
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
            "IMO unknown/incomplete campaign files; no reset"
        );
        let header = json!({"version":VERSION,"plan":plan,"admission":admission});
        let (log, txs) = TransactionLog::<Transaction>::open(&root.join("transactions"), &header)?;
        let (seals, stamps) = TransactionLog::<Seal>::open(&root.join("seals"), &header)?;
        ensure!(
            seals.count() <= log.count() && log.count() - seals.count() <= 1,
            "IMO unsealed interior transaction"
        );
        let dates = plan.dates(&calendar);
        let mut result = Self {
            plan,
            calendar,
            dates,
            log,
            seals,
            state: State::default(),
            clock,
            flag_scan_cache: None,
            as_observed_future: false,
        };
        let cache = adapter.pair_cache()?;
        for tx in txs {
            ensure!(tx.at_utc <= clock(), "IMO future campaign transaction");
            let mut next = result.state.clone();
            let out = next.apply(
                &result.execution(adapter, &cache),
                &tx.operation,
                (tx.at_utc, tx.index),
            )?;
            ensure!(
                out == tx.output && next.digest()? == tx.state_sha256,
                "IMO original-source/state replay differs"
            );
            let (seal, sealed) = if let Some(seal) = stamps.get(tx.index as usize - 1) {
                let mut sealed = next;
                let (eligible, quality) = sealed.note_seal(
                    &result.plan,
                    &result.calendar,
                    &tx,
                    seal.observed_durable_at_utc,
                    seal.recovered_unsealed,
                    &cache,
                )?;
                ensure!(
                    seal.transaction_sha256 == hash(&tx)?
                        && seal.records_eligible == eligible
                        && seal.quality_after == quality
                        && seal.state_sha256 == sealed.digest()?,
                    "IMO seal/state witness differs"
                );
                (seal.clone(), sealed)
            } else {
                let (seal, sealed) = result.make_seal(&tx, next, clock(), true, &cache)?;
                result.seals.append(&seal)?;
                (seal, sealed)
            };
            ensure!(seal.observed_durable_at_utc <= clock(), "IMO future seal");
            result.state = sealed;
        }
        ensure!(
            result.state.clock_floor <= clock(),
            "IMO restart clock regression"
        );
        Ok(result)
    }
    fn execution<'a>(&'a self, adapter: &'a Adapter, cache: &'a InputCache) -> Execution<'a> {
        Execution {
            plan: &self.plan,
            cal: &self.calendar,
            dates: &self.dates,
            adapter,
            cache,
        }
    }
    fn make_seal(
        &self,
        tx: &Transaction,
        mut next: State,
        durable: i64,
        recovered: bool,
        cache: &InputCache,
    ) -> Result<(Seal, State)> {
        let (records_eligible, quality_after) =
            next.note_seal(&self.plan, &self.calendar, tx, durable, recovered, cache)?;
        Ok((
            Seal {
                index: tx.index,
                previous_sha256: self.seals.head().into(),
                transaction_sha256: hash(tx)?,
                observed_durable_at_utc: durable,
                recovered_unsealed: recovered,
                records_eligible,
                quality_after,
                state_sha256: next.digest()?,
            },
            next,
        ))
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
        ensure!(at >= self.state.clock_floor, "IMO commit clock regression");
        let read = match &operation {
            Operation::Core {
                op: CoreOp::Freeze { read, .. } | CoreOp::Observe { read },
                ..
            }
            | Operation::Core {
                op: CoreOp::FreezeAsObservedWithRevisionAuditV1 { read, .. },
                ..
            }
            | Operation::TerminalProof { read, .. } => Some(read),
            _ => None,
        };
        if let Some(read) = read {
            ensure!(read.completed <= at, "IMO source read clock regression");
            if at - read.started > self.plan.reader.max_queue_age_seconds
                || at - read.health_at > self.plan.reader.max_health_age_seconds
                || adapter.pair_read(cache, at)?.is_none()
            {
                return Ok(false);
            }
        }
        let mut next = self.state.clone();
        let output = next.apply(
            &self.execution(adapter, cache),
            &operation,
            (at, self.log.count() + 1),
        )?;
        let tx = Transaction {
            index: self.log.count() + 1,
            previous_sha256: self.log.head().into(),
            at_utc: at,
            operation,
            output,
            state_sha256: next.digest()?,
        };
        self.log.append(&tx)?;
        let (seal, sealed) = self.make_seal(&tx, next, (self.clock)(), false, cache)?;
        self.seals.append(&seal)?;
        self.state = sealed;
        Ok(true)
    }
    pub fn tick(&mut self, adapter: &mut Adapter) -> Result<Status> {
        self.log.healthy()?;
        self.seals.healthy()?;
        if let Err(error) = self.advance(adapter) {
            return Err(self.log.fail(error));
        }
        Ok(self.status())
    }
    fn advance(&mut self, adapter: &mut Adapter) -> Result<()> {
        ensure!(
            self.as_observed_future || !self.state.uses_as_observed(),
            "as-observed revision policy cannot automatically downgrade after Freeze"
        );
        ensure!(
            hash(adapter.plan())? == hash(&self.plan.reader)?,
            "IMO source plan changed"
        );
        let cache = adapter.pair_cache()?;
        let view = adapter.ledger_view(&cache)?;
        let scan = (
            adapter.component_audit_count_at(view.source_transaction),
            self.state.closed.len(),
            self.state
                .active
                .as_ref()
                .filter(|d| d.core.revision_audit.is_some())
                .map(|d| d.date),
        );
        if self.flag_scan_cache != Some(scan) {
            let flags = self
                .state
                .flags_at(&self.plan, adapter, &view, &self.calendar, &cache)?;
            if !flags.is_empty() {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Audit {
                        view: view.clone(),
                        flags,
                    },
                )?;
            }
            self.flag_scan_cache = Some(scan);
        }
        for _ in 0..32 {
            if self.state.completed(&self.plan, &self.dates) {
                break;
            }
            let now = (self.clock)();
            let Some(date) = self.state.next(&self.dates) else {
                break;
            };
            let (cutoff, close) = self.calendar.bounds_utc(date).unwrap();
            if self.state.active.is_none() {
                if now < cutoff {
                    break;
                }
                if now >= cutoff + 600 {
                    self.commit(adapter, &cache, Operation::Skip { date })?;
                    continue;
                }
                let Some(read) = adapter.pair_read(&cache, now)? else {
                    break;
                };
                if read.started < cutoff || read.health_at < cutoff {
                    break;
                }
                let barrier = adapter.pair_cutoff(cutoff, now)?;
                let oi = OiDecision::capture(
                    &self.plan.session(date),
                    &self.calendar,
                    self.plan.qualified_oi_root.as_deref(),
                );
                let op = if self.as_observed_future {
                    CoreOp::FreezeAsObservedWithRevisionAuditV1 {
                        read,
                        barrier,
                        oi,
                        dependency_mask: DependencyMask::CanonicalSourceIdsV1,
                    }
                } else {
                    CoreOp::Freeze {
                        read,
                        barrier,
                        oi,
                        dependency_mask: DependencyMask::CanonicalSourceIdsV1,
                    }
                };
                if !self.commit(adapter, &cache, Operation::Core { date, op })? {
                    break;
                }
                continue;
            }
            let day = self.state.active.as_ref().unwrap();
            let read = adapter.pair_read(&cache, now)?;
            let all = day.core.next_slot == self.calendar.expected_labels_utc(date).len();
            if all
                && !day.proof_known
                && now <= close + self.plan.reader.max_terminal_model_lateness_seconds
                && adapter.timely_terminal_at(date, view.source_transaction)
            {
                if let Some(read) = read.clone() {
                    if self.commit(adapter, &cache, Operation::TerminalProof { date, read })? {
                        continue;
                    }
                }
            }
            let day = self.state.active.as_ref().unwrap();
            if now > close + self.plan.reader.max_terminal_model_lateness_seconds || day.proof_known
            {
                let op = if day.proof_known {
                    CoreOp::FinalizeAfterSealedProof { view: view.clone() }
                } else {
                    CoreOp::Finalize {
                        view: view.clone(),
                        read,
                    }
                };
                self.commit(adapter, &cache, Operation::Core { date, op })?;
                continue;
            }
            if day.core.quality != Quality::Active {
                break;
            }
            let labels = self.calendar.expected_labels_utc(date);
            let Some(&label) = labels.get(day.core.next_slot) else {
                break;
            };
            let budget = if day.core.next_slot + 1 == labels.len() {
                self.plan.reader.max_terminal_model_lateness_seconds
            } else {
                i64::from(self.plan.max_execution_lag_seconds)
            };
            if let Some(read) = read {
                if now < label + 600
                    || now <= label + 600 + budget
                        && !cache
                            .inputs
                            .iter()
                            .take(read.ledger.through_sequence as usize)
                            .any(|i| i.bar.close_time_utc == label)
                {
                    break;
                }
                if !self.commit(
                    adapter,
                    &cache,
                    Operation::Core {
                        date,
                        op: CoreOp::Observe { read },
                    },
                )? {
                    break;
                }
            } else if now > label + 600 + i64::from(self.plan.max_execution_lag_seconds) {
                self.commit(
                    adapter,
                    &cache,
                    Operation::Core {
                        date,
                        op: CoreOp::Incomplete {
                            view: view.clone(),
                            reason: "source_not_ready".into(),
                        },
                    },
                )?;
            } else {
                break;
            }
        }
        Ok(())
    }
    pub fn status(&self) -> Status {
        let completed = self.state.completed(&self.plan, &self.dates);
        Status {
            active_session: self.state.active.as_ref().map(|d| d.date),
            next_session: if completed {
                None
            } else {
                self.state.next(&self.dates)
            },
            quality: self.state.active.as_ref().map(|d| d.core.quality.clone()),
            observed_model_bars: self.state.active.as_ref().map_or(0, |d| d.core.next_slot),
            price_common_clean_sessions: self.state.clean(),
            oi_common_clean_sessions: self.state.oi_clean(),
            arm_clean_sessions: [
                self.state.clean(),
                self.state.clean(),
                self.state.oi_clean(),
            ],
            session_attempts: self.state.closed.len(),
            analytical_flags: self.state.flags.len(),
            completed,
            committed_transactions: self.log.count(),
            sealed_transactions: self.seals.count(),
            order_emission_allowed: false,
            input_audit: self
                .state
                .active
                .as_ref()
                .and_then(|d| d.core.input_audit.clone()),
            revision_audit: self
                .state
                .active
                .as_ref()
                .and_then(|d| d.core.revision_audit.clone()),
            revision_analytics: self.state.revision_analytics(),
        }
    }
    pub fn summaries(&self) -> BTreeMap<NaiveDate, Summary> {
        self.state
            .closed
            .iter()
            .map(|(d, c)| (*d, c.summary.clone()))
            .collect()
    }
    pub fn analytical_flags(&self) -> Vec<AnalyticalFlag> {
        self.state.flags.values().cloned().collect()
    }
    pub fn committed_output(&self, index: u64) -> Result<PublishedOutput> {
        self.log.healthy()?;
        self.seals.healthy()?;
        ensure!(
            index > 0 && index <= self.seals.count(),
            "IMO output is not sealed"
        );
        let tx = self.log.read(index)?;
        let seal = self.seals.read(index)?;
        ensure!(
            seal.transaction_sha256 == hash(&tx)?,
            "IMO outbox/seal mismatch"
        );
        let mut output = tx.output;
        if let Some(core) = &mut output.core {
            if !seal.records_eligible {
                core.records.clear();
            }
            if let Some(quality) = &seal.quality_after {
                core.quality = quality.clone();
            }
        }
        Ok(PublishedOutput {
            output,
            model_payload_durable_observed_at_utc: seal.observed_durable_at_utc,
            recovered_unsealed: seal.recovered_unsealed,
            records_eligible: seal.records_eligible,
            economic_comparison_requires_final_clean_day: true,
        })
    }
}
