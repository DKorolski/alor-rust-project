use super::*;
use crate::gateway_v1_shadow::local;
use crate::gateway_v1_shadow::{tests as f, RequiredWindow, Snapshot, StreamRow};
use crate::shadow_calendar::{Definition, SCHEMA};

mod dependencies;

#[cfg(feature = "shadow-oi-http")]
pub(super) mod oi_tests;

fn fixture() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../tests/fixtures/component_reaction_reference_v1.json"
    ))
    .unwrap()
}
fn plan() -> Plan {
    let mut reader = f::plan("IMOEXF");
    reader.first_label_utc = f::ts("2026-11-05", "07:00:00");
    reader.first_prospective_session = f::date("2026-11-09");
    reader.binding.terminal.first_live_session = reader.first_prospective_session;
    let t = reader.binding.terminal.symbols.get_mut("IMOEXF").unwrap();
    t.weekday_end = f::time("23:50:00");
    t.weekend_end = Some(f::time("19:00:00"));
    reader.binding.coverage.weekday[0].end = f::time("23:50:00");
    reader.binding.coverage.weekend = vec![RequiredWindow {
        start: f::time("10:00:00"),
        end: f::time("19:00:00"),
    }];
    let def: Definition = serde_json::from_value(fixture()["definition"].clone()).unwrap();
    assert_eq!(def.schema_version, SCHEMA);
    let raw = serde_json::to_string(&def).unwrap();
    let pin = ArtifactPin {
        artifact_sha256: super::super::bytes_hash(raw.as_bytes()),
        reference_sha256: def.reference_sha256,
        calendar_version: def.calendar_version,
        symbol: def.symbol,
        first_date: def.first_date,
        last_date: def.last_date,
    };
    Plan {
        date: reader.first_prospective_session,
        reader,
        calendar_json: raw,
        calendar_pin: pin,
        model_sha256: MODEL_SHA256.into(),
        max_execution_lag_seconds: 300,
    }
}
fn price(row: &mut StreamRow, values: &[Value]) {
    f::edit(row, |v| {
        for (key, value) in ["o", "h", "l", "c", "v"].iter().zip(&values[1..]) {
            v["payload"][key] = value.clone();
        }
    });
}
struct Chain {
    root: tempfile::TempDir,
    plan: Plan,
    reader: Adapter,
    model: Session,
    rows: Vec<StreamRow>,
    audits: Vec<StreamRow>,
    outcomes: Vec<StreamRow>,
}
impl Chain {
    fn new(context_name: &str, drop_optional: bool) -> Self {
        let plan = plan();
        f::set_clock(f::ts("2026-11-09", "06:50:00"));
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let mut reader =
            Adapter::create_with_clock(&root.path().join("source"), plan.reader.clone(), f::clock)
                .unwrap();
        let mut rows = vec![];
        for values in fixture()["histories"][context_name].as_array().unwrap() {
            let v = values.as_array().unwrap();
            let label = v[0].as_i64().unwrap();
            if drop_optional
                && local(label).unwrap().time() == f::time("09:50:00")
                && local(label)
                    .unwrap()
                    .date()
                    .weekday()
                    .num_days_from_monday()
                    >= 5
            {
                continue;
            }
            let mut row = f::row(&plan.reader, label, "history");
            price(&mut row, v);
            rows.push(row);
        }
        reader
            .accept(f::snapshot(&plan.reader, rows.clone()))
            .unwrap();
        let model =
            Session::create_with_clock(&root.path().join("model"), plan.clone(), f::clock).unwrap();
        Self {
            root,
            plan,
            reader,
            model,
            rows,
            audits: vec![],
            outcomes: vec![],
        }
    }
    fn snapshot(&self) -> Snapshot {
        let mut s = f::snapshot(&self.plan.reader, self.rows.clone());
        for row in &self.audits {
            f::add_audit(&self.plan.reader, &mut s, row.clone());
            s.audits.last_mut().unwrap().id = row.id.clone();
        }
        for row in &self.outcomes {
            f::add_outcome(&mut s, row.clone());
            s.outcomes.last_mut().unwrap().id = row.id.clone();
        }
        s
    }
    fn poll(&mut self) {
        self.reader.accept(self.snapshot()).unwrap();
    }
    fn freeze(&mut self) -> Output {
        f::set_clock(f::ts("2026-11-09", "07:00:00"));
        self.poll();
        self.model.freeze(&mut self.reader, None).unwrap()
    }
    fn bar(&mut self, values: &Value, origin: &str, lag: i64) -> Output {
        let v = values.as_array().unwrap();
        let label = v[0].as_i64().unwrap();
        f::set_clock(label + 600 + lag);
        let mut row = f::row(&self.plan.reader, label, origin);
        price(&mut row, v);
        if label == f::ts("2026-11-09", "23:40:00") && origin == "live" {
            self.outcomes
                .push(f::outcome(&self.plan.reader, &row, "TIMELY", f::clock()));
        }
        self.rows.push(row);
        self.poll();
        self.model.tick(&self.reader).unwrap().unwrap()
    }
    fn restart(&mut self) {
        let replacement =
            Session::create_with_clock(&self.root.path().join("unused"), self.plan.clone(), || {
                f::ts("2026-11-09", "06:50:00")
            })
            .unwrap();
        drop(std::mem::replace(&mut self.model, replacement));
        self.model = Session::open_with_clock(
            &self.root.path().join("model"),
            self.plan.clone(),
            &self.reader,
            f::clock,
        )
        .unwrap();
        std::fs::remove_dir_all(self.root.path().join("unused")).unwrap();
    }
}

fn trace(s: &Value) -> Value {
    let p = &s["position"];
    let a = &s["pending"];
    json!([
        s["last_label_utc"],
        s["observed_bars"],
        s["mr_entries"],
        s["used_long"],
        s["used_short"],
        s["day_high"],
        s["day_low"],
        s["first_high"],
        s["first_low"],
        s["bo_long_level"],
        s["bo_short_level"],
        s["author_allowed"],
        p["entry"]["owner"],
        p["entry"]["side"],
        p["entry"]["signal_ts_utc"],
        p["entry"]["at_utc"],
        p["price"],
        p["bars_held"],
        if a.is_null() {
            Value::Null
        } else {
            json!(if a["exit_reason"].is_null() {
                "entry"
            } else {
                "exit"
            })
        },
        a["owner"],
        a["side"],
        a["signal_ts_utc"],
        a["at_utc"],
        a["exit_reason"],
        s["decision_site"],
        s["mr_predicate"],
        s["bo_long_predicate"],
        s["bo_short_predicate"]
    ])
}
fn same(a: &Value, b: &Value) {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => assert!(
            (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-9,
            "{a} != {b}"
        ),
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len());
            for (a, b) in a.iter().zip(b) {
                same(a, b);
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
            for (k, a) in a {
                same(a, &b[k]);
            }
        }
        _ => assert_eq!(a, b),
    }
}

#[test]
fn v1_components_frozen_state_events_trades_and_restart_match_reference() {
    reference_series(&[
        "rounds",
        "stops",
        "mr_hold",
        "quota",
        "mr_ambiguous",
        "breakeven",
    ]);
}

#[test]
fn v1_components_terminal_deadline_is_inclusive_and_matches_reference() {
    reference_series(&["terminal"]);
}

fn reference_series(series_list: &[&str]) {
    let data = fixture();
    for &series in series_list {
        let mut chain = Chain::new("regular", false);
        let frozen = chain.freeze();
        assert_eq!(frozen.quality, Quality::Active);
        assert!(!frozen.oi_input_valid && !frozen.oi_allows_new_bo);
        let cases: Vec<_> = ARMS
            .iter()
            .map(|arm| {
                data["cases"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|c| {
                        c["context"] == "regular"
                            && c["series"] == series
                            && c["arm"] == serde_json::to_value(arm).unwrap()
                            && if *arm == Arm::ImoAbOi {
                                c["gate"] == false
                            } else {
                                c["gate"].is_null()
                            }
                    })
                    .unwrap()
            })
            .collect();
        for (n, bar) in data["series"][series]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let out = if series == "terminal" && n == 100 {
                let values = bar.as_array().unwrap();
                let label = values[0].as_i64().unwrap();
                f::set_clock(label + 610);
                let mut row = f::row(&chain.plan.reader, label, "live");
                price(&mut row, values);
                chain
                    .outcomes
                    .push(f::outcome(&chain.plan.reader, &row, "TIMELY", f::clock()));
                chain.rows.push(row);
                chain.poll();
                // A timely accepted input may be processed exactly at the
                // inclusive terminal deadline, after a fresh source poll.
                f::set_clock(label + 720);
                chain.poll();
                chain.model.tick(&chain.reader).unwrap().unwrap()
            } else {
                chain.bar(bar, "live", 10)
            };
            assert_eq!(out.quality, Quality::Active);
            for (arm, expected) in cases.iter().enumerate() {
                same(
                    &trace(&out.states.as_ref().unwrap()[arm]),
                    &expected["expected_state_trace"][n],
                );
            }
            assert!(!out.order_emission_allowed && out.operational_admission_required);
            if n == 17 {
                chain.restart();
            }
        }
        for (arm, expected) in cases.iter().enumerate() {
            let e = &chain.model.state.engines.as_ref().unwrap()[arm];
            same(
                &serde_json::to_value(e.events()).unwrap(),
                &expected["events"],
            );
            same(
                &serde_json::to_value(e.trades()).unwrap(),
                &expected["trades"],
            );
        }
        let final_out = chain.model.tick(&chain.reader).unwrap().unwrap();
        assert_eq!(final_out.quality, Quality::Clean);
        assert!(final_out.finalized);
        chain.restart();
        assert_eq!(
            chain.model.committed_output(final_out.transaction).unwrap(),
            final_out
        );
        assert!(chain.model.tick(&chain.reader).unwrap().is_none());
    }
}

#[test]
fn v1_components_dsvd_optional_bar_and_separate_a_b_contexts() {
    for drop_optional in [false, true] {
        let mut c = Chain::new("regular", drop_optional);
        let f = c.freeze().frozen.unwrap();
        for arm in &f {
            assert_eq!(
                arm["mr"]["previous"]["anchor"]["session_date"],
                "2026-11-06"
            );
        }
        assert_eq!(
            f[0]["bo"]["previous"]["anchor"]["session_date"],
            "2026-11-06"
        );
        assert_eq!(
            f[1]["bo"]["previous"]["anchor"]["session_date"],
            "2026-11-08"
        );
        assert_eq!(f[2]["bo"], f[1]["bo"]);
        assert_eq!(c.model.state.quality, Quality::Active);
    }
}

#[test]
fn v1_components_recovery_never_becomes_forward_or_widens_300s_budget() {
    let data = fixture();
    for (origin, lag, reason) in [
        ("history_gap", 10, "model_input_not_prospective"),
        ("live", 301, "model_input_deadline"),
    ] {
        let mut c = Chain::new("regular", false);
        c.freeze();
        let out = c.bar(&data["series"]["rounds"][0], origin, lag);
        assert_eq!(
            out.quality,
            Quality::Incomplete {
                reason: reason.into()
            }
        );
        assert_eq!(c.model.state.next_slot, 0);
    }
}

#[test]
fn v1_components_pause_and_idle_do_not_duplicate_or_append_empty_ticks() {
    let mut c = Chain::new("regular", false);
    c.freeze();
    let tx = c.model.log.count();
    assert!(!c.model.status().operational_clean_proven);
    assert!(!c.model.status().order_emission_allowed);
    assert!(c.model.tick(&c.reader).unwrap().is_none());
    c.reader.transport_pause();
    f::set_clock(f::clock() + 15);
    assert!(c.model.tick(&c.reader).unwrap().is_none());
    c.poll();
    assert!(c.model.tick(&c.reader).unwrap().is_none());
    assert_eq!(c.model.log.count(), tx);
    assert_eq!(
        c.bar(&fixture()["series"]["rounds"][0], "live", 10)
            .states
            .unwrap()[0]["observed_bars"],
        1
    );
    assert!(c.model.tick(&c.reader).unwrap().is_none());
}

#[test]
fn v1_components_finalize_rechecks_precutoff_hlc_even_after_restart_and_pause() {
    let data = fixture();
    let mut c = Chain::new("regular", false);
    c.freeze();
    for row in data["series"]["rounds"].as_array().unwrap() {
        c.bar(row, "live", 10);
    }
    let now = f::clock();
    f::set_clock(f::ts("2026-11-09", "06:59:59"));
    let original = c
        .rows
        .iter()
        .find(|r| r.id == format!("{}-0", f::ts("2026-11-06", "08:00:00") * 1000))
        .unwrap();
    // Daily OHLC is unchanged; a consumed non-extreme H input still changed.
    let audit = f::audit(&c.plan.reader, original, "h", 101.5);
    f::set_clock(now);
    c.audits.push(audit);
    c.poll();
    c.restart();
    c.reader.transport_pause();
    f::set_clock(f::ts("2026-11-09", "23:52:00"));
    let out = c.model.tick(&c.reader).unwrap().unwrap();
    assert_eq!(
        out.quality,
        Quality::Incomplete {
            reason: "selected_context_hlc_revision".into()
        }
    );
    assert!(out.finalized);
}

#[test]
fn v1_components_only_consumed_fields_block_and_late_revisions_do_not_rewrite() {
    for (field, value, precutoff, blocked) in [
        ("h", 101.5, true, true),
        ("v", 11., true, false),
        ("o", 100.5, true, false),
        ("h", 101.5, false, false),
    ] {
        let mut c = Chain::new("regular", false);
        let frozen = c.freeze().frozen;
        f::set_clock(f::ts(
            "2026-11-09",
            if precutoff { "06:59:59" } else { "07:00:01" },
        ));
        let original = c
            .rows
            .iter()
            .find(|r| r.id == format!("{}-0", f::ts("2026-11-06", "08:00:00") * 1000))
            .unwrap();
        c.audits
            .push(f::audit(&c.plan.reader, original, field, value));
        let out = c.bar(&fixture()["series"]["rounds"][0], "live", 10);
        assert_eq!(matches!(out.quality, Quality::Incomplete { .. }), blocked);
        assert_eq!(c.model.committed_output(1).unwrap().frozen, frozen);
    }
}

#[test]
fn v1_components_plan_pins_calendar_and_restart_target_and_rejects_late_freeze() {
    let mut p = plan();
    p.max_execution_lag_seconds = 301;
    assert!(p.validate().is_err());
    p = plan();
    p.reader.binding.coverage.weekend[0].start = f::time("09:50:00");
    assert!(p.validate().is_err());
    let mut c = Chain::new("regular", false);
    f::set_clock(f::ts("2026-11-09", "07:10:00"));
    c.poll();
    assert!(c.model.freeze(&mut c.reader, None).is_err());
    assert_eq!(c.model.log.count(), 0);
    let out = c.model.tick(&c.reader).unwrap().unwrap();
    assert_eq!(
        out.quality,
        Quality::Incomplete {
            reason: "freeze_deadline".into()
        }
    );
    let mut changed = c.plan.clone();
    changed.reader.binding.target_manifest_sha256 = "c".repeat(64);
    assert!(
        Session::open_with_clock(&c.root.path().join("model"), changed, &c.reader, f::clock)
            .is_err()
    );
}
