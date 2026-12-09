use super::*;
#[cfg(feature = "shadow-oi-http")]
use crate::gateway_v1_shadow::tests::timely_recovery::Incident;
use crate::gateway_v1_shadow::{InputAdmissionPolicy, InputContinuity};

#[test]
fn timely_recovery_imo_unsealed_tail_preserves_audit_once_and_stays_incomplete() {
    let mut p = plan();
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_plan(p);
    x.freeze("2026-11-09");
    let old_head = fs::read(x.root.path().join("model/seals/HEAD.json")).unwrap();
    f::set_clock(f::ts("2026-11-09", "07:10:10"));
    let data = reference();
    x.rows.push(priced(
        &x.plan,
        data["series"]["rounds"][0].as_array().unwrap(),
        "history_gap",
        None,
    ));
    x.poll();
    x.tick();
    let index = x.driver.as_ref().unwrap().status().sealed_transactions;
    drop(x.driver.take());
    fs::remove_file(x.root.path().join(format!("model/seals/{index:08}.json"))).unwrap();
    fs::write(x.root.path().join("model/seals/HEAD.json"), old_head).unwrap();
    x.driver = Some(
        Driver::open_with_clock(
            &x.root.path().join("model"),
            x.plan.clone(),
            admission(&x.plan),
            &x.reader,
            clock,
        )
        .unwrap(),
    );
    let out = x.driver.as_ref().unwrap().committed_output(index).unwrap();
    assert!(out.recovered_unsealed && !out.records_eligible);
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .input_audit
            .unwrap()
            .recovered_inputs
            .len(),
        1
    );
    assert!(matches!(
        x.driver.as_ref().unwrap().status().quality,
        Some(Quality::Incomplete { .. })
    ));
    x.restart();
    x.tick();
    assert_eq!(
        x.driver.as_ref().unwrap().committed_output(index).unwrap(),
        out
    );
    assert_eq!(x.driver.as_ref().unwrap().status().observed_model_bars, 1);
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        0
    );
}

#[test]
fn timely_recovery_imo_complete_forward_and_recovered_days_have_identical_numerics() {
    let mut results = vec![];
    for (opt_in, recover, as_observed) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let mut p = plan();
        if opt_in {
            p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        }
        let mut fixture = Fixture::with_plan(p);
        if as_observed {
            fixture
                .driver
                .as_mut()
                .unwrap()
                .enable_as_observed_revision_audit();
        }
        fixture.freeze("2026-11-09");
        for n in 0..101 {
            if n != 24 {
                fixture.bar("2026-11-09", n);
            } else {
                f::set_clock(f::ts("2026-11-09", "11:10:10"));
                let data = reference();
                fixture.rows.push(priced(
                    &fixture.plan,
                    data["series"]["rounds"][n].as_array().unwrap(),
                    if recover { "history_gap" } else { "live" },
                    None,
                ));
                fixture.poll();
                fixture.tick();
                let before = fixture.outputs();
                fixture.restart();
                if as_observed {
                    fixture
                        .driver
                        .as_mut()
                        .unwrap()
                        .enable_as_observed_revision_audit();
                }
                fixture.tick();
                assert_eq!(fixture.outputs(), before);
            }
        }
        f::set_clock(f::ts("2026-11-09", "23:52:00"));
        fixture.poll();
        fixture.tick();
        let summary = fixture.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].clone();
        assert_eq!(summary.quality, DayQuality::Clean);
        assert!(summary.price_common_clean);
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
        results.push((summary.states, summary.economics));
    }
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0], results[2]);
    assert_eq!(results[0], results[3]);
}

#[test]
#[cfg(feature = "shadow-oi-http")]
#[ignore = "requires exact private read-only Dec 2 incident capsule"]
fn timely_recovery_actual_imo_state_oi_restart_and_no_duplicates() {
    let incident = Incident::load("IMOEXF");
    let source = incident.source();
    for opt_in in [false, true] {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let oi_root = root.path().join("oi-fixture");
        let files = &incident.value["model"][0]["value"]["payload"]["operation"]["op"]["oi"]
            ["snapshot"]["files"];
        for (key, bytes) in files.as_object().unwrap() {
            assert!(!key.starts_with('/') && !key.contains(".."));
            let path = oi_root.join(key);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                bytes
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b.as_u64().unwrap() as u8)
                    .collect::<Vec<_>>(),
            )
            .unwrap();
        }
        let mut p: Plan = serde_json::from_value(incident.value["plan"].clone()).unwrap();
        p.qualified_oi_root = Some(oi_root);
        if opt_in {
            p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        }
        let start = source[0]["observed_at_utc"].as_i64().unwrap();
        let a = Admission {
            version: ADMISSION_VERSION.into(),
            plan_sha256: p.fingerprint().unwrap(),
            issued_at_utc: start - 60,
            authorized_by: "private-counterfactual-fixture-not-owner-GO".into(),
            numerical_shadow_authorized: true,
            order_emission_allowed: false,
        };
        f::set_clock(start);
        let mut reader =
            Adapter::create_with_clock(&root.path().join("input"), p.reader.clone(), f::clock)
                .unwrap();
        let mut driver =
            Driver::create_with_clock(&root.path().join("model"), p.clone(), a.clone(), f::clock)
                .unwrap();
        let mut timeline: Vec<_> = source
            .iter()
            .enumerate()
            .map(|(n, t)| (t["observed_at_utc"].as_i64().unwrap(), 0, n))
            .collect();
        timeline.extend(incident.model_times().into_iter().map(|t| (t, 1, 0)));
        // The old worker stopped observing after the rejected frame. Test future
        // ticks at the recorded source arrival times, not invented earlier times.
        timeline.extend(source.iter().filter_map(|t| {
            let at = t["observed_at_utc"].as_i64().unwrap();
            (at >= 1796199007).then_some((at, 1, 0))
        }));
        timeline.sort_unstable();
        timeline.dedup();
        let mut before_gap = None;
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
            if driver.status().observed_model_bars == 24 && before_gap.is_none() {
                let out = driver
                    .committed_output(driver.status().sealed_transactions)
                    .unwrap()
                    .output
                    .core
                    .unwrap();
                assert!(out.oi_input_valid);
                assert!(!out.oi_allows_new_bo);
                let trades = (1..=driver.status().sealed_transactions)
                    .flat_map(|i| {
                        driver
                            .committed_output(i)
                            .unwrap()
                            .output
                            .core
                            .into_iter()
                            .flat_map(|c| c.records)
                    })
                    .filter(|r| r.kind == "trade" && r.arm == Arm::ImoAa)
                    .count();
                assert_eq!(trades, 2);
                before_gap = out.states;
            }
            if opt_in && !restarted && driver.status().observed_model_bars >= 25 {
                let checkpoints = driver
                    .committed_output(driver.status().sealed_transactions)
                    .unwrap()
                    .output
                    .core
                    .unwrap()
                    .states;
                assert_ne!(checkpoints, before_gap);
                let before: Vec<_> = (1..=driver.status().sealed_transactions)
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
                driver = Driver::open_with_clock(
                    &root.path().join("model"),
                    p.clone(),
                    a.clone(),
                    &reader,
                    f::clock,
                )
                .unwrap();
                assert_eq!(
                    driver
                        .committed_output(driver.status().sealed_transactions)
                        .unwrap()
                        .output
                        .core
                        .unwrap()
                        .states,
                    checkpoints
                );
                assert_eq!(
                    (1..=driver.status().sealed_transactions)
                        .map(|i| driver.committed_output(i).unwrap())
                        .collect::<Vec<_>>(),
                    before
                );
                let count = driver.status().committed_transactions;
                driver.tick(&mut reader).unwrap();
                assert_eq!(driver.status().committed_transactions, count);
                restarted = true;
            }
        }
        assert!(before_gap.is_some());
        let status = driver.status();
        if opt_in {
            assert!(restarted);
            assert_eq!(status.quality, Some(Quality::Active));
            assert!(status.observed_model_bars > 24);
            let audit = status.input_audit.unwrap();
            assert_eq!(audit.recovered_inputs.len(), 1);
            let e = &audit.recovered_inputs[0];
            assert_eq!(
                (
                    e.label_utc,
                    e.collector_received_at_utc,
                    e.collector_durable_at_utc,
                    e.decision_at_utc
                ),
                (1796198400, 1796199007, 1796199007, 1796199007)
            );
        } else {
            assert_eq!(status.observed_model_bars, 24);
            assert!(matches!(status.quality, Some(Quality::Incomplete { .. })));
        }
        assert_eq!(status.price_common_clean_sessions, 0);
        println!(
            "IMO actual opt_in={opt_in} bars={} restart={restarted}",
            status.observed_model_bars
        );
    }
}
