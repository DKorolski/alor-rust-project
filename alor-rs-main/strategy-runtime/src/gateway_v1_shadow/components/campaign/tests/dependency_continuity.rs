use super::*;
use crate::gateway_v1_shadow::components::DependencyMask;

#[test]
fn canonical_dependencies_campaign_mixed_wal_keeps_clean_counters_and_generation() {
    let mut x = Fixture::new();
    let day = f::date("2026-11-09");
    f::set_clock(f::ts("2026-11-09", "07:00:00"));
    x.poll();
    let cache = x.reader.pair_cache().unwrap();
    let read = x.reader.pair_read(&cache, clock()).unwrap().unwrap();
    let barrier = x.reader.pair_cutoff(clock(), clock()).unwrap();
    let session = x.plan.session(day);
    let cal = x.plan.validate().unwrap();
    let oi = OiDecision::capture(&session, &cal, None);
    x.driver
        .as_mut()
        .unwrap()
        .qualification_commit(
            &x.reader,
            &cache,
            Operation::Core {
                date: day,
                op: CoreOp::Freeze {
                    read,
                    barrier,
                    oi,
                    dependency_mask: DependencyMask::ExpectedCalendarV0,
                },
            },
        )
        .unwrap();
    for n in 0..101 {
        x.bar("2026-11-09", n);
    }
    f::set_clock(f::ts("2026-11-09", "23:52:00"));
    x.poll();
    x.tick();
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        1
    );
    let original = x.outputs();
    let header = fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap();
    x.restart();
    assert_eq!(x.outputs(), original);
    x.freeze("2026-11-10");
    let d = x.driver.as_ref().unwrap();
    let op = serde_json::to_value(
        d.qualification_transaction(d.status().committed_transactions)
            .unwrap()
            .operation,
    )
    .unwrap();
    assert_eq!(op["op"]["dependency_mask"], "canonical_source_ids_v1");
    assert_eq!(&x.outputs()[..original.len()], &original);
    x.restart();
    assert_eq!(
        fs::read(x.root.path().join("model/transactions/manifest.json")).unwrap(),
        header
    );
    for n in 0..101 {
        x.bar("2026-11-10", n);
    }
    f::set_clock(f::ts("2026-11-10", "23:52:00"));
    x.poll();
    x.tick();
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        2
    );
    let outputs = x.outputs();
    x.restart();
    assert_eq!(x.outputs(), outputs);
    assert_eq!(
        x.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        2
    );
}

#[test]
#[ignore = "requires owned copies of qualified Dec 7 WALs and exact private observation"]
fn canonical_dependencies_actual_imo_freeze_all_15_audits_and_wal_continuity() {
    let root = PathBuf::from(std::env::var("ALOR_CONTEXT_REVISION_OWNED_ROOT").unwrap());
    let raw = fs::read(root.join("evidence.json")).unwrap();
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
    let p: Plan = serde_json::from_slice(&fs::read(root.join("imo/plan.json")).unwrap()).unwrap();
    let a: Admission =
        serde_json::from_slice(&fs::read(root.join("imo/ADMISSION.json")).unwrap()).unwrap();
    let model_root = root.join("imo/generation/model");
    let input_root = root.join("imo/generation/input");
    let reader = Adapter::open(&input_root, p.reader.clone()).unwrap();
    let driver = Driver::open(&model_root, p.clone(), a.clone(), &reader).unwrap();
    assert_eq!(driver.status().price_common_clean_sessions, 2);
    assert_eq!(driver.status().oi_common_clean_sessions, 2);
    assert_eq!(driver.status().observed_model_bars, 0);
    assert_eq!(
        driver.status().quality,
        Some(Quality::Incomplete {
            reason: "selected_context_hlc_revision".into()
        })
    );
    let day = f::date("2026-12-07");
    let tx = (1..=driver.status().committed_transactions).map(|i| driver.qualification_transaction(i).unwrap()).find(|tx|
        matches!(&tx.operation, Operation::Core { date, op: CoreOp::Freeze { .. } } if *date == day)).unwrap();
    let Operation::Core {
        op:
            CoreOp::Freeze {
                read,
                barrier,
                oi,
                dependency_mask,
            },
        ..
    } = &tx.operation
    else {
        unreachable!()
    };
    assert!(dependency_mask.is_legacy());
    let cache = reader.pair_cache().unwrap();
    let session = p.session(day);
    let cal = p.validate().unwrap();
    let mut counterfactual = CoreState::default();
    let out = counterfactual
        .apply(
            &session,
            &cal,
            &reader,
            &cache,
            &CoreOp::Freeze {
                read: read.clone(),
                barrier: barrier.clone(),
                oi: oi.clone(),
                dependency_mask: DependencyMask::CanonicalSourceIdsV1,
            },
            (tx.at_utc, tx.index),
        )
        .unwrap();
    assert_eq!(out.quality, Quality::Active);
    assert_eq!(out.frozen, tx.output.core.as_ref().unwrap().frozen);
    assert!(out.oi_input_valid && out.oi_allows_new_bo);
    assert_eq!(counterfactual.next_slot, 0);
    let contexts = counterfactual.contexts.as_ref().unwrap();
    let legacy = DependencyMask::ExpectedCalendarV0
        .select(&cal, contexts, &cache)
        .unwrap();
    let current = &counterfactual.selected_fields;
    let cutoff = cal.bounds_utc(day).unwrap().0;
    assert_eq!(
        reader
            .revisions_at(&legacy, read.ledger.source_transaction, cutoff)
            .unwrap(),
        vec![f::ts("2026-12-06", "09:50:00")]
    );
    assert!(reader
        .revisions_at(current, read.ledger.source_transaction, cutoff)
        .unwrap()
        .is_empty());
    let before = serde_json::to_value(driver.status()).unwrap();
    drop(driver);
    let driver = Driver::open(&model_root, p, a, &reader).unwrap();
    assert_eq!(serde_json::to_value(driver.status()).unwrap(), before);
    assert_eq!(
        driver.qualification_transaction(tx.index).unwrap().output,
        tx.output
    );
    println!(
        "{}",
        json!({"diagnostic_only":true,"production_qualification":false,
        "actual_audits":15,"legacy_conflicts":1,"canonical_conflicts":0,
        "old_quality_preserved":driver.status().quality,"clean_sessions":2,
        "counterfactual_only_quality":out.quality,"oi_compatibility":true})
    );
}
