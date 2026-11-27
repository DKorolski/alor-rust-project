//! R1 regressions exercise the actual epoch/receipt/fence protocol.
mod g1;
mod r1a;
use super::*;
use crate::{
    gateway_v1::{
        RequiredWindow, SubscriptionIdentity,
        outcome::{Outcome, Status},
    },
    health::HealthState,
    models::*,
    transport::EventSink,
};
use parking_lot::{Mutex, RwLock};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default)]
struct Sink {
    bars: Mutex<Vec<(BarEvent, Value)>>,
    outcomes: Mutex<Vec<Outcome>>,
    audits: Mutex<Vec<BarEvent>>,
    fail: AtomicBool,
    unknown_after_append: AtomicBool,
}
#[async_trait::async_trait]
impl EventSink for Sink {
    async fn gateway_v1_audit_rows(&self) -> Result<usize> {
        Ok(self.audits.lock().len())
    }
    fn gateway_v1_identity(&self) -> Option<String> {
        Some("gateway_v1.fixture".into())
    }
    async fn terminal_outcomes(&self) -> Result<Vec<Outcome>> {
        Ok(self.outcomes.lock().clone())
    }
    async fn record_terminal_outcome(&self, fact: Outcome) -> Result<()> {
        fact.validate()?;
        let mut facts = self.outcomes.lock();
        if !facts.iter().any(|f| f.id().ok() == fact.id().ok()) {
            facts.push(fact);
        }
        Ok(())
    }
    async fn confirmed_bar_head(&self) -> Result<Option<BarEvent>> {
        Ok(self.bars.lock().last().map(|(b, _)| b.clone()))
    }
    async fn read_confirmed_bar(&self, label: i64) -> Result<Option<(BarEvent, Value)>> {
        Ok(self
            .bars
            .lock()
            .iter()
            .find(|(b, _)| b.close_time_utc == label)
            .cloned())
    }
    async fn publish_confirmed_bar(&self, bar: BarEvent, evidence: Value) -> Result<String> {
        ensure!(!self.fail.load(Ordering::SeqCst), "owned publication fault");
        let mut bars = self.bars.lock();
        if let Some((old, proof)) = bars
            .iter()
            .find(|(b, _)| b.close_time_utc == bar.close_time_utc)
        {
            ensure!(
                serde_json::to_value(old)? == serde_json::to_value(&bar)? && proof == &evidence,
                "canonical conflict"
            );
        } else {
            bars.push((bar.clone(), evidence));
        }
        ensure!(
            !self.unknown_after_append.load(Ordering::SeqCst),
            "owned lost confirmation after append"
        );
        Ok(format!("{}-0", bar.close_time_utc * 1000))
    }
    async fn audit_bar_observation(
        &self,
        bar: BarEvent,
        _received: i64,
        _generation: u64,
    ) -> Result<bool> {
        if self.bars.lock().iter().any(|(old, _)| {
            serde_json::to_value(old).unwrap() == serde_json::to_value(&bar).unwrap()
        }) {
            return Ok(false);
        }
        self.audits.lock().push(bar);
        Ok(true)
    }
    async fn publish_bar(&self, _e: BarEvent) -> Result<()> {
        anyhow::bail!("legacy queue used")
    }
    async fn publish_order(&self, _e: OrderEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_stop_order(&self, _e: StopOrderEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_trade(&self, _e: TradeEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_position(&self, _e: PositionEvent) -> Result<()> {
        Ok(())
    }
    async fn publish_health(&self, _e: HealthState) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_orders(&self, _e: OrdersSnapshot) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_stop_orders(&self, _e: StopOrdersSnapshot) -> Result<()> {
        Ok(())
    }
    async fn publish_snapshot_positions(&self, _e: PositionsSnapshot) -> Result<()> {
        Ok(())
    }
}

fn ts(s: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(&format!("2026-11-24T{s}+03:00"))
        .unwrap()
        .timestamp()
}
fn clock(s: &str) -> Clock {
    Clock {
        utc: ts(s),
        monotonic_ms: (ts(s) - ts("00:00:00")) as u64 * 1000,
    }
}
fn bar(s: &str) -> BarEvent {
    BarEvent {
        symbol: "USDRUBF".into(),
        close_time_utc: ts(s),
        o: 82.27,
        h: 82.33,
        l: 82.26,
        c: 82.32,
        v: 537.,
        origin: DataOrigin::Live,
    }
}
fn policy() -> TerminalPolicy {
    serde_json::from_value(json!({"enabled":true,"first_live_session":"2026-11-24",
    "grace_seconds":10,"max_lateness_seconds":90,"max_heartbeat_age_seconds":45,"max_clock_step_seconds":5,
    "symbols":{"USDRUBF":{"weekday_end":"23:50:00","weekend_end":"19:00:00"}}})).unwrap()
}
fn coverage(start: &str) -> CoveragePolicy {
    CoveragePolicy {
        ordinary_gap_recovery_seconds: 300,
        weekday: vec![RequiredWindow {
            start: start.parse().unwrap(),
            end: "23:50:00".parse().unwrap(),
        }],
        weekend: vec![],
        overrides: BTreeMap::new(),
        recovery_scope: crate::gateway_v1::RecoveryScope::RetainedPrefix,
    }
}
fn identity(epoch: u64, start: &str, from: &str) -> SubscriptionIdentity {
    SubscriptionIdentity {
        generation: 1,
        epoch,
        guid: format!("fixture-{epoch}"),
        symbol: "USDRUBF".into(),
        started_at_utc: ts(start),
        from_ts: ts(from),
        history_origin: DataOrigin::HistoryGap,
    }
}

struct Harness {
    state: State,
    sink: Arc<Sink>,
    rx: mpsc::Receiver<BarEvent>,
    tx: mpsc::Sender<BarEvent>,
    accounts: AccountSenders,
    identity: SubscriptionIdentity,
    sequence: u64,
}
impl Harness {
    async fn new(start: &str, required: &str) -> Self {
        let sink = Arc::new(Sink::default());
        let mut publication = Publication::new(
            sink.clone(),
            "USDRUBF".into(),
            Arc::new(RwLock::new(HealthState::default())),
        )
        .await
        .unwrap();
        Publication::set_test_clock(&mut publication, || ts("23:50:12"));
        let state = State::new(policy(), coverage(required), publication).unwrap();
        let (tx, rx) = mpsc::channel(128);
        let accounts = AccountSenders {
            positions: mpsc::channel(16).0,
            orders: mpsc::channel(16).0,
            stops: mpsc::channel(16).0,
            trades: mpsc::channel(16).0,
            control: mpsc::channel(16).0,
        };
        let mut h = Self {
            state,
            sink,
            rx,
            tx,
            accounts,
            identity: identity(1, start, required),
            sequence: 0,
        };
        h.event(MdEvent::Started {
            subscription: h.identity.clone(),
            clock: clock(start),
        })
        .await;
        h.event(MdEvent::Ack {
            subscription: h.identity.clone(),
            clock: clock(start),
        })
        .await;
        h
    }
    async fn event(&mut self, event: MdEvent) {
        self.state
            .event(event, &self.tx, &self.accounts)
            .await
            .unwrap();
    }
    async fn frame(&mut self, bar: BarEvent, at: &str, provenance: Provenance) {
        self.sequence += 1;
        let value = json!({"data":{"symbol":bar.symbol,"time":bar.close_time_utc,"open":bar.o,"high":bar.h,"low":bar.l,"close":bar.c,"volume":bar.v}});
        self.event(MdEvent::Frame {
            value,
            receipt: Receipt {
                subscription: self.identity.clone(),
                sequence: self.sequence,
                received_at_utc: ts(at),
                provenance,
                is_bar: true,
            },
            clock: clock(at),
        })
        .await;
    }
    async fn fence(&mut self, at: &str) {
        self.event(MdEvent::Fence {
            subscription: self.identity.clone(),
            through_sequence: self.sequence,
            last_rx_utc: ts(at),
            clock: clock(at),
        })
        .await;
    }
    async fn publish_all(&mut self) {
        while let Ok(bar) = self.rx.try_recv() {
            self.state.publication.publish(&bar).await.unwrap();
        }
    }
    fn outcome(&self) -> Outcome {
        self.state.publication.outcome(ts("23:40:00")).unwrap()
    }
    async fn restored(&self) -> Arc<Publication> {
        let restored = Publication::new(
            self.sink.clone(),
            "USDRUBF".into(),
            Arc::new(RwLock::new(HealthState::default())),
        )
        .await
        .unwrap();
        restored.select_day("2026-11-24".parse().unwrap()).unwrap();
        restored
    }
}

#[tokio::test]
async fn ordinary_299_300_301_320_delay_preserves_quote_and_continues() {
    for delay in [299, 300, 301, 320] {
        let mut h = Harness::new("22:00:00", "23:40:00").await;
        h.frame(bar("23:00:00"), "23:00:01", Provenance::Forward)
            .await;
        let at = chrono::DateTime::from_timestamp(ts("23:10:00") + delay, 0).unwrap()
            + chrono::Duration::hours(3);
        h.frame(
            bar("23:10:00"),
            &at.format("%H:%M:%S").to_string(),
            Provenance::Forward,
        )
        .await;
        h.publish_all().await;
        assert_eq!(h.sink.bars.lock()[0].0.close_time_utc, ts("23:00:00"));
        assert_eq!(
            h.state
                .publication
                .health
                .read()
                .gateway_v1
                .as_ref()
                .unwrap()
                .last_ordinary_delay_seconds,
            Some(delay)
        );
    }
}

#[tokio::test]
async fn b1_gap_is_not_recovery_and_can_recover_before_deadline() {
    let mut h = Harness::new("23:00:00", "23:10:00").await;
    h.frame(bar("23:10:00"), "23:10:01", Provenance::Forward)
        .await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    assert!(h.state.publication.pending(ts("23:10:00")));
    assert!(!h.state.publication.pending(ts("23:40:00")));
    h.publish_all().await;
    h.frame(bar("23:20:00"), "23:50:11", Provenance::Recovery)
        .await;
    h.frame(bar("23:30:00"), "23:50:11", Provenance::Recovery)
        .await;
    h.publish_all().await;
    h.fence("23:50:12").await;
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Timely);
    assert_eq!(
        h.sink
            .bars
            .lock()
            .iter()
            .map(|(b, _)| b.close_time_utc)
            .collect::<Vec<_>>(),
        vec![
            ts("23:10:00"),
            ts("23:20:00"),
            ts("23:30:00"),
            ts("23:40:00")
        ]
    );
}

#[tokio::test]
async fn b1_unrecovered_gap_is_explicit_but_collection_continues() {
    let mut h = Harness::new("23:00:00", "23:10:00").await;
    h.frame(bar("23:10:00"), "23:10:01", Provenance::Forward)
        .await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    h.publish_all().await;
    h.fence("23:51:31").await;
    Publication::set_test_clock(&mut h.state.publication, || ts("23:51:32"));
    h.publish_all().await;
    assert_ne!(h.outcome().status, Status::Timely);
    assert!(
        !h.state
            .publication
            .health
            .read()
            .gateway_v1
            .as_ref()
            .unwrap()
            .publication_failed
    );
    h.frame(bar("23:20:00"), "23:51:33", Provenance::Recovery)
        .await;
    assert_eq!(h.sink.bars.lock().len(), 2);
    assert!(!h.sink.audits.lock().is_empty());
}

#[tokio::test]
async fn b1_required_previous_session_gap_is_not_silently_clamped_to_today() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    let yesterday = ts("23:40:00") - 86400;
    h.state.coverage.from = yesterday;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    assert!(h.rx.try_recv().is_err());
    assert_eq!(
        h.state.recovery(ts("23:40:00")).unwrap().missing_labels,
        vec![yesterday]
    );
    let mut previous = bar("23:40:00");
    previous.close_time_utc = yesterday;
    h.frame(previous, "23:50:11", Provenance::Recovery).await;
    h.publish_all().await;
    h.fence("23:50:12").await;
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Timely);
}

#[tokio::test]
async fn b2_bad_producer_fence_cannot_skip_a_received_frame() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    let bad = MdEvent::Fence {
        subscription: h.identity.clone(),
        through_sequence: h.sequence + 1,
        last_rx_utc: ts("23:50:09"),
        clock: clock("23:50:10"),
    };
    assert!(h.state.event(bad, &h.tx, &h.accounts).await.is_err());
    assert!(h.rx.try_recv().is_err());
    let mut update = bar("23:40:00");
    update.c = 82.30;
    h.frame(update, "23:50:09", Provenance::Forward).await;
    h.fence("23:50:10").await;
    h.publish_all().await;
    assert_eq!(h.sink.bars.lock()[0].0.c, 82.30);
}

#[tokio::test]
async fn b3_same_connection_new_epoch_rejects_old_ack_and_old_frames() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    let old = h.identity.clone();
    h.identity = identity(2, "23:42:00", "23:40:00");
    h.event(MdEvent::Started {
        subscription: h.identity.clone(),
        clock: clock("23:42:00"),
    })
    .await;
    h.event(MdEvent::Ack {
        subscription: old,
        clock: clock("23:42:01"),
    })
    .await;
    assert!(!h.state.coverage.acked);
    h.frame(bar("23:40:00"), "23:42:02", Provenance::Recovery)
        .await;
    h.fence("23:50:10").await;
    assert!(h.rx.try_recv().is_err());
    h.event(MdEvent::Ack {
        subscription: h.identity.clone(),
        clock: clock("23:50:11"),
    })
    .await;
    h.fence("23:50:12").await;
    h.publish_all().await;
    assert_eq!(h.sink.bars.lock()[0].0.origin, DataOrigin::HistoryGap);
    assert_eq!(h.outcome().status, Status::Unknown);
}

#[tokio::test]
async fn b4_timely_terminal_once_survives_restart_and_date_rollover() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    h.fence("23:50:11").await;
    h.publish_all().await;
    h.frame(bar("23:50:00"), "23:50:12", Provenance::Forward)
        .await;
    h.publish_all().await;
    assert_eq!(h.sink.bars.lock().len(), 1);
    assert_eq!(h.outcome().status, Status::Timely);
    let restored = h.restored().await;
    assert_eq!(
        restored.outcome(ts("23:40:00")).unwrap().status,
        Status::Timely
    );
    restored.select_day("2026-11-25".parse().unwrap()).unwrap();
    let health = restored.health.read();
    let status = health.gateway_v1.as_ref().unwrap();
    assert!(status.terminal_status.is_none());
    assert!(status.last_terminal_error.is_none());
    assert_eq!(status.terminal_history.len(), 1);
}

#[tokio::test]
async fn b4_late_queued_publication_is_collected_not_claimed_clean_after_restart() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    Publication::set_test_clock(&mut h.state.publication, || ts("23:51:31"));
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Late);
    assert_eq!(
        h.restored().await.outcome(ts("23:40:00")).unwrap().status,
        Status::Late
    );
    assert_eq!(h.sink.bars.lock().len(), 1);
    assert!(
        !h.state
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
async fn b4_late_confirmation_fact_survives_restart() {
    fn clock_after_dispatch() -> i64 {
        use std::sync::atomic::AtomicUsize;
        static READS: AtomicUsize = AtomicUsize::new(0);
        ts(if READS.fetch_add(1, Ordering::SeqCst) < 2 {
            "23:51:29"
        } else {
            "23:51:31"
        })
    }
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    Publication::set_test_clock(&mut h.state.publication, clock_after_dispatch);
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Late);
    assert_eq!(
        h.restored().await.outcome(ts("23:40:00")).unwrap().status,
        Status::Late
    );
}

#[tokio::test]
async fn b4_missing_and_unknown_do_not_become_timely_on_readback() {
    let mut missing = Harness::new("23:00:00", "23:40:00").await;
    missing.fence("23:51:31").await;
    assert_eq!(missing.outcome().status, Status::Missing);
    assert_eq!(
        missing
            .restored()
            .await
            .outcome(ts("23:40:00"))
            .unwrap()
            .status,
        Status::Missing
    );
    let mut unknown = Harness::new("23:00:00", "23:40:00").await;
    unknown
        .frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    unknown.fence("23:50:10").await;
    unknown.sink.fail.store(true, Ordering::SeqCst);
    let terminal = unknown.rx.recv().await.unwrap();
    assert!(unknown.state.publication.publish(&terminal).await.is_err());
    let restored = unknown.restored().await;
    assert_eq!(
        restored.outcome(ts("23:40:00")).unwrap().status,
        Status::Unknown
    );
    restored
        .observe_deadline(ts("23:40:00"), ts("23:51:30"), ts("23:51:31"))
        .await
        .unwrap();
    assert_eq!(
        restored.outcome(ts("23:40:00")).unwrap().status,
        Status::Unknown
    );
}

#[tokio::test]
async fn b4_row_without_terminal_fact_and_history_only_row_remain_unknown() {
    let h = Harness::new("23:00:00", "23:40:00").await;
    let mut history = bar("23:40:00");
    history.origin = DataOrigin::HistoryGap;
    h.sink
        .bars
        .lock()
        .push((history, json!({"kind":"history"})));
    let restored = h.restored().await;
    restored
        .observe_deadline(ts("23:40:00"), ts("23:51:30"), ts("23:51:31"))
        .await
        .unwrap();
    let fact = restored.outcome(ts("23:40:00")).unwrap();
    assert_eq!(fact.status, Status::Unknown);
    assert!(fact.confirmation_observed_at_utc.is_none());
}

#[tokio::test]
async fn b4_unknown_append_ack_restart_readback_never_fabricates_first_confirmation() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    h.sink.unknown_after_append.store(true, Ordering::SeqCst);
    let terminal = h.rx.recv().await.unwrap();
    assert!(h.state.publication.publish(&terminal).await.is_err());
    assert_eq!(h.sink.bars.lock().len(), 1);
    let restored = h.restored().await;
    restored
        .observe_deadline(ts("23:40:00"), ts("23:51:30"), ts("23:51:31"))
        .await
        .unwrap();
    let outcome = restored.outcome(ts("23:40:00")).unwrap();
    assert_eq!(outcome.status, Status::Unknown);
    assert!(outcome.confirmation_observed_at_utc.is_none());
    assert_eq!(h.sink.bars.lock().len(), 1);
}

#[tokio::test]
async fn reconnect_history_for_existing_prefix_is_not_misclassified_as_a_new_gap() {
    let mut h = Harness::new("23:00:00", "23:10:00").await;
    for (label, at) in [
        ("23:10:00", "23:10:01"),
        ("23:20:00", "23:20:01"),
        ("23:30:00", "23:30:01"),
    ] {
        h.frame(bar(label), at, Provenance::Forward).await;
        h.publish_all().await;
    }
    let mut next = identity(1, "23:39:00", "23:10:00");
    next.generation = 2;
    h.identity = next;
    h.sequence = 0;
    h.event(MdEvent::Disconnected { generation: 1 }).await;
    h.event(MdEvent::Started {
        subscription: h.identity.clone(),
        clock: clock("23:39:00"),
    })
    .await;
    h.event(MdEvent::Ack {
        subscription: h.identity.clone(),
        clock: clock("23:39:00"),
    })
    .await;
    h.frame(bar("23:10:00"), "23:39:01", Provenance::Recovery)
        .await;
    h.frame(bar("23:20:00"), "23:39:01", Provenance::Recovery)
        .await;
    h.frame(bar("23:30:00"), "23:40:00", Provenance::Recovery)
        .await;
    h.publish_all().await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Timely);
    assert!(h.state.coverage.irreversible.is_empty());
    assert_eq!(h.sink.bars.lock().len(), 4);
}

#[tokio::test]
async fn b5_changed_pending_observation_is_audited_without_rewrite() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.fence("23:50:10").await;
    let mut revision = bar("23:40:00");
    revision.c = 82.30;
    h.frame(revision, "23:50:11", Provenance::Forward).await;
    h.publish_all().await;
    assert_eq!(h.sink.bars.lock()[0].0.c, 82.32);
    assert_eq!(h.sink.audits.lock()[0].c, 82.30);
}

#[tokio::test]
async fn first_doji_next_tick_closes_previous_without_inventing_quote() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    let mut next = bar("23:50:00");
    next.o = 82.30;
    next.h = 82.30;
    next.l = 82.30;
    next.c = 82.30;
    h.frame(next, "23:50:05", Provenance::Forward).await;
    h.publish_all().await;
    assert_eq!(h.sink.bars.lock().len(), 1);
    assert_eq!(h.outcome().status, Status::Timely);
}

#[tokio::test]
async fn invalid_ohlcv_does_not_advance_coverage_or_manufacture_terminal() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    let mut invalid = bar("23:40:00");
    invalid.l = 0.;
    h.frame(invalid, "23:40:01", Provenance::Forward).await;
    h.fence("23:51:31").await;
    assert_eq!(h.outcome().status, Status::Missing);
    assert!(h.sink.bars.lock().is_empty());
}

#[tokio::test]
async fn real_break_is_not_missing_required_coverage() {
    let mut h = Harness::new("23:00:00", "23:10:00").await;
    h.state.coverage_policy.weekday = vec![
        RequiredWindow {
            start: "23:10:00".parse().unwrap(),
            end: "23:20:00".parse().unwrap(),
        },
        RequiredWindow {
            start: "23:40:00".parse().unwrap(),
            end: "23:50:00".parse().unwrap(),
        },
    ];
    h.frame(bar("23:10:00"), "23:10:01", Provenance::Forward)
        .await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    h.fence("23:50:10").await;
    h.publish_all().await;
    assert_eq!(h.outcome().status, Status::Timely);
}

#[tokio::test]
async fn stale_heartbeat_and_clock_fault_never_prove_timely_terminal() {
    let mut h = Harness::new("23:00:00", "23:40:00").await;
    h.frame(bar("23:40:00"), "23:40:01", Provenance::Forward)
        .await;
    h.event(MdEvent::Fence {
        subscription: h.identity.clone(),
        through_sequence: h.sequence,
        last_rx_utc: ts("23:40:01"),
        clock: clock("23:50:10"),
    })
    .await;
    assert!(h.rx.try_recv().is_err());
    let mut bad_clock = clock("23:50:11");
    bad_clock.monotonic_ms += 30000;
    assert!(
        h.state
            .event(
                MdEvent::Fence {
                    subscription: h.identity.clone(),
                    through_sequence: h.sequence,
                    last_rx_utc: ts("23:50:11"),
                    clock: bad_clock
                },
                &h.tx,
                &h.accounts
            )
            .await
            .is_err()
    );
}
