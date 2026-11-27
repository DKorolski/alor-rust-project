//! Opaque bridge from verified R0 input ownership to the numerical pair.
use super::*;
use crate::ri_context::ReceiptBarrier;

pub(super) struct ReadCheckpoint {
    pub started: i64,
    pub completed: i64,
    pub health_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LedgerView {
    pub source_transaction: u64,
    pub through_sequence: u64,
    pub prefix_sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadWitness {
    pub ledger: LedgerView,
    pub started: i64,
    pub completed: i64,
    pub health_at: i64,
}
pub(crate) struct InputCache {
    pub inputs: Vec<AcceptedInput>,
    hashes: Vec<String>,
}
impl InputCache {
    pub fn prefix_hash(&self, through: u64) -> Result<&str> {
        self.hashes
            .get(through as usize)
            .map(String::as_str)
            .context("V1 pair source prefix absent")
    }
    pub fn input(&self, sequence: u64) -> Result<&AcceptedInput> {
        ensure!(sequence > 0, "V1 pair input sequence zero");
        self.inputs
            .get(sequence as usize - 1)
            .context("V1 pair input missing")
    }
}
impl Adapter {
    pub(crate) fn pair_cache(&self) -> Result<InputCache> {
        let inputs = self.inputs()?;
        let mut hashes = vec![hash(&("v1-pair-input-chain-r1", self.plan()))?];
        for input in &inputs {
            hashes.push(hash(&(hashes.last().unwrap(), input))?);
        }
        Ok(InputCache { inputs, hashes })
    }
    pub(crate) fn ledger_view(&self, cache: &InputCache) -> Result<LedgerView> {
        self.log.healthy()?;
        let through_sequence = self.journal.last_sequence();
        Ok(LedgerView {
            source_transaction: self.log.count(),
            through_sequence,
            prefix_sha256: cache.prefix_hash(through_sequence)?.into(),
        })
    }
    pub(crate) fn pair_read(&self, cache: &InputCache, now: i64) -> Result<Option<ReadWitness>> {
        let Some(read) = &self.last_read else {
            return Ok(None);
        };
        if self.current_state != SourceState::Ready
            || read.completed > now
            || now - read.started > self.plan.max_queue_age_seconds
        {
            return Ok(None);
        }
        let Some(health_at) = read.health_at else {
            return Ok(None);
        };
        if now - health_at > self.plan.max_health_age_seconds {
            return Ok(None);
        }
        Ok(Some(ReadWitness {
            ledger: self.ledger_view(cache)?,
            started: read.started,
            completed: read.completed,
            health_at,
        }))
    }
    pub(crate) fn verify_view(&self, cache: &InputCache, view: &LedgerView, at: i64) -> Result<()> {
        self.log.healthy()?;
        ensure!(
            view.source_transaction > 0 && view.source_transaction <= self.log.count(),
            "V1 pair uncommitted source view"
        );
        let through = self
            .data
            .bar_transactions
            .values()
            .filter(|&&tx| tx <= view.source_transaction)
            .count() as u64;
        ensure!(
            view.through_sequence == through && cache.prefix_hash(through)? == view.prefix_sha256,
            "V1 pair accepted prefix changed"
        );
        let tx = self.log.read(view.source_transaction)?;
        ensure!(tx.observed_at_utc <= at, "V1 pair future source view");
        Ok(())
    }
    pub(crate) fn verify_read(
        &self,
        cache: &InputCache,
        read: &ReadWitness,
        at: i64,
    ) -> Result<()> {
        self.verify_view(cache, &read.ledger, at)?;
        ensure!(
            read.started <= read.completed
                && read.completed <= at
                && at - read.started <= self.plan.max_queue_age_seconds
                && read.health_at <= read.completed
                && at - read.health_at <= self.plan.max_health_age_seconds
                && self.log.read(read.ledger.source_transaction)?.source_state
                    == SourceState::Ready,
            "V1 pair stale/unready source witness"
        );
        Ok(())
    }
    pub(crate) fn pair_cutoff(&mut self, cutoff: i64, now: i64) -> Result<ReceiptBarrier> {
        let cache = self.pair_cache()?;
        let read = self
            .pair_read(&cache, now)?
            .context("V1 pair source not ready for cutoff")?;
        ensure!(
            read.started >= cutoff && read.health_at >= cutoff,
            "V1 pair needs post-cutoff source poll and health"
        );
        self.journal.seal_cutoff(cutoff)
    }
    pub(crate) fn verify_pair_cutoff(&self, barrier: &ReceiptBarrier) -> Result<()> {
        ensure!(
            self.journal.sealed_barriers()?.contains(barrier),
            "V1 pair unattested cutoff"
        );
        Ok(())
    }
    pub(crate) fn revisions_at(
        &self,
        labels: &BTreeMap<i64, u8>,
        source_tx: u64,
        cutoff: i64,
    ) -> Result<Vec<i64>> {
        let mut conflicts = BTreeSet::new();
        for (id, row) in &self.data.audits {
            if self.data.audit_transactions[id] > source_tx {
                continue;
            }
            let v: Value = serde_json::from_str(&row.payload)?;
            let label = v["label"].as_i64().context("V1 pair audit label")?;
            let Some(&fields) = labels.get(&label) else {
                continue;
            };
            if v["received_at_utc"]
                .as_i64()
                .context("V1 pair audit receipt")?
                >= cutoff
            {
                continue;
            }
            let changed = if v["original"].is_null() {
                31
            } else {
                let a: GatewayBar = serde_json::from_value(v["original"].clone())?;
                let b: GatewayBar = serde_json::from_value(v["observed"].clone())?;
                [a.o != b.o, a.h != b.h, a.l != b.l, a.c != b.c, a.v != b.v]
                    .into_iter()
                    .enumerate()
                    .fold(0, |mask, (n, different)| mask | (u8::from(different) << n))
            };
            if changed & fields != 0 {
                conflicts.insert(label);
            }
        }
        Ok(conflicts.into_iter().collect())
    }
    pub(crate) fn timely_terminal_at(&self, day: NaiveDate, source_tx: u64) -> bool {
        self.data.outcomes.iter().any(|(id, (_, f))| {
            self.data.outcome_transactions[id] <= source_tx
                && f.session_date == day
                && f.status == TerminalStatus::Timely
        })
    }
}
