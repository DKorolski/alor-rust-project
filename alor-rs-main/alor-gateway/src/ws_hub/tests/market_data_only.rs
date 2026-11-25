//! Owned in-memory WS transport. No Redis, real socket, broker or OAuth request.
mod r1a;
use super::*;
use std::{
    pin::Pin,
    sync::Mutex,
    task::{Context, Poll},
};

#[tokio::test]
async fn v1_inflight_raw_send_precedes_producer_fence_without_a_separate_wsrx() {
    let (tx, mut rx) = mpsc::channel(1);
    let mut manager = SubscriptionManager {
        v1: Some(crate::gateway_v1::producer::Producer::new(
            1,
            Instant::now(),
        )),
        ..Default::default()
    };
    let producer = manager.v1.as_mut().unwrap();
    producer.begin("owned".into(), "TEST".into(), 600, DataOrigin::HistoryGap);
    producer.ack("owned").unwrap();
    tx.send(WsEvent::Ignored {
        symbol: None,
        reason: IgnoredReason::JsonParseError,
        generation: 1,
    })
    .await
    .unwrap();
    let owner = tokio::spawn(async move {
        let map = HashMap::from([("owned".into(), "TEST".into())]);
        send_raw_event(
            &mut manager,
            &tx,
            serde_json::json!({"guid":"owned","data":{"symbol":"TEST","time":600,"close":101.}}),
            &map,
            1,
            Utc::now().timestamp(),
        )
        .await
        .unwrap();
        let fence = manager
            .v1
            .as_ref()
            .unwrap()
            .fence(Utc::now().timestamp())
            .unwrap();
        tx.send(WsEvent::V1(Box::new(fence))).await.unwrap();
    });
    tokio::task::yield_now().await;
    assert!(matches!(rx.recv().await, Some(WsEvent::Ignored { .. })));
    let Some(WsEvent::V1(frame)) = rx.recv().await else {
        panic!("receipt and raw must be atomic")
    };
    let crate::gateway_v1::MdEvent::Frame { receipt, value, .. } = *frame else {
        panic!("fence overtook raw")
    };
    assert_eq!(value["data"]["close"], 101.);
    let Some(WsEvent::V1(fence)) = rx.recv().await else {
        panic!("producer fence missing")
    };
    let crate::gateway_v1::MdEvent::Fence {
        through_sequence, ..
    } = *fence
    else {
        panic!("unexpected event")
    };
    assert_eq!(through_sequence, receipt.sequence);
    owner.await.unwrap();
}

#[test]
fn v1_epoch_resets_ack_and_recent_history_never_becomes_live_by_age() {
    use crate::gateway_v1::{MdEvent, Provenance};
    let mut producer = crate::gateway_v1::producer::Producer::new(7, Instant::now());
    let MdEvent::Started {
        subscription: first,
        ..
    } = producer.begin("first".into(), "TEST".into(), 600, DataOrigin::HistoryGap)
    else {
        panic!()
    };
    producer.ack("first").unwrap();
    let label = first.started_at_utc / 600 * 600;
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":label}}),
            true,
            first.started_at_utc,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Recovery);
    producer.begin("second".into(), "TEST".into(), 600, DataOrigin::HistoryGap);
    assert!(producer.ack("first").is_err());
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":label+600}}),
            true,
            label + 601,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Recovery);
    assert_eq!(receipt.subscription.generation, 7);
    assert_eq!(receipt.subscription.epoch, 2);
    producer.ack("second").unwrap();
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":label+600}}),
            true,
            label + 601,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Forward);
}

type Reply = Result<Message, tokio_tungstenite::tungstenite::Error>;

#[tokio::test]
async fn v1_confirmed_md_fence_is_not_blocked_by_pending_account_ack() {
    let (tx, mut rx) = mpsc::channel(16);
    let mut manager = SubscriptionManager {
        v1: Some(crate::gateway_v1::producer::Producer::new(
            1,
            Instant::now(),
        )),
        ..Default::default()
    };
    manager
        .v1
        .as_mut()
        .unwrap()
        .begin("bars".into(), "TEST".into(), 600, DataOrigin::HistoryGap);
    manager.v1.as_mut().unwrap().ack("bars").unwrap();
    let mut stream = futures_util::stream::pending::<Reply>();
    let map = HashMap::from([("bars".into(), "TEST".into())]);
    let last = Arc::new(AtomicI64::new(Utc::now().timestamp()));
    assert!(
        read_until_guid(
            &mut stream,
            "pending-account",
            Duration::from_millis(50),
            &tx,
            &map,
            &mut manager,
            &last,
            1,
            SubscriptionScope::TradingTerminalV1
        )
        .await
        .is_err()
    );
    assert!(matches!(rx.try_recv(),Ok(WsEvent::V1(event))
        if matches!(*event,crate::gateway_v1::MdEvent::Fence {..})));
}

#[test]
fn v1_closed_unseen_label_is_ambiguous_and_forming_witness_is_epoch_scoped() {
    use crate::gateway_v1::{MdEvent, Provenance};
    let mut producer = crate::gateway_v1::producer::Producer::new(1, Instant::now());
    let MdEvent::Started { subscription, .. } =
        producer.begin("a".into(), "TEST".into(), 600, DataOrigin::HistoryGap)
    else {
        panic!()
    };
    producer.ack("a").unwrap();
    let start = subscription.started_at_utc / 600 * 600;
    let closed = start + 600;
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":closed}}),
            true,
            closed + 601,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Ambiguous);
    let forming = closed + 600;
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":forming.to_string()}}),
            true,
            forming + 1,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Forward);
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":forming}}),
            true,
            forming + 605,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Forward);
    producer.begin("b".into(), "TEST".into(), 600, DataOrigin::HistoryGap);
    producer.ack("b").unwrap();
    let MdEvent::Frame { receipt, .. } = producer
        .frame(
            serde_json::json!({"data":{"time":forming}}),
            true,
            forming + 606,
        )
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(receipt.provenance, Provenance::Ambiguous);
}

#[test]
fn remote_termination_recovers_in_md_and_v1_but_preserves_legacy_trading_behavior() {
    for reason in [ConnectionExit::RemoteClose, ConnectionExit::RemoteEof] {
        assert!(reason.reconnects(SubscriptionScope::MarketDataOnly));
        assert!(reason.reconnects(SubscriptionScope::TradingTerminalV1));
        assert!(!reason.reconnects(SubscriptionScope::Trading));
    }
}

#[test]
fn requested_termination_does_not_reconnect() {
    for scope in [
        SubscriptionScope::MarketDataOnly,
        SubscriptionScope::Trading,
        SubscriptionScope::TradingTerminalV1,
    ] {
        for reason in [
            ConnectionExit::RequestedShutdown,
            ConnectionExit::EventConsumerDropped,
        ] {
            assert!(!reason.reconnects(scope));
        }
    }
}

#[tokio::test]
async fn md_remote_normal_close_recovers_subscription_and_operator_stop_ends_owner() {
    md_remote_close(1000).await;
}

#[tokio::test]
async fn md_remote_going_away_recovers_subscription_and_operator_stop_ends_owner() {
    md_remote_close(1001).await;
}

async fn md_remote_close(code: u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (close_tx, mut close_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        for connection in 1..=2 {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut subscriptions = 0;
            let mut unsubscriptions = 0;
            loop {
                tokio::select! {
                    _ = &mut close_rx, if connection == 1 => {
                        ws.close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                            code: code.into(), reason: "owned fixture close".into(),
                        })).await.unwrap();
                        break;
                    }
                    frame = ws.next() => {
                        match frame.unwrap().unwrap() {
                            Message::Text(text) => {
                                let value: Value = serde_json::from_str(&text).unwrap();
                                match value["opcode"].as_str().unwrap() {
                                    "BarsGetAndSubscribe" => {
                                        assert!(value.get("portfolio").is_none());
                                        subscriptions += 1;
                                        ws.send(Message::Text(serde_json::json!({
                                            "guid":value["guid"],"httpCode":200,
                                        }).to_string().into())).await.unwrap();
                                        if subscriptions == 2 {
                                            ws.send(Message::Text(serde_json::json!({
                                                "guid":value["guid"],"data":{"time":1200,
                                                "open":100.,"high":102.,"low":98.,"close":101.,"volume":1.}
                                            }).to_string().into())).await.unwrap();
                                        }
                                    }
                                    "unsubscribe" => unsubscriptions += 1,
                                    other => panic!("forbidden opcode: {other}"),
                                }
                            }
                            Message::Ping(body) => ws.send(Message::Pong(body)).await.unwrap(),
                            Message::Close(_) => {
                                assert_eq!(connection, 2);
                                assert_eq!(unsubscriptions, 2);
                                ws.flush().await.unwrap();
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }
            assert_eq!(subscriptions, 2);
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
    });
    let mut cfg = config();
    cfg.ws_url = format!("ws://{addr}");
    cfg.backoff_initial_ms = 10;
    cfg.backoff_max_ms = 20;
    let token =
        TokenProvider::new_with_token("http://127.0.0.1:1/unused-oauth", "fixture", "fixture");
    let (handle, mut events) = WsHub::start_market_data_only(cfg, token);
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut close_tx = Some(close_tx);
        let mut disconnected = false;
        while let Some(event) = events.recv().await {
            match event {
                WsEvent::Conn {
                    event: ConnEvent::Disconnected,
                    generation: 1,
                } => disconnected = true,
                WsEvent::Raw { generation: 1, .. } => {
                    close_tx.take().unwrap().send(()).unwrap();
                }
                WsEvent::Raw { generation: 2, .. } => {
                    assert!(disconnected);
                    return;
                }
                _ => {}
            }
        }
        panic!("remote close ended the MD reconnect owner");
    })
    .await
    .unwrap();
    handle.shutdown().await;
    tokio::time::timeout(Duration::from_secs(3), async {
        while events.recv().await.is_some() {}
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
}

struct AckSink {
    replies: futures::channel::mpsc::UnboundedSender<Reply>,
    opcodes: Arc<Mutex<Vec<String>>>,
    refuse_accounts: bool,
    ack_code: Option<i64>,
}
impl futures_util::Sink<Message> for AckSink {
    type Error = tokio_tungstenite::tungstenite::Error;
    fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn start_send(self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
        let this = self.get_mut();
        let value: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        let opcode = value["opcode"].as_str().unwrap().to_string();
        this.opcodes.lock().unwrap().push(opcode.clone());
        if this.refuse_accounts && opcode != "BarsGetAndSubscribe" {
            return Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed);
        }
        assert!(!value["token"].as_str().unwrap().is_empty());
        let mut ack = serde_json::json!({"guid":value["guid"],"message":"fixture"});
        if let Some(code) = this.ack_code {
            ack["httpCode"] = code.into();
        }
        this.replies
            .unbounded_send(Ok(Message::Text(ack.to_string().into())))
            .map_err(|_| tokio_tungstenite::tungstenite::Error::ConnectionClosed)
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }
}

fn config() -> AlorGatewayConfig {
    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        tmp.path(),
        r#"
portfolio = "fixture-no-account"
refresh_token = "fixture-not-a-credential"
symbols = ["IMOEXF", "USDRUBF"]
tf_sec = 600
"#,
    )
    .unwrap();
    AlorGatewayConfig::from_file_with_sources(tmp.path().to_str().unwrap().into())
        .unwrap()
        .config
}

async fn scoped_subscribe(scope: SubscriptionScope, warm: bool) -> Vec<String> {
    let cfg = config();
    let (tx, mut replies) = futures::channel::mpsc::unbounded();
    let opcodes = Arc::new(Mutex::new(vec![]));
    let mut sink = AckSink {
        replies: tx,
        opcodes: opcodes.clone(),
        refuse_accounts: scope == SubscriptionScope::MarketDataOnly,
        ack_code: Some(200),
    };
    let (events, mut event_rx) = mpsc::channel(128);
    let mut subscriptions = SubscriptionManager::default();
    let last = Arc::new(AtomicI64::new(0));
    let map = subscribe_all(
        &cfg,
        "fixture-access-token",
        &mut sink,
        &mut replies,
        warm.then_some(1200),
        1200,
        false,
        &events,
        &mut subscriptions,
        &last,
        1000,
        1,
        1,
        scope,
    )
    .await
    .unwrap();
    assert_eq!(map.len(), 2);
    let expected = if scope == SubscriptionScope::MarketDataOnly {
        2
    } else {
        6
    };
    assert_eq!(subscriptions.active_count(), expected);
    assert_eq!(subscriptions.pending_counts().bars, 0);
    let mut acks = vec![];
    while let Ok(event) = event_rx.try_recv() {
        if let WsEvent::SubscriptionAck {
            subscription_type, ..
        } = event
        {
            acks.push(subscription_type);
        }
    }
    assert_eq!(acks.len() as u32, expected);
    if scope == SubscriptionScope::MarketDataOnly {
        assert_eq!(acks, vec!["bars", "bars"]);
    }
    opcodes.lock().unwrap().clone()
}

#[tokio::test]
async fn md_only_does_not_activate_rejected_or_missing_status_ack() {
    rejects_bad_ack(SubscriptionScope::MarketDataOnly).await;
}

#[tokio::test]
async fn gateway_v1_does_not_activate_rejected_or_missing_bars_ack() {
    rejects_bad_ack(SubscriptionScope::TradingTerminalV1).await;
}

async fn rejects_bad_ack(scope: SubscriptionScope) {
    for ack_code in [Some(401), None] {
        let cfg = config();
        let (tx, mut replies) = futures::channel::mpsc::unbounded();
        let mut sink = AckSink {
            replies: tx,
            opcodes: Arc::new(Mutex::new(vec![])),
            refuse_accounts: true,
            ack_code,
        };
        let (events, mut event_rx) = mpsc::channel(128);
        let mut subscriptions = SubscriptionManager::default();
        let last = Arc::new(AtomicI64::new(0));
        assert!(
            subscribe_all(
                &cfg,
                "fixture",
                &mut sink,
                &mut replies,
                None,
                1200,
                false,
                &events,
                &mut subscriptions,
                &last,
                1000,
                1,
                1,
                scope
            )
            .await
            .is_err()
        );
        assert_eq!(subscriptions.active_count(), 0);
        while let Ok(event) = event_rx.try_recv() {
            assert!(!matches!(event, WsEvent::SubscriptionAck { .. }));
        }
        assert_eq!(*sink.opcodes.lock().unwrap(), vec!["BarsGetAndSubscribe"]);
    }
}

#[tokio::test]
async fn md_only_initial_and_resubscribe_never_emit_account_opcodes() {
    for warm in [false, true] {
        assert_eq!(
            scoped_subscribe(SubscriptionScope::MarketDataOnly, warm).await,
            vec!["BarsGetAndSubscribe", "BarsGetAndSubscribe"]
        );
    }
}

#[tokio::test]
async fn gateway_v1_keeps_full_account_subscriptions_on_initial_and_warm_connect() {
    for warm in [false, true] {
        assert_eq!(
            scoped_subscribe(SubscriptionScope::TradingTerminalV1, warm).await,
            scoped_subscribe(SubscriptionScope::Trading, warm).await
        );
    }
}

#[tokio::test]
async fn md_history_before_status_is_preserved_but_does_not_confirm_subscription() {
    history_before_status(SubscriptionScope::MarketDataOnly).await;
}

#[tokio::test]
async fn gateway_v1_history_before_status_cannot_be_mistaken_for_a_bars_ack() {
    history_before_status(SubscriptionScope::TradingTerminalV1).await;
}

async fn history_before_status(scope: SubscriptionScope) {
    for code in [Some(200), Some(401), None] {
        let (events, mut rx) = mpsc::channel(32);
        let mut manager = SubscriptionManager::default();
        manager.add_subscription(Subscription {
            guid: "owned".into(),
            symbol: "IMOEXF".into(),
            subscription_type: "bars".into(),
            is_active: false,
        });
        let map = HashMap::from([("owned".into(), "IMOEXF".into())]);
        let mut frames = vec![];
        for label in [600, 1200] {
            frames.push(Ok(Message::Text(
                serde_json::json!({"guid":"owned","data":{
                    "time":label,"open":100.,"high":102.,"low":98.,"close":101.,"volume":1.
                }})
                .to_string()
                .into(),
            )));
        }
        if let Some(code) = code {
            frames.push(Ok(Message::Text(
                serde_json::json!({"requestGuid":"owned","httpCode":code})
                    .to_string()
                    .into(),
            )));
        }
        let mut stream = futures_util::stream::iter(frames);
        let last = Arc::new(AtomicI64::new(0));
        let result = read_until_guid(
            &mut stream,
            "owned",
            Duration::from_millis(100),
            &events,
            &map,
            &mut manager,
            &last,
            1,
            scope,
        )
        .await;
        if let Some(code) = code {
            assert_eq!(result.unwrap()["httpCode"], code)
        } else {
            assert!(result.is_err())
        }
        assert_eq!(manager.active_count(), 0);
        let mut labels = vec![];
        while let Ok(event) = rx.try_recv() {
            if let WsEvent::Raw { value, .. } = event {
                assert_eq!(value["data"]["symbol"], "IMOEXF");
                labels.push(value["data"]["time"].as_i64().unwrap());
            } else {
                assert!(!matches!(event, WsEvent::SubscriptionAck { .. }));
            }
        }
        assert_eq!(labels, vec![600, 1200]);
    }
}

#[tokio::test]
async fn default_trading_scope_preserves_all_existing_subscriptions() {
    assert_eq!(
        scoped_subscribe(SubscriptionScope::Trading, false).await,
        vec![
            "BarsGetAndSubscribe",
            "BarsGetAndSubscribe",
            "PositionsGetAndSubscribeV2",
            "OrdersGetAndSubscribeV2",
            "StopOrdersGetAndSubscribeV2",
            "TradesGetAndSubscribeV2"
        ]
    );
}

#[tokio::test]
async fn md_only_hub_connects_acks_receives_and_unsubscribes_on_owned_ws() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server_seen = seen.clone();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let mut subscriptions = vec![];
        let mut unsubscriptions = 0;
        while let Some(frame) = ws.next().await {
            match frame.unwrap() {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    let opcode = value["opcode"].as_str().unwrap().to_string();
                    server_seen.lock().unwrap().push(opcode.clone());
                    match opcode.as_str() {
                        "BarsGetAndSubscribe" => {
                            assert!(value.get("portfolio").is_none());
                            let guid = value["guid"].as_str().unwrap().to_string();
                            subscriptions.push(guid.clone());
                            ws.send(Message::Text(
                                serde_json::json!({"guid":guid,"httpCode":200})
                                    .to_string()
                                    .into(),
                            ))
                            .await
                            .unwrap();
                            if subscriptions.len() == 2 {
                                for guid in &subscriptions {
                                    ws.send(Message::Text(serde_json::json!({"guid":guid,"data":{
                                        "time":1200,"open":100.,"high":105.,"low":99.,"close":103.,"volume":10.
                                    }}).to_string().into())).await.unwrap();
                                }
                            }
                        }
                        "unsubscribe" => {
                            unsubscriptions += 1;
                        }
                        other => panic!("forbidden account/order opcode: {other}"),
                    }
                }
                Message::Ping(body) => ws.send(Message::Pong(body)).await.unwrap(),
                Message::Close(_) => {
                    ws.flush().await.unwrap();
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(unsubscriptions, 2);
    });
    let mut cfg = config();
    cfg.ws_url = format!("ws://{addr}");
    let token =
        TokenProvider::new_with_token("http://127.0.0.1:1/unused-oauth", "fixture", "fixture");
    let (handle, mut events) = WsHub::start_market_data_only(cfg, token);
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        let mut raw_symbols = std::collections::BTreeSet::new();
        let mut active = false;
        while let Some(event) = events.recv().await {
            match event {
                WsEvent::SubscriptionStats {
                    desired, active: n, ..
                } => {
                    assert!(desired <= 2);
                    active = n == 2;
                }
                WsEvent::SubscriptionAck {
                    subscription_type, ..
                } => assert_eq!(subscription_type, "bars"),
                WsEvent::Raw { value, .. } => {
                    raw_symbols.insert(value["data"]["symbol"].as_str().unwrap().to_string());
                }
                _ => {}
            }
            if active && raw_symbols.len() == 2 {
                break;
            }
        }
        assert_eq!(
            raw_symbols,
            std::collections::BTreeSet::from(["IMOEXF".into(), "USDRUBF".into()])
        );
    })
    .await;
    handle.shutdown().await;
    result.unwrap();
    tokio::time::timeout(Duration::from_secs(3), server)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            "BarsGetAndSubscribe",
            "BarsGetAndSubscribe",
            "unsubscribe",
            "unsubscribe"
        ]
    );
}
