use super::*;

#[test]
#[ignore = "requires owned qualified Dec 7 input/model WAL copies"]
fn canonical_dependencies_actual_usd_anchor_selection_conflict_and_wal_continuity() {
    let root = std::path::PathBuf::from(std::env::var("ALOR_CONTEXT_REVISION_OWNED_ROOT").unwrap())
        .join("usd");
    let p: PairPlan = serde_json::from_slice(&fs::read(root.join("plan.json")).unwrap()).unwrap();
    let a: ModelAdmission =
        serde_json::from_slice(&fs::read(root.join("ADMISSION.json")).unwrap()).unwrap();
    let reader = Adapter::open(&root.join("generation/input"), p.reader.clone()).unwrap();
    let driver = PairDriver::open(
        &root.join("generation/model"),
        p.clone(),
        a.clone(),
        &reader,
    )
    .unwrap();
    assert_eq!(driver.status().clean_sessions, 2);
    assert_eq!(driver.status().observed_model_bars, 0);
    assert_eq!(
        driver.status().quality,
        Some(SessionQuality::NotAdmitted {
            reason: "selected_context_revision".into()
        })
    );
    let day = f::date("2026-12-07");
    let stores = driver.state.stores.as_ref().unwrap();
    let weekday = stores[0].frozen(day).unwrap();
    let weekend = stores[1].frozen(day).unwrap();
    assert_eq!(
        weekday.previous.as_ref().unwrap().session_date,
        f::date("2026-12-04")
    );
    assert_eq!(
        weekday.previous2.as_ref().unwrap().session_date,
        f::date("2026-12-03")
    );
    assert_eq!(
        weekend.previous.as_ref().unwrap().session_date,
        f::date("2026-12-06")
    );
    assert_eq!(
        weekend.previous2.as_ref().unwrap().session_date,
        f::date("2026-12-05")
    );
    assert_eq!(weekend.previous2.as_ref().unwrap().close, 83.08);
    let selected = &driver.state.active.as_ref().unwrap().selected;
    let optional = f::ts("2026-12-06", "09:50:00");
    let conflict = f::ts("2026-12-05", "18:50:00");
    assert!(!selected.contains_key(&optional));
    assert_eq!(selected[&conflict], 8);
    let tx = (1..=driver.log.count())
        .map(|i| driver.log.read(i).unwrap())
        .find(|t| matches!(&t.operation, Operation::Freeze { day: d, .. } if *d == day))
        .unwrap();
    let Operation::Freeze { read, .. } = &tx.operation else {
        unreachable!()
    };
    let mut weekday_mask = selected.clone();
    weekday_mask.retain(|at, _| local(*at).unwrap().date().weekday().num_days_from_monday() < 5);
    assert!(reader
        .revisions_at(&weekday_mask, read.ledger.source_transaction, p.cutoff(day))
        .unwrap()
        .is_empty());
    assert_eq!(
        reader
            .revisions_at(selected, read.ledger.source_transaction, p.cutoff(day))
            .unwrap(),
        vec![conflict]
    );
    let before = serde_json::to_value(driver.status()).unwrap();
    println!(
        "{}",
        json!({"diagnostic_only":true,"production_qualification":false,
        "weekday_anchors":[weekday.previous.as_ref().unwrap().session_date,weekday.previous2.as_ref().unwrap().session_date],
        "weekend_anchors":[weekend.previous.as_ref().unwrap().session_date,weekend.previous2.as_ref().unwrap().session_date],
        "weekday_conflicts":0,"weekend_conflict_label":conflict,"canonical_close":83.08,"revised_close":83.07,
        "clean_sessions":2,"tolerance":null,"branch_admission_changed":false})
    );
    drop(driver);
    let driver = PairDriver::open(&root.join("generation/model"), p, a, &reader).unwrap();
    assert_eq!(serde_json::to_value(driver.status()).unwrap(), before);
    assert_eq!(driver.log.read(tx.index).unwrap().output, tx.output);
}
