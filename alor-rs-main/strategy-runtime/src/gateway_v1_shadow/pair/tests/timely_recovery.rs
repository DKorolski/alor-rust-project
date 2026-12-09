use super::*;
use crate::gateway_v1_shadow::{
    tests::timely_recovery::Incident, InputAdmissionPolicy, InputContinuity,
};

#[test]
fn timely_recovery_pair_unsealed_tail_preserves_audit_once_and_stays_incomplete() {
    let mut p = plan("USDRUBF");
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_plan(p);
    x.freeze("2026-11-26");
    let label = f::ts("2026-11-26", "07:00:00");
    f::set_clock(label + 610);
    x.rows.push(f::row(&x.plan.reader, label, "history_gap"));
    x.reader.accept(x.snapshot()).unwrap();
    let cache = x.reader.pair_cache().unwrap();
    let sequence = cache.inputs.last().unwrap().sequence;
    x.driver.ingest_to(&x.reader, &cache, sequence).unwrap();
    let read = x.reader.pair_read(&cache, f::clock()).unwrap().unwrap();
    let (_, tx) = x
        .driver
        .prepare(
            &x.reader,
            &cache,
            Operation::Observe { sequence, read },
            f::clock(),
        )
        .unwrap();
    x.driver.log.append(&tx).unwrap();
    let index = tx.index;
    x = x.reopen();
    let out = x.driver.committed_output(index).unwrap();
    assert!(out.recovered_unsealed);
    assert_eq!(
        x.driver
            .status()
            .input_audit
            .unwrap()
            .recovered_inputs
            .len(),
        1
    );
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
    x.poll_tick();
    x = x.reopen();
    assert_eq!(x.driver.committed_output(index).unwrap(), out);
    assert_eq!(x.driver.status().observed_model_bars, 1);
    assert_eq!(
        x.driver
            .status()
            .input_audit
            .unwrap()
            .recovered_inputs
            .len(),
        1
    );
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
fn timely_recovery_pair_complete_forward_and_recovered_days_have_identical_numerics() {
    let mut results = vec![];
    for (opt_in, recover, as_observed) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let mut p = plan("USDRUBF");
        if opt_in {
            p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        }
        let mut fixture = Fixture::with_plan(p);
        if as_observed {
            fixture.driver.enable_as_observed_revision_audit().unwrap();
        }
        fixture.freeze("2026-11-26");
        for n in 0..101 {
            if n != 24 {
                fixture.bar("2026-11-26", n, true);
            } else {
                let label = f::ts("2026-11-26", "11:00:00");
                f::set_clock(label + 610);
                let mut r = f::row(
                    &fixture.plan.reader,
                    label,
                    if recover { "history_gap" } else { "live" },
                );
                f::edit(&mut r, |v| {
                    v["payload"]["o"] = json!(105.);
                    v["payload"]["h"] = json!(105.02);
                    v["payload"]["l"] = json!(104.98);
                    v["payload"]["c"] = json!(105.);
                });
                fixture.rows.push(r);
                fixture.poll_tick();
                let states = fixture.driver.states().unwrap();
                fixture = fixture.reopen();
                if as_observed {
                    fixture.driver.enable_as_observed_revision_audit().unwrap();
                }
                fixture.poll_tick();
                assert_eq!(fixture.driver.states().unwrap(), states);
            }
        }
        fixture.close("2026-11-26");
        let summary = fixture.driver.summaries()[&f::date("2026-11-26")].clone();
        assert_eq!(summary.quality, SessionQuality::Clean);
        assert!(summary.economic_comparison_eligible);
        if opt_in {
            let audit = summary.input_audit.as_ref().unwrap();
            assert_eq!(audit.forward_inputs, if recover { 100 } else { 101 });
            assert_eq!(audit.recovered_inputs.len(), usize::from(recover));
            assert_eq!(
                audit.continuity,
                if recover {
                    InputContinuity::TimelyRecovered
                } else {
                    InputContinuity::ForwardOnly
                }
            );
        } else {
            assert!(summary.input_audit.is_none());
        }
        results.push(summary.traces.unwrap_or_else(|| {
            summary
                .branches
                .unwrap()
                .map(|branch| branch.trace.unwrap())
        }));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
    assert_eq!(results[0], results[3]);
}

#[test]
#[ignore = "requires exact private read-only Dec 2 incident capsule"]
fn timely_recovery_actual_usd_pending_exit_restart_and_no_duplicates() {
    let incident = Incident::load("USDRUBF");
    let source = incident.source();
    for opt_in in [false, true] {
        let mut p: PairPlan = serde_json::from_value(incident.value["plan"].clone()).unwrap();
        if opt_in {
            p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        }
        let start = source[0]["observed_at_utc"].as_i64().unwrap();
        let a = ModelAdmission {
            version: ADMISSION_VERSION.into(),
            plan_sha256: p.fingerprint().unwrap(),
            issued_at_utc: start - 60,
            authorized_by: "private-counterfactual-fixture-not-owner-GO".into(),
            numerical_shadow_authorized: true,
            order_emission_allowed: false,
        };
        f::set_clock(start);
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let mut reader =
            Adapter::create_with_clock(&root.path().join("input"), p.reader.clone(), f::clock)
                .unwrap();
        let mut driver = PairDriver::create_with_clock(
            &root.path().join("model"),
            p.clone(),
            a.clone(),
            f::clock,
        )
        .unwrap();
        let mut timeline: Vec<_> = source
            .iter()
            .enumerate()
            .map(|(n, t)| (t["observed_at_utc"].as_i64().unwrap(), 0, n))
            .collect();
        timeline.extend(incident.model_times().into_iter().map(|t| (t, 1, 0)));
        timeline.sort_unstable();
        let mut saw_pending = false;
        let mut restarted = false;
        let mut source_through = None;
        for (at, kind, n) in timeline {
            if at > 1796200200 {
                break;
            }
            f::set_clock(at);
            if kind == 0 {
                reader.accept(incident.snapshot(&p.reader, n)).unwrap();
                source_through = Some(n);
                continue;
            }
            reader
                .accept(incident.snapshot(&p.reader, source_through.unwrap()))
                .unwrap();
            driver.tick(&mut reader).unwrap();
            if driver.status().observed_model_bars == 24 {
                let states = driver.states().unwrap().unwrap();
                let s = &states[0]["model"]["state"];
                assert_eq!(s["pending"]["Exit"]["action"], "2026-12-02T11:00:00");
                assert_eq!(s["position"]["entry"]["side"], "short");
                assert_eq!(s["position"]["price"], json!(82.85));
                saw_pending = true;
            }
            if opt_in && !restarted && driver.status().observed_model_bars >= 25 {
                let states = driver.states().unwrap().unwrap();
                for s in &states {
                    assert!(s["model"]["state"]["position"].is_null());
                    assert!(s["model"]["state"]["pending"].is_null());
                    assert_eq!(s["model"]["state"]["trades"].as_array().unwrap().len(), 1);
                }
                let before: Vec<_> = (1..=driver.log.count())
                    .map(|i| driver.committed_output(i).unwrap())
                    .collect();
                drop(driver);
                drop(reader);
                reader = Adapter::open_with_clock(
                    &root.path().join("input"),
                    p.reader.clone(),
                    f::clock,
                )
                .unwrap();
                driver = PairDriver::open_with_clock(
                    &root.path().join("model"),
                    p.clone(),
                    a.clone(),
                    &reader,
                    f::clock,
                )
                .unwrap();
                assert_eq!(driver.states().unwrap(), Some(states));
                assert_eq!(
                    (1..=driver.log.count())
                        .map(|i| driver.committed_output(i).unwrap())
                        .collect::<Vec<_>>(),
                    before
                );
                let count = driver.log.count();
                driver.tick(&mut reader).unwrap();
                assert_eq!(driver.log.count(), count);
                restarted = true;
            }
        }
        assert!(saw_pending);
        let status = driver.status();
        if opt_in {
            assert!(restarted);
            assert_eq!(status.quality, Some(SessionQuality::Active));
            assert!(status.observed_model_bars > 24);
            let audit = status.input_audit.unwrap();
            assert_eq!(audit.recovered_inputs.len(), 1);
            let e = &audit.recovered_inputs[0];
            assert_eq!(
                (
                    e.label_utc,
                    e.original_received_at_utc,
                    e.collector_received_at_utc,
                    e.collector_durable_at_utc,
                    e.decision_at_utc
                ),
                (1796198400, 1796199000, 1796199004, 1796199004, 1796199004)
            );
        } else {
            assert_eq!(status.observed_model_bars, 24);
            assert!(matches!(
                status.quality,
                Some(SessionQuality::Incomplete { .. })
            ));
        }
        println!(
            "USD actual opt_in={opt_in} bars={} clean={} restart={restarted}",
            status.observed_model_bars, status.clean_sessions
        );
        assert_eq!(status.clean_sessions, 0);
    }
}
