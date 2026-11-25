use super::*;
use crate::{health::HealthState, models::*, transport::EventSink};
use parking_lot::RwLock;
use std::collections::BTreeMap;

#[derive(Default)]
struct Sink {
    bars: parking_lot::Mutex<Vec<BarEvent>>,
    fail: std::sync::atomic::AtomicBool,
}
#[async_trait::async_trait]
impl EventSink for Sink {
    async fn audit_bar_observation(
        &self,
        _bar: BarEvent,
        _received: i64,
        _generation: u64,
    ) -> Result<bool> {
        Ok(false)
    }
    async fn confirmed_bar_head(&self) -> Result<Option<BarEvent>> {
        Ok(self.bars.lock().last().cloned())
    }
    async fn publish_confirmed_bar(&self, bar: BarEvent, _evidence: Value) -> Result<String> {
        ensure!(
            !self.fail.load(std::sync::atomic::Ordering::SeqCst),
            "fixture publication failed"
        );
        self.bars.lock().push(bar.clone());
        Ok(format!("{}-0", bar.close_time_utc * 1000))
    }
    async fn publish_bar(&self, _value: BarEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_order(&self, _value: OrderEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_stop_order(&self, _value: StopOrderEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_trade(&self, _value: TradeEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_position(&self, _value: PositionEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_health(&self, _value: HealthState) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_orders(&self, _value: OrdersSnapshot) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_stop_orders(&self, _value: StopOrdersSnapshot) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_positions(&self, _value: PositionsSnapshot) -> Result<()> {
        Ok(())
    }
}

fn ts(time: &str) -> i64 {
    DateTime::parse_from_rfc3339(&format!("2026-11-24T{time}+03:00"))
        .unwrap()
        .timestamp()
}
fn clock(time: &str) -> Clock {
    Clock {
        utc: ts(time),
        monotonic_ms: (ts(time) - ts("07:00:00")) as u64 * 1000,
    }
}
fn policy() -> TerminalPolicy {
    TerminalPolicy {
        enabled: true,
        first_live_session: "2026-11-24".parse().unwrap(),
        grace_seconds: 10,
        max_lateness_seconds: 90,
        max_heartbeat_age_seconds: 45,
        max_clock_step_seconds: 5,
        symbols: BTreeMap::from([(
            "USDRUBF".into(),
            crate::terminal_bar::SessionCalendar {
                weekday_end: "23:50:00".parse().unwrap(),
                weekend_end: Some("19:00:00".parse().unwrap()),
                overrides: BTreeMap::new(),
            },
        )]),
    }
}
fn bar(time: &str) -> BarEvent {
    BarEvent {
        symbol: "USDRUBF".into(),
        close_time_utc: ts(time),
        o: 82.27,
        h: 82.33,
        l: 82.26,
        c: 82.32,
        v: 537.,
        origin: DataOrigin::Live,
    }
}
async fn fixture() -> (
    State,
    Arc<Sink>,
    mpsc::Receiver<BarEvent>,
    mpsc::Sender<BarEvent>,
) {
    let sink = Arc::new(Sink::default());
    let mut publication = Publication::new(
        sink.clone(),
        "USDRUBF".into(),
        Arc::new(RwLock::new(HealthState::default())),
    )
    .await
    .unwrap();
    Publication::set_test_clock(&mut publication, || ts("23:50:12"));
    let mut state = State::new(policy(), publication).unwrap();
    state
        .feed(
            FeedEvidence {
                generation: 1,
                connected: true,
                subscribed: true,
                gap_resolved: true,
                last_rx_utc: ts("23:00:00"),
            },
            clock("23:00:00"),
        )
        .unwrap();
    let (tx, rx) = mpsc::channel(32);
    (state, sink, rx, tx)
}

#[tokio::test]
async fn ordinary_320_second_delay_is_collected_without_terminal_budget_expansion() {
    let (mut state, sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:00:00"), ts("23:00:29"), &tx)
        .await
        .unwrap();
    state
        .bar(bar("23:10:00"), ts("23:15:20"), &tx)
        .await
        .unwrap();
    let ordinary = rx.recv().await.unwrap();
    assert_eq!(ordinary.close_time_utc, ts("23:00:00"));
    assert_eq!(state.policy.max_lateness_seconds, 90);
    state.publication.publish(&ordinary).await.unwrap();
    assert_eq!(sink.bars.lock().len(), 1);
    assert_eq!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .last_ordinary_delay_seconds,
        Some(320)
    );
}

#[tokio::test]
async fn terminal_is_proposed_once_and_commits_only_after_publication() {
    let (mut state, sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:02"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:09"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert_eq!(state.publication.confirmed(), None);
    state.tick(clock("23:50:11"), &tx).await.unwrap();
    let terminal = rx.recv().await.unwrap();
    assert!(rx.try_recv().is_err());
    state.publication.publish(&terminal).await.unwrap();
    assert_eq!(state.publication.confirmed(), Some(ts("23:40:00")));
    assert_eq!(sink.bars.lock().len(), 1);
    state.tick(clock("23:50:12"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn terminal_missing_or_unhealthy_does_not_manufacture_a_bar() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state.tick(clock("23:51:31"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
    assert!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .last_terminal_error
            .is_some()
    );
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:02"), &tx)
        .await
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn reconnect_discards_unpublished_buffer_and_requires_new_generation_quote() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:02"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                generation: 2,
                last_rx_utc: ts("23:49:59"),
                ..state.feed.unwrap()
            },
            clock("23:49:59"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
    state
        .bar(bar("23:40:00"), ts("23:50:11"), &tx)
        .await
        .unwrap();
    state.tick(clock("23:50:12"), &tx).await.unwrap();
    assert!(rx.try_recv().is_ok());
}

#[tokio::test]
async fn failed_publication_does_not_advance_durable_watermark() {
    let (mut state, sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:00:00"), ts("23:00:01"), &tx)
        .await
        .unwrap();
    state
        .bar(bar("23:10:00"), ts("23:10:01"), &tx)
        .await
        .unwrap();
    sink.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        state
            .publication
            .publish(&rx.recv().await.unwrap())
            .await
            .is_err()
    );
    assert_eq!(state.publication.confirmed(), None);
    assert!(sink.bars.lock().is_empty());
    assert!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .publication_failed
    );
}

#[tokio::test]
async fn ordinary_boundary_delays_all_preserve_quote_and_order() {
    for delay in [299, 300, 301, 320] {
        let (mut state, _sink, mut rx, tx) = fixture().await;
        state
            .bar(bar("23:00:00"), ts("23:00:01"), &tx)
            .await
            .unwrap();
        state
            .bar(bar("23:10:00"), ts("23:10:00") + delay, &tx)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(rx.recv().await.unwrap()).unwrap(),
            serde_json::to_value(bar("23:00:00")).unwrap()
        );
        assert!(
            !state
                .publication
                .health
                .read()
                .gateway_v1
                .as_ref()
                .unwrap()
                .publication_failed
        );
    }
}

#[tokio::test]
async fn next_timestamp_wins_terminal_race_without_duplicate() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .bar(bar("23:50:00"), ts("23:50:05"), &tx)
        .await
        .unwrap();
    let terminal = rx.recv().await.unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
    state.publication.publish(&terminal).await.unwrap();
    assert_eq!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .terminal_published_total,
        1
    );
}

#[tokio::test]
async fn timer_wins_next_timestamp_race_without_duplicate() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    let terminal = rx.recv().await.unwrap();
    state
        .bar(bar("23:50:00"), ts("23:50:11"), &tx)
        .await
        .unwrap();
    assert!(rx.try_recv().is_err());
    state.publication.publish(&terminal).await.unwrap();
}

#[tokio::test]
async fn terminal_still_rejects_lateness_over_90_even_with_fresh_ws() {
    for gap_resolved in [false, true] {
        let (mut state, _sink, mut rx, tx) = fixture().await;
        state
            .bar(bar("23:40:00"), ts("23:40:01"), &tx)
            .await
            .unwrap();
        state
            .feed(
                FeedEvidence {
                    last_rx_utc: ts("23:51:31"),
                    gap_resolved,
                    ..state.feed.unwrap()
                },
                clock("23:51:31"),
            )
            .unwrap();
        state.tick(clock("23:51:31"), &tx).await.unwrap();
        assert!(rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn delayed_next_timestamp_cannot_bypass_terminal_freshness() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .bar(bar("23:50:00"), ts("23:55:20"), &tx)
        .await
        .unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(state.publication.confirmed(), None);
    assert_eq!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .last_terminal_error
            .as_deref(),
        Some("terminal_bar_outside_deadline")
    );
}

#[tokio::test]
async fn first_doji_tick_of_next_candle_still_closes_previous_candle_immediately() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:00:00"), ts("23:00:01"), &tx)
        .await
        .unwrap();
    let mut first_tick = bar("23:10:00");
    first_tick.o = 82.30;
    first_tick.h = 82.30;
    first_tick.l = 82.30;
    first_tick.c = 82.30;
    state.bar(first_tick, ts("23:10:01"), &tx).await.unwrap();
    assert_eq!(rx.recv().await.unwrap().close_time_utc, ts("23:00:00"));
}

#[tokio::test]
async fn timely_proposal_stuck_in_queue_cannot_be_published_after_terminal_deadline() {
    let (mut state, sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    let terminal = rx.recv().await.unwrap();
    Publication::set_test_clock(&mut state.publication, || ts("23:51:31"));
    assert!(state.publication.publish(&terminal).await.is_err());
    assert!(sink.bars.lock().is_empty());
    assert_eq!(state.publication.confirmed(), None);
}

#[tokio::test]
async fn append_confirmed_after_deadline_retains_canonical_row_without_timely_eod_claim() {
    fn clock_becomes_late_after_dispatch() -> i64 {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static READS: AtomicUsize = AtomicUsize::new(0);
        ts(if READS.fetch_add(1, Ordering::SeqCst) < 2 {
            "23:51:29"
        } else {
            "23:51:31"
        })
    }
    let (mut state, sink, _rx, _tx) = fixture().await;
    let terminal = bar("23:40:00");
    state
        .publication
        .stage(
            &terminal,
            json!({"kind":"session_boundary_ws", "publication_deadline_utc":ts("23:51:30")}),
        )
        .unwrap();
    Publication::set_test_clock(&mut state.publication, clock_becomes_late_after_dispatch);
    assert!(state.publication.publish(&terminal).await.is_err());
    assert_eq!(sink.bars.lock().len(), 1);
    assert_eq!(state.publication.confirmed(), Some(ts("23:40:00")));
    {
        let health = state.publication.health.read();
        let status = health.gateway_v1.as_ref().unwrap();
        assert!(status.publication_failed);
        assert_eq!(status.last_confirmed_label, Some(ts("23:40:00")));
        assert_eq!(status.last_terminal_label, None);
        assert_eq!(status.terminal_published_total, 0);
        assert_eq!(
            status.last_terminal_error.as_deref(),
            Some("terminal_confirmation_after_deadline")
        );
    }
    assert!(state.publication.publish(&terminal).await.is_err());
    assert_eq!(sink.bars.lock().len(), 1);
}

#[tokio::test]
async fn queued_publication_cannot_hide_missing_terminal_deadline() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    let _queued = rx.recv().await.unwrap();
    state.tick(clock("23:51:31"), &tx).await.unwrap();
    assert_eq!(
        state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .last_terminal_error
            .as_deref(),
        Some("terminal_publication_unresolved_after_deadline")
    );
    assert_eq!(state.publication.confirmed(), None);
}

#[tokio::test]
async fn staged_quote_cannot_change_before_redis_publication() {
    let (mut state, sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:00:00"), ts("23:00:01"), &tx)
        .await
        .unwrap();
    state
        .bar(bar("23:10:00"), ts("23:10:01"), &tx)
        .await
        .unwrap();
    let mut staged = rx.recv().await.unwrap();
    staged.c += 0.01;
    assert!(state.publication.publish(&staged).await.is_err());
    assert!(sink.bars.lock().is_empty());
}

#[tokio::test]
async fn history_is_not_relabelled_as_live_terminal() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    let mut historical = bar("23:40:00");
    historical.origin = DataOrigin::HistoryGap;
    state.bar(historical, ts("23:50:01"), &tx).await.unwrap();
    let history = rx.recv().await.unwrap();
    assert_eq!(history.origin, DataOrigin::HistoryGap);
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn legacy_and_v1_match_ordinary_frames() {
    let (state, _sink, _rx, _tx) = fixture().await;
    let publication = state.publication.clone();
    let (candidate, mut candidate_streams) = Router::start_gateway_v1(policy(), publication)
        .await
        .unwrap();
    let (raw, legacy_rx) = mpsc::channel(32);
    let (_control, mut legacy) = Router::start(legacy_rx, 600);
    candidate
        .send(RouterCommand::GatewayFeed {
            feed: state.feed.unwrap(),
            clock: clock("23:00:00"),
        })
        .await
        .unwrap();
    for time in ["23:00:00", "23:10:00", "23:20:00"] {
        let b = bar(time);
        let value = json!({"data":{"symbol":b.symbol,"time":b.close_time_utc,
            "open":b.o,"high":b.h,"low":b.l,"close":b.c,"volume":b.v}});
        raw.send(value.clone()).await.unwrap();
        candidate
            .send(RouterCommand::GatewayFrame {
                value,
                generation: 1,
                received_at_utc: ts(time) + 1,
            })
            .await
            .unwrap();
    }
    for _ in 0..2 {
        let old = tokio::time::timeout(std::time::Duration::from_secs(1), legacy.bars_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let new = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            candidate_streams.bars_rx.recv(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            serde_json::to_value(old).unwrap(),
            serde_json::to_value(new).unwrap()
        );
    }
}

#[tokio::test]
async fn unified_router_requires_explicit_drained_ws_prefix() {
    let (state, _sink, _rx, _tx) = fixture().await;
    let (candidate, mut streams) = Router::start_gateway_v1(policy(), state.publication.clone())
        .await
        .unwrap();
    candidate
        .send(RouterCommand::GatewayFeed {
            feed: state.feed.unwrap(),
            clock: clock("23:00:00"),
        })
        .await
        .unwrap();
    let b = bar("23:40:00");
    candidate.send(RouterCommand::GatewayFrame{generation:1,received_at_utc:ts("23:40:01"),value:json!({"data":{
        "symbol":b.symbol,"time":b.close_time_utc,"open":b.o,"high":b.h,"low":b.l,"close":b.c,"volume":b.v}})}).await.unwrap();
    candidate
        .send(RouterCommand::GatewayFeed {
            feed: FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock: clock("23:50:05"),
        })
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), streams.bars_rx.recv())
            .await
            .is_err()
    );
    candidate
        .send(RouterCommand::GatewayDrained {
            clock: clock("23:50:10"),
        })
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(1), streams.bars_rx.recv())
            .await
            .unwrap()
            .unwrap()
            .close_time_utc,
        ts("23:40:00")
    );
}

#[tokio::test]
async fn terminal_md_finalization_does_not_wait_for_full_account_cws_readiness() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                gap_resolved: false,
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert_eq!(rx.recv().await.unwrap().close_time_utc, ts("23:40:00"));
}

#[tokio::test]
async fn terminal_waits_for_prior_history_publication_not_just_an_empty_input_queue() {
    let (mut state, _sink, mut rx, tx) = fixture().await;
    let mut history = bar("23:30:00");
    history.origin = DataOrigin::HistoryGap;
    state.bar(history, ts("23:40:00"), &tx).await.unwrap();
    let queued = rx.recv().await.unwrap();
    state
        .bar(bar("23:40:00"), ts("23:40:01"), &tx)
        .await
        .unwrap();
    state
        .feed(
            FeedEvidence {
                last_rx_utc: ts("23:50:05"),
                ..state.feed.unwrap()
            },
            clock("23:50:05"),
        )
        .unwrap();
    state.tick(clock("23:50:10"), &tx).await.unwrap();
    assert!(rx.try_recv().is_err());
    state.publication.publish(&queued).await.unwrap();
    state.tick(clock("23:50:11"), &tx).await.unwrap();
    assert!(rx.try_recv().is_ok());
}
