use super::*;
use crate::gateway_v1_shadow::InputAdmissionPolicy;

fn monday(observed: bool) -> Fixture {
    let mut p = later_plan("USDRUBF", "2026-12-07");
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_history(p, &[f::date("2026-12-05"), f::date("2026-12-06")]);
    x.driver.enable_independent_admission().unwrap();
    if observed {
        x.driver.enable_as_observed_revision_audit().unwrap();
    }
    x
}
fn outputs(x: &Fixture) -> [BranchOutput; 2] {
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
fn restart(x: Fixture) -> Fixture {
    let mut x = x.reopen();
    x.driver.enable_as_observed_revision_audit().unwrap();
    x
}

#[test]
fn as_observed_usd_pre_cutoff_hlc_matrix_keeps_canonical_models_and_independent_arms() {
    for (day, time, field, value, affected) in [
        ("2026-12-04", "08:00:00", "h", 150., [true, false]),
        ("2026-12-04", "08:00:00", "l", 50., [true, false]),
        ("2026-12-05", "18:50:00", "c", 100.25, [false, true]),
        ("2026-12-06", "10:00:00", "h", 150., [false, true]),
    ] {
        let mut x = monday(true);
        f::set_clock(f::ts("2026-12-07", "06:50:00"));
        let canonical = x.rows.clone();
        x.audits.push(revision(&x, day, time, field, value));
        x.poll_tick();
        x.freeze("2026-12-07");
        let frozen = outputs(&x);
        assert!(frozen
            .iter()
            .all(|b| b.admitted && b.quality == SessionQuality::Active));
        for arm in 0..2 {
            assert_eq!(
                frozen[arm]
                    .revision_audit
                    .as_ref()
                    .unwrap()
                    .selected_context_revision_count,
                usize::from(affected[arm])
            );
        }
        assert_eq!(&x.rows[..canonical.len()], &canonical);
        let mut reference = x.references("2026-12-07");
        for n in 0..101 {
            x.bar("2026-12-07", n, true);
            let input = x.reader.inputs().unwrap().last().unwrap().clone();
            for model in &mut reference {
                model
                    .observe(
                        input.numerical_candidate(&x.plan.reader).unwrap(),
                        f::clock(),
                    )
                    .unwrap();
            }
            if n == 4 {
                x = restart(x);
            }
        }
        for (arm, b) in outputs(&x).iter().enumerate() {
            assert_eq!(
                b.trace,
                Some(trace(&reference[arm].state().unwrap()).unwrap())
            );
        }
        x.close("2026-12-07");
        let summary = x.driver.summaries()[&f::date("2026-12-07")].clone();
        assert_eq!(summary.quality, SessionQuality::Clean);
        assert!(summary.economic_comparison_eligible);
        for (arm, branch) in summary.branches.as_ref().unwrap().iter().enumerate() {
            let audit = branch.revision_audit.as_ref().unwrap();
            assert!(audit.operational_clean);
            assert_eq!(audit.strict_revision_free_eligible, !affected[arm]);
        }
        let analytic = x.driver.status().revision_analytics.unwrap();
        assert_eq!(analytic.price_common.operational_clean_sessions, 1);
        assert_eq!(analytic.price_common.strict_revision_free_clean_sessions, 0);
        let prefix: Vec<_> = (1..=x.driver.log.count())
            .map(|i| x.driver.committed_output(i).unwrap())
            .collect();
        x = restart(x);
        assert_eq!(x.driver.summaries()[&f::date("2026-12-07")], summary);
        assert_eq!(
            (1..=x.driver.log.count())
                .map(|i| x.driver.committed_output(i).unwrap())
                .collect::<Vec<_>>(),
            prefix
        );
    }
}

#[test]
fn as_observed_usd_late_pre_cutoff_revision_preserves_running_state_and_pending_owner() {
    let mut x = monday(true);
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    let late = revision(&x, "2026-12-04", "08:00:00", "h", 150.);
    x.freeze("2026-12-07");
    let mut reference = x.references("2026-12-07");
    for n in 0..101 {
        x.bar("2026-12-07", n, true);
        let input = x.reader.inputs().unwrap().last().unwrap().clone();
        for model in &mut reference {
            model
                .observe(
                    input.numerical_candidate(&x.plan.reader).unwrap(),
                    f::clock(),
                )
                .unwrap();
        }
        if n == 3 {
            let states = x.driver.states().unwrap();
            x.audits.push(late.clone());
            x.poll_tick();
            assert_eq!(x.driver.states().unwrap(), states);
            assert_eq!(x.driver.status().quality, Some(SessionQuality::Active));
            assert_eq!(x.driver.state.independent_flags.len(), 1);
            x = restart(x);
            assert_eq!(x.driver.states().unwrap(), states);
        }
    }
    x.close("2026-12-07");
    let b = x.driver.summaries()[&f::date("2026-12-07")]
        .branches
        .as_ref()
        .unwrap();
    for arm in 0..2 {
        assert_eq!(
            b[arm].trace,
            Some(trace(&reference[arm].state().unwrap()).unwrap())
        );
        assert_eq!(b[arm].quality, SessionQuality::Clean);
    }
}

#[test]
fn as_observed_usd_late_closed_revision_only_changes_revision_free_projection() {
    let mut x = monday(true);
    x.freeze("2026-12-07");
    for n in 0..101 {
        x.bar("2026-12-07", n, true);
    }
    x.close("2026-12-07");
    let summary = x.driver.summaries()[&f::date("2026-12-07")].clone();
    assert_eq!(
        x.driver
            .status()
            .revision_analytics
            .unwrap()
            .price_common
            .strict_revision_free_clean_sessions,
        1
    );
    f::set_clock(f::clock() + 1);
    x.audits
        .push(revision(&x, "2026-12-05", "18:50:00", "c", 100.25));
    x.poll_tick();
    let status = x.driver.status();
    assert_eq!(status.clean_sessions, 1);
    assert_eq!(
        status
            .revision_analytics
            .unwrap()
            .price_common
            .strict_revision_free_clean_sessions,
        0
    );
    assert_eq!(x.driver.summaries()[&f::date("2026-12-07")], summary);
    let flags = x.driver.state.independent_flags.clone();
    x = restart(x);
    x.poll_tick();
    assert_eq!(x.driver.state.independent_flags, flags);
    assert_eq!(x.driver.summaries()[&f::date("2026-12-07")], summary);
}

#[test]
fn as_observed_usd_selected_revision_keeps_real_pending_exit_through_timely_recovery() {
    let mut x = monday(true);
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    let late = revision(&x, "2026-12-04", "08:00:00", "h", 150.);
    x.freeze("2026-12-07");
    for n in 0..24 {
        x.priced_bar("2026-12-07", n, true, if n >= 21 { 97.1 } else { 101. });
    }
    let before = outputs(&x);
    let model = &before[0].trace.as_ref().unwrap()["model"];
    assert!(!model["position"].is_null());
    assert_eq!(model["pending"]["Exit"]["action"], "2026-12-07T11:00:00");
    x.audits.push(late);
    x.poll_tick();
    let revised = outputs(&x);
    for arm in 0..2 {
        assert_eq!(revised[arm].quality, SessionQuality::Active);
        assert_eq!(revised[arm].trace, before[arm].trace);
    }
    x = restart(x);
    assert_eq!(outputs(&x), revised);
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
    let out = outputs(&x);
    let model = &out[0].trace.as_ref().unwrap()["model"];
    assert!(model["position"].is_null() && model["pending"]["Exit"].is_null());
    assert_eq!(out[0].trace.as_ref().unwrap()["trades_count"], 1);
    assert_eq!(
        out[0].input_audit.as_ref().unwrap().recovered_inputs.len(),
        1
    );
    assert_eq!(
        out[0]
            .revision_audit
            .as_ref()
            .unwrap()
            .selected_context_revision_count,
        1
    );
    x = restart(x);
    x.poll_tick();
    assert_eq!(outputs(&x), out);
}

#[test]
fn as_observed_usd_opt_in_does_not_reopen_existing_strict_not_admitted_freeze() {
    let mut x = monday(false);
    f::set_clock(f::ts("2026-12-07", "06:50:00"));
    x.audits
        .push(revision(&x, "2026-12-04", "08:00:00", "h", 150.));
    f::set_clock(f::clock() + 1);
    x.audits
        .push(revision(&x, "2026-12-05", "18:50:00", "c", 100.25));
    x.freeze("2026-12-07");
    let old = outputs(&x);
    assert!(old
        .iter()
        .all(|b| matches!(b.quality, SessionQuality::NotAdmitted { .. })));
    x.driver.enable_as_observed_revision_audit().unwrap();
    x.bar("2026-12-07", 0, true);
    assert_eq!(outputs(&x), old);
    assert_eq!(x.driver.status().observed_model_bars, 0);
    assert!(x.driver.status().revision_analytics.is_none());
    x = restart(x);
    assert_eq!(outputs(&x), old);
}

#[test]
fn as_observed_usd_mixed_strict_new_wal_retains_header_results_counters_and_rejects_downgrade() {
    let mut p = plan("USDRUBF");
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_plan(p);
    x.driver.enable_independent_admission().unwrap();
    x.freeze("2026-11-26");
    for n in 0..101 {
        x.bar("2026-11-26", n, true);
    }
    x.close("2026-11-26");
    let old = x.driver.summaries().clone();
    let header = fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap();
    x.driver.enable_as_observed_revision_audit().unwrap();
    x.freeze("2026-11-27");
    for n in 0..101 {
        x.bar("2026-11-27", n, true);
    }
    x.close("2026-11-27");
    assert_eq!(x.driver.status().clean_sessions, 2);
    assert_eq!(
        x.driver.summaries()[&f::date("2026-11-26")],
        old[&f::date("2026-11-26")]
    );
    let analytical = x.driver.status().revision_analytics.unwrap();
    assert_eq!(analytical.historical_strict_or_unfrozen_sessions, 1);
    assert_eq!(analytical.price_common.operational_clean_sessions, 1);
    assert_eq!(
        analytical.price_common.strict_revision_free_clean_sessions,
        1
    );
    x = x.reopen();
    assert_eq!(
        fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap(),
        header
    );
    assert!(x.driver.tick(&mut x.reader).is_err());
}

#[test]
fn as_observed_usd_missing_terminal_and_late_model_input_stay_incomplete() {
    let mut x = monday(true);
    x.freeze("2026-12-07");
    x.bar("2026-12-07", 0, false);
    f::set_clock(
        f::ts("2026-12-07", "07:10:00") + x.plan.reader.max_ordinary_model_lateness_seconds + 1,
    );
    x.poll_tick();
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
    assert_eq!(x.driver.status().clean_sessions, 0);

    let mut x = monday(true);
    x.freeze("2026-12-07");
    for n in 0..100 {
        x.bar("2026-12-07", n, true);
    }
    x.close("2026-12-07");
    assert!(matches!(
        x.driver.summaries()[&f::date("2026-12-07")].quality,
        SessionQuality::Incomplete { .. }
    ));
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
#[ignore = "requires owned copies of qualified Dec 7 and Dec 9 WALs"]
fn as_observed_usd_actual_dec7_dec9_canonical_replay_keeps_strict_history_immutable() {
    let root = std::path::PathBuf::from(std::env::var("ALOR_AS_OBSERVED_OWNED_ROOT").unwrap());
    let raw = fs::read(root.join("dec9/evidence.json")).unwrap();
    assert_eq!(
        crate::gateway_v1_shadow::bytes_hash(&raw),
        "431103b1a33001ab00d75b44711734d4e3df5df9241d016f8c8f9a2726cb9b60"
    );
    let evidence: Value = serde_json::from_slice(&raw).unwrap();
    let fact = evidence["sources"]["USDRUBF"]["revision_audit"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| {
            f["identity_sha256"]
                == "af91d99b30741e4f4153596b9159502842d5cb41ad8e45a6266108a79957d6af"
        })
        .unwrap();
    assert_eq!(fact["original"]["c"], 83.06);
    assert_eq!(fact["observed"]["c"], 83.05);
    assert_eq!(fact["received_at_utc"], 1796775202_i64);
    assert_eq!(fact["canonical_rewritten"], false);
    for (date, subdir, expected_clean, affected, original_close, revised_close) in [
        ("2026-12-07", "dec7/usd", 2, [false, true], 83.08, 83.07),
        ("2026-12-09", "dec9/usd", 3, [true, true], 83.06, 83.05),
    ] {
        let r = root.join(subdir);
        let p: PairPlan = serde_json::from_slice(&fs::read(r.join("plan.json")).unwrap()).unwrap();
        let a: ModelAdmission =
            serde_json::from_slice(&fs::read(r.join("ADMISSION.json")).unwrap()).unwrap();
        let reader = Adapter::open(&r.join("generation/input"), p.reader.clone()).unwrap();
        let driver =
            PairDriver::open(&r.join("generation/model"), p.clone(), a.clone(), &reader).unwrap();
        assert_eq!(driver.status().clean_sessions, expected_clean);
        assert_eq!(driver.status().observed_model_bars, 0);
        let before = serde_json::to_value(driver.status()).unwrap();
        let summaries = driver.summaries().clone();
        let cache = reader.pair_cache().unwrap();
        let mut state = State::new(&p);
        let mut tested = false;
        for i in 1..=driver.log.count() {
            let tx = driver.log.read(i).unwrap();
            let freeze = match &tx.operation {
                Operation::Freeze { day, read, barrier }
                | Operation::FreezeIndependentBranchesV1 { day, read, barrier }
                    if *day == f::date(date) =>
                {
                    Some((read, barrier))
                }
                _ => None,
            };
            if let Some((read, barrier)) = freeze {
                let mut hypothetical = state.clone();
                hypothetical
                    .apply(
                        &p,
                        &reader,
                        &cache,
                        &Operation::FreezeAsObservedWithRevisionAuditV1 {
                            day: f::date(date),
                            read: read.clone(),
                            barrier: barrier.clone(),
                        },
                        tx.processed_at_utc,
                        tx.index,
                    )
                    .unwrap();
                let out = hypothetical
                    .active
                    .as_ref()
                    .unwrap()
                    .independent
                    .as_ref()
                    .unwrap()
                    .outputs()
                    .unwrap();
                assert!(out
                    .iter()
                    .all(|b| b.admitted && b.quality == SessionQuality::Active));
                for (arm, b) in out.iter().enumerate() {
                    assert_eq!(
                        b.revision_audit
                            .as_ref()
                            .unwrap()
                            .selected_context_revision_count
                            > 0,
                        affected[arm]
                    );
                }
                let label = if date == "2026-12-07" {
                    f::ts("2026-12-05", "18:50:00")
                } else {
                    f::ts("2026-12-08", "23:40:00")
                };
                let canonical = cache
                    .inputs
                    .iter()
                    .find(|r| r.bar.close_time_utc == label)
                    .unwrap();
                assert_eq!(canonical.bar.c, original_close);
                let revisions = reader
                    .component_revisions(
                        &hypothetical.active.as_ref().unwrap().selected,
                        read.ledger.source_transaction,
                    )
                    .unwrap();
                assert!(revisions.iter().any(|r| r.label_utc == label));
                // This is an in-memory counterfactual, never an update to historical Freeze.
                println!(
                    "{}",
                    json!({"measurement":"as_observed_actual_usd", "date":date,
                    "canonical_close":original_close,"revised_close":revised_close,
                    "admitted":[true,true],"affected_arms":affected,"counterfactual_only":true,
                    "original_clean_sessions":expected_clean,"no_retroactive_credit":true})
                );
                tested = true;
                break;
            }
            state
                .apply(
                    &p,
                    &reader,
                    &cache,
                    &tx.operation,
                    tx.processed_at_utc,
                    tx.index,
                )
                .unwrap();
            state
                .note_seal(&p, &tx, &driver.seals.read(i).unwrap(), &cache)
                .unwrap();
        }
        assert!(tested);
        drop(driver);
        let driver = PairDriver::open(&r.join("generation/model"), p, a, &reader).unwrap();
        assert_eq!(serde_json::to_value(driver.status()).unwrap(), before);
        assert_eq!(driver.summaries(), &summaries);
    }
}
