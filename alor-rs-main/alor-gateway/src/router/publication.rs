use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use parking_lot::{Mutex, RwLock};
use serde_json::Value;

use crate::{
    health::{GatewayV1Health, HealthState},
    models::BarEvent,
    transport::EventSink,
};

pub struct Publication {
    sink: Arc<dyn EventSink>,
    evidence: Mutex<HashMap<i64, (BarEvent, Value)>>,
    confirmed: RwLock<Option<i64>>,
    pub health: Arc<RwLock<HealthState>>,
    symbol: String,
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
        health.write().gateway_v1 = Some(GatewayV1Health {
            last_confirmed_label: head.as_ref().map(|bar| bar.close_time_utc),
            ..GatewayV1Health::default()
        });
        Ok(Arc::new(Self {
            sink,
            symbol,
            evidence: Mutex::new(HashMap::new()),
            confirmed: RwLock::new(head.map(|b| b.close_time_utc)),
            health,
            now: || chrono::Utc::now().timestamp(),
        }))
    }

    #[cfg(test)]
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
        self.evidence.lock().keys().any(|pending| *pending < label)
    }

    pub fn discard(&self, bar: &BarEvent) {
        self.evidence.lock().remove(&bar.close_time_utc);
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

    pub fn stage(&self, bar: &BarEvent, evidence: Value) -> Result<bool> {
        ensure!(bar.symbol == self.symbol, "candidate instrument mismatch");
        if self
            .confirmed()
            .is_some_and(|label| bar.close_time_utc <= label)
        {
            return Ok(false);
        }
        let mut pending = self.evidence.lock();
        if pending.contains_key(&bar.close_time_utc) {
            return Ok(false);
        }
        ensure!(pending.len() < 4096, "candidate publication queue budget");
        pending.insert(bar.close_time_utc, (bar.clone(), evidence));
        Ok(true)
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
            "gateway_v1 publication requires operator recovery"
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
        if let Some(deadline) = evidence["publication_deadline_utc"].as_i64()
            && (self.now)() > deadline
        {
            self.fail("terminal_publication_after_deadline");
            anyhow::bail!("terminal publication deadline exceeded before confirmed append");
        }
        let mut error = None;
        for _ in 0..2 {
            if evidence["publication_deadline_utc"]
                .as_i64()
                .is_some_and(|deadline| (self.now)() > deadline)
            {
                self.fail("terminal_publication_after_deadline");
                anyhow::bail!(
                    "terminal publication deadline exceeded; reconcile uncertain outcome before restart"
                );
            }
            match tokio::time::timeout(
                Duration::from_secs(3),
                self.sink
                    .publish_confirmed_bar(bar.clone(), evidence.clone()),
            )
            .await
            {
                Ok(Ok(_)) => {
                    *self.confirmed.write() = Some(bar.close_time_utc);
                    self.evidence.lock().remove(&bar.close_time_utc);
                    if evidence["publication_deadline_utc"]
                        .as_i64()
                        .is_some_and(|deadline| (self.now)() > deadline)
                    {
                        self.health
                            .write()
                            .gateway_v1
                            .as_mut()
                            .unwrap()
                            .last_confirmed_label = Some(bar.close_time_utc);
                        self.fail("terminal_confirmation_after_deadline");
                        anyhow::bail!(
                            "terminal append confirmed after deadline; canonical row retained, session not clean"
                        );
                    }
                    let mut health = self.health.write();
                    health.last_event_publish_ts = chrono::Utc::now().timestamp();
                    let status = health.gateway_v1.as_mut().unwrap();
                    status.last_confirmed_label = Some(bar.close_time_utc);
                    if evidence["kind"] == "session_boundary_ws" || evidence["terminal"] == true {
                        status.terminal_published_total += 1;
                        status.last_terminal_label = Some(bar.close_time_utc);
                        status.last_terminal_error = None;
                    }
                    return Ok(());
                }
                Ok(Err(e)) => error = Some(e),
                Err(e) => error = Some(e.into()),
            }
        }
        self.fail("confirmed_publication_failed");
        Err(error.unwrap())
    }

    pub fn fail(&self, code: &str) {
        let mut health = self.health.write();
        health.readiness = false;
        let status = health.gateway_v1.as_mut().unwrap();
        status.publication_failed = true;
        status.last_terminal_error = Some(code.to_string());
    }
}
