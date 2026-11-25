use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Duration};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::{info, warn};

use super::{
    Router, RouterCommand, RouterControl, RouterStreams, parse_bars, parse_order, parse_position,
    parse_stop_order, parse_trade, publication::Publication,
};
use crate::{
    models::{BarEvent, DataOrigin},
    terminal_bar::{Clock, FeedEvidence, TerminalFinalizer, TerminalPolicy},
};

#[derive(Clone)]
struct Buffered {
    bar: BarEvent,
    first: i64,
    last: i64,
    generation: u64,
    proposed: bool,
}

struct State {
    policy: TerminalPolicy,
    core: TerminalFinalizer,
    feed: Option<FeedEvidence>,
    current: HashMap<String, Buffered>,
    cutoff: Option<i64>,
    origin: DataOrigin,
    publication: Arc<Publication>,
    terminal_error: Option<(i64, String)>,
}

impl State {
    fn new(policy: TerminalPolicy, publication: Arc<Publication>) -> Result<Self> {
        Ok(Self {
            core: TerminalFinalizer::new(policy.clone())?,
            policy,
            publication,
            feed: None,
            current: HashMap::new(),
            cutoff: None,
            origin: DataOrigin::History,
            terminal_error: None,
        })
    }

    fn feed(&mut self, feed: FeedEvidence, clock: Clock) -> Result<()> {
        if self
            .feed
            .is_some_and(|old| feed.generation < old.generation)
        {
            return Ok(());
        }
        if self
            .feed
            .is_none_or(|old| old.generation != feed.generation)
            || !feed.connected
        {
            self.current.clear();
        }
        self.core.update_feed(feed, clock)?;
        self.feed = Some(feed);
        Ok(())
    }

    async fn emit(
        &self,
        bar: BarEvent,
        mut evidence: Value,
        tx: &mpsc::Sender<BarEvent>,
    ) -> Result<()> {
        if bar.origin == DataOrigin::Live
            && local_date(bar.close_time_utc)? >= self.policy.first_live_session
            && self.policy.symbols[&bar.symbol].terminal_label(local_date(bar.close_time_utc)?)
                == Some(bar.close_time_utc)
        {
            evidence["publication_deadline_utc"] =
                json!(bar.close_time_utc + 600 + self.policy.max_lateness_seconds);
        }
        if self.publication.stage(&bar, evidence)? {
            tx.send(bar)
                .await
                .context("gateway_v1 bar consumer stopped")?;
        }
        Ok(())
    }

    async fn bar(
        &mut self,
        bar: BarEvent,
        received: i64,
        tx: &mpsc::Sender<BarEvent>,
    ) -> Result<()> {
        ensure!(
            bar.close_time_utc <= received && bar.v.is_finite() && bar.l > 0.,
            "future gateway_v1 bar receipt"
        );
        if bar.close_time_utc <= 0
            || bar.close_time_utc % 600 != 0
            || ![bar.o, bar.h, bar.l, bar.c, bar.v]
                .iter()
                .all(|x| x.is_finite())
            || bar.l <= 0.
            || bar.v < 0.
            || bar.h < bar.o.max(bar.c)
            || bar.l > bar.o.min(bar.c)
        {
            warn!(
                symbol = bar.symbol,
                label = bar.close_time_utc,
                "gateway_v1 invalid raw candle update; not accepted"
            );
            if self
                .current
                .get(&bar.symbol)
                .is_some_and(|old| old.bar.close_time_utc == bar.close_time_utc)
            {
                self.current.remove(&bar.symbol);
            }
            return Ok(());
        }
        let generation = self.feed.context("gateway_v1 feed missing")?.generation;
        if self
            .publication
            .confirmed()
            .is_some_and(|last| bar.close_time_utc <= last)
        {
            self.publication.audit(bar, received, generation).await?;
            return Ok(());
        }
        if bar.origin != DataOrigin::Live {
            return self
                .emit(
                    bar,
                    json!({"kind":"history","received_at_utc":received,"generation":generation}),
                    tx,
                )
                .await;
        }
        if let Some(old) = self.current.get(&bar.symbol).cloned() {
            if bar.close_time_utc < old.bar.close_time_utc {
                self.publication.audit(bar, received, generation).await?;
                return Ok(());
            }
            if bar.close_time_utc == old.bar.close_time_utc {
                if !old.proposed {
                    ensure!(received >= old.last, "gateway_v1 receipt clock reversed");
                    self.current.insert(
                        bar.symbol.clone(),
                        Buffered {
                            bar,
                            last: received,
                            ..old
                        },
                    );
                } else {
                    self.publication.audit(bar, received, generation).await?;
                }
                return Ok(());
            }
            if !old.proposed && local_date(old.bar.close_time_utc)? == local_date(received)? {
                let delay = received - old.bar.close_time_utc - 600;
                let terminal = local_date(old.bar.close_time_utc)?
                    >= self.policy.first_live_session
                    && self.policy.symbols[&old.bar.symbol]
                        .terminal_label(local_date(old.bar.close_time_utc)?)
                        == Some(old.bar.close_time_utc);
                if terminal && delay > self.policy.max_lateness_seconds {
                    self.terminal_error(old.bar.close_time_utc, "terminal_bar_outside_deadline");
                    self.publication
                        .audit(old.bar, received, generation)
                        .await?;
                    self.current.insert(
                        bar.symbol.clone(),
                        Buffered {
                            bar,
                            first: received,
                            last: received,
                            generation,
                            proposed: false,
                        },
                    );
                    return Ok(());
                }
                if delay > self.policy.max_lateness_seconds {
                    let mut health = self.publication.health.write();
                    let status = health.gateway_v1.as_mut().unwrap();
                    status.ordinary_delayed_total += 1;
                    status.last_ordinary_delay_seconds = Some(delay);
                    info!(
                        symbol = old.bar.symbol,
                        label = old.bar.close_time_utc,
                        received_at_utc = received,
                        lateness_seconds = delay,
                        "gateway_v1 ordinary bar delayed; collection continues"
                    );
                }
                self.emit(
                    old.bar.clone(),
                    json!({"kind":"next_timestamp","generation":generation,
                    "terminal":terminal,
                    "first_received_at_utc":old.first,"last_received_at_utc":old.last,
                    "observation_cutoff_utc":received,"next_label_utc":bar.close_time_utc}),
                    tx,
                )
                .await?;
            }
        }
        self.current.insert(
            bar.symbol.clone(),
            Buffered {
                bar,
                first: received,
                last: received,
                generation,
                proposed: false,
            },
        );
        Ok(())
    }

    async fn tick(&mut self, clock: Clock, tx: &mpsc::Sender<BarEvent>) -> Result<()> {
        let day = local_date(clock.utc)?;
        for (symbol, calendar) in self.policy.symbols.clone() {
            let Some(label) = calendar.terminal_label(day) else {
                continue;
            };
            if day < self.policy.first_live_session
                || clock.utc < label + 600 + self.policy.grace_seconds
            {
                continue;
            }
            if self
                .publication
                .confirmed()
                .is_some_and(|last| last >= label)
            {
                continue;
            }
            if self.publication.pending(label) {
                if clock.utc > label + 600 + self.policy.max_lateness_seconds {
                    self.terminal_error(label, "terminal_publication_unresolved_after_deadline");
                }
                continue;
            }
            let Some(buffer) = self
                .current
                .get(&symbol)
                .cloned()
                .filter(|b| b.bar.close_time_utc == label)
            else {
                if clock.utc > label + 600 + self.policy.max_lateness_seconds {
                    self.terminal_error(label, "terminal_candle_missing");
                }
                continue;
            };
            if buffer.proposed {
                continue;
            }
            // Full Trading readiness also needs CWS/account snapshots. Terminal
            // eligibility uses the drained MD prefix, not those unrelated gates.
            let mut feed = self.feed.context("gateway_v1 terminal feed missing")?;
            feed.gap_resolved =
                !self.publication.pending_before(label) && buffer.generation == feed.generation;
            self.core.update_feed(feed, clock)?;
            match self.core.propose_gateway_terminal(
                &buffer.bar,
                buffer.first,
                buffer.last,
                buffer.generation,
                clock,
            ) {
                Ok(Some(release)) => {
                    self.emit(
                        buffer.bar.clone(),
                        json!({"kind":"session_boundary_ws","release":release}),
                        tx,
                    )
                    .await?;
                    self.current.get_mut(&symbol).unwrap().proposed = true;
                }
                Ok(None) => {}
                Err(error) => self.terminal_error(label, &format!("{error:#}")),
            }
        }
        Ok(())
    }

    fn terminal_error(&mut self, label: i64, reason: &str) {
        let entry = (label, reason.to_string());
        if self.terminal_error.as_ref() != Some(&entry) {
            warn!(
                label,
                reason, "gateway_v1 terminal release withheld; no synthetic bar"
            );
            self.publication
                .health
                .write()
                .gateway_v1
                .as_mut()
                .unwrap()
                .last_terminal_error = Some(reason.to_string());
            self.terminal_error = Some(entry);
        }
    }
}

fn local_date(ts: i64) -> Result<chrono::NaiveDate> {
    Ok(DateTime::from_timestamp(ts, 0)
        .context("invalid gateway clock")?
        .naive_utc()
        .checked_add_signed(Duration::hours(3))
        .context("gateway date overflow")?
        .date())
}

impl Router {
    pub async fn start_gateway_v1(
        policy: TerminalPolicy,
        publication: Arc<Publication>,
    ) -> Result<(mpsc::Sender<RouterCommand>, RouterStreams)> {
        let mut state = State::new(policy, publication.clone())?;
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1024);
        let (bars_tx, bars_rx) = mpsc::channel(1024);
        let (positions_tx, positions_rx) = mpsc::channel(1024);
        let (orders_tx, orders_rx) = mpsc::channel(1024);
        let (stop_orders_tx, stop_orders_rx) = mpsc::channel(1024);
        let (trades_tx, trades_rx) = mpsc::channel(1024);
        let (control_tx, control_rx) = mpsc::channel(32);
        let owner = publication.clone();
        tokio::spawn(async move {
            while let Some(command) = cmd_rx.recv().await {
                let result = async {
                    match command {
                        RouterCommand::GatewayFeed { feed, clock } => state.feed(feed, clock)?,
                        RouterCommand::GatewayDrained { clock } => {
                            state.tick(clock, &bars_tx).await?
                        }
                        RouterCommand::UpdateSubscribeWallclock {
                            wallclock_ts,
                            history_origin,
                        } => {
                            state.cutoff = Some(wallclock_ts - 1200);
                            state.origin = history_origin;
                        }
                        RouterCommand::GatewayFrame {
                            value,
                            generation,
                            received_at_utc,
                        } => {
                            if state.feed.is_none_or(|feed| feed.generation != generation) {
                                return Ok(());
                            }
                            if let Some(code) = value.get("httpCode").and_then(Value::as_i64) {
                                if matches!(code, 401 | 403) {
                                    let _ = control_tx.send(RouterControl::AuthError(code)).await;
                                }
                                return Ok(());
                            }
                            let bars = parse_bars(&value, state.cutoff, state.origin);
                            if !bars.is_empty() {
                                for bar in bars {
                                    state.bar(bar, received_at_utc, &bars_tx).await?;
                                }
                            } else if let Some(trade) = parse_trade(&value) {
                                let _ = trades_tx.send(trade).await;
                            } else if let Some(position) = parse_position(&value) {
                                let _ = positions_tx.send(position).await;
                            } else if let Some(stop) = parse_stop_order(&value) {
                                let _ = stop_orders_tx.send(stop).await;
                            } else if let Some(order) = parse_order(&value) {
                                let _ = orders_tx.send(order).await;
                            }
                        }
                    }
                    Ok::<(), anyhow::Error>(())
                }
                .await;
                if let Err(error) = result {
                    owner.fail("gateway_v1_router_fault");
                    warn!(error=%format!("{error:#}"),"gateway_v1 router failed; operator review required");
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
