use super::*;
use crate::gateway_v1_shadow::{InputAdmissionPolicy, InputContinuity};
use std::path::PathBuf;

fn monday() -> Fixture {
    let mut p = later_plan("USDRUBF", "2026-12-07");
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_history(p, &[f::date("2026-12-05"), f::date("2026-12-06")]);
    x.driver.enable_independent_admission().unwrap();
    x
}

fn revision(x: &Fixture, day: &str, time: &str, field: &str, price: f64) -> StreamRow {
    let label = f::ts(day, time);
    let original = x
        .rows
        .iter()
        .find(|r| {
            serde_json::from_str::<Value>(&r.payload).unwrap()["payload"]["close_time_utc"] == label
        })
        .unwrap();
    f::audit(&x.plan.reader, original, field, price)
}

fn branches(x: &Fixture) -> [BranchOutput; 2] {
    x.driver
        .state
        .active
        .as_ref()
        .unwrap()
        .independent
        .as_ref()
        .unwrap()
        .outputs()
        .unwrap()
}

fn add_weekend_conflict(x: &mut Fixture) {
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    x.audits
        .push(revision(x, "2026-12-05", "18:50:00", "c", 100.25));
    x.poll_tick();
}

fn model_state(output: &BranchOutput) -> &Value {
    &output.trace.as_ref().unwrap()["model"]
}

#[test]
fn independent_admission_selected_field_matrix_and_restart() {
    for (weekend, weekday) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut x = monday();
        if weekend {
            add_weekend_conflict(&mut x);
        }
        if weekday {
            f::set_clock(f::ts("2026-12-07", "06:51:00"));
            x.audits
                .push(revision(&x, "2026-12-04", "08:00:00", "h", 101.5));
            x.poll_tick();
        }
        x.freeze("2026-12-07");
        let outputs = branches(&x);
        for (arm, conflict) in [(0, weekday), (1, weekend)] {
            assert_eq!(outputs[arm].admitted, !conflict);
            assert_eq!(outputs[arm].economics.is_some(), !conflict);
            assert_eq!(outputs[arm].trace.is_some(), !conflict);
            assert_eq!(
                outputs[arm].quality,
                if conflict {
                    SessionQuality::NotAdmitted {
                        reason: "selected_context_revision".into(),
                    }
                } else {
                    SessionQuality::Active
                }
            );
        }
        x = x.reopen();
        assert_eq!(branches(&x), outputs);
        x.bar("2026-12-07", 0, true);
        for (arm, conflict) in [(0, weekday), (1, weekend)] {
            assert_eq!(
                branches(&x)[arm].observed_model_bars,
                usize::from(!conflict)
            );
        }
        assert_eq!(x.driver.status().clean_sessions, 0);
        assert!(!x.driver.status().order_emission_allowed);
    }
}

#[test]
fn independent_admission_masks_only_canonical_previous_hl_and_final_closing_c() {
    for (day, time, field, price) in [
        ("2026-12-05", "10:00:00", "h", 109.),
        ("2026-12-05", "18:40:00", "c", 100.25),
        ("2026-12-03", "08:00:00", "h", 101.5),
        ("2026-12-04", "08:00:00", "c", 100.),
        ("2026-12-06", "11:00:00", "o", 100.),
        ("2026-12-06", "11:00:00", "v", 11.),
    ] {
        let mut x = monday();
        f::set_clock(f::ts("2026-12-07", "06:50:00"));
        x.audits.push(revision(&x, day, time, field, price));
        x.poll_tick();
        x.freeze("2026-12-07");
        assert!(branches(&x)
            .iter()
            .all(|b| b.quality == SessionQuality::Active));
        assert_eq!(x.driver.status().branch_revision_flags, Some(0));
    }
    let p = later_plan("USDRUBF", "2026-12-07");
    let mut x = Fixture::with_edited_history_at(
        p,
        &[f::date("2026-12-05"), f::date("2026-12-06")],
        &std::env::temp_dir().canonicalize().unwrap(),
        |rows| {
            rows.retain(|r| {
                let value: Value = serde_json::from_str(&r.payload).unwrap();
                value["payload"]["close_time_utc"] != f::ts("2026-12-06", "09:50:00")
            })
        },
    );
    x.driver.enable_independent_admission().unwrap();
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    let mut observed: Value = serde_json::from_str(&x.rows.last().unwrap().payload).unwrap();
    observed["payload"]["close_time_utc"] = json!(f::ts("2026-12-06", "09:50:00"));
    let mut audit = f::audit(
        &x.plan.reader,
        &StreamRow {
            id: "synthetic-only".into(),
            payload: observed.to_string(),
            sha256: None,
        },
        "c",
        100.,
    );
    let mut value: Value = serde_json::from_str(&audit.payload).unwrap();
    value["original"] = Value::Null;
    let b = &value["observed"];
    value["identity_sha256"] = json!(hash(&json!({"original":null,
        "observed":[b["symbol"],b["close_time_utc"],b["o"],b["h"],b["l"],b["c"],b["v"]]}))
    .unwrap());
    audit.payload = value.to_string();
    x.audits.push(audit);
    x.poll_tick();
    x.freeze("2026-12-07");
    assert!(branches(&x)
        .iter()
        .all(|b| b.quality == SessionQuality::Active));
    let selected = x
        .driver
        .state
        .active
        .as_ref()
        .unwrap()
        .independent
        .as_ref()
        .unwrap()
        .selected();
    assert!(selected
        .iter()
        .all(|m| !m.contains_key(&f::ts("2026-12-06", "09:50:00"))));
}

#[test]
fn independent_admission_weekday_clean_with_rejected_weekend_and_no_fake_economics() {
    let mut x = monday();
    add_weekend_conflict(&mut x);
    x.freeze("2026-12-07");
    let mut oracle = x.references("2026-12-07")[0].clone();
    for n in 0..101 {
        x.bar("2026-12-07", n, true);
        let input = x.reader.inputs().unwrap().last().unwrap().clone();
        oracle
            .observe(
                input.numerical_candidate(&x.plan.reader).unwrap(),
                f::clock(),
            )
            .unwrap();
    }
    let expected = trace(&oracle.state().unwrap()).unwrap();
    assert_eq!(branches(&x)[0].trace.as_ref(), Some(&expected));
    x.close("2026-12-07");
    let summary = &x.driver.summaries()[&f::date("2026-12-07")];
    assert!(!summary.economic_comparison_eligible);
    assert!(summary.traces.is_none());
    let b = summary.branches.as_ref().unwrap();
    assert_eq!(b[0].quality, SessionQuality::Clean);
    assert_eq!(b[0].observed_model_bars, 101);
    assert!(b[0].terminal_proof_known);
    assert!(b[1].economics.is_none());
    assert!(b[1].trace.is_none());
    assert_eq!(b[1].observed_model_bars, 0);
    let state = model_state(&b[0]);
    assert!(state["position"].is_null() && state["pending"].is_null());
    let count = x.driver.status().branch_counters.unwrap();
    assert_eq!([count[0].clean_sessions, count[1].clean_sessions], [1, 0]);
    assert_eq!(
        [count[0].session_attempts, count[1].session_attempts],
        [1, 1]
    );
    assert_eq!(count[1].not_admitted_sessions, 1);
    assert_eq!(x.driver.status().clean_sessions, 0);
    let sealed = summary.clone();
    x = x.reopen();
    assert_eq!(x.driver.summaries()[&f::date("2026-12-07")], sealed);
    assert_eq!(x.driver.status().branch_counters.unwrap(), count);
}

#[test]
fn independent_admission_complete_day_matches_legacy_numerical_traces_and_costs() {
    let mut expected = None;
    for independent in [false, true] {
        let mut p = plan("USDRUBF");
        p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        let mut x = Fixture::with_plan(p);
        if independent {
            x.driver.enable_independent_admission().unwrap();
        }
        x.freeze("2026-11-26");
        for n in 0..101 {
            x.bar("2026-11-26", n, true);
        }
        x.close("2026-11-26");
        let summary = &x.driver.summaries()[&f::date("2026-11-26")];
        assert_eq!(summary.quality, SessionQuality::Clean);
        assert_eq!(x.driver.status().clean_sessions, 1);
        let traces = if let Some(b) = &summary.branches {
            for branch in b {
                assert_eq!(branch.quality, SessionQuality::Clean);
                let e = branch.economics.as_ref().unwrap();
                assert!(e.fees_rub > 0. && e.mr_rounds + e.bo_rounds > 0);
                assert!((e.gross_rub - e.fees_rub - e.net_rub).abs() < 1e-8);
            }
            [b[0].trace.clone().unwrap(), b[1].trace.clone().unwrap()]
        } else {
            summary.traces.clone().unwrap()
        };
        if let Some(old) = &expected {
            assert_eq!(old, &traces);
        }
        expected = Some(traces);
    }
}

#[test]
fn independent_admission_late_pre_cutoff_conflict_preserves_other_branch_pending_exit() {
    let mut x = monday();
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    let late = revision(&x, "2026-12-05", "18:50:00", "c", 100.25);
    x.freeze("2026-12-07");
    let mut oracle = x.references("2026-12-07")[0].clone();
    let mut saw_pending = false;
    let mut saw_exit = false;
    for n in 0..40 {
        if n == 3 {
            x.audits.push(late.clone());
            x.poll_tick();
            assert!(matches!(
                branches(&x)[1].quality,
                SessionQuality::Incomplete { .. }
            ));
            assert_eq!(branches(&x)[0].quality, SessionQuality::Active);
        }
        x.priced_bar("2026-12-07", n, false, if n < 2 { 100.6 } else { 101. });
        x.driver.tick(&mut x.reader).unwrap();
        let input = x.reader.inputs().unwrap().last().unwrap().clone();
        oracle
            .observe(
                input.numerical_candidate(&x.plan.reader).unwrap(),
                f::clock(),
            )
            .unwrap();
        let b = branches(&x);
        let s = model_state(&b[0]);
        saw_pending |= !s["pending"].is_null();
        saw_exit |= b[0].trace.as_ref().unwrap()["trades_count"]
            .as_u64()
            .unwrap()
            > 0;
        assert_eq!(b[0].trace, Some(trace(&oracle.state().unwrap()).unwrap()));
        if n == 2 || n == 4 {
            let before = branches(&x);
            x = x.reopen();
            assert_eq!(branches(&x), before);
            let count = x.driver.log.count();
            x.poll_tick();
            assert_eq!(x.driver.log.count(), count);
        }
    }
    assert!(saw_pending && saw_exit);
    let flags: Vec<_> = x.driver.state.independent_flags.values().collect();
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].arm, 1);
    assert_eq!(flags[0].class, "pre_cutoff_consumed_revision");
    let ids: Vec<_> = (1..=x.driver.log.count())
        .flat_map(|i| x.driver.committed_output(i).unwrap().output.records)
        .map(|r| r.id)
        .collect();
    assert_eq!(ids.len(), ids.iter().collect::<BTreeSet<_>>().len());
}

#[test]
fn independent_admission_post_cutoff_revision_is_audited_once_without_rewrite() {
    let mut x = monday();
    x.freeze("2026-12-07");
    x.bar("2026-12-07", 0, true);
    let before = branches(&x);
    x.audits
        .push(revision(&x, "2026-12-05", "18:50:00", "c", 100.25));
    x.poll_tick();
    assert_eq!(branches(&x), before);
    assert_eq!(x.driver.state.independent_flags.len(), 1);
    let flag = x.driver.state.independent_flags.values().next().unwrap();
    assert_eq!(flag.class, "post_cutoff_consumed_revision");
    assert!(!flag.canonical_rewrite && !flag.economic_rewrite);
    x = x.reopen();
    let count = x.driver.log.count();
    x.poll_tick();
    assert_eq!(x.driver.log.count(), count);
    assert_eq!(branches(&x), before);
    x.close("2026-12-07");
    let sealed = x.driver.summaries().clone();
    f::set_clock(f::ts("2026-12-08", "06:50:00"));
    x.audits
        .push(revision(&x, "2026-12-04", "08:00:00", "h", 101.5));
    x.poll_tick();
    assert_eq!(x.driver.summaries(), &sealed);
    assert_eq!(x.driver.state.independent_flags.len(), 2);
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
fn independent_admission_shared_missing_bar_is_sticky_and_does_not_change_rejection() {
    let mut x = monday();
    add_weekend_conflict(&mut x);
    x.freeze("2026-12-07");
    f::set_clock(
        f::ts("2026-12-07", "07:10:00") + x.plan.reader.max_ordinary_model_lateness_seconds + 1,
    );
    x.poll_tick();
    let out = branches(&x);
    assert!(
        matches!(&out[0].quality, SessionQuality::Incomplete { reason, .. } if reason=="missing_or_late_model_bar")
    );
    assert!(matches!(
        &out[1].quality,
        SessionQuality::NotAdmitted { .. }
    ));
    x = x.reopen();
    assert_eq!(branches(&x), out);
    x.close("2026-12-07");
    assert_eq!(x.driver.status().clean_sessions, 0);
    assert_eq!(
        x.driver.status().branch_counters.unwrap()[0].incomplete_sessions,
        1
    );
}

#[test]
fn independent_admission_timely_recovery_and_restart_keep_branch_inputs_and_pending() {
    let mut x = monday();
    add_weekend_conflict(&mut x);
    x.freeze("2026-12-07");
    for n in 0..24 {
        x.priced_bar("2026-12-07", n, true, if n >= 21 { 97.1 } else { 101. });
    }
    let before = branches(&x);
    assert!(!model_state(&before[0])["position"].is_null());
    assert_eq!(
        model_state(&before[0])["pending"]["Exit"]["action"],
        "2026-12-07T11:00:00"
    );
    x = x.reopen();
    assert_eq!(branches(&x), before);
    let label = f::ts("2026-12-07", "11:00:00");
    f::set_clock(label + 610);
    let mut recovered = f::row(&x.plan.reader, label, "history_gap");
    f::edit(&mut recovered, |v| {
        v["payload"]["o"] = json!(105.);
        v["payload"]["h"] = json!(105.02);
        v["payload"]["l"] = json!(104.98);
        v["payload"]["c"] = json!(105.);
    });
    x.rows.push(recovered);
    x.poll_tick();
    let out = branches(&x);
    assert_eq!(out[0].quality, SessionQuality::Active);
    assert_eq!(out[0].observed_model_bars, 25);
    assert!(model_state(&out[0])["position"].is_null());
    assert!(model_state(&out[0])["pending"]["Exit"].is_null());
    assert_eq!(out[0].trace.as_ref().unwrap()["trades_count"], 1);
    let audit = out[0].input_audit.as_ref().unwrap();
    assert_eq!(audit.continuity, InputContinuity::TimelyRecovered);
    assert_eq!(audit.recovered_inputs.len(), 1);
    assert_eq!(audit.recovered_inputs[0].label_utc, label);
    assert_eq!(out[1].observed_model_bars, 0);
    x = x.reopen();
    assert_eq!(branches(&x), out);
    let count = x.driver.log.count();
    x.poll_tick();
    assert_eq!(x.driver.log.count(), count);
    for n in 25..101 {
        x.bar("2026-12-07", n, true);
    }
    x.close("2026-12-07");
    let counters = x.driver.status().branch_counters.unwrap();
    assert_eq!(counters[0].timely_recovered_clean_sessions, 1);
    assert_eq!(counters[0].forward_only_clean_sessions, 0);
    assert_eq!(counters[1].clean_sessions, 0);
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
fn independent_admission_is_usd_h4_w4_only_and_active_legacy_freeze_is_immutable() {
    let mut imo = Fixture::new("IMOEXF");
    assert!(imo.driver.enable_independent_admission().is_err());
    let mut p = plan("USDRUBF");
    if let Config::Usdrubf { settings } = &mut p.model {
        settings.mr_horizon = 3;
    }
    p.model_config_sha256 = p.model.fingerprint().unwrap();
    let mut h3 = Fixture::with_plan(p);
    assert!(h3.driver.enable_independent_admission().is_err());
    let mut x = Fixture::new("USDRUBF");
    x.freeze("2026-11-26");
    let states = x.driver.states().unwrap();
    let bytes =
        serde_json::to_vec(&x.driver.committed_output(x.driver.log.count()).unwrap()).unwrap();
    x.driver.enable_independent_admission().unwrap();
    assert_eq!(x.driver.states().unwrap(), states);
    assert!(x.driver.status().branches.is_none());
    x = x.reopen();
    assert_eq!(
        serde_json::to_vec(&x.driver.committed_output(x.driver.log.count()).unwrap()).unwrap(),
        bytes
    );
    assert!(x.driver.status().branch_counters.is_none());
    let mut unknown = serde_json::to_value(Operation::SkipIndependentBranchesV1 {
        day: f::date("2026-12-08"),
        reason: "synthetic-only".into(),
    })
    .unwrap();
    unknown["operation"] = json!("skip_independent_branches_v2");
    assert!(serde_json::from_value::<Operation>(unknown).is_err());
}

#[test]
fn independent_admission_missing_weekday_anchor_does_not_block_ready_weekend_context() {
    let mut x = Fixture::with_plan(later_plan("USDRUBF", "2026-12-04"));
    x.driver.enable_independent_admission().unwrap();
    x.freeze("2026-12-04");
    x.close("2026-12-04");
    f::set_clock(f::ts("2026-12-07", "06:40:00"));
    for day in ["2026-12-05", "2026-12-06"] {
        for n in 0..55 {
            let label = f::ts(day, "09:50:00") + n * 600;
            x.rows.push(f::row(&x.plan.reader, label, "history"));
        }
    }
    x.poll_tick();
    x.freeze("2026-12-07");
    let out = branches(&x);
    assert_eq!(
        out[0].quality,
        SessionQuality::NotAdmitted {
            reason: "expected_regular_context_not_ready".into(),
        }
    );
    assert_eq!(out[1].quality, SessionQuality::Active);
    assert_eq!(
        out[1].trace.as_ref().unwrap()["frozen"]["previous"]["session_date"],
        "2026-12-06"
    );
    x.bar("2026-12-07", 0, true);
    assert_eq!(branches(&x)[1].observed_model_bars, 1);
}

#[test]
fn independent_admission_unsealed_observation_remains_incomplete_without_duplicate_outbox() {
    let mut x = monday();
    x.freeze("2026-12-07");
    let label = f::ts("2026-12-07", "07:00:00");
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
    x = x.reopen();
    let published = x.driver.committed_output(tx.index).unwrap();
    assert!(published.recovered_unsealed);
    for b in branches(&x) {
        assert!(matches!(b.quality, SessionQuality::Incomplete { .. }));
        assert_eq!(b.observed_model_bars, 1);
        assert_eq!(b.input_audit.unwrap().recovered_inputs.len(), 1);
    }
    x.poll_tick();
    x = x.reopen();
    assert_eq!(x.driver.committed_output(tx.index).unwrap(), published);
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
fn independent_admission_shared_prefix_ack_and_provenance_guards_are_not_branch_bypassed() {
    for failure in ["prefix", "ack", "ambiguous", "bootstrap"] {
        let mut x = monday();
        x.freeze("2026-12-07");
        let label = f::ts("2026-12-07", "07:00:00");
        f::set_clock(label + 610);
        if failure == "prefix" {
            let before = branches(&x);
            let mut snapshot = x.snapshot();
            f::edit(&mut snapshot.bars[0], |v| v["payload"]["c"] = json!(100.));
            assert!(x.reader.accept(snapshot).is_err());
            assert_eq!(branches(&x), before);
            continue;
        }
        let mut row = f::row(
            &x.plan.reader,
            label,
            if failure == "bootstrap" {
                "history"
            } else {
                "history_gap"
            },
        );
        if failure == "ack" {
            f::edit(&mut row, |v| {
                v["gateway_evidence"]["observation"]["recovery"]["acked"] = json!(false)
            });
        } else if failure == "ambiguous" {
            f::edit(&mut row, |v| {
                v["gateway_evidence"]["observation"]["receipt"]["provenance"] = json!("ambiguous")
            });
        }
        x.rows.push(row);
        x.poll_tick();
        for b in branches(&x) {
            assert!(
                matches!(b.quality, SessionQuality::Incomplete { .. }),
                "{failure}"
            );
            assert_eq!(b.observed_model_bars, 0);
        }
    }
}

#[test]
#[ignore = "native qualification: full EOD with late pre-cutoff audit while source paused"]
fn independent_admission_finalize_revalidates_each_branch_after_restart_when_source_paused() {
    let mut x = monday();
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    let audit = revision(&x, "2026-12-05", "18:50:00", "c", 100.25);
    x.freeze("2026-12-07");
    for n in 0..101 {
        x.bar("2026-12-07", n, true);
    }
    let before = branches(&x);
    f::set_clock(f::ts("2026-12-08", "06:40:00"));
    x = x.reopen();
    x.audits.push(audit);
    let mut snapshot = x.snapshot();
    f::edit(snapshot.health.as_mut().unwrap(), |v| {
        v["payload"]["ws_connected"] = json!(false)
    });
    x.reader.accept(snapshot).unwrap();
    x.driver.tick(&mut x.reader).unwrap();
    let summary = x.driver.summaries()[&f::date("2026-12-07")].clone();
    let b = summary.branches.as_ref().unwrap();
    assert_eq!(b[0].quality, SessionQuality::Clean);
    assert_eq!(
        b[1].quality,
        SessionQuality::Incomplete {
            reason: "late_selected_context_revision".into(),
            label: None
        }
    );
    for arm in 0..2 {
        assert_eq!(b[arm].trace, before[arm].trace);
        assert_eq!(b[arm].economics, before[arm].economics);
    }
    assert_eq!(x.driver.status().clean_sessions, 0);
    assert_eq!(
        x.driver.status().branch_counters.unwrap()[0].clean_sessions,
        1
    );
    x = x.reopen();
    assert_eq!(x.driver.summaries()[&f::date("2026-12-07")], summary);
}

#[test]
#[ignore = "requires owned qualified Dec 7 input/model WAL copies"]
fn independent_admission_actual_dec7_freeze_counterfactual_preserves_legacy_wal() {
    let root =
        PathBuf::from(std::env::var("ALOR_CONTEXT_REVISION_OWNED_ROOT").unwrap()).join("usd");
    let p: PairPlan = serde_json::from_slice(&fs::read(root.join("plan.json")).unwrap()).unwrap();
    let a: ModelAdmission =
        serde_json::from_slice(&fs::read(root.join("ADMISSION.json")).unwrap()).unwrap();
    let reader = Adapter::open(&root.join("generation/input"), p.reader.clone()).unwrap();
    let driver = PairDriver::open(&root.join("generation/model"), p.clone(), a, &reader).unwrap();
    let original_summaries = driver.summaries().clone();
    let original_status = serde_json::to_value(driver.status()).unwrap();
    let cache = reader.pair_cache().unwrap();
    let mut state = State::new(&p);
    let day = f::date("2026-12-07");
    let mut replayed = false;
    for index in 1..=driver.log.count() {
        let tx = driver.log.read(index).unwrap();
        if let Operation::Freeze {
            day: d,
            barrier,
            read,
        } = &tx.operation
        {
            if *d == day {
                assert_eq!(index, 519);
                let out = state
                    .apply(
                        &p,
                        &reader,
                        &cache,
                        &Operation::FreezeIndependentBranchesV1 {
                            day,
                            barrier: barrier.clone(),
                            read: read.clone(),
                        },
                        tx.processed_at_utc,
                        index,
                    )
                    .unwrap();
                let b = out.branches.unwrap();
                assert_eq!(b[0].quality, SessionQuality::Active);
                assert_eq!(
                    b[1].quality,
                    SessionQuality::NotAdmitted {
                        reason: "selected_context_revision".into()
                    }
                );
                assert_eq!(
                    b[0].trace.as_ref().unwrap()["frozen"]["previous"]["session_date"],
                    "2026-12-04"
                );
                assert_eq!(
                    b[0].trace.as_ref().unwrap()["frozen"]["previous2"]["session_date"],
                    "2026-12-03"
                );
                let frozen = b[1].frozen_if_not_admitted.as_ref().unwrap();
                assert_eq!(
                    frozen.previous.as_ref().unwrap().session_date,
                    f::date("2026-12-06")
                );
                assert_eq!(
                    frozen.previous2.as_ref().unwrap().session_date,
                    f::date("2026-12-05")
                );
                assert_eq!(frozen.previous2.as_ref().unwrap().close, 83.08);
                let masks = state
                    .active
                    .as_ref()
                    .unwrap()
                    .independent
                    .as_ref()
                    .unwrap()
                    .selected();
                assert!(reader
                    .revisions_at(&masks[0], read.ledger.source_transaction, p.cutoff(day))
                    .unwrap()
                    .is_empty());
                assert_eq!(
                    reader
                        .revisions_at(&masks[1], read.ledger.source_transaction, p.cutoff(day))
                        .unwrap(),
                    vec![f::ts("2026-12-05", "18:50:00")]
                );
                let counters = state.branch_counters().unwrap();
                assert_eq!(
                    [counters[0].clean_sessions, counters[1].clean_sessions],
                    [2, 2]
                );
                println!(
                    "{}",
                    json!({"diagnostic_only":true,"production_qualification":false,
                    "actual_freeze_transaction":index,"weekday_admitted":true,"weekend_admitted":false,
                    "canonical_close":83.08,"revised_close":83.07,"tolerance":null,"legacy_clean_preserved":2})
                );
                replayed = true;
                break;
            }
        }
        let out = state
            .apply(
                &p,
                &reader,
                &cache,
                &tx.operation,
                tx.processed_at_utc,
                index,
            )
            .unwrap();
        assert_eq!(out, tx.output);
        state
            .note_seal(&p, &tx, &driver.seals.read(index).unwrap(), &cache)
            .unwrap();
    }
    assert!(replayed);
    assert_eq!(driver.summaries(), &original_summaries);
    assert_eq!(
        serde_json::to_value(driver.status()).unwrap(),
        original_status
    );
    assert_eq!(driver.status().clean_sessions, 2);
    assert!(matches!(
        driver.status().quality,
        Some(SessionQuality::NotAdmitted { .. })
    ));
}

#[test]
#[ignore = "native qualification: multi-session mixed-WAL campaign"]
fn independent_admission_mixed_wal_preserves_two_legacy_clean_days_and_branch_counters() {
    let mut p = later_plan("USDRUBF", "2026-12-03");
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_plan(p);
    for day in ["2026-12-03", "2026-12-04"] {
        x.freeze(day);
        for n in 0..101 {
            x.bar(day, n, true);
        }
        x.close(day);
    }
    assert_eq!(x.driver.status().clean_sessions, 2);
    let prefix = x.driver.log.count();
    let legacy: Vec<_> = (1..=prefix)
        .map(|i| serde_json::to_vec(&x.driver.log.read(i).unwrap()).unwrap())
        .collect();
    let summaries = x.driver.summaries().clone();
    f::set_clock(f::ts("2026-12-07", "06:40:00"));
    for day in ["2026-12-05", "2026-12-06"] {
        for n in 0..55 {
            let label = f::ts(day, "09:50:00") + n * 600;
            x.rows.push(f::row(&x.plan.reader, label, "history"));
        }
    }
    x.poll_tick();
    x.driver.enable_independent_admission().unwrap();
    add_weekend_conflict(&mut x);
    x.freeze("2026-12-07");
    for n in 0..101 {
        x.bar("2026-12-07", n, true);
    }
    x.close("2026-12-07");
    let restart = std::time::Instant::now();
    x = x.reopen();
    let restart_ms = restart.elapsed().as_millis();
    let first_tick = std::time::Instant::now();
    x.poll_tick();
    let first_tick_ms = first_tick.elapsed().as_millis();
    assert_eq!(x.driver.status().clean_sessions, 2);
    assert_eq!(x.driver.status().session_attempts, 3);
    let counters = x.driver.status().branch_counters.unwrap();
    assert_eq!(
        [counters[0].clean_sessions, counters[1].clean_sessions],
        [3, 2]
    );
    assert_eq!(counters[0].legacy_paired_attempts, 2);
    assert_eq!(counters[0].independent_attempts, 1);
    for (date, summary) in summaries {
        assert_eq!(x.driver.summaries()[&date], summary);
    }
    for i in 1..=prefix {
        assert_eq!(
            serde_json::to_vec(&x.driver.log.read(i).unwrap()).unwrap(),
            legacy[i as usize - 1]
        );
    }
    fn bytes(path: &Path) -> u64 {
        fs::read_dir(path)
            .unwrap()
            .map(|e| {
                let p = e.unwrap().path();
                if p.is_dir() {
                    bytes(&p)
                } else {
                    p.metadata().unwrap().len()
                }
            })
            .sum()
    }
    println!(
        "{}",
        json!({"measurement":"mixed_wal_restart_v1","synthetic_fixture_only":true,
        "production_qualification":false,"restart_ms":restart_ms,"first_tick_ms":first_tick_ms,
        "model_wal_bytes":bytes(&x.root.path().join("model")),"input_wal_bytes":bytes(&x.root.path().join("input")),
        "model_transactions":x.driver.log.count(),"attempts":3,"legacy_clean":2,
        "branch_clean":[3,2],"common_clean":2,"legacy_prefix_transactions":prefix})
    );
}
