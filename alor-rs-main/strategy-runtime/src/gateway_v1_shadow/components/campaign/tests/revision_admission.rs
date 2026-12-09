use super::*;
use crate::gateway_v1_shadow::InputAdmissionPolicy;

fn fixture() -> Fixture {
    let mut p = plan();
    p.reader.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    let mut x = Fixture::with_plan(p);
    x.driver
        .as_mut()
        .unwrap()
        .enable_as_observed_revision_audit();
    x
}
fn revision(x: &Fixture, label: i64, field: &str, value: f64) -> StreamRow {
    let row = x
        .rows
        .iter()
        .find(|r| {
            serde_json::from_str::<Value>(&r.payload).unwrap()["payload"]["close_time_utc"] == label
        })
        .unwrap();
    f::audit(&x.plan.reader, row, field, value)
}
fn restart(x: &mut Fixture) {
    x.restart();
    x.driver
        .as_mut()
        .unwrap()
        .enable_as_observed_revision_audit();
}
fn checkpoints(x: &Fixture) -> Option<[String; 3]> {
    x.driver
        .as_ref()
        .unwrap()
        .qualification_state()
        .active
        .as_ref()
        .unwrap()
        .core
        .checkpoints()
        .unwrap()
}

#[test]
fn as_observed_imo_selected_hlc_are_audit_only_without_tolerance_or_context_rewrite() {
    let mut baseline = fixture();
    baseline.freeze("2026-11-09");
    let frozen = baseline
        .driver
        .as_ref()
        .unwrap()
        .qualification_contexts()
        .unwrap();
    let selected = baseline
        .driver
        .as_ref()
        .unwrap()
        .qualification_state()
        .active
        .as_ref()
        .unwrap()
        .core
        .selected_fields
        .clone();
    let old_states = checkpoints(&baseline);
    for (field, bit, price) in [("h", 2, 150.), ("l", 4, 50.), ("c", 8, 100.25)] {
        let label = *selected
            .iter()
            .find(|(_, mask)| **mask & bit != 0)
            .unwrap()
            .0;
        let mut x = fixture();
        f::set_clock(f::ts("2026-11-09", "06:50:00"));
        let canonical = x.rows.clone();
        x.audits.push(revision(&x, label, field, price));
        x.poll();
        let s = x.freeze("2026-11-09");
        assert_eq!(s.quality, Some(Quality::Active));
        assert_eq!(s.revision_audit.unwrap().selected_context_revision_count, 1);
        assert_eq!(
            serde_json::to_value(x.driver.as_ref().unwrap().qualification_contexts().unwrap())
                .unwrap(),
            serde_json::to_value(&frozen).unwrap()
        );
        assert_eq!(checkpoints(&x), old_states);
        assert_eq!(x.rows, canonical);
        x.tick();
        let flags: Vec<_> = x
            .driver
            .as_ref()
            .unwrap()
            .qualification_state()
            .flags
            .values()
            .collect();
        assert_eq!(flags.len(), 1);
        assert!(!flags[0].affected_arms.is_empty());
        let outputs = x.outputs();
        restart(&mut x);
        x.tick();
        assert_eq!(x.outputs(), outputs);
        assert_eq!(checkpoints(&x), old_states);
    }
}

#[test]
fn as_observed_imo_late_revision_preserves_callbacks_pending_state_economics_and_missing_oi() {
    let mut x = fixture();
    x.freeze("2026-11-09");
    let label = *x
        .driver
        .as_ref()
        .unwrap()
        .qualification_state()
        .active
        .as_ref()
        .unwrap()
        .core
        .selected_fields
        .iter()
        .find(|(_, mask)| **mask & 2 != 0)
        .unwrap()
        .0;
    let canonical = x.rows.clone();
    let mut reference = fixture();
    reference.freeze("2026-11-09");
    f::set_clock(f::ts("2026-11-09", "06:50:00"));
    let late = revision(&x, label, "h", 150.);
    for n in 0..101 {
        reference.bar("2026-11-09", n);
        x.bar("2026-11-09", n);
        if n == 3 {
            let before = checkpoints(&x);
            x.audits.push(late.clone());
            x.poll();
            assert_eq!(x.tick().quality, Some(Quality::Active));
            assert_eq!(checkpoints(&x), before);
            let outputs = x.outputs();
            restart(&mut x);
            assert_eq!(x.outputs(), outputs);
            assert_eq!(checkpoints(&x), before);
        }
    }
    let day = f::date("2026-11-09");
    let summary = x.driver.as_ref().unwrap().summaries()[&day].clone();
    let oracle = reference.driver.as_ref().unwrap().summaries()[&day].clone();
    assert_eq!(summary.quality, DayQuality::Clean);
    assert_eq!(summary.states, oracle.states);
    assert_eq!(summary.economics, oracle.economics);
    assert_eq!(summary.frozen_sha256, oracle.frozen_sha256);
    assert!(summary.price_common_clean);
    assert!(!summary.oi_input_valid && !summary.oi_common_clean);
    assert_eq!(x.rows[..canonical.len()], canonical);
    let status = x.driver.as_ref().unwrap().status();
    assert_eq!(status.arm_clean_sessions, [1, 1, 0]);
    let analytics = status.revision_analytics.unwrap();
    assert_eq!(analytics.price_common.operational_clean_sessions, 1);
    assert_eq!(
        analytics.price_common.strict_revision_free_clean_sessions,
        0
    );
    assert_eq!(analytics.oi_common.unwrap().operational_clean_sessions, 0);
    assert!(!summary.arm_revision_audit.as_ref().unwrap()[2].operational_clean);
    let outputs = x.outputs();
    restart(&mut x);
    x.tick();
    assert_eq!(x.driver.as_ref().unwrap().summaries()[&day], summary);
    assert_eq!(x.outputs(), outputs);
}

#[test]
fn as_observed_imo_late_closed_revision_only_changes_revision_free_projection() {
    let mut x = fixture();
    x.day("2026-11-09");
    let date = f::date("2026-11-09");
    let summary = x.driver.as_ref().unwrap().summaries()[&date].clone();
    let selected = &x.driver.as_ref().unwrap().qualification_state().closed[&date].selected;
    let label = *selected.iter().find(|(_, mask)| **mask & 8 != 0).unwrap().0;
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .revision_analytics
            .unwrap()
            .price_common
            .strict_revision_free_clean_sessions,
        1
    );
    f::set_clock(f::clock() + 1);
    x.audits.push(revision(&x, label, "c", 100.25));
    x.poll();
    let status = x.tick();
    assert_eq!(status.price_common_clean_sessions, 1);
    assert_eq!(
        status
            .revision_analytics
            .unwrap()
            .price_common
            .strict_revision_free_clean_sessions,
        0
    );
    assert_eq!(x.driver.as_ref().unwrap().summaries()[&date], summary);
    let flags = x
        .driver
        .as_ref()
        .unwrap()
        .qualification_state()
        .flags
        .clone();
    restart(&mut x);
    x.tick();
    assert_eq!(
        x.driver.as_ref().unwrap().qualification_state().flags,
        flags
    );
    assert_eq!(x.driver.as_ref().unwrap().summaries()[&date], summary);
}

#[test]
fn as_observed_imo_mixed_strict_new_wal_retains_results_header_counters_and_blocks_downgrade() {
    let mut x = Fixture::new();
    x.day("2026-11-09");
    let old = x.outputs();
    let old_summary = x.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].clone();
    let header = fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap();
    x.driver
        .as_mut()
        .unwrap()
        .enable_as_observed_revision_audit();
    x.day("2026-11-10");
    assert_eq!(&x.outputs()[..old.len()], &old);
    assert_eq!(
        x.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")],
        old_summary
    );
    let s = x.driver.as_ref().unwrap().status();
    assert_eq!(s.price_common_clean_sessions, 2);
    let a = s.revision_analytics.unwrap();
    assert_eq!(a.historical_strict_or_unfrozen_sessions, 1);
    assert_eq!(a.price_common.operational_clean_sessions, 1);
    assert_eq!(a.price_common.strict_revision_free_clean_sessions, 1);
    x.restart();
    assert_eq!(
        fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap(),
        header
    );
    assert!(x.driver.as_mut().unwrap().tick(&mut x.reader).is_err());
}

#[test]
fn as_observed_imo_opt_in_does_not_reopen_existing_strict_incomplete_freeze() {
    let mut x = Fixture::new();
    f::set_clock(f::ts("2026-11-09", "06:50:00"));
    x.audits
        .push(revision(&x, f::ts("2026-11-06", "08:00:00"), "h", 150.));
    x.freeze("2026-11-09");
    assert!(matches!(
        x.driver.as_ref().unwrap().status().quality,
        Some(Quality::Incomplete { .. })
    ));
    x.driver
        .as_mut()
        .unwrap()
        .enable_as_observed_revision_audit();
    x.bar("2026-11-09", 0);
    let s = x.driver.as_ref().unwrap().status();
    assert_eq!(s.observed_model_bars, 0);
    assert!(s.revision_audit.is_none());
    assert!(s.revision_analytics.is_none());
    let outputs = x.outputs();
    restart(&mut x);
    assert_eq!(x.outputs(), outputs);
}

#[test]
fn as_observed_imo_missing_terminal_still_prevents_clean_credit() {
    let mut x = fixture();
    x.freeze("2026-11-09");
    for n in 0..100 {
        x.bar("2026-11-09", n);
    }
    f::set_clock(f::ts("2026-11-09", "23:55:00"));
    x.poll();
    let status = x.tick();
    assert_eq!(status.price_common_clean_sessions, 0);
    assert!(matches!(
        x.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].quality,
        DayQuality::Incomplete { .. }
    ));
}

#[test]
fn as_observed_imo_still_rejects_bad_prefix_cutoff_and_legacy_dependency_mask() {
    let mut x = fixture();
    x.freeze("2026-11-09");
    let driver = x.driver.as_ref().unwrap();
    let tx = (1..=driver.status().committed_transactions)
        .map(|i| driver.qualification_transaction(i).unwrap())
        .find(|t| {
            matches!(
                &t.operation,
                Operation::Core {
                    op: CoreOp::FreezeAsObservedWithRevisionAuditV1 { .. },
                    ..
                }
            )
        })
        .unwrap();
    let Operation::Core {
        op:
            CoreOp::FreezeAsObservedWithRevisionAuditV1 {
                read, barrier, oi, ..
            },
        ..
    } = tx.operation
    else {
        unreachable!()
    };
    let cache = x.reader.pair_cache().unwrap();
    let cal = x.plan.validate().unwrap();
    let p = x.plan.session(f::date("2026-11-09"));
    for kind in ["prefix", "cutoff", "dependency", "late"] {
        let mut r = read.clone();
        let mut b = barrier.clone();
        let mut mask = DependencyMask::CanonicalSourceIdsV1;
        let mut at = f::ts("2026-11-09", "07:00:00");
        match kind {
            "prefix" => r.ledger.prefix_sha256 = "0".repeat(64),
            "cutoff" => b.through_utc -= 600,
            "dependency" => mask = DependencyMask::ExpectedCalendarV0,
            "late" => at += 600,
            _ => unreachable!(),
        }
        f::set_clock(at);
        assert!(
            CoreState::default()
                .apply(
                    &p,
                    &cal,
                    &x.reader,
                    &cache,
                    &CoreOp::FreezeAsObservedWithRevisionAuditV1 {
                        read: r,
                        barrier: b,
                        oi: oi.clone(),
                        dependency_mask: mask,
                    },
                    (at, tx.index)
                )
                .is_err(),
            "{kind}"
        );
    }
}

#[test]
#[ignore = "requires owned copies of qualified Dec 7 and Dec 9 WALs"]
fn as_observed_imo_actual_dec7_dec9_canonical_masks_oi_and_legacy_results_are_preserved() {
    let root = PathBuf::from(std::env::var("ALOR_AS_OBSERVED_OWNED_ROOT").unwrap());
    let raw = fs::read(root.join("dec7/evidence.json")).unwrap();
    assert_eq!(
        crate::gateway_v1_shadow::bytes_hash(&raw),
        "b126a1a1df86c557aa3d0c5c3ada0123d1616a4d78c31d29302a9cfc6212d814"
    );
    let evidence: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        evidence["sources"]["IMOEXF"]["revision_audit"]
            .as_array()
            .unwrap()
            .len(),
        15
    );
    for (date, dir, clean) in [("2026-12-07", "dec7/imo", 2), ("2026-12-09", "dec9/imo", 3)] {
        let r = root.join(dir);
        let p: Plan = serde_json::from_slice(&fs::read(r.join("plan.json")).unwrap()).unwrap();
        let a: Admission =
            serde_json::from_slice(&fs::read(r.join("ADMISSION.json")).unwrap()).unwrap();
        let reader = Adapter::open(&r.join("generation/input"), p.reader.clone()).unwrap();
        let driver =
            Driver::open(&r.join("generation/model"), p.clone(), a.clone(), &reader).unwrap();
        assert_eq!(driver.status().price_common_clean_sessions, clean);
        assert_eq!(driver.status().oi_common_clean_sessions, clean);
        let before = serde_json::to_value(driver.status()).unwrap();
        let summaries = driver.summaries();
        let tx = (1..=driver.status().committed_transactions)
            .map(|i| driver.qualification_transaction(i).unwrap())
            .find(|t| {
                matches!(&t.operation, Operation::Core {
                date: d, op: CoreOp::Freeze { .. } } if *d == f::date(date))
            })
            .unwrap();
        let Operation::Core {
            op: CoreOp::Freeze {
                read, barrier, oi, ..
            },
            ..
        } = &tx.operation
        else {
            unreachable!()
        };
        let cache = reader.pair_cache().unwrap();
        let cal = p.validate().unwrap();
        let mut state = CoreState::default();
        let out = state
            .apply(
                &p.session(f::date(date)),
                &cal,
                &reader,
                &cache,
                &CoreOp::FreezeAsObservedWithRevisionAuditV1 {
                    read: read.clone(),
                    barrier: barrier.clone(),
                    oi: oi.clone(),
                    dependency_mask: DependencyMask::CanonicalSourceIdsV1,
                },
                (tx.at_utc, tx.index),
            )
            .unwrap();
        assert_eq!(out.quality, Quality::Active);
        assert_eq!(
            out.revision_audit
                .as_ref()
                .unwrap()
                .selected_context_revision_count,
            0
        );
        let original = tx.output.core.as_ref().unwrap();
        assert_eq!(out.frozen, original.frozen);
        assert_eq!(out.oi_input_valid, original.oi_input_valid);
        assert_eq!(out.oi_allows_new_bo, original.oi_allows_new_bo);
        println!(
            "{}",
            json!({"measurement":"as_observed_actual_imo", "date":date,
            "all_dec7_audit_facts":15,"canonical_selected_conflicts":0,
            "canonical_context_unchanged":true,"oi_compatibility":true,
            "original_clean_sessions":clean,"counterfactual_only":true})
        );
        drop(driver);
        let driver = Driver::open(&r.join("generation/model"), p, a, &reader).unwrap();
        assert_eq!(serde_json::to_value(driver.status()).unwrap(), before);
        assert_eq!(driver.summaries(), summaries);
    }
}
