use super::*;

fn freeze_with(c: &mut Chain, dependency_mask: DependencyMask) -> Output {
    f::set_clock(f::ts("2026-11-09", "07:00:00"));
    c.poll();
    let barrier = c.reader.pair_cutoff(f::clock(), f::clock()).unwrap();
    let cache = c.reader.pair_cache().unwrap();
    let read = c.reader.pair_read(&cache, f::clock()).unwrap().unwrap();
    let oi = OiDecision::capture(&c.plan, &c.model.calendar, None);
    c.model
        .commit(
            &c.reader,
            &cache,
            Operation::Freeze {
                read,
                barrier,
                oi,
                dependency_mask,
            },
        )
        .unwrap()
}

fn optional_audit(c: &Chain) -> StreamRow {
    let label = f::ts("2026-11-08", "09:50:00");
    let row = f::row(&c.plan.reader, label, "history");
    let payload: Value = serde_json::from_str(&row.payload).unwrap();
    let b = &payload["payload"];
    let quote = json!([
        b["symbol"],
        b["close_time_utc"],
        b["o"],
        b["h"],
        b["l"],
        b["c"],
        b["v"]
    ]);
    StreamRow {
        id: format!("{}-0", f::clock() * 1000),
        sha256: None,
        payload: json!({"version":"gateway_v1_audit","canonical_rewritten":false,
            "identity_sha256":hash(&json!({"original":null,"observed":quote})).unwrap(),
            "original":null,"observed":b,"received_at_utc":f::clock(),
            "generation":2,"label":label})
        .to_string(),
    }
}

#[test]
fn canonical_dependencies_ignore_absent_optional_audit_and_preserve_legacy_wal() {
    for policy in [
        DependencyMask::ExpectedCalendarV0,
        DependencyMask::CanonicalSourceIdsV1,
    ] {
        let mut c = Chain::new("regular", true);
        f::set_clock(f::ts("2026-11-09", "06:59:59"));
        c.audits.push(optional_audit(&c));
        let out = freeze_with(&mut c, policy);
        assert_eq!(
            matches!(out.quality, Quality::Incomplete { .. }),
            policy.is_legacy()
        );
        let op = serde_json::to_value(c.model.log.read(1).unwrap().operation).unwrap();
        assert_eq!(op.get("dependency_mask").is_none(), policy.is_legacy());
        if !policy.is_legacy() {
            assert_eq!(op["dependency_mask"], "canonical_source_ids_v1");
        }
        let before = std::fs::read(c.root.path().join("model/HEAD.json")).unwrap();
        c.restart();
        assert_eq!(c.model.committed_output(1).unwrap(), out);
        assert_eq!(
            std::fs::read(c.root.path().join("model/HEAD.json")).unwrap(),
            before
        );
        assert!(!c.model.status().order_emission_allowed);
    }
}

#[test]
fn canonical_dependencies_keep_exact_h_l_final_c_but_not_unused_fields() {
    for (day, time, field, value, blocked) in [
        ("2026-11-06", "08:00:00", "h", 101.5, true),
        ("2026-11-06", "08:00:00", "l", 98.5, true),
        ("2026-11-06", "23:40:00", "c", 100.25, true),
        ("2026-11-05", "23:40:00", "c", 100.25, true),
        ("2026-11-05", "23:40:00", "h", 103., false),
        ("2026-11-06", "08:00:00", "c", 100.25, false),
        ("2026-11-06", "08:00:00", "o", 100.25, false),
        ("2026-11-06", "08:00:00", "v", 11., false),
        ("2026-11-08", "09:50:00", "h", 103., true),
        ("2026-11-07", "18:50:00", "c", 100.25, true),
    ] {
        let mut c = Chain::new("regular", false);
        f::set_clock(f::ts("2026-11-09", "06:59:59"));
        let id = format!("{}-0", f::ts(day, time) * 1000);
        let original = c.rows.iter().find(|r| r.id == id).unwrap();
        c.audits
            .push(f::audit(&c.plan.reader, original, field, value));
        let out = c.freeze();
        assert_eq!(
            matches!(out.quality, Quality::Incomplete { .. }),
            blocked,
            "{day} {time} {field}"
        );
        c.restart();
        assert_eq!(c.model.committed_output(1).unwrap(), out);
    }
}

#[test]
fn canonical_dependencies_do_not_relax_coverage_or_canonical_identity() {
    let mut c = Chain::new("regular", true);
    // Replace only this test's input journal before its first model Freeze.
    c.rows.retain(|row| {
        let at = serde_json::from_str::<Value>(&row.payload).unwrap()["payload"]["close_time_utc"]
            .as_i64()
            .unwrap();
        !(f::ts("2026-11-08", "10:00:00")..f::ts("2026-11-08", "17:00:00")).contains(&at)
    });
    c.reader = Adapter::create_with_clock(
        &c.root.path().join("incomplete-source"),
        c.plan.reader.clone(),
        f::clock,
    )
    .unwrap();
    let out = c.freeze();
    assert_eq!(
        out.quality,
        Quality::Incomplete {
            reason: "component_context_not_ready".into()
        }
    );
    assert!(out.states.is_none());

    let mut c = Chain::new("regular", true);
    c.freeze();
    let cache = c.reader.pair_cache().unwrap();
    let mut contexts = c.model.state.contexts.clone().unwrap();
    contexts[0].mr.previous.as_mut().unwrap().source_ids[0] = "wrong-canonical-id".into();
    assert!(DependencyMask::CanonicalSourceIdsV1
        .select(&c.model.calendar, &contexts, &cache)
        .is_err());
}

#[test]
fn canonical_dependencies_full_regular_grid_has_identical_frozen_state_and_numerics() {
    let mut outcomes = vec![];
    for policy in [
        DependencyMask::ExpectedCalendarV0,
        DependencyMask::CanonicalSourceIdsV1,
    ] {
        let mut c = Chain::new("regular", true);
        let out = freeze_with(&mut c, policy);
        for values in fixture()["series"]["rounds"]
            .as_array()
            .unwrap()
            .iter()
            .take(30)
        {
            c.bar(values, "live", 10);
        }
        c.restart();
        outcomes.push((out.frozen, c.model.state.checkpoints().unwrap()));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}

#[test]
fn canonical_dependencies_legacy_freeze_serialization_and_unknown_version_fail_closed() {
    let mut c = Chain::new("regular", true);
    freeze_with(&mut c, DependencyMask::ExpectedCalendarV0);
    let op = serde_json::to_value(c.model.log.read(1).unwrap().operation).unwrap();
    let roundtrip: Operation = serde_json::from_value(op.clone()).unwrap();
    assert_eq!(serde_json::to_value(roundtrip).unwrap(), op);
    let mut unknown = op;
    unknown["dependency_mask"] = json!("unqualified_future_version");
    assert!(serde_json::from_value::<Operation>(unknown).is_err());
}
