use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicI64, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::auth::TokenProvider;
use crate::config::AlorGatewayConfig;
use crate::data_quality::{IgnoredReason, PendingAcks};
use crate::gateway_events::{GatewayEvent, log_event};
use crate::health::ResyncMode;
use crate::models::DataOrigin;
use crate::ws_subscriptions::{
    build_bars_subscribe, build_orders_subscribe, build_positions_subscribe,
    build_stop_orders_subscribe, build_trades_subscribe, build_unsubscribe,
};

#[derive(Debug)]
pub enum WsEvent {
    V1(Box<crate::gateway_v1::MdEvent>),
    Raw {
        value: Value,
        generation: u64,
        /// Original receipt and payload travel together, including queue delays.
        received_at_utc: Option<i64>,
    },
    Conn {
        event: ConnEvent,
        generation: u64,
    },
    Subscribed {
        wallclock_ts: i64,
        history_origin: DataOrigin,
        bars_from_ts: i64,
        skip_history: bool,
        generation: u64,
    },
    SubscriptionAck {
        subscription_type: String,
        generation: u64,
    },
    SubscriptionStats {
        desired: u32,
        active: u32,
        pending_acks: PendingAcks,
        generation: u64,
    },
    WsRx {
        ts: i64,
        generation: u64,
    },
    Ignored {
        symbol: Option<String>,
        reason: IgnoredReason,
        generation: u64,
    },
}

#[derive(Debug)]
pub enum ConnEvent {
    Connected,
    Disconnected,
    Reconnecting,
}

#[derive(Debug, Clone)]
pub struct WsHubHandle {
    cmd_tx: mpsc::Sender<HubCommand>,
    backfill_plan: Arc<RwLock<BackfillPlan>>,
}

#[derive(Debug)]
enum HubCommand {
    Resubscribe { from_ts: Option<i64> },
    Reconnect,
    Shutdown,
}

#[derive(Debug, Clone)]
struct Subscription {
    guid: String,
    symbol: String,
    subscription_type: String,
    is_active: bool,
}

#[derive(Debug, Default)]
struct SubscriptionManager {
    desired_subscriptions: HashMap<String, Subscription>,
    active_subscriptions: HashMap<String, Subscription>,
    v1: Option<crate::gateway_v1::producer::Producer>,
    v1_history_origin: Option<DataOrigin>,
}

impl SubscriptionManager {
    fn add_subscription(&mut self, subscription: Subscription) {
        let duplicate_pending_guid =
            self.desired_subscriptions
                .iter()
                .find_map(|(guid, existing)| {
                    (existing.subscription_type == subscription.subscription_type
                        && existing.symbol == subscription.symbol)
                        .then(|| guid.clone())
                });
        if let Some(guid) = duplicate_pending_guid {
            self.desired_subscriptions.remove(&guid);
        }
        self.desired_subscriptions
            .insert(subscription.guid.clone(), subscription);
    }

    fn activate_subscription(&mut self, guid: &str) -> Option<Subscription> {
        if let Some(mut subscription) = self.desired_subscriptions.remove(guid) {
            subscription.is_active = true;
            self.active_subscriptions
                .insert(guid.to_string(), subscription.clone());
            return Some(subscription);
        }
        None
    }

    fn reset(&mut self) {
        self.desired_subscriptions.clear();
        self.active_subscriptions.clear();
    }

    fn desired_count(&self) -> u32 {
        self.desired_subscriptions.len() as u32 + self.active_subscriptions.len() as u32
    }

    fn active_count(&self) -> u32 {
        self.active_subscriptions.len() as u32
    }

    fn is_active_guid(&self, guid: &str) -> bool {
        self.active_subscriptions.contains_key(guid)
    }

    fn pending_counts(&self) -> PendingAcks {
        let mut pending = PendingAcks::default();
        for subscription in self.desired_subscriptions.values() {
            match subscription.subscription_type.as_str() {
                "bars" => pending.bars += 1,
                "positions" => pending.positions += 1,
                "orders" => pending.orders += 1,
                "stop_orders" => pending.orders += 1,
                _ => {}
            }
        }
        pending
    }

    fn all_guids(&self) -> Vec<String> {
        let mut guids =
            Vec::with_capacity(self.desired_subscriptions.len() + self.active_subscriptions.len());
        guids.extend(self.active_subscriptions.keys().cloned());
        guids.extend(self.desired_subscriptions.keys().cloned());
        guids.sort();
        guids.dedup();
        guids
    }
}

pub struct WsHub;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubscriptionScope {
    Trading,
    TradingTerminalV1,
    MarketDataOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnectionExit {
    RequestedShutdown,
    EventConsumerDropped,
    RemoteClose,
    RemoteEof,
}

struct ConnectionContext {
    generation: u64,
    scope: SubscriptionScope,
    clock_origin: Instant,
}

impl ConnectionExit {
    fn reconnects(self, scope: SubscriptionScope) -> bool {
        scope != SubscriptionScope::Trading && matches!(self, Self::RemoteClose | Self::RemoteEof)
    }
}

impl WsHub {
    pub fn start(
        cfg: AlorGatewayConfig,
        token_provider: TokenProvider,
    ) -> (WsHubHandle, mpsc::Receiver<WsEvent>) {
        let scope = if cfg
            .terminal_bar
            .as_ref()
            .is_some_and(|policy| policy.enabled)
        {
            SubscriptionScope::TradingTerminalV1
        } else {
            SubscriptionScope::Trading
        };
        Self::start_scoped(cfg, token_provider, scope)
    }

    /// Bars/auth/reconnect only. No account subscriptions or CWS are started.
    /// This is a transport building block, not a complete durable MD source.
    pub fn start_market_data_only(
        cfg: AlorGatewayConfig,
        token_provider: TokenProvider,
    ) -> (WsHubHandle, mpsc::Receiver<WsEvent>) {
        Self::start_scoped(cfg, token_provider, SubscriptionScope::MarketDataOnly)
    }

    fn start_scoped(
        cfg: AlorGatewayConfig,
        token_provider: TokenProvider,
        scope: SubscriptionScope,
    ) -> (WsHubHandle, mpsc::Receiver<WsEvent>) {
        let (event_tx, event_rx) = mpsc::channel(1024);
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let backfill_plan = Arc::new(RwLock::new(BackfillPlan::cold()));
        let backfill_plan_task = backfill_plan.clone();

        let generation = Arc::new(AtomicU64::new(0));
        let clock_origin = Instant::now();
        tokio::spawn(async move {
            let mut attempt: u64 = 0;
            let mut backoff = Duration::from_millis(cfg.backoff_initial_ms);
            loop {
                let current_generation = generation.fetch_add(1, Ordering::SeqCst) + 1;
                if event_tx
                    .send(WsEvent::Conn {
                        event: ConnEvent::Reconnecting,
                        generation: current_generation,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
                attempt += 1;
                log_event(GatewayEvent::Reconnecting { attempt });
                match connect_and_run(
                    &cfg,
                    &token_provider,
                    &event_tx,
                    &mut cmd_rx,
                    backfill_plan_task.clone(),
                    ConnectionContext {
                        generation: current_generation,
                        scope,
                        clock_origin,
                    },
                )
                .await
                {
                    Ok(reason) if reason.reconnects(scope) => {
                        warn!(?reason, "ws hub remote stream ended; reconnecting");
                    }
                    Ok(reason) => {
                        info!(?reason, "ws hub ended gracefully");
                        break;
                    }
                    Err(error) => {
                        warn!(?error, "ws hub error; reconnecting");
                    }
                }
                if event_tx
                    .send(WsEvent::Conn {
                        event: ConnEvent::Disconnected,
                        generation: current_generation,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
                tokio::time::sleep(jittered(backoff)).await;
                backoff = next_backoff(backoff, &cfg);
            }
        });

        (
            WsHubHandle {
                cmd_tx,
                backfill_plan,
            },
            event_rx,
        )
    }
}

impl WsHubHandle {
    pub async fn resubscribe_all(&self) {
        let _ = self
            .cmd_tx
            .send(HubCommand::Resubscribe { from_ts: None })
            .await;
    }

    pub async fn resubscribe_from(&self, from_ts: i64) {
        let _ = self
            .cmd_tx
            .send(HubCommand::Resubscribe {
                from_ts: Some(from_ts),
            })
            .await;
    }

    pub async fn reconnect(&self) {
        let _ = self.cmd_tx.send(HubCommand::Reconnect).await;
    }

    pub async fn shutdown(&self) {
        let _ = self.cmd_tx.send(HubCommand::Shutdown).await;
    }

    pub fn set_backfill_plan(&self, plan: BackfillPlan) {
        *self.backfill_plan.write() = plan;
    }

    pub fn backfill_plan(&self) -> BackfillPlan {
        self.backfill_plan.read().clone()
    }
}

#[derive(Debug, Clone)]
pub struct BackfillPlan {
    pub mode: ResyncMode,
    pub from_ts: Option<i64>,
    pub gap_sec: u64,
}

impl BackfillPlan {
    pub fn cold() -> Self {
        Self {
            mode: ResyncMode::Cold,
            from_ts: None,
            gap_sec: 0,
        }
    }
}

async fn connect_and_run(
    cfg: &AlorGatewayConfig,
    token_provider: &TokenProvider,
    event_tx: &mpsc::Sender<WsEvent>,
    cmd_rx: &mut mpsc::Receiver<HubCommand>,
    backfill_plan: Arc<RwLock<BackfillPlan>>,
    context: ConnectionContext,
) -> anyhow::Result<ConnectionExit> {
    let ConnectionContext {
        generation,
        scope,
        clock_origin,
    } = context;
    let token = token_provider
        .access_token_with_context("ws_hub_connect")
        .await?;
    let (ws_stream, _) = tokio_tungstenite::connect_async(&cfg.ws_url).await?;
    let (mut ws_sink, mut ws_stream) = ws_stream.split();
    let mut subscription_manager = SubscriptionManager::default();
    if scope == SubscriptionScope::TradingTerminalV1 {
        subscription_manager.v1 = Some(crate::gateway_v1::producer::Producer::new(
            generation,
            clock_origin,
        ));
    }
    let last_ws_rx_ts = Arc::new(AtomicI64::new(Utc::now().timestamp()));
    let mut heartbeat = tokio::time::interval(Duration::from_secs(cfg.ws_ping_interval_sec));

    info!("ws hub connected");
    log_event(GatewayEvent::Connected);
    let _ = event_tx
        .send(WsEvent::Conn {
            event: ConnEvent::Connected,
            generation,
        })
        .await;

    let subscribe_wallclock_ts = Utc::now().timestamp();
    let skip_history = backfill_plan.read().from_ts.is_none() && cfg.skip_history_bars;
    let history_origin = if skip_history {
        DataOrigin::Live
    } else {
        match backfill_plan.read().mode {
            ResyncMode::Warm => DataOrigin::HistoryGap,
            ResyncMode::Cold => DataOrigin::History,
        }
    };
    subscription_manager.v1_history_origin = Some(history_origin);
    let plan = backfill_plan.read().clone();
    let bars_from_ts = plan.from_ts.unwrap_or(cfg.from_ts);
    let skip_history = plan.from_ts.is_none() && cfg.skip_history_bars;
    let _ = event_tx
        .send(WsEvent::Subscribed {
            wallclock_ts: subscribe_wallclock_ts,
            history_origin,
            bars_from_ts,
            skip_history,
            generation,
        })
        .await;
    subscription_manager.reset();
    let _ = event_tx
        .send(WsEvent::SubscriptionStats {
            desired: subscription_manager.desired_count(),
            active: subscription_manager.active_count(),
            pending_acks: subscription_manager.pending_counts(),
            generation,
        })
        .await;
    let mut bars_guid_map = subscribe_all(
        cfg,
        token.token(),
        &mut ws_sink,
        &mut ws_stream,
        plan.from_ts,
        bars_from_ts,
        skip_history,
        event_tx,
        &mut subscription_manager,
        &last_ws_rx_ts,
        cfg.subscribe_ack_timeout_ms,
        cfg.subscribe_ack_retries,
        generation,
        scope,
    )
    .await?;

    let mut terminal_tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(HubCommand::Resubscribe { from_ts }) => {
                        info!("ws hub resubscribe requested");
                        log_event(GatewayEvent::ResyncStarted {
                            mode: backfill_plan.read().mode,
                            reason: "resubscribe",
                        });
                        let subscribe_wallclock_ts = Utc::now().timestamp();
                        let skip_history = backfill_plan.read().from_ts.is_none() && cfg.skip_history_bars;
                        let history_origin = if skip_history {
                            DataOrigin::Live
                        } else {
                            match backfill_plan.read().mode {
                                ResyncMode::Warm => DataOrigin::HistoryGap,
                                ResyncMode::Cold => DataOrigin::History,
                            }
                        };
                        subscription_manager.v1_history_origin = Some(history_origin);
                        let bars_from_ts = from_ts.unwrap_or(cfg.from_ts);
                        let skip_history = from_ts.is_none() && cfg.skip_history_bars;
                        let _ = event_tx
                            .send(WsEvent::Subscribed {
                                wallclock_ts: subscribe_wallclock_ts,
                                history_origin,
                                bars_from_ts,
                                skip_history,
                                generation,
                            })
                            .await;
                        subscription_manager.reset();
                        let _ = event_tx
                            .send(WsEvent::SubscriptionStats {
                                desired: subscription_manager.desired_count(),
                                active: subscription_manager.active_count(),
                                pending_acks: subscription_manager.pending_counts(),
                                generation,
                            })
                            .await;
                        bars_guid_map = subscribe_all(
                            cfg,
                            token.token(),
                            &mut ws_sink,
                            &mut ws_stream,
                            from_ts,
                            bars_from_ts,
                            skip_history,
                            event_tx,
                            &mut subscription_manager,
                            &last_ws_rx_ts,
                            cfg.subscribe_ack_timeout_ms,
                            cfg.subscribe_ack_retries,
                            generation,
                            scope,
                        )
                        .await?;
                        log_event(GatewayEvent::ResyncDone {
                            mode: backfill_plan.read().mode,
                            gap_sec: backfill_plan.read().gap_sec,
                            bars_backfilled: 0,
                        });
                    }
                    Some(HubCommand::Reconnect) => {
                        info!("ws hub reconnect requested");
                        return Err(anyhow::anyhow!("forced reconnect"));
                    }
                    Some(HubCommand::Shutdown) | None => {
                        info!("ws hub shutdown requested");
                        if let Err(error) = best_effort_unsubscribe_all(
                            &mut ws_sink,
                            &subscription_manager,
                            token.token(),
                        )
                        .await
                        {
                            warn!(?error, "best-effort unsubscribe failed during shutdown");
                        }
                        if scope == SubscriptionScope::MarketDataOnly {
                            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                                ws_sink.send(Message::Close(None)).await?;
                                while let Some(frame) = ws_stream.next().await {
                                    if matches!(frame?, Message::Close(_)) { break; }
                                }
                                Ok::<(), tokio_tungstenite::tungstenite::Error>(())
                            }).await;
                        }
                        return Ok(ConnectionExit::RequestedShutdown);
                    }
                }
            }
            _ = heartbeat.tick() => {
                let now = Utc::now().timestamp();
                let idle_age = now - last_ws_rx_ts.load(Ordering::SeqCst);
                if idle_age > cfg.ws_idle_timeout_sec as i64 {
                    return Err(anyhow::anyhow!("ws idle timeout"));
                }
                if idle_age > cfg.ws_ping_timeout_sec as i64 {
                    return Err(anyhow::anyhow!("ws ping timeout"));
                }
                ws_sink.send(Message::Ping(Vec::new().into())).await?;
            }
            msg = ws_stream.next() => {
                match msg {
                    Some(Ok(Message::Text(txt))) => {
                        let now = Utc::now().timestamp();
                        last_ws_rx_ts.store(now, Ordering::SeqCst);
                        if scope == SubscriptionScope::Trading {
                            let _ = event_tx
                                .send(WsEvent::WsRx { ts: now, generation })
                                .await;
                        }
                        tracing::trace!(payload = %txt, "ws recv text");
                        match serde_json::from_str::<Value>(&txt) {
                            Ok(val) => {
                                let val = attach_symbol(val, &bars_guid_map);
                                if let Some(guid) = guid_of(&val) {
                                    let symbol = bars_guid_map.get(&guid).cloned();
                                    if !subscription_manager.is_active_guid(&guid) {
                                        let reason = if symbol.is_some() {
                                            IgnoredReason::InactiveGuid
                                        } else {
                                            IgnoredReason::UnknownGuid
                                        };
                                        let _ = event_tx
                                            .send(WsEvent::Ignored { symbol, reason, generation })
                                            .await;
                                        continue;
                                    }
                                }
                                if send_raw_event(&mut subscription_manager,event_tx,val,
                                    &bars_guid_map,generation,now).await.is_err() {
                                    return Ok(ConnectionExit::EventConsumerDropped);
                                }
                            }
                            Err(_) => {
                                let _ = event_tx
                                    .send(WsEvent::Ignored {
                                        symbol: None,
                                        reason: IgnoredReason::JsonParseError,
                                        generation,
                                    })
                                    .await;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let now = Utc::now().timestamp();
                        last_ws_rx_ts.store(now, Ordering::SeqCst);
                        let _ = event_tx
                            .send(WsEvent::WsRx { ts: now, generation })
                            .await;
                        ws_sink.send(Message::Pong(payload)).await?;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        let now = Utc::now().timestamp();
                        last_ws_rx_ts.store(now, Ordering::SeqCst);
                        let _ = event_tx
                            .send(WsEvent::WsRx { ts: now, generation })
                            .await;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        info!(?frame, "ws close received");
                        return Ok(ConnectionExit::RemoteClose);
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(error.into()),
                    None => return Ok(ConnectionExit::RemoteEof),
                }
            }
            _ = terminal_tick.tick(), if scope == SubscriptionScope::TradingTerminalV1 => {
                if let Some(producer) = &subscription_manager.v1 {
                    // The same task parsed and sent every earlier received frame.
                    // No supervisor queue-emptiness guess or second timer publisher.
                    let fence = producer.fence(last_ws_rx_ts.load(Ordering::SeqCst))?;
                    event_tx.send(WsEvent::V1(Box::new(fence))).await
                        .map_err(|_|anyhow::anyhow!("V1 fence consumer stopped"))?;
                }
            }
        }
    }
}

async fn send_raw_event(
    manager: &mut SubscriptionManager,
    tx: &mpsc::Sender<WsEvent>,
    value: Value,
    bars_guids: &HashMap<String, String>,
    generation: u64,
    received: i64,
) -> anyhow::Result<()> {
    let event = if let Some(producer) = &mut manager.v1 {
        let is_bar = guid_of(&value).is_some_and(|guid| bars_guids.contains_key(&guid));
        WsEvent::V1(Box::new(producer.frame(value, is_bar, received)?))
    } else {
        WsEvent::Raw {
            value,
            generation,
            received_at_utc: Some(received),
        }
    };
    tx.send(event)
        .await
        .map_err(|_| anyhow::anyhow!("WS raw consumer stopped"))
}

async fn best_effort_unsubscribe_all(
    ws_sink: &mut (
             impl futures_util::sink::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
             + Unpin
         ),
    subscription_manager: &SubscriptionManager,
    access_token: &str,
) -> anyhow::Result<()> {
    let guids = subscription_manager.all_guids();
    if guids.is_empty() {
        return Ok(());
    }

    for guid in guids {
        let payload = build_unsubscribe(&guid, access_token);
        ws_sink.send(Message::Text(payload.into())).await?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn subscribe_all(
    cfg: &AlorGatewayConfig,
    token: &str,
    ws_sink: &mut (
             impl futures_util::sink::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
             + Unpin
         ),
    ws_stream: &mut (
             impl futures_util::stream::Stream<
        Item = Result<Message, tokio_tungstenite::tungstenite::Error>,
    > + Unpin
         ),
    from_ts: Option<i64>,
    bars_from_ts: i64,
    skip_history: bool,
    event_tx: &mpsc::Sender<WsEvent>,
    subscription_manager: &mut SubscriptionManager,
    last_ws_rx_ts: &Arc<AtomicI64>,
    subscribe_ack_timeout_ms: u64,
    subscribe_ack_retries: u8,
    generation: u64,
    scope: SubscriptionScope,
) -> anyhow::Result<HashMap<String, String>> {
    let mut bars_guid_map = HashMap::new();
    debug!(
        bars_from_ts,
        bars_from_ts_rfc3339 = %format_ts(bars_from_ts),
        skip_history,
        "ws bars subscribe window"
    );
    for symbol in &cfg.symbols {
        let mut attempt = 0;
        loop {
            let (guid, msg) = build_bars_subscribe(cfg, symbol, token, bars_from_ts, skip_history);
            if let Some(producer) = &mut subscription_manager.v1 {
                let started = producer.begin(
                    guid.clone(),
                    symbol.clone(),
                    bars_from_ts,
                    subscription_manager
                        .v1_history_origin
                        .unwrap_or(DataOrigin::History),
                );
                event_tx
                    .send(WsEvent::V1(Box::new(started)))
                    .await
                    .map_err(|_| anyhow::anyhow!("V1 subscribe consumer stopped"))?;
            }
            bars_guid_map.insert(guid.clone(), symbol.clone());
            subscription_manager.add_subscription(Subscription {
                guid: guid.clone(),
                symbol: symbol.clone(),
                subscription_type: "bars".to_string(),
                is_active: false,
            });
            let _ = event_tx
                .send(WsEvent::SubscriptionStats {
                    desired: subscription_manager.desired_count(),
                    active: subscription_manager.active_count(),
                    pending_acks: subscription_manager.pending_counts(),
                    generation,
                })
                .await;
            if send_and_ack(
                ws_sink,
                ws_stream,
                &guid,
                &msg,
                "bars",
                event_tx,
                &bars_guid_map,
                subscription_manager,
                last_ws_rx_ts,
                subscribe_ack_timeout_ms,
                generation,
                scope,
            )
            .await
            .is_ok()
            {
                break;
            }
            attempt += 1;
            if attempt >= subscribe_ack_retries {
                return Err(anyhow::anyhow!("ws subscribe retry exceeded"));
            }
        }
    }

    if scope == SubscriptionScope::MarketDataOnly {
        return Ok(bars_guid_map);
    }

    let positions_skip_history = if from_ts.is_some() {
        false
    } else {
        cfg.skip_history_positions
    };
    let mut attempt = 0;
    loop {
        let (guid, msg) = build_positions_subscribe(cfg, token, positions_skip_history);
        subscription_manager.add_subscription(Subscription {
            guid: guid.clone(),
            symbol: cfg.portfolio.clone(),
            subscription_type: "positions".to_string(),
            is_active: false,
        });
        let _ = event_tx
            .send(WsEvent::SubscriptionStats {
                desired: subscription_manager.desired_count(),
                active: subscription_manager.active_count(),
                pending_acks: subscription_manager.pending_counts(),
                generation,
            })
            .await;
        if send_and_ack(
            ws_sink,
            ws_stream,
            &guid,
            &msg,
            "positions",
            event_tx,
            &bars_guid_map,
            subscription_manager,
            last_ws_rx_ts,
            subscribe_ack_timeout_ms,
            generation,
            scope,
        )
        .await
        .is_ok()
        {
            break;
        }
        attempt += 1;
        if attempt >= subscribe_ack_retries {
            return Err(anyhow::anyhow!("ws subscribe retry exceeded"));
        }
    }

    let orders_skip_history = if from_ts.is_some() {
        false
    } else {
        cfg.skip_history_orders
    };
    let mut attempt = 0;
    loop {
        let (guid, msg) = build_orders_subscribe(cfg, token, orders_skip_history);
        subscription_manager.add_subscription(Subscription {
            guid: guid.clone(),
            symbol: cfg.portfolio.clone(),
            subscription_type: "orders".to_string(),
            is_active: false,
        });
        let _ = event_tx
            .send(WsEvent::SubscriptionStats {
                desired: subscription_manager.desired_count(),
                active: subscription_manager.active_count(),
                pending_acks: subscription_manager.pending_counts(),
                generation,
            })
            .await;
        if send_and_ack(
            ws_sink,
            ws_stream,
            &guid,
            &msg,
            "orders",
            event_tx,
            &bars_guid_map,
            subscription_manager,
            last_ws_rx_ts,
            subscribe_ack_timeout_ms,
            generation,
            scope,
        )
        .await
        .is_ok()
        {
            break;
        }
        attempt += 1;
        if attempt >= subscribe_ack_retries {
            return Err(anyhow::anyhow!("ws subscribe retry exceeded"));
        }
    }

    let mut attempt = 0;
    loop {
        let (guid, msg) = build_stop_orders_subscribe(cfg, token, orders_skip_history);
        subscription_manager.add_subscription(Subscription {
            guid: guid.clone(),
            symbol: cfg.portfolio.clone(),
            subscription_type: "stop_orders".to_string(),
            is_active: false,
        });
        let _ = event_tx
            .send(WsEvent::SubscriptionStats {
                desired: subscription_manager.desired_count(),
                active: subscription_manager.active_count(),
                pending_acks: subscription_manager.pending_counts(),
                generation,
            })
            .await;
        if send_and_ack(
            ws_sink,
            ws_stream,
            &guid,
            &msg,
            "stop_orders",
            event_tx,
            &bars_guid_map,
            subscription_manager,
            last_ws_rx_ts,
            subscribe_ack_timeout_ms,
            generation,
            scope,
        )
        .await
        .is_ok()
        {
            break;
        }
        attempt += 1;
        if attempt >= subscribe_ack_retries {
            return Err(anyhow::anyhow!("ws subscribe retry exceeded"));
        }
    }

    let trades_skip_history = if from_ts.is_some() {
        false
    } else {
        cfg.skip_history_orders
    };
    let mut attempt = 0;
    loop {
        let (guid, msg) = build_trades_subscribe(cfg, token, trades_skip_history);
        subscription_manager.add_subscription(Subscription {
            guid: guid.clone(),
            symbol: cfg.portfolio.clone(),
            subscription_type: "trades".to_string(),
            is_active: false,
        });
        let _ = event_tx
            .send(WsEvent::SubscriptionStats {
                desired: subscription_manager.desired_count(),
                active: subscription_manager.active_count(),
                pending_acks: subscription_manager.pending_counts(),
                generation,
            })
            .await;
        if send_and_ack(
            ws_sink,
            ws_stream,
            &guid,
            &msg,
            "trades",
            event_tx,
            &bars_guid_map,
            subscription_manager,
            last_ws_rx_ts,
            subscribe_ack_timeout_ms,
            generation,
            scope,
        )
        .await
        .is_ok()
        {
            break;
        }
        attempt += 1;
        if attempt >= subscribe_ack_retries {
            return Err(anyhow::anyhow!("ws subscribe retry exceeded"));
        }
    }

    Ok(bars_guid_map)
}

#[allow(clippy::too_many_arguments)]
async fn send_and_ack(
    ws_sink: &mut (
             impl futures_util::sink::Sink<Message, Error = tokio_tungstenite::tungstenite::Error>
             + Unpin
         ),
    ws_stream: &mut (
             impl futures_util::stream::Stream<
        Item = Result<Message, tokio_tungstenite::tungstenite::Error>,
    > + Unpin
         ),
    guid: &str,
    msg: &str,
    label: &str,
    event_tx: &mpsc::Sender<WsEvent>,
    bars_guid_map: &HashMap<String, String>,
    subscription_manager: &mut SubscriptionManager,
    last_ws_rx_ts: &Arc<AtomicI64>,
    subscribe_ack_timeout_ms: u64,
    generation: u64,
    scope: SubscriptionScope,
) -> anyhow::Result<()> {
    info!(guid, label, "ws subscribe send");
    let redacted_payload = redact_token(msg);
    debug!(payload = %redacted_payload, guid, label, "ws subscribe payload");
    ws_sink.send(Message::Text(msg.to_string().into())).await?;

    let ack = read_until_guid(
        ws_stream,
        guid,
        Duration::from_millis(subscribe_ack_timeout_ms),
        event_tx,
        bars_guid_map,
        subscription_manager,
        last_ws_rx_ts,
        generation,
        scope,
    )
    .await?;
    if (scope == SubscriptionScope::MarketDataOnly
        || scope == SubscriptionScope::TradingTerminalV1 && label == "bars")
        && ack.get("httpCode").and_then(Value::as_i64) != Some(200)
    {
        return Err(anyhow::anyhow!(
            "market-data subscription ACK not confirmed"
        ));
    }
    if let Some(subscription) = subscription_manager.activate_subscription(guid) {
        let subscription_type = subscription.subscription_type.clone();
        if subscription_type == "bars"
            && let Some(producer) = &mut subscription_manager.v1
        {
            let ack = producer.ack(guid)?;
            event_tx
                .send(WsEvent::V1(Box::new(ack)))
                .await
                .map_err(|_| anyhow::anyhow!("V1 ACK consumer stopped"))?;
        }
        log_event(GatewayEvent::Subscribed {
            symbol: subscription.symbol,
            subscription_type: subscription_type.clone(),
        });
        let _ = event_tx
            .send(WsEvent::SubscriptionAck {
                subscription_type,
                generation,
            })
            .await;
        let _ = event_tx
            .send(WsEvent::SubscriptionStats {
                desired: subscription_manager.desired_count(),
                active: subscription_manager.active_count(),
                pending_acks: subscription_manager.pending_counts(),
                generation,
            })
            .await;
    }
    info!(payload = %ack, guid, label, "ws subscribe ack");
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn read_until_guid(
    stream: &mut (
             impl futures_util::stream::Stream<
        Item = Result<Message, tokio_tungstenite::tungstenite::Error>,
    > + Unpin
         ),
    guid: &str,
    timeout_dur: Duration,
    event_tx: &mpsc::Sender<WsEvent>,
    bars_guid_map: &HashMap<String, String>,
    subscription_manager: &mut SubscriptionManager,
    last_ws_rx_ts: &Arc<AtomicI64>,
    generation: u64,
    scope: SubscriptionScope,
) -> anyhow::Result<Value> {
    let deadline = tokio::time::Instant::now() + timeout_dur;
    let fut = async {
        let mut terminal_tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            let fence_enabled = subscription_manager
                .v1
                .as_ref()
                .is_some_and(|p| p.is_acked());
            let wait = async {
                tokio::select! {
                    msg = stream.next() => Some(msg),
                    _ = terminal_tick.tick(), if fence_enabled => None,
                }
            };
            // V1's ACK budget bounds waiting, not delivery of a frame already received.
            let next = if scope == SubscriptionScope::TradingTerminalV1 {
                if tokio::time::Instant::now() >= deadline {
                    return Err(subscription_ack_timeout(subscription_manager, guid));
                }
                tokio::time::timeout_at(deadline, wait)
                    .await
                    .map_err(|_| subscription_ack_timeout(subscription_manager, guid))?
            } else {
                wait.await
            };
            let msg = match next {
                Some(Some(msg)) => msg,
                Some(None) => break,
                None => {
                    let fence = subscription_manager
                        .v1
                        .as_ref()
                        .unwrap()
                        .fence(last_ws_rx_ts.load(Ordering::SeqCst))?;
                    event_tx
                        .send(WsEvent::V1(Box::new(fence)))
                        .await
                        .map_err(|_| anyhow::anyhow!("V1 ACK-wait fence consumer stopped"))?;
                    continue;
                }
            };
            let msg = msg?;
            if let Message::Text(txt) = msg {
                let now = Utc::now().timestamp();
                last_ws_rx_ts.store(now, Ordering::SeqCst);
                if scope == SubscriptionScope::Trading {
                    let _ = event_tx
                        .send(WsEvent::WsRx {
                            ts: now,
                            generation,
                        })
                        .await;
                }
                tracing::trace!(payload = %txt, "ws recv text (awaiting guid)");
                match serde_json::from_str::<Value>(&txt) {
                    Ok(val) => {
                        if guid_of(&val).as_deref() == Some(guid) {
                            // ALOR may stream requested history before its 200
                            // response. Preserve it without activating the guid.
                            if (scope == SubscriptionScope::MarketDataOnly
                                || scope == SubscriptionScope::TradingTerminalV1
                                    && bars_guid_map.contains_key(guid))
                                && val.get("httpCode").is_none()
                                && val.get("data").is_some()
                            {
                                send_raw_event(
                                    subscription_manager,
                                    event_tx,
                                    attach_symbol(val, bars_guid_map),
                                    bars_guid_map,
                                    generation,
                                    now,
                                )
                                .await?;
                                continue;
                            }
                            return Ok(val);
                        }
                        let val = attach_symbol(val, bars_guid_map);
                        if let Some(guid) = guid_of(&val) {
                            let symbol = bars_guid_map.get(&guid).cloned();
                            if !subscription_manager.is_active_guid(&guid) {
                                let reason = if symbol.is_some() {
                                    IgnoredReason::InactiveGuid
                                } else {
                                    IgnoredReason::UnknownGuid
                                };
                                let _ = event_tx
                                    .send(WsEvent::Ignored {
                                        symbol,
                                        reason,
                                        generation,
                                    })
                                    .await;
                                continue;
                            }
                        }
                        send_raw_event(
                            subscription_manager,
                            event_tx,
                            val,
                            bars_guid_map,
                            generation,
                            now,
                        )
                        .await?;
                    }
                    Err(_) => {
                        let _ = event_tx
                            .send(WsEvent::Ignored {
                                symbol: None,
                                reason: IgnoredReason::JsonParseError,
                                generation,
                            })
                            .await;
                    }
                }
            }
        }
        Err(anyhow::anyhow!("ws stream ended before response"))
    };

    if scope == SubscriptionScope::TradingTerminalV1 {
        return fut.await;
    }
    match tokio::time::timeout(timeout_dur, fut).await {
        Ok(inner) => inner,
        Err(_) => Err(subscription_ack_timeout(subscription_manager, guid)),
    }
}

fn subscription_ack_timeout(manager: &SubscriptionManager, guid: &str) -> anyhow::Error {
    let subscription = manager.desired_subscriptions.get(guid);
    log_event(GatewayEvent::AckTimeout {
        symbol: subscription
            .map_or("<unknown>", |s| s.symbol.as_str())
            .to_string(),
        subscription_type: subscription
            .map_or("<unknown>", |s| s.subscription_type.as_str())
            .to_string(),
    });
    anyhow::anyhow!("ws subscribe timeout")
}

fn guid_of(value: &Value) -> Option<String> {
    value
        .get("guid")
        .and_then(Value::as_str)
        .or_else(|| value.get("requestGuid").and_then(Value::as_str))
        .map(|value| value.to_string())
}
fn redact_token(payload: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(payload) else {
        return "<unparseable payload>".to_string();
    };
    if let Some(obj) = value
        .as_object_mut()
        .filter(|obj| obj.contains_key("token"))
    {
        obj.insert("token".to_string(), Value::String("***".to_string()));
    }
    value.to_string()
}
fn attach_symbol(mut value: Value, bars_guid_map: &HashMap<String, String>) -> Value {
    let Some(guid) = guid_of(&value) else {
        return value;
    };
    let Some(symbol) = bars_guid_map.get(&guid) else {
        return value;
    };
    let Some(data) = value.get_mut("data") else {
        return value;
    };
    if let Some(obj) = data
        .as_object_mut()
        .filter(|obj| !obj.contains_key("symbol") && !obj.contains_key("code"))
    {
        obj.insert("symbol".to_string(), Value::String(symbol.clone()));
    } else if let Some(arr) = data.as_array_mut() {
        for item in arr.iter_mut() {
            if let Some(obj) = item
                .as_object_mut()
                .filter(|obj| !obj.contains_key("symbol") && !obj.contains_key("code"))
            {
                obj.insert("symbol".to_string(), Value::String(symbol.clone()));
            }
        }
    }
    value
}

fn format_ts(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .unwrap_or_else(|| Utc.timestamp_opt(0, 0).unwrap())
        .to_rfc3339()
}

fn next_backoff(current: Duration, cfg: &AlorGatewayConfig) -> Duration {
    (current * cfg.backoff_multiplier as u32).min(Duration::from_millis(cfg.backoff_max_ms))
}

fn jittered(duration: Duration) -> Duration {
    let jitter_pct = 0.2;
    let millis = duration.as_millis() as f64;
    let jitter = rand::random::<f64>() * jitter_pct;
    let offset = millis * jitter;
    let lower = millis - offset;
    let upper = millis + offset;
    let jittered = lower + (rand::random::<f64>() * (upper - lower));
    Duration::from_millis(jittered.max(0.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    mod market_data_only;

    fn subscription(
        guid: &str,
        symbol: &str,
        subscription_type: &str,
        active: bool,
    ) -> Subscription {
        Subscription {
            guid: guid.to_string(),
            symbol: symbol.to_string(),
            subscription_type: subscription_type.to_string(),
            is_active: active,
        }
    }

    #[test]
    fn desired_count_includes_trades_subscription() {
        let mut manager = SubscriptionManager::default();
        manager.add_subscription(subscription("g-bars", "S1", "bars", false));
        manager.add_subscription(subscription("g-pos", "P", "positions", false));
        manager.add_subscription(subscription("g-ord", "P", "orders", false));
        manager.add_subscription(subscription("g-trd", "P", "trades", false));

        assert_eq!(manager.desired_count(), 4);
    }

    #[test]
    fn retry_replaces_pending_subscription_for_same_symbol_and_type() {
        let mut manager = SubscriptionManager::default();
        manager.add_subscription(subscription("old-guid", "7502T0U", "positions", false));
        manager.add_subscription(subscription("new-guid", "7502T0U", "positions", false));

        assert_eq!(manager.desired_count(), 1);
        assert!(manager.desired_subscriptions.contains_key("new-guid"));
        assert!(!manager.desired_subscriptions.contains_key("old-guid"));
    }
}
