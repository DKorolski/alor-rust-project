//! Actual candidate/publication protocol; the Redis/adapter/pair gate is separate.
use super::*;
use std::cell::Cell;

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(0) };
}
fn now() -> i64 {
    NOW.get()
}
fn at(utc: i64) -> Clock {
    NOW.set(utc);
    Clock {
        utc,
        monotonic_ms: (utc - ts("00:00:00")) as u64 * 1000,
    }
}
async fn frame(h: &mut Harness, label: i64, utc: i64, provenance: Provenance) {
    h.sequence += 1;
    let b = bar("07:00:00");
    let value = json!({"data":{"symbol":b.symbol,"time":label,
        "open":b.o,"high":b.h,"low":b.l,"close":b.c,"volume":b.v}});
    h.event(MdEvent::Frame {
        value,
        receipt: Receipt {
            subscription: h.identity.clone(),
            sequence: h.sequence,
            received_at_utc: utc,
            provenance,
            is_bar: true,
        },
        clock: at(utc),
    })
    .await;
    h.publish_all().await;
}
async fn fence(h: &mut Harness, utc: i64) {
    h.event(MdEvent::Fence {
        subscription: h.identity.clone(),
        through_sequence: h.sequence,
        last_rx_utc: utc,
        clock: at(utc),
    })
    .await;
    h.publish_all().await;
}

async fn scenario(scope: crate::gateway_v1::RecoveryScope, restart: bool, second_gap: bool) {
    let mut h = Harness::new("06:50:00", "07:00:00").await;
    h.state.coverage_policy.recovery_scope = scope;
    Publication::set_test_clock(&mut h.state.publication, now);
    let missing = ts("07:10:00");
    for n in 0..101 {
        let label = ts("07:00:00") + n * 600;
        if label != missing {
            frame(&mut h, label, label + 1, Provenance::Forward).await;
        }
    }
    fence(&mut h, ts("23:51:31")).await;
    let d1 = h.sink.bars.lock().clone();
    let fact = h.outcome();
    assert_eq!(d1.len(), 100);
    assert_ne!(fact.status, Status::Timely);
    assert!(h.state.coverage.irreversible.contains(&missing));
    h.event(MdEvent::Disconnected { generation: 1 }).await;
    if restart {
        let mut publication = h.restored().await;
        Publication::set_test_clock(&mut publication, now);
        let coverage = h.state.coverage_policy.clone();
        h.state = State::new(policy(), coverage, publication).unwrap();
        h.identity.generation = 2;
        h.identity.epoch = 1;
        h.sequence = 0;
    } else {
        h.identity.epoch = 2;
    }
    let open = ts("07:00:00") + 86400;
    h.identity.started_at_utc = open - 600;
    // The historical subscription still asks for D1; this must not turn an
    // irreversible D1 defect into an eternal current-session recovery ban.
    h.event(MdEvent::Started {
        subscription: h.identity.clone(),
        clock: at(open - 600),
    })
    .await;
    h.event(MdEvent::Ack {
        subscription: h.identity.clone(),
        clock: at(open - 599),
    })
    .await;
    frame(&mut h, missing, open - 598, Provenance::Recovery).await;
    assert_eq!(
        serde_json::to_value(&*h.sink.bars.lock()).unwrap(),
        serde_json::to_value(&d1).unwrap(),
        "late D1 history must not repair canonical prefix"
    );
    assert_eq!(h.sink.audits.lock().len(), 1);
    for n in 0..101 {
        let label = open + n * 600;
        if !second_gap || n != 1 {
            frame(&mut h, label, label + 1, Provenance::Forward).await;
        }
    }
    fence(&mut h, open + 101 * 600 + 11).await;
    let terminal = open + 100 * 600;
    let expected = scope == crate::gateway_v1::RecoveryScope::CurrentSession && !second_gap;
    let timely = h
        .state
        .publication
        .outcome(terminal)
        .is_some_and(|f| f.status == Status::Timely);
    assert_eq!(
        timely, expected,
        "G1: scope={scope:?} restart={restart} D2_gap={second_gap}"
    );
    if !expected {
        fence(&mut h, terminal + 600 + 91).await;
        assert_ne!(
            h.state.publication.outcome(terminal).unwrap().status,
            Status::Timely
        );
    }
    let all = h.sink.bars.lock();
    assert_eq!(
        serde_json::to_value(&all[..d1.len()]).unwrap(),
        serde_json::to_value(&d1).unwrap()
    );
    assert_eq!(all.len(), if second_gap { 200 } else { 201 });
    assert_eq!(
        all.last().unwrap().1["collection_quality"] == "complete",
        expected
    );
    drop(all);
    assert_eq!(
        h.state
            .publication
            .outcome(ts("23:40:00"))
            .unwrap()
            .id()
            .unwrap(),
        fact.id().unwrap()
    );
    assert!(h.state.coverage.irreversible.contains(&missing));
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
async fn complete_d2_after_d1_irreversible_gap_can_be_timely_without_erasing_d1() {
    for restart in [false, true] {
        scenario(
            crate::gateway_v1::RecoveryScope::CurrentSession,
            restart,
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn current_session_scope_never_hides_a_gap_inside_d2() {
    for restart in [false, true] {
        scenario(
            crate::gateway_v1::RecoveryScope::CurrentSession,
            restart,
            true,
        )
        .await;
    }
}

#[tokio::test]
async fn legacy_retained_prefix_mode_keeps_its_original_historical_gap_guard() {
    for restart in [false, true] {
        scenario(crate::gateway_v1::RecoveryScope::default(), restart, false).await;
    }
}
