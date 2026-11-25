//! R1a cancellation regressions; owned channel and in-memory WS frames only.
use super::*;

#[tokio::test]
async fn r1a_account_ack_timeout_does_not_cancel_an_accepted_raw_send() {
    accepted_raw_survives_ack_timeout(false).await;
}

#[tokio::test]
async fn r1a_bars_ack_timeout_does_not_cancel_an_accepted_raw_send() {
    accepted_raw_survives_ack_timeout(true).await;
}

async fn accepted_raw_survives_ack_timeout(bars_retry: bool) {
    use crate::gateway_v1::MdEvent;
    use std::sync::atomic::AtomicBool;
    let (tx, mut rx) = mpsc::channel(1);
    let mut manager = SubscriptionManager {
        v1: Some(crate::gateway_v1::producer::Producer::new(
            7,
            Instant::now(),
        )),
        ..Default::default()
    };
    manager
        .v1
        .as_mut()
        .unwrap()
        .begin("bars".into(), "TEST".into(), 600, DataOrigin::HistoryGap);
    manager.add_subscription(Subscription {
        guid: "bars".into(),
        symbol: "TEST".into(),
        subscription_type: "bars".into(),
        is_active: false,
    });
    if !bars_retry {
        manager.activate_subscription("bars").unwrap();
        manager.v1.as_mut().unwrap().ack("bars").unwrap();
    }
    tx.send(WsEvent::Ignored {
        symbol: None,
        reason: IgnoredReason::JsonParseError,
        generation: 7,
    })
    .await
    .unwrap();
    let accepted = Arc::new(AtomicBool::new(false));
    let flag = accepted.clone();
    let fill = tx.clone();
    let last = Arc::new(AtomicI64::new(0));
    let observed = last.clone();
    let owner = tokio::spawn(async move {
        let mut first = true;
        let mut stream = futures_util::stream::poll_fn(move |_| {
            if !first {
                return Poll::Pending;
            }
            first = false;
            if fill.capacity() > 0 {
                fill.try_send(WsEvent::Ignored {
                    symbol: None,
                    reason: IgnoredReason::JsonParseError,
                    generation: 7,
                })
                .unwrap();
            }
            flag.store(true, Ordering::SeqCst);
            Poll::Ready(Some(Ok(Message::Text(
                serde_json::json!({
                    "guid":"bars","data":{"time":600,"close":101.}
                })
                .to_string()
                .into(),
            ))))
        });
        let map = HashMap::from([("bars".into(), "TEST".into())]);
        let result = read_until_guid(
            &mut stream,
            if bars_retry { "bars" } else { "account" },
            Duration::from_millis(40),
            &tx,
            &map,
            &mut manager,
            &observed,
            7,
            SubscriptionScope::TradingTerminalV1,
        )
        .await;
        (manager, tx, result)
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        while !accepted.load(Ordering::SeqCst) {
            // The current-thread test cannot race this check/drain with the producer.
            let _ = rx.try_recv();
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let receipt_time = last.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !owner.is_finished(),
        "R1a-01: account/bars ACK deadline cancelled an accepted raw frame"
    );
    let frame = loop {
        match tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            WsEvent::V1(event) if matches!(*event, MdEvent::Frame { .. }) => break *event,
            _ => {}
        }
    };
    let MdEvent::Frame { receipt, value, .. } = frame else {
        unreachable!()
    };
    assert_eq!(receipt.sequence, 1);
    assert_eq!(receipt.received_at_utc, receipt_time);
    assert_eq!(value["data"]["close"], 101.);
    let (mut manager, tx, result) = tokio::time::timeout(Duration::from_secs(2), owner)
        .await
        .unwrap()
        .unwrap();
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("subscribe timeout")
    );
    let epoch = receipt.subscription.epoch;
    if bars_retry {
        manager.v1.as_mut().unwrap().begin(
            "retry".into(),
            "TEST".into(),
            600,
            DataOrigin::HistoryGap,
        );
        manager.v1.as_mut().unwrap().ack("retry").unwrap();
    }
    let guid = if bars_retry { "retry" } else { "bars" };
    send_raw_event(
        &mut manager,
        &tx,
        serde_json::json!({"guid":guid,"data":{"time":1200,"close":102.}}),
        &HashMap::from([(guid.into(), "TEST".into())]),
        7,
        receipt_time + 1,
    )
    .await
    .unwrap();
    let Some(WsEvent::V1(event)) = rx.recv().await else {
        panic!("retry frame missing")
    };
    let MdEvent::Frame { receipt: next, .. } = *event else {
        panic!("wrong retry event")
    };
    assert_eq!(next.sequence, receipt.sequence + 1);
    assert_eq!(
        next.subscription.generation,
        receipt.subscription.generation
    );
    assert_eq!(next.subscription.epoch, epoch + u64::from(bars_retry));
    let MdEvent::Fence {
        through_sequence, ..
    } = manager
        .v1
        .as_ref()
        .unwrap()
        .fence(receipt_time + 1)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(through_sequence, next.sequence);
}

#[tokio::test]
async fn r1a_closed_consumer_is_a_bounded_delivery_failure() {
    let (tx, rx) = mpsc::channel(1);
    drop(rx);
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
    let mut stream = futures_util::stream::iter([Ok(Message::Text(
        serde_json::json!({"guid":"bars","data":{"time":600,"close":101.}})
            .to_string()
            .into(),
    ))]);
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        read_until_guid(
            &mut stream,
            "bars",
            Duration::from_secs(10),
            &tx,
            &HashMap::from([("bars".into(), "TEST".into())]),
            &mut manager,
            &Arc::new(AtomicI64::new(0)),
            1,
            SubscriptionScope::TradingTerminalV1,
        ),
    )
    .await
    .unwrap();
    assert!(result.unwrap_err().to_string().contains("consumer stopped"));
}
