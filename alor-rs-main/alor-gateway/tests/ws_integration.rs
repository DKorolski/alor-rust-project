mod support;

use std::time::Duration;

use alor_gateway::config::{AlorGatewayConfig, ControlCwsMode};
use alor_gateway::models::BarEvent;
use alor_gateway::supervisor::{GatewayHandle, Supervisor};
use alor_types::{Action, StrategyBar, StrategyContext, StrategyCore};
use serde_json::Value;
use tempfile::NamedTempFile;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout};

use support::fixtures::{ack_for_guid, bar_message};
use support::mock_cws::MockCwsServer;
use support::mock_ws::{MockWsEvent, MockWsServer, parse_guid, parse_opcode};

#[derive(Default)]
struct TestStrategy;

struct CandidateSink {
    inner: alor_gateway::transport::InprocEventSink,
    accepted: parking_lot::Mutex<Vec<BarEvent>>,
}

#[async_trait::async_trait]
impl alor_gateway::transport::EventSink for CandidateSink {
    async fn gateway_v1_audit_rows(&self) -> anyhow::Result<usize> {
        Ok(0)
    }
    fn gateway_v1_identity(&self) -> Option<String> {
        Some("gateway_v1.owned_full".into())
    }
    async fn terminal_outcomes(
        &self,
    ) -> anyhow::Result<Vec<alor_gateway::gateway_v1::outcome::Outcome>> {
        Ok(Vec::new())
    }
    async fn record_terminal_outcome(
        &self,
        _fact: alor_gateway::gateway_v1::outcome::Outcome,
    ) -> anyhow::Result<()> {
        Ok(())
    }
    async fn read_confirmed_bar(&self, label: i64) -> anyhow::Result<Option<(BarEvent, Value)>> {
        Ok(self
            .accepted
            .lock()
            .iter()
            .find(|bar| bar.close_time_utc == label)
            .cloned()
            .map(|bar| (bar, serde_json::json!({}))))
    }
    async fn confirmed_bar_head(&self) -> anyhow::Result<Option<BarEvent>> {
        Ok(None)
    }
    async fn publish_confirmed_bar(&self, bar: BarEvent, _proof: Value) -> anyhow::Result<String> {
        let id = format!("{}-0", bar.close_time_utc * 1000);
        self.accepted.lock().push(bar);
        Ok(id)
    }
    async fn audit_bar_observation(
        &self,
        _bar: BarEvent,
        _received: i64,
        _generation: u64,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }
    async fn publish_bar(&self, _bar: BarEvent) -> anyhow::Result<()> {
        anyhow::bail!("candidate must not also publish through the legacy queue")
    }
    async fn publish_order(&self, e: alor_gateway::models::OrderEvent) -> anyhow::Result<()> {
        self.inner.publish_order(e).await
    }
    async fn publish_stop_order(
        &self,
        e: alor_gateway::models::StopOrderEvent,
    ) -> anyhow::Result<()> {
        self.inner.publish_stop_order(e).await
    }
    async fn publish_trade(&self, e: alor_gateway::models::TradeEvent) -> anyhow::Result<()> {
        self.inner.publish_trade(e).await
    }
    async fn publish_position(&self, e: alor_gateway::models::PositionEvent) -> anyhow::Result<()> {
        self.inner.publish_position(e).await
    }
    async fn publish_health(&self, e: alor_gateway::health::HealthState) -> anyhow::Result<()> {
        self.inner.publish_health(e).await
    }
    async fn publish_snapshot_orders(
        &self,
        e: alor_gateway::models::OrdersSnapshot,
    ) -> anyhow::Result<()> {
        self.inner.publish_snapshot_orders(e).await
    }
    async fn publish_snapshot_stop_orders(
        &self,
        e: alor_gateway::models::StopOrdersSnapshot,
    ) -> anyhow::Result<()> {
        self.inner.publish_snapshot_stop_orders(e).await
    }
    async fn publish_snapshot_positions(
        &self,
        e: alor_gateway::models::PositionsSnapshot,
    ) -> anyhow::Result<()> {
        self.inner.publish_snapshot_positions(e).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_v1_full_transport_without_strategy_does_not_mutate_existing_account_orders() {
    use alor_gateway::services::command_consumer::{
        CommandConsumerConfig, CommandConsumerInfo, InMemoryIdempotency,
    };
    use alor_gateway::supervisor::CommandTransport;
    use std::sync::Arc;
    let result=timeout(Duration::from_secs(15),async{
        let (ws_server,mut ws_events)=MockWsServer::start().await.unwrap();
        let cws=MockCwsServer::start().await.unwrap();
        let report=NamedTempFile::new().unwrap();let dump=NamedTempFile::new().unwrap();
        let mut cfg=test_config(ws_server.ws_url(),cws.ws_url(),report.path().to_string_lossy().into(),dump.path().to_string_lossy().into());
        cfg.tf_sec=600;cfg.control_cws_mode=ControlCwsMode::ActionScoped;
        cfg.from_ts=chrono::Utc::now().timestamp()/600*600-1800;
        cfg.gateway_v1_coverage=Some(serde_json::from_value(serde_json::json!({
            "weekday":[{"start":"00:00:00","end":"23:50:00"}],
            "weekend":[{"start":"00:00:00","end":"19:00:00"}]})).unwrap());
        let day=(chrono::Utc::now()+chrono::Duration::hours(3)).date_naive();
        cfg.terminal_bar=Some(serde_json::from_value(serde_json::json!({"enabled":true,"first_live_session":day,
            "grace_seconds":10,"max_lateness_seconds":90,"max_heartbeat_age_seconds":45,"max_clock_step_seconds":5,
            "symbols":{"TEST":{"weekday_end":"23:50:00","weekend_end":"19:00:00"}}})).unwrap());
        let (events,mut output,commands,_empty_source,_acks)=alor_gateway::transport::InprocTransport::new(256).split();
        let sink=Arc::new(CandidateSink{inner:events,accepted:Default::default()});
        let command_transport=CommandTransport{source:Box::new(_empty_source),sink:Arc::new(commands.clone()),
            idempotency:Arc::new(InMemoryIdempotency::new(CommandConsumerConfig::default().idempotency_ttl,100)),
            info:CommandConsumerInfo{consumer_group:"owned-empty".into(),consumer_name:"owned".into(),stream:"owned-no-producers".into(),block_ms:10}};
        let supervisor=Supervisor::new_with_token(cfg,"test-token".into());
        let handle=supervisor.start_transport_with_handle(sink.clone(),Some(command_transport));
        let mut emitted=handle.subscribe_emitted_bars();
        let conn=wait_for_connection(&mut ws_events).await;
        let guid=ack_subscriptions(&ws_server,&mut ws_events,conn).await;
        ws_server.send_text(conn,serde_json::json!({"data":{"symbol":"TEST","qty":3,"avgPrice":100.}}).to_string()).await.unwrap();
        ws_server.send_text(conn,serde_json::json!({"data":{"symbol":"TEST","id":77,"status":"working","side":"sell","qty":3,"filled":0,"price":101.}}).to_string()).await.unwrap();
        let label=chrono::Utc::now().timestamp()/600*600;
        for ts in [label-1800,label-1200,label-600,label]{ws_server.send_text(conn,bar_message("TEST",ts,&guid)).await.unwrap();}
        assert_eq!(collect_close_times(&mut emitted,3,Duration::from_secs(2)).await,vec![label-1800,label-1200,label-600]);
        for _ in 0..50{
            if handle.state_snapshot().cws_authorized{break;}
            sleep(Duration::from_millis(10)).await;
        }
        let health=handle.state_snapshot();assert!(health.cws_authorized);assert!(health.command_consumer_alive);
        assert_eq!(health.commands_received_total,0);assert_eq!(health.action_scope_send_total,0);
        assert_eq!(sink.accepted.lock().len(),3);
        assert!(cws.snapshot_requests().iter().all(|r|r.opcode=="authorize"));
        let mut seen_order=false;
        while let Ok(Some(event))=timeout(Duration::from_millis(10),output.next_event()).await{
            if matches!(event,alor_gateway::transport::EventMessage::Order(_)){seen_order=true;break;}
        }
        assert!(seen_order,"working account order must remain observable");
        handle.stop().await.unwrap();
    }).await;
    assert!(result.is_ok(), "full gateway_v1 fixture timed out");
}

impl StrategyCore for TestStrategy {
    fn on_bar(&mut self, _bar: StrategyBar, _ctx: StrategyContext) -> Vec<Action> {
        Vec::new()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_resubscribe_no_duplicates() {
    let result = timeout(Duration::from_secs(15), async {
        let (ws_server, mut ws_events) = MockWsServer::start().await.unwrap();
        let cws_server = MockCwsServer::start().await.unwrap();

        let report = NamedTempFile::new().unwrap();
        let bar_dump = NamedTempFile::new().unwrap();
        let cfg = test_config(
            ws_server.ws_url(),
            cws_server.ws_url(),
            report.path().to_string_lossy().to_string(),
            bar_dump.path().to_string_lossy().to_string(),
        );
        let supervisor = Supervisor::new_with_token(cfg, "test-token".to_string());
        let handle = supervisor.start_with_handle(TestStrategy);
        let mut emitted = handle.subscribe_emitted_bars();

        let first_conn = wait_for_connection(&mut ws_events).await;
        let first_guid = ack_subscriptions(&ws_server, &mut ws_events, first_conn).await;
        sleep(Duration::from_millis(50)).await;

        for ts in [60, 120, 180] {
            ws_server
                .send_text(first_conn, bar_message("TEST", ts, &first_guid))
                .await
                .unwrap();
        }
        let first_times = collect_close_times(&mut emitted, 3, Duration::from_secs(2)).await;
        assert_eq!(first_times, vec![60, 120, 180]);

        let reconnect_target = handle.state_snapshot().ws_reconnects_total + 1;
        ws_server
            .set_respond_to_ping(first_conn, false)
            .await
            .unwrap();
        handle.request_reconnect().await.unwrap();
        wait_for_ws_reconnect(&handle, reconnect_target).await;

        let second_conn = wait_for_connection(&mut ws_events).await;
        let second_guid = ack_subscriptions(&ws_server, &mut ws_events, second_conn).await;
        sleep(Duration::from_millis(50)).await;

        for ts in [180, 240, 300] {
            ws_server
                .send_text(second_conn, bar_message("TEST", ts, &second_guid))
                .await
                .unwrap();
        }

        let times = collect_close_times(&mut emitted, 2, Duration::from_secs(2)).await;
        assert_eq!(times, vec![240, 300]);

        sleep(Duration::from_millis(200)).await;
        handle.stop().await.unwrap();
    })
    .await;
    assert!(result.is_ok(), "test timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn request_reconnect_opens_new_connection() {
    let result = timeout(Duration::from_secs(15), async {
        let (ws_server, mut ws_events) = MockWsServer::start().await.unwrap();
        let cws_server = MockCwsServer::start().await.unwrap();

        let report = NamedTempFile::new().unwrap();
        let bar_dump = NamedTempFile::new().unwrap();
        let cfg = test_config(
            ws_server.ws_url(),
            cws_server.ws_url(),
            report.path().to_string_lossy().to_string(),
            bar_dump.path().to_string_lossy().to_string(),
        );
        let supervisor = Supervisor::new_with_token(cfg, "test-token".to_string());
        let handle = supervisor.start_with_handle(TestStrategy);

        let first_conn = wait_for_connection(&mut ws_events).await;
        let _ = ack_subscriptions(&ws_server, &mut ws_events, first_conn).await;

        let reconnect_target = handle.state_snapshot().ws_reconnects_total + 1;
        handle.request_reconnect().await.unwrap();
        wait_for_ws_reconnect(&handle, reconnect_target).await;

        let second_conn = wait_for_connection(&mut ws_events).await;
        let _ = ack_subscriptions(&ws_server, &mut ws_events, second_conn).await;

        assert_ne!(first_conn, second_conn);

        handle.stop().await.unwrap();
    })
    .await;
    assert!(result.is_ok(), "test timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "ping timeout reconnect is timing dependent; enable in stress runs"]
async fn ping_timeout_triggers_reconnect() {
    let result = timeout(Duration::from_secs(15), async {
        let (ws_server, mut ws_events) = MockWsServer::start().await.unwrap();
        let cws_server = MockCwsServer::start().await.unwrap();

        let report = NamedTempFile::new().unwrap();
        let bar_dump = NamedTempFile::new().unwrap();
        let cfg = test_config(
            ws_server.ws_url(),
            cws_server.ws_url(),
            report.path().to_string_lossy().to_string(),
            bar_dump.path().to_string_lossy().to_string(),
        );
        let supervisor = Supervisor::new_with_token(cfg, "test-token".to_string());
        let handle = supervisor.start_with_handle(TestStrategy);

        let first_conn = wait_for_connection(&mut ws_events).await;
        let _ = ack_subscriptions(&ws_server, &mut ws_events, first_conn).await;

        let reconnect_target = handle.state_snapshot().ws_reconnects_total + 1;
        ws_server
            .set_respond_to_ping(first_conn, false)
            .await
            .unwrap();
        wait_for_ws_reconnect(&handle, reconnect_target).await;

        let second_conn = wait_for_connection(&mut ws_events).await;
        let _ = ack_subscriptions(&ws_server, &mut ws_events, second_conn).await;

        assert_ne!(first_conn, second_conn);

        sleep(Duration::from_millis(200)).await;
        handle.stop().await.unwrap();
    })
    .await;
    assert!(result.is_ok(), "test timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_guid_after_reconnect_ignored() {
    let result = timeout(Duration::from_secs(15), async {
        let (ws_server, mut ws_events) = MockWsServer::start().await.unwrap();
        let cws_server = MockCwsServer::start().await.unwrap();

        let report = NamedTempFile::new().unwrap();
        let bar_dump = NamedTempFile::new().unwrap();
        let cfg = test_config(
            ws_server.ws_url(),
            cws_server.ws_url(),
            report.path().to_string_lossy().to_string(),
            bar_dump.path().to_string_lossy().to_string(),
        );
        let supervisor = Supervisor::new_with_token(cfg, "test-token".to_string());
        let handle = supervisor.start_with_handle(TestStrategy);
        let mut emitted = handle.subscribe_emitted_bars();

        let first_conn = wait_for_connection(&mut ws_events).await;
        let first_guid = ack_subscriptions(&ws_server, &mut ws_events, first_conn).await;

        ws_server
            .send_text(first_conn, bar_message("TEST", 60, &first_guid))
            .await
            .unwrap();

        let _ = collect_close_times(&mut emitted, 1, Duration::from_secs(2)).await;

        let reconnect_target = handle.state_snapshot().ws_reconnects_total + 1;
        ws_server
            .set_respond_to_ping(first_conn, false)
            .await
            .unwrap();
        handle.request_reconnect().await.unwrap();
        wait_for_ws_reconnect(&handle, reconnect_target).await;

        let second_conn = wait_for_connection(&mut ws_events).await;
        let second_guid = ack_subscriptions(&ws_server, &mut ws_events, second_conn).await;

        ws_server
            .send_text(second_conn, bar_message("TEST", 120, &first_guid))
            .await
            .unwrap();
        ws_server
            .send_text(second_conn, bar_message("TEST", 180, &second_guid))
            .await
            .unwrap();

        let times = collect_close_times(&mut emitted, 1, Duration::from_secs(2)).await;
        assert_eq!(times, vec![180]);

        handle.stop().await.unwrap();

        let report_json: Value =
            serde_json::from_reader(std::fs::File::open(report.path()).unwrap()).unwrap();
        let ignored_entries = report_json
            .get("ignored")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let ignored = ignored_entries
            .iter()
            .find(|entry| entry.get("reason").and_then(Value::as_str) == Some("UnknownGuid"));
        assert!(ignored.is_some());
    })
    .await;
    assert!(result.is_ok(), "test timed out");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_ack_retry_ignores_old_guid() {
    let result = timeout(Duration::from_secs(15), async {
        let (ws_server, mut ws_events) = MockWsServer::start().await.unwrap();
        let cws_server = MockCwsServer::start().await.unwrap();

        let report = NamedTempFile::new().unwrap();
        let bar_dump = NamedTempFile::new().unwrap();
        let cfg = test_config(
            ws_server.ws_url(),
            cws_server.ws_url(),
            report.path().to_string_lossy().to_string(),
            bar_dump.path().to_string_lossy().to_string(),
        );
        let supervisor = Supervisor::new_with_token(cfg, "test-token".to_string());
        let handle = supervisor.start_with_handle(TestStrategy);
        let mut emitted = handle.subscribe_emitted_bars();

        let conn = wait_for_connection(&mut ws_events).await;
        let (first_guid, second_guid) = delayed_bars_ack(&ws_server, &mut ws_events, conn).await;

        for ts in [60, 120] {
            ws_server
                .send_text(conn, bar_message("TEST", ts, &second_guid))
                .await
                .unwrap();
        }

        let times = collect_close_times(&mut emitted, 2, Duration::from_secs(2)).await;
        assert_eq!(times, vec![60, 120]);

        handle.stop().await.unwrap();

        let report_json: Value =
            serde_json::from_reader(std::fs::File::open(report.path()).unwrap()).unwrap();
        let ignored_entries = report_json
            .get("ignored")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let ignored = ignored_entries
            .iter()
            .find(|entry| entry.get("reason").and_then(Value::as_str) == Some("InactiveGuid"));
        assert!(ignored.is_some());
        assert_ne!(first_guid, second_guid);
    })
    .await;
    assert!(result.is_ok(), "test timed out");
}

async fn wait_for_connection(events: &mut tokio::sync::mpsc::Receiver<MockWsEvent>) -> usize {
    loop {
        if let Some(MockWsEvent::Connected { id }) = events.recv().await {
            return id;
        }
    }
}

async fn ack_subscriptions(
    server: &MockWsServer,
    events: &mut tokio::sync::mpsc::Receiver<MockWsEvent>,
    conn_id: usize,
) -> String {
    let mut bars_guid = None;
    let mut positions_ok = false;
    let mut orders_ok = false;
    let mut stop_orders_ok = false;
    let mut trades_ok = false;
    while bars_guid.is_none() || !positions_ok || !orders_ok || !stop_orders_ok || !trades_ok {
        let Some(event) = events.recv().await else {
            continue;
        };
        let MockWsEvent::Text { id, text } = event else {
            continue;
        };
        if id != conn_id {
            continue;
        }
        let opcode = parse_opcode(&text).unwrap_or_default();
        let guid = parse_guid(&text).unwrap_or_default();
        match opcode.as_str() {
            "BarsGetAndSubscribe" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                bars_guid = Some(guid);
            }
            "PositionsGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                positions_ok = true;
            }
            "OrdersGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                orders_ok = true;
            }
            "StopOrdersGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                stop_orders_ok = true;
            }
            "TradesGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                trades_ok = true;
            }
            _ => {}
        }
    }
    bars_guid.expect("bars guid missing")
}

async fn delayed_bars_ack(
    server: &MockWsServer,
    events: &mut tokio::sync::mpsc::Receiver<MockWsEvent>,
    conn_id: usize,
) -> (String, String) {
    let mut first_guid = None;
    let mut second_guid = None;
    let mut positions_ok = false;
    let mut orders_ok = false;
    let mut stop_orders_ok = false;
    let mut trades_ok = false;

    while second_guid.is_none() || !positions_ok || !orders_ok || !stop_orders_ok || !trades_ok {
        let Some(event) = events.recv().await else {
            continue;
        };
        let MockWsEvent::Text { id, text } = event else {
            continue;
        };
        if id != conn_id {
            continue;
        }
        let opcode = parse_opcode(&text).unwrap_or_default();
        let guid = parse_guid(&text).unwrap_or_default();
        match opcode.as_str() {
            "BarsGetAndSubscribe" => match first_guid.as_ref() {
                None => {
                    first_guid = Some(guid);
                    sleep(Duration::from_millis(350)).await;
                }
                Some(_) => {
                    second_guid = Some(guid.clone());
                    let first = first_guid.clone().unwrap();
                    server
                        .send_text(conn_id, ack_for_guid(&first))
                        .await
                        .unwrap();
                    server
                        .send_text(conn_id, ack_for_guid(&guid))
                        .await
                        .unwrap();
                }
            },
            "PositionsGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                positions_ok = true;
            }
            "OrdersGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                orders_ok = true;
            }
            "StopOrdersGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                stop_orders_ok = true;
            }
            "TradesGetAndSubscribeV2" => {
                server
                    .send_text(conn_id, ack_for_guid(&guid))
                    .await
                    .unwrap();
                trades_ok = true;
            }
            _ => {}
        }
    }

    (first_guid.unwrap(), second_guid.unwrap())
}

async fn collect_close_times(
    rx: &mut broadcast::Receiver<BarEvent>,
    count: usize,
    per_item_timeout: Duration,
) -> Vec<i64> {
    let mut times = Vec::with_capacity(count);
    for _ in 0..count {
        let bar = timeout(per_item_timeout, rx.recv())
            .await
            .expect("timed out waiting for bar")
            .expect("broadcast recv failed");
        times.push(bar.close_time_utc);
    }
    times
}

async fn wait_for_ws_reconnect(handle: &GatewayHandle, reconnects: u64) {
    let result = timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = handle.state_snapshot();
            if snapshot.ws_reconnects_total >= reconnects && snapshot.ws_connected {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(result.is_ok(), "timed out waiting for ws reconnect");
}

fn test_config(
    ws_url: String,
    cws_url: String,
    report_path: String,
    bar_dump_path: String,
) -> AlorGatewayConfig {
    AlorGatewayConfig {
        terminal_bar: None,
        gateway_v1_coverage: None,
        portfolio: "TEST".to_string(),
        exchange: "MOEX".to_string(),
        instrument_group: "RFUD".to_string(),
        symbols: vec!["TEST".to_string()],
        tf_sec: 60,
        from_ts: 0,
        ws_url,
        cws_url,
        oauth_url: "http://localhost/unused".to_string(),
        refresh_token: "unused".to_string(),
        skip_history_bars: false,
        skip_history_positions: true,
        skip_history_orders: true,
        split_adjust: false,
        format: "Simple".to_string(),
        frequency_ms: 250,
        backoff_initial_ms: 10,
        backoff_max_ms: 50,
        backoff_multiplier: 2,
        max_silence_bars_sec: 600,
        trading_periods: None,
        history_sessions: 1,
        history_days_back: 1,
        session_rollover_hour_utc: 0,
        health_listen_addr: "127.0.0.1:0".to_string(),
        price_step: 0.0,
        volume_step: 0.0,
        log_positions_filter: vec![],
        log_cash_positions: false,
        cash_symbols: vec![],
        log_existing_snapshot_orders: false,
        ws_idle_timeout_sec: 1,
        ws_ping_interval_sec: 1,
        ws_ping_timeout_sec: 2,
        subscribe_ack_timeout_ms: 200,
        subscribe_ack_timeout_positions_ms: 200,
        subscribe_ack_retries: 2,
        warm_reconnect_max_gap_sec: 10,
        gap_backfill_padding_bars: 1,
        cold_start_history_days_back: 1,
        bar_silence_resync_min_sec: 60,
        control_path_stale_after_sec: 900,
        control_path_pre_entry_recycle_enabled: true,
        control_path_pre_exit_recycle_enabled: true,
        control_path_recycle_timeout_ms: 5_000,
        control_path_recycle_timeout_ms_exit: 10_000,
        control_path_post_recycle_exit_send_window_ms: 5_000,
        control_path_hardening_log_only: false,
        control_cws_mode: ControlCwsMode::LegacyLongLived,
        action_scope_enable_create_limit: false,
        action_scope_enable_market: false,
        action_scope_enable_delete_limit: false,
        action_scope_enable_replace_limit: false,
        action_scope_enable_exit: false,
        action_scope_open_timeout_ms: 5_000,
        action_scope_authorize_timeout_ms: 5_000,
        action_scope_force_token_refresh_before_authorize: false,
        action_scope_followup_window_ms: 5_000,
        action_scope_max_session_lifetime_ms: 15_000,
        action_scope_close_timeout_ms: 2_000,
        data_report_path: Some(report_path),
        bar_dump_path: Some(bar_dump_path),
    }
}
