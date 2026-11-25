//! Called only by the WS task: a fence cannot overtake its in-flight frame send.
use std::{collections::BTreeSet, time::Instant};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{MdEvent, Provenance, Receipt, SubscriptionIdentity};
use crate::{models::DataOrigin, terminal_bar::Clock};

#[derive(Debug)]
pub(crate) struct Producer {
    generation: u64,
    epoch: u64,
    sequence: u64,
    identity: Option<SubscriptionIdentity>,
    acked: bool,
    forward_labels: BTreeSet<i64>,
    origin: Instant,
}

impl Producer {
    pub fn new(generation: u64, origin: Instant) -> Self {
        Self {
            generation,
            epoch: 0,
            sequence: 0,
            identity: None,
            acked: false,
            forward_labels: BTreeSet::new(),
            origin,
        }
    }
    pub fn clock(&self) -> Clock {
        Clock {
            utc: chrono::Utc::now().timestamp(),
            monotonic_ms: self.origin.elapsed().as_millis() as u64,
        }
    }
    pub fn is_acked(&self) -> bool {
        self.acked
    }
    pub fn begin(
        &mut self,
        guid: String,
        symbol: String,
        from_ts: i64,
        history_origin: DataOrigin,
    ) -> MdEvent {
        self.epoch += 1;
        self.acked = false;
        self.forward_labels.clear();
        let clock = self.clock();
        let identity = SubscriptionIdentity {
            generation: self.generation,
            epoch: self.epoch,
            guid,
            symbol,
            from_ts,
            history_origin,
            started_at_utc: clock.utc,
        };
        self.identity = Some(identity.clone());
        MdEvent::Started {
            subscription: identity,
            clock,
        }
    }
    pub fn ack(&mut self, guid: &str) -> Result<MdEvent> {
        let identity = self
            .identity
            .as_ref()
            .context("V1 ACK without subscription")?;
        ensure!(identity.guid == guid, "stale V1 subscription ACK");
        self.acked = true;
        Ok(MdEvent::Ack {
            subscription: identity.clone(),
            clock: self.clock(),
        })
    }
    pub fn frame(&mut self, value: Value, is_bar: bool, received: i64) -> Result<MdEvent> {
        let subscription = self.identity.clone().context("V1 frame before subscribe")?;
        let label = value
            .get("data")
            .and_then(|d| d.get("time").or_else(|| d.get("timestamp")))
            .and_then(crate::router::to_i64);
        let provenance = if !is_bar {
            Provenance::Account
        } else if !self.acked
            || label.is_none_or(|label| label <= subscription.started_at_utc.div_euclid(600) * 600)
        {
            if subscription.history_origin == DataOrigin::History {
                Provenance::Bootstrap
            } else {
                Provenance::Recovery
            }
        } else if let Some(label) = label
            && ((label <= received && received < label + 600)
                || self.forward_labels.contains(&label))
        {
            self.forward_labels
                .retain(|old| *old >= received.div_euclid(600) * 600 - 1200);
            self.forward_labels.insert(label);
            Provenance::Forward
        } else {
            Provenance::Ambiguous
        };
        self.sequence += 1;
        let clock = self.clock();
        Ok(MdEvent::Frame {
            value,
            receipt: Receipt {
                subscription,
                sequence: self.sequence,
                received_at_utc: received,
                provenance,
                is_bar,
            },
            clock,
        })
    }
    pub fn fence(&self, last_rx_utc: i64) -> Result<MdEvent> {
        Ok(MdEvent::Fence {
            subscription: self.identity.clone().context("V1 fence before subscribe")?,
            through_sequence: self.sequence,
            last_rx_utc,
            clock: self.clock(),
        })
    }
}
