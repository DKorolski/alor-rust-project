use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};

use crate::{
    gateway_v1::{
        RecoveryEvidence, local_date,
        outcome::{Outcome, Status, Summary, canonical_hash, materialize},
    },
    health::{GatewayV1Health, HealthState},
    models::BarEvent,
    transport::EventSink,
};

pub struct Publication {
    sink: Arc<dyn EventSink>,
    evidence: Mutex<HashMap<i64, (BarEvent, Value)>>,
    confirmed: RwLock<Option<i64>>,
    facts: Mutex<BTreeMap<chrono::NaiveDate, Outcome>>,
    outcome_write: tokio::sync::Mutex<()>,
    pub health: Arc<RwLock<HealthState>>,
    symbol: String,
    source: String,
    now: fn() -> i64,
}

impl Publication {
    pub async fn new(
        sink: Arc<dyn EventSink>,
        symbol: String,
        health: Arc<RwLock<HealthState>>,
    ) -> Result<Arc<Self>> {
        let head =
            tokio::time::timeout(Duration::from_secs(5), sink.confirmed_bar_head()).await??;
        if let Some(bar) = &head {
            ensure!(
                bar.symbol == symbol,
                "candidate stream contains another instrument"
            );
        }
        let source = sink
            .gateway_v1_identity()
            .context("V1 source identity missing")?;
        let outcomes =
            tokio::time::timeout(Duration::from_secs(5), sink.terminal_outcomes()).await??;
        ensure!(
            outcomes
                .iter()
                .all(|f| f.source == source && f.symbol == symbol),
            "terminal outcome source identity mismatch"
        );
        let audit_rows =
            tokio::time::timeout(Duration::from_secs(5), sink.gateway_v1_audit_rows()).await??;
        health.write().gateway_v1 = Some(GatewayV1Health {
            audit_rows_total: audit_rows as u64,
            last_confirmed_label: head.as_ref().map(|b| b.close_time_utc),
            ..Default::default()
        });
        let publication = Arc::new(Self {
            sink,
            symbol,
            source,
            evidence: Mutex::new(HashMap::new()),
            confirmed: RwLock::new(head.map(|b| b.close_time_utc)),
            facts: Mutex::new(materialize(&outcomes)?),
            outcome_write: tokio::sync::Mutex::new(()),
            health,
            now: || chrono::Utc::now().timestamp(),
        });
        publication.select_day(local_date((publication.now)())?)?;
        Ok(publication)
    }

    #[cfg(any(test, feature = "gateway-v1-qualification"))]
    pub(crate) fn set_test_clock(owner: &mut Arc<Self>, clock: fn() -> i64) {
        Arc::get_mut(owner)
            .expect("set fixture clock before sharing")
            .now = clock;
    }
    pub fn confirmed(&self) -> Option<i64> {
        *self.confirmed.read()
    }
    pub fn pending(&self, label: i64) -> bool {
        self.evidence.lock().contains_key(&label)
    }
    pub fn pending_before(&self, label: i64) -> bool {
        self.evidence.lock().keys().any(|p| *p < label)
    }
    pub fn discard(&self, bar: &BarEvent) {
        self.evidence.lock().remove(&bar.close_time_utc);
    }
    pub fn outcome(&self, label: i64) -> Option<Outcome> {
        self.facts
            .lock()
            .values()
            .find(|f| f.label == label)
            .cloned()
    }
    pub async fn canonical_exists(&self, label: i64) -> Result<bool> {
        Ok(
            tokio::time::timeout(Duration::from_secs(3), self.sink.read_confirmed_bar(label))
                .await??
                .is_some(),
        )
    }

    pub async fn confirmed_recovery(&self) -> Result<Option<RecoveryEvidence>> {
        let Some(label) = self.confirmed() else {
            return Ok(None);
        };
        let (_, proof) =
            tokio::time::timeout(Duration::from_secs(3), self.sink.read_confirmed_bar(label))
                .await??
                .context("V1 confirmed head missing during gap recovery")?;
        let recovery = proof
            .get("recovery")
            .context("V1 confirmed head recovery evidence missing")?;
        Ok(Some(serde_json::from_value(recovery.clone())?))
    }

    pub fn select_day(&self, day: chrono::NaiveDate) -> Result<()> {
        let facts = self.facts.lock();
        let mut health = self.health.write();
        let status = health.gateway_v1.as_mut().unwrap();
        status.current_session_date = Some(day);
        status.terminal_history = facts
            .iter()
            .rev()
            .take(32)
            .map(|(day, f)| {
                Ok((
                    *day,
                    Summary {
                        label: f.label,
                        status: f.status,
                        reason: f.reason.clone(),
                        confirmation_observed_at_utc: f.confirmation_observed_at_utc,
                        fact_sha256: f.id()?,
                    },
                ))
            })
            .collect::<Result<_>>()?;
        status.terminal_status = facts.get(&day).map(|f| f.status);
        status.last_terminal_error = facts
            .get(&day)
            .filter(|f| f.status != Status::Timely)
            .map(|f| f.reason.clone());
        status.last_terminal_label = facts
            .get(&day)
            .filter(|f| f.status == Status::Timely)
            .map(|f| f.label);
        Ok(())
    }

    async fn record(&self, fact: Outcome) -> Result<()> {
        let _write = self.outcome_write.lock().await;
        fact.validate()?;
        if self
            .outcome(fact.label)
            .is_some_and(|old| old.id().ok() == fact.id().ok())
        {
            return Ok(());
        }
        tokio::time::timeout(
            Duration::from_secs(3),
            self.sink.record_terminal_outcome(fact.clone()),
        )
        .await??;
        {
            let mut facts = self.facts.lock();
            let mut all: Vec<_> = facts.values().cloned().collect();
            all.push(fact);
            *facts = materialize(&all)?;
        }
        let day = self
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .current_session_date;
        if let Some(day) = day {
            self.select_day(day)?;
        }
        Ok(())
    }

    pub async fn audit(&self, bar: BarEvent, received: i64, generation: u64) -> Result<()> {
        if tokio::time::timeout(
            Duration::from_secs(3),
            self.sink.audit_bar_observation(bar, received, generation),
        )
        .await??
        {
            self.health
                .write()
                .gateway_v1
                .as_mut()
                .unwrap()
                .audit_rows_total += 1;
        }
        Ok(())
    }

    pub async fn stage(&self, bar: &BarEvent, evidence: Value) -> Result<bool> {
        ensure!(bar.symbol == self.symbol, "candidate instrument mismatch");
        let old = self.evidence.lock().get(&bar.close_time_utc).cloned();
        if let Some((old, _)) = &old {
            let quote = |bar: &BarEvent| {
                json!([
                    bar.symbol,
                    bar.close_time_utc,
                    bar.o,
                    bar.h,
                    bar.l,
                    bar.c,
                    bar.v
                ])
            };
            if quote(old) == quote(bar) {
                return Ok(false);
            }
        }
        if self
            .confirmed()
            .is_some_and(|label| bar.close_time_utc <= label)
            || old.is_some()
        {
            self.audit(
                bar.clone(),
                evidence
                    .pointer("/receipt/received_at_utc")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| (self.now)()),
                evidence
                    .pointer("/receipt/subscription/generation")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            )
            .await?;
            return Ok(false);
        }
        let mut pending = self.evidence.lock();
        ensure!(pending.len() < 4096, "candidate publication queue budget");
        pending.insert(bar.close_time_utc, (bar.clone(), evidence));
        Ok(true)
    }

    fn fact(&self, bar: &BarEvent, evidence: &Value, now: i64) -> Result<Option<Outcome>> {
        let Some(deadline) = evidence["publication_deadline_utc"].as_i64() else {
            return Ok(None);
        };
        Ok(Some(Outcome {
            version: "gateway_v1_terminal_outcome_r1".into(),
            source: self.source.clone(),
            symbol: self.symbol.clone(),
            session_date: local_date(bar.close_time_utc)?,
            label: bar.close_time_utc,
            canonical_id: Some(format!("{}-0", bar.close_time_utc * 1000)),
            canonical_sha256: Some(canonical_hash(bar, evidence)?),
            canonical_observed: false,
            receipt: evidence["receipt"].clone(),
            cutoff_utc: evidence["observation_cutoff_utc"].as_i64(),
            confirmation_observed_at_utc: None,
            observed_at_utc: now,
            deadline_utc: deadline,
            recovery: evidence
                .get("recovery")
                .map(|v| serde_json::from_value::<RecoveryEvidence>(v.clone()))
                .transpose()?,
            status: Status::Unknown,
            reason: "append_attempt_started".into(),
        }))
    }

    pub async fn observe_deadline(&self, label: i64, deadline: i64, now: i64) -> Result<()> {
        self.select_day(local_date(now)?)?;
        if now <= deadline || self.outcome(label).is_some() {
            return Ok(());
        }
        let staged = self.evidence.lock().get(&label).cloned();
        let stored =
            tokio::time::timeout(Duration::from_secs(3), self.sink.read_confirmed_bar(label))
                .await??;
        let canonical_observed = stored.is_some();
        let present = stored.or(staged);
        let mut fact = if let Some((bar, evidence)) = present {
            self.fact(&bar, &evidence, now)?.unwrap_or(Outcome {
                version: "gateway_v1_terminal_outcome_r1".into(),
                source: self.source.clone(),
                symbol: self.symbol.clone(),
                session_date: local_date(label)?,
                label,
                canonical_id: Some(format!("{}-0", label * 1000)),
                canonical_sha256: Some(canonical_hash(&bar, &evidence)?),
                receipt: json!(null),
                canonical_observed,
                cutoff_utc: None,
                confirmation_observed_at_utc: None,
                observed_at_utc: now,
                deadline_utc: deadline,
                recovery: None,
                status: Status::Unknown,
                reason: "unproven_terminal_readback".into(),
            })
        } else {
            Outcome {
                version: "gateway_v1_terminal_outcome_r1".into(),
                source: self.source.clone(),
                symbol: self.symbol.clone(),
                session_date: local_date(label)?,
                label,
                canonical_id: None,
                canonical_sha256: None,
                receipt: json!(null),
                cutoff_utc: None,
                canonical_observed: false,
                confirmation_observed_at_utc: None,
                observed_at_utc: now,
                deadline_utc: deadline,
                recovery: None,
                status: Status::Missing,
                reason: "terminal_candle_missing".into(),
            }
        };
        if fact.status == Status::Unknown {
            fact.reason = "terminal_confirmation_unknown".into();
        }
        fact.canonical_observed = canonical_observed;
        self.record(fact).await
    }

    pub async fn publish(&self, bar: &BarEvent) -> Result<()> {
        ensure!(
            !self
                .health
                .read()
                .gateway_v1
                .as_ref()
                .unwrap()
                .publication_failed,
            "V1 publication integrity requires recovery"
        );
        let (staged, evidence) = self
            .evidence
            .lock()
            .get(&bar.close_time_utc)
            .cloned()
            .context("candidate receipt provenance missing")?;
        ensure!(
            serde_json::to_value(staged)? == serde_json::to_value(bar)?,
            "candidate staged quote changed"
        );
        let mut outcome = self.fact(bar, &evidence, (self.now)())?;
        if let Some(fact) = &outcome {
            self.record(fact.clone()).await?;
        }
        let mut error = None;
        for _ in 0..2 {
            let before = (self.now)();
            let elapsed = Instant::now();
            match tokio::time::timeout(
                Duration::from_secs(3),
                self.sink
                    .publish_confirmed_bar(bar.clone(), evidence.clone()),
            )
            .await
            {
                Ok(Ok(_)) => {
                    let now = (self.now)();
                    if let Some(fact) = &mut outcome {
                        fact.observed_at_utc = now;
                        fact.canonical_observed = true;
                        fact.confirmation_observed_at_utc = Some(now);
                        let clock_valid = (now - before - elapsed.elapsed().as_secs() as i64).abs()
                            <= 5
                            && fact.cutoff_utc.is_none_or(|cutoff| now >= cutoff);
                        let eligible = evidence["forward_terminal"] == true
                            && clock_valid
                            && fact.recovery.as_ref().is_some_and(|r| {
                                r.md_recovery_complete && r.acked && r.publication_queue_drained
                            });
                        fact.status = if !clock_valid {
                            Status::Unknown
                        } else if now > fact.deadline_utc {
                            Status::Late
                        } else if eligible {
                            Status::Timely
                        } else {
                            Status::Unknown
                        };
                        fact.reason = match fact.status {
                            Status::Timely => "terminal_confirmed_timely",
                            Status::Late => "terminal_confirmation_after_deadline",
                            _ => "non_forward_or_incomplete_terminal",
                        }
                        .into();
                        self.record(fact.clone()).await?;
                    }
                    *self.confirmed.write() = Some(bar.close_time_utc);
                    self.evidence.lock().remove(&bar.close_time_utc);
                    let mut health = self.health.write();
                    health.last_event_publish_ts = now;
                    let status = health.gateway_v1.as_mut().unwrap();
                    status.last_confirmed_label = Some(bar.close_time_utc);
                    if outcome.as_ref().is_some_and(|f| f.status == Status::Timely) {
                        status.terminal_published_total += 1;
                    }
                    return Ok(());
                }
                Ok(Err(e)) => error = Some(e),
                Err(e) => error = Some(e.into()),
            }
        }
        self.fail("confirmed_publication_failed_unknown_outcome");
        Err(error.unwrap())
    }

    pub fn fail(&self, code: &str) {
        let mut health = self.health.write();
        health.readiness = false;
        let status = health.gateway_v1.as_mut().unwrap();
        if !status.publication_failed {
            status.last_publication_error = Some(code.into());
        }
        status.publication_failed = true;
    }
}
