use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::{
    Router, RouterCommand, RouterControl, RouterStreams, parse_bars, parse_order, parse_position,
    parse_stop_order, parse_trade, publication::Publication,
};
use crate::{
    gateway_v1::{
        Coverage, CoveragePolicy, MdEvent, Provenance, Receipt, RecoveryEvidence, local_date,
    },
    models::{BarEvent, DataOrigin},
    terminal_bar::{Clock, FeedEvidence, TerminalFinalizer, TerminalPolicy},
};

#[cfg(feature = "gateway-v1-qualification")]
pub(super) mod qualification;

#[derive(Clone)]
struct Buffered {
    bar: BarEvent,
    first: i64,
    last: i64,
    receipt: Receipt,
    proposed: bool,
}

struct State {
    policy: TerminalPolicy,
    coverage_policy: CoveragePolicy,
    coverage: Coverage,
    core: TerminalFinalizer,
    feed: Option<FeedEvidence>,
    current: HashMap<String, Buffered>,
    closed: BTreeMap<i64, Buffered>,
    publication: Arc<Publication>,
}

impl State {
    fn new(
        policy: TerminalPolicy,
        coverage_policy: CoveragePolicy,
        publication: Arc<Publication>,
    ) -> Result<Self> {
        coverage_policy.validate()?;
        Ok(Self {
            core: TerminalFinalizer::new(policy.clone())?,
            policy,
            coverage_policy,
            coverage: Coverage::new(),
            feed: None,
            current: HashMap::new(),
            closed: BTreeMap::new(),
            publication,
        })
    }

    fn recovery(&self, through: i64) -> Result<RecoveryEvidence> {
        let evidence = self.coverage.evidence(
            &self.coverage_policy,
            &self.policy,
            self.policy.symbols.keys().next().unwrap(),
            through,
            !self.publication.pending_before(through),
        )?;
        let mut health = self.publication.health.write();
        let status = health.gateway_v1.as_mut().unwrap();
        status.md_recovery_complete = evidence.md_recovery_complete;
        status.recovery_range_truncated = evidence.range_truncated;
        status.missing_required_count =
            evidence.missing_labels.len() + evidence.irreversible_missing_labels.len();
        status.missing_required_sample = evidence
            .missing_labels
            .iter()
            .chain(&evidence.irreversible_missing_labels)
            .copied()
            .take(64)
            .collect();
        Ok(evidence)
    }

    fn update_feed(&mut self, clock: Clock, last_rx: i64, through: i64) -> Result<()> {
        let recovery = self.recovery(through)?;
        let feed = FeedEvidence {
            generation: recovery.generation,
            connected: self.coverage.connected,
            subscribed: self.coverage.acked,
            gap_resolved: recovery.md_recovery_complete && recovery.publication_queue_drained,
            last_rx_utc: last_rx,
        };
        self.core.update_feed(feed, clock)?;
        self.feed = Some(feed);
        Ok(())
    }

    async fn event(
        &mut self,
        event: MdEvent,
        tx: &mpsc::Sender<BarEvent>,
        accounts: &AccountSenders,
    ) -> Result<()> {
        match event {
            MdEvent::Started {
                subscription,
                clock,
            } => {
                if self.coverage.subscription.as_ref().is_some_and(|old| {
                    (old.generation, old.epoch) >= (subscription.generation, subscription.epoch)
                }) {
                    return Ok(());
                }
                let head = self.publication.confirmed();
                let retained: Vec<_> = self
                    .closed
                    .keys()
                    .copied()
                    .chain(self.current.values().map(|b| b.bar.close_time_utc))
                    .collect();
                self.coverage.seen.retain(|label| {
                    head.is_some_and(|head| *label <= head) || retained.contains(label)
                });
                self.coverage.start(subscription, head)?;
                if let Some(head) = head {
                    self.coverage.seen.insert(head);
                    if let Some(recovery) = self.publication.confirmed_recovery().await? {
                        self.coverage.irreversible.extend(
                            recovery
                                .missing_labels
                                .into_iter()
                                .chain(recovery.irreversible_missing_labels)
                                .filter(|label| *label < head),
                        );
                    }
                    if let Some(first) = self.coverage.irreversible.first() {
                        self.coverage.from = self.coverage.from.min(*first);
                    }
                }
                self.update_feed(clock, clock.utc, clock.utc.div_euclid(600) * 600 - 600)?;
            }
            MdEvent::Ack {
                subscription,
                clock,
            } => {
                if !self.coverage.matches(&subscription) {
                    return Ok(());
                }
                self.coverage.acked = true;
                self.update_feed(clock, clock.utc, clock.utc.div_euclid(600) * 600 - 600)?;
            }
            MdEvent::Disconnected { generation } => {
                if self
                    .coverage
                    .subscription
                    .as_ref()
                    .is_none_or(|old| generation >= old.generation)
                {
                    self.coverage.acked = false;
                    self.coverage.connected = false;
                    // Keep received observations; their original epoch cannot prove forward EOD.
                }
            }
            MdEvent::Frame {
                value,
                receipt,
                clock,
            } => {
                if !self.coverage.matches(&receipt.subscription) {
                    return Ok(());
                }
                ensure!(
                    receipt.sequence == self.coverage.last_sequence + 1,
                    "V1 producer sequence gap"
                );
                self.coverage.last_sequence = receipt.sequence;
                self.update_feed(
                    clock,
                    receipt.received_at_utc,
                    clock.utc.div_euclid(600) * 600 - 600,
                )?;
                if value
                    .get("httpCode")
                    .and_then(Value::as_i64)
                    .is_some_and(|code| matches!(code, 401 | 403))
                {
                    accounts.send(&value).await;
                    return Ok(());
                }
                if receipt.is_bar {
                    for mut bar in parse_bars(&value, None, DataOrigin::Live) {
                        bar.origin = receipt.provenance.origin();
                        self.accept_bar(bar, receipt.clone(), clock, tx).await?;
                    }
                } else {
                    accounts.send(&value).await;
                }
            }
            MdEvent::Fence {
                subscription,
                through_sequence,
                last_rx_utc,
                clock,
            } => {
                if !self.coverage.matches(&subscription) {
                    return Ok(());
                }
                ensure!(
                    through_sequence == self.coverage.last_sequence,
                    "V1 fence before in-flight receipt processed"
                );
                self.update_feed(clock, last_rx_utc, clock.utc.div_euclid(600) * 600 - 600)?;
                self.flush(clock, tx).await?;
                self.tick(clock, tx).await?;
            }
        }
        Ok(())
    }

    async fn emit(
        &self,
        buffer: &Buffered,
        clock: Clock,
        kind: &str,
        tx: &mpsc::Sender<BarEvent>,
    ) -> Result<()> {
        let bar = &buffer.bar;
        let day = local_date(bar.close_time_utc)?;
        let recovery = self.recovery(bar.close_time_utc)?;
        let terminal = self.policy.symbols[&bar.symbol].terminal_label(day)
            == Some(bar.close_time_utc)
            && day >= self.policy.first_live_session;
        let forward = buffer.receipt.provenance == Provenance::Forward
            && self.coverage.matches(&buffer.receipt.subscription)
            && self.coverage.connected
            && self.coverage.acked
            && recovery.md_recovery_complete;
        let mut evidence = json!({"md_contract":"gateway_v1_r1","kind":kind,"receipt":buffer.receipt,
            "terminal_policy_sha256":crate::gateway_v1::digest(&self.policy)?,
            "coverage_policy_sha256":crate::gateway_v1::digest(&self.coverage_policy)?,
            "first_received_at_utc":buffer.first,"last_received_at_utc":buffer.last,
            "observation_cutoff_utc":clock.utc,"recovery":recovery,
            "ordinary_gap_recovery_seconds":self.coverage_policy.ordinary_gap_recovery_seconds,
            "collection_quality":if recovery.md_recovery_complete {"complete"} else {"diagnostic_gap"},
            "forward_terminal":terminal && forward,"terminal":terminal});
        if terminal {
            evidence["publication_deadline_utc"] =
                json!(bar.close_time_utc + 600 + self.policy.max_lateness_seconds);
        }
        if self.publication.stage(bar, evidence).await? {
            tx.send(bar.clone())
                .await
                .context("V1 bar consumer stopped")?;
        }
        Ok(())
    }

    async fn accept_bar(
        &mut self,
        bar: BarEvent,
        receipt: Receipt,
        clock: Clock,
        tx: &mpsc::Sender<BarEvent>,
    ) -> Result<()> {
        ensure!(
            self.policy.symbols.contains_key(&bar.symbol),
            "V1 wrong instrument"
        );
        if bar.close_time_utc <= 0
            || bar.close_time_utc % 600 != 0
            || bar.close_time_utc > receipt.received_at_utc
            || ![bar.o, bar.h, bar.l, bar.c, bar.v]
                .iter()
                .all(|v| v.is_finite())
            || bar.l <= 0.
            || bar.v < 0.
            || bar.h < bar.o.max(bar.c)
            || bar.l > bar.o.min(bar.c)
        {
            warn!(
                label = bar.close_time_utc,
                "V1 invalid raw OHLCV; coverage not advanced"
            );
            if self
                .publication
                .confirmed()
                .is_none_or(|head| bar.close_time_utc > head)
            {
                self.coverage.seen.remove(&bar.close_time_utc);
                if self
                    .current
                    .get(&bar.symbol)
                    .is_some_and(|old| old.bar.close_time_utc == bar.close_time_utc)
                {
                    self.current.remove(&bar.symbol);
                }
            }
            return Ok(());
        }
        let already_seen = self.coverage.seen.contains(&bar.close_time_utc);
        self.coverage.seen.insert(bar.close_time_utc);
        if self
            .publication
            .confirmed()
            .is_some_and(|head| bar.close_time_utc <= head)
        {
            if !already_seen
                && !self
                    .publication
                    .canonical_exists(bar.close_time_utc)
                    .await?
            {
                self.coverage.irreversible.insert(bar.close_time_utc);
            }
            self.publication
                .audit(
                    bar,
                    receipt.received_at_utc,
                    receipt.subscription.generation,
                )
                .await?;
            return Ok(());
        }
        let symbol = bar.symbol.clone();
        let mut buffer = Buffered {
            first: receipt.received_at_utc,
            last: receipt.received_at_utc,
            bar,
            receipt,
            proposed: false,
        };
        if let Some(old) = self.current.get(&symbol).cloned() {
            if buffer.bar.close_time_utc == old.bar.close_time_utc {
                if old.proposed {
                    self.publication
                        .audit(
                            buffer.bar,
                            buffer.last,
                            buffer.receipt.subscription.generation,
                        )
                        .await?;
                    return Ok(());
                }
                buffer.first = old.first;
            } else if buffer.bar.close_time_utc > old.bar.close_time_utc {
                if !old.proposed {
                    self.queue_closed(old);
                }
            } else {
                if buffer.bar.close_time_utc + 600 <= clock.utc {
                    self.queue_closed(buffer);
                    self.flush(clock, tx).await?;
                }
                return Ok(());
            }
        }
        if buffer.bar.origin != DataOrigin::Live && buffer.bar.close_time_utc + 600 <= clock.utc {
            self.queue_closed(buffer);
        } else {
            self.current.insert(symbol, buffer);
        }
        ensure!(self.closed.len() <= 4096, "V1 recovery buffer budget");
        self.flush(clock, tx).await
    }

    fn queue_closed(&mut self, mut buffer: Buffered) {
        if let Some(old) = self.closed.get(&buffer.bar.close_time_utc) {
            buffer.first = old.first.min(buffer.first);
        }
        self.closed.insert(buffer.bar.close_time_utc, buffer);
    }

    async fn flush(&mut self, clock: Clock, tx: &mpsc::Sender<BarEvent>) -> Result<()> {
        if !self.coverage.connected || !self.coverage.acked {
            return Ok(());
        }
        while let Some((&label, buffer)) = self.closed.first_key_value() {
            let recovery = self.recovery(label)?;
            let day = local_date(label)?;
            let terminal = self.policy.symbols[&buffer.bar.symbol].terminal_label(day);
            let before_deadline =
                terminal.is_some_and(|t| clock.utc <= t + 600 + self.policy.max_lateness_seconds);
            let recovery_deadline = recovery
                .missing_labels
                .iter()
                .filter(|missing| **missing < label && local_date(**missing).ok() == Some(day))
                .map(|missing| missing + 600 + self.coverage_policy.ordinary_gap_recovery_seconds)
                .min();
            let irreversible = recovery
                .irreversible_missing_labels
                .iter()
                .any(|missing| local_date(*missing).ok() == Some(day));
            if day >= self.policy.first_live_session
                && ((!irreversible
                    && recovery_deadline.is_some_and(|deadline| clock.utc < deadline))
                    || (before_deadline
                        && terminal == Some(label)
                        && !recovery.publication_queue_drained))
            {
                break;
            }
            if !recovery.md_recovery_complete {
                self.coverage.irreversible.extend(
                    recovery
                        .missing_labels
                        .iter()
                        .filter(|missing| **missing < label),
                );
            }
            let buffer = buffer.clone();
            let delay = clock.utc - label - 600;
            if terminal != Some(label) && delay > self.policy.max_lateness_seconds {
                let mut health = self.publication.health.write();
                let status = health.gateway_v1.as_mut().unwrap();
                status.ordinary_delayed_total += 1;
                status.last_ordinary_delay_seconds = Some(delay);
                info!(
                    label,
                    lateness_seconds = delay,
                    "V1 ordinary delay; collection continues"
                );
            }
            self.emit(&buffer, clock, "next_timestamp_or_closed_history", tx)
                .await?;
            self.closed.remove(&label);
        }
        Ok(())
    }

    async fn tick(&mut self, clock: Clock, tx: &mpsc::Sender<BarEvent>) -> Result<()> {
        let day = local_date(clock.utc)?;
        self.publication.select_day(day)?;
        if day < self.policy.first_live_session {
            return Ok(());
        }
        for (symbol, calendar) in self.policy.symbols.clone() {
            let Some(label) = calendar.terminal_label(day) else {
                continue;
            };
            let deadline = label + 600 + self.policy.max_lateness_seconds;
            if !self.coverage.connected || !self.coverage.acked {
                self.publication
                    .observe_deadline(label, deadline, clock.utc)
                    .await?;
                continue;
            }
            if clock.utc < label + 600 + self.policy.grace_seconds {
                continue;
            }
            let Some(buffer) = self
                .current
                .get(&symbol)
                .cloned()
                .filter(|b| b.bar.close_time_utc == label)
            else {
                self.publication
                    .observe_deadline(label, deadline, clock.utc)
                    .await?;
                continue;
            };
            if buffer.proposed
                || self.publication.pending(label)
                || self
                    .publication
                    .confirmed()
                    .is_some_and(|head| head >= label)
            {
                self.publication
                    .observe_deadline(label, deadline, clock.utc)
                    .await?;
                continue;
            }
            let recovery = self.recovery(label)?;
            if clock.utc <= deadline {
                if !recovery.md_recovery_complete || !recovery.publication_queue_drained {
                    continue;
                }
                let mut feed = self.feed.context("V1 terminal feed missing")?;
                feed.gap_resolved =
                    recovery.md_recovery_complete && recovery.publication_queue_drained;
                self.core.update_feed(feed, clock)?;
                if buffer.bar.origin == DataOrigin::Live {
                    if !matches!(
                        self.core.propose_gateway_terminal(
                            &buffer.bar,
                            buffer.first,
                            buffer.last,
                            buffer.receipt.subscription.generation,
                            clock
                        ),
                        Ok(Some(_))
                    ) {
                        continue;
                    }
                } else if !feed.connected
                    || !feed.subscribed
                    || clock.utc - feed.last_rx_utc > self.policy.max_heartbeat_age_seconds
                {
                    continue;
                }
            }
            self.emit(&buffer, clock, "session_boundary_ws", tx).await?;
            self.current.get_mut(&symbol).unwrap().proposed = true;
            self.publication
                .observe_deadline(label, deadline, clock.utc)
                .await?;
        }
        Ok(())
    }
}

struct AccountSenders {
    positions: mpsc::Sender<crate::models::PositionEvent>,
    orders: mpsc::Sender<crate::models::OrderEvent>,
    stops: mpsc::Sender<crate::models::StopOrderEvent>,
    trades: mpsc::Sender<crate::models::TradeEvent>,
    control: mpsc::Sender<RouterControl>,
}
impl AccountSenders {
    async fn send(&self, value: &Value) {
        if let Some(code) = value
            .get("httpCode")
            .and_then(Value::as_i64)
            .filter(|code| matches!(code, 401 | 403))
        {
            let _ = self.control.send(RouterControl::AuthError(code)).await;
        } else if let Some(trade) = parse_trade(value) {
            let _ = self.trades.send(trade).await;
        } else if let Some(position) = parse_position(value) {
            let _ = self.positions.send(position).await;
        } else if let Some(stop) = parse_stop_order(value) {
            let _ = self.stops.send(stop).await;
        } else if let Some(order) = parse_order(value) {
            let _ = self.orders.send(order).await;
        }
    }
}

impl Router {
    pub async fn start_gateway_v1(
        policy: TerminalPolicy,
        coverage: CoveragePolicy,
        publication: Arc<Publication>,
    ) -> Result<(mpsc::Sender<RouterCommand>, RouterStreams)> {
        let mut state = State::new(policy, coverage, publication.clone())?;
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1024);
        let (bars_tx, bars_rx) = mpsc::channel(1024);
        let (positions, positions_rx) = mpsc::channel(1024);
        let (orders, orders_rx) = mpsc::channel(1024);
        let (stops, stop_orders_rx) = mpsc::channel(1024);
        let (trades, trades_rx) = mpsc::channel(1024);
        let (control, control_rx) = mpsc::channel::<RouterControl>(32);
        let accounts = AccountSenders {
            positions,
            orders,
            stops,
            trades,
            control,
        };
        let owner = publication.clone();
        tokio::spawn(async move {
            while let Some(command) = cmd_rx.recv().await {
                if let RouterCommand::V1(event) = command
                    && let Err(error) = state.event(event, &bars_tx, &accounts).await
                {
                    owner.fail("gateway_v1_router_integrity_fault");
                    warn!(error=%format!("{error:#}"),"V1 router integrity failure; preserve evidence");
                    break;
                }
            }
        });
        Ok((
            cmd_tx,
            RouterStreams {
                publication: Some(publication),
                bars_rx,
                positions_rx,
                orders_rx,
                stop_orders_rx,
                trades_rx,
                control_rx,
            },
        ))
    }
}

#[cfg(test)]
mod tests;
