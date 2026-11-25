//! R1a ordinary-gap budget regressions, without broker or service Redis.
use super::*;

async fn early_gap() -> Harness {
    let mut h = Harness::new("07:00:00", "07:10:00").await;
    h.frame(bar("07:10:00"), "07:10:01", Provenance::Forward)
        .await;
    h.frame(bar("07:30:00"), "07:30:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    h
}

#[tokio::test]
async fn r1a_intraday_gap_does_not_hold_the_collector_until_eod() {
    let mut h = early_gap().await;
    h.frame(bar("07:40:00"), "07:40:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    assert_eq!(
        h.sink.bars.lock().len(),
        2,
        "R1a-02: an early gap held subsequent closed bars until EOD"
    );
    let (published, proof) = h.sink.bars.lock().last().unwrap().clone();
    assert_eq!(published.close_time_utc, ts("07:30:00"));
    assert_eq!(proof["receipt"]["received_at_utc"], ts("07:30:01"));
    assert_eq!(proof["observation_cutoff_utc"], ts("07:40:01"));
    assert_eq!(proof["collection_quality"], "diagnostic_gap");
    assert_eq!(
        proof["recovery"]["irreversible_missing_labels"],
        json!([ts("07:20:00")])
    );
    let prefix = h.sink.bars.lock().clone();
    h.frame(bar("07:20:00"), "07:40:02", Provenance::Recovery)
        .await;
    assert_eq!(h.sink.bars.lock().len(), prefix.len());
    assert_eq!(h.sink.bars.lock()[1].1, prefix[1].1);
    assert_eq!(
        h.sink.audits.lock().last().unwrap().close_time_utc,
        ts("07:20:00")
    );
    assert!(
        !h.state
            .recovery(ts("07:30:00"))
            .unwrap()
            .md_recovery_complete
    );
}

#[tokio::test]
async fn r1a_gap_repair_before_budget_keeps_the_ordered_prefix_complete() {
    let mut h = early_gap().await;
    h.frame(bar("07:20:00"), "07:34:59", Provenance::Recovery)
        .await;
    h.publish_all().await;
    h.frame(bar("07:40:00"), "07:40:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    assert_eq!(
        h.sink
            .bars
            .lock()
            .iter()
            .map(|(b, _)| b.close_time_utc)
            .collect::<Vec<_>>(),
        vec![ts("07:10:00"), ts("07:20:00"), ts("07:30:00")]
    );
    assert!(
        h.state
            .recovery(ts("07:30:00"))
            .unwrap()
            .md_recovery_complete
    );
}

#[tokio::test]
async fn r1a_reconnect_retains_received_but_not_yet_closed_observations() {
    let mut h = early_gap().await;
    h.event(MdEvent::Disconnected { generation: 1 }).await;
    h.identity.epoch += 1;
    h.identity.started_at_utc = ts("07:36:00");
    h.event(MdEvent::Started {
        subscription: h.identity.clone(),
        clock: clock("07:36:00"),
    })
    .await;
    h.event(MdEvent::Ack {
        subscription: h.identity.clone(),
        clock: clock("07:36:01"),
    })
    .await;
    h.frame(bar("07:40:00"), "07:40:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    assert_eq!(
        h.sink.bars.lock().last().unwrap().0.close_time_utc,
        ts("07:30:00"),
        "R1a-02: reconnect discarded an already observed bar"
    );
    assert_eq!(
        h.sink.bars.lock().last().unwrap().1["receipt"]["subscription"]["epoch"],
        1
    );
}

#[tokio::test]
async fn r1a_restart_restores_the_canonical_gaps_even_with_narrower_resubscribe() {
    let mut h = early_gap().await;
    h.frame(bar("07:40:00"), "07:40:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    let pub_ = h.restored().await;
    h.state = State::new(policy(), coverage("07:10:00"), pub_).unwrap();
    h.identity.generation = 2;
    h.identity.epoch = 1;
    h.identity.from_ts = ts("07:30:00");
    h.identity.started_at_utc = ts("07:41:00");
    h.sequence = 0;
    h.event(MdEvent::Started {
        subscription: h.identity.clone(),
        clock: clock("07:41:00"),
    })
    .await;
    h.event(MdEvent::Ack {
        subscription: h.identity.clone(),
        clock: clock("07:41:01"),
    })
    .await;
    assert!(
        h.state.coverage.irreversible.contains(&ts("07:20:00")),
        "R1a-02: restart forgot the canonical gap"
    );
    h.frame(bar("07:50:00"), "07:50:01", Provenance::Forward)
        .await;
    h.publish_all().await;
    assert_eq!(
        h.sink.bars.lock().last().unwrap().1["collection_quality"],
        "diagnostic_gap"
    );
    assert!(
        !h.state
            .recovery(ts("07:40:00"))
            .unwrap()
            .md_recovery_complete
    );
}

#[tokio::test]
async fn r1a_healthy_intraday_feed_after_gap_continues_diagnostically_through_eod() {
    let mut h = early_gap().await;
    for label in (ts("07:40:00")..=ts("23:40:00")).step_by(600) {
        let local =
            chrono::DateTime::from_timestamp(label, 0).unwrap() + chrono::Duration::hours(3);
        let time = local.format("%H:%M:%S").to_string();
        h.frame(bar(&time), &time, Provenance::Forward).await;
        h.publish_all().await;
    }
    Publication::set_test_clock(&mut h.state.publication, || ts("23:51:32"));
    h.fence("23:51:31").await;
    h.publish_all().await;
    let bars = h.sink.bars.lock();
    assert_eq!(bars.last().unwrap().0.close_time_utc, ts("23:40:00"));
    assert!(
        bars.windows(2)
            .all(|pair| pair[0].0.close_time_utc < pair[1].0.close_time_utc)
    );
    assert!(!bars.iter().any(|(b, _)| b.close_time_utc == ts("07:20:00")));
    assert_eq!(
        bars.last().unwrap().1["collection_quality"],
        "diagnostic_gap"
    );
    drop(bars);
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
}
