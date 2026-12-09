use super::*;
use crate::gateway_v1_shadow::{tests as f, RequiredWindow, Snapshot, StreamRow};
use crate::shadow_calendar::{Definition, Session as CalendarSession, SCHEMA};

mod dependency_continuity;
mod qualification;
mod revision_admission;
mod timely_recovery;

thread_local! {static JUMP:std::cell::RefCell<Option<(PathBuf,i64)>>=const{std::cell::RefCell::new(None)};}
thread_local! {static CRASH:std::cell::RefCell<Option<PathBuf>>=const{std::cell::RefCell::new(None)};}
fn clock() -> i64 {
    CRASH.with(|cell| {
        if cell.borrow().as_ref().is_some_and(|p| p.exists()) {
            cell.borrow_mut().take();
            panic!("synthetic process interruption after durable proof seal");
        }
    });
    JUMP.with(|cell| {
        let fire = cell.borrow().as_ref().is_some_and(|(p, _)| p.exists());
        if fire {
            let (_, delta) = cell.borrow_mut().take().unwrap();
            f::set_clock(f::clock() + delta);
        }
    });
    f::clock()
}
fn reference() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../../tests/fixtures/component_reaction_reference_v1.json"
    ))
    .unwrap()
}
fn plan() -> Plan {
    let mut r = f::plan("IMOEXF");
    r.first_label_utc = f::ts("2026-11-05", "07:00:00");
    r.first_prospective_session = f::date("2026-11-09");
    r.binding.terminal.first_live_session = r.first_prospective_session;
    r.binding
        .terminal
        .symbols
        .get_mut("IMOEXF")
        .unwrap()
        .weekday_end = f::time("23:50:00");
    r.binding
        .terminal
        .symbols
        .get_mut("IMOEXF")
        .unwrap()
        .weekend_end = Some(f::time("19:00:00"));
    r.binding.coverage.weekday[0].end = f::time("23:50:00");
    r.binding.coverage.weekend = vec![RequiredWindow {
        start: f::time("10:00:00"),
        end: f::time("19:00:00"),
    }];
    let mut def: Definition = serde_json::from_value(reference()["definition"].clone()).unwrap();
    assert_eq!(def.schema_version, SCHEMA);
    def.last_date = f::date("2026-11-12");
    let base = def.sessions.last().unwrap().clone();
    for day in ["2026-11-10", "2026-11-11", "2026-11-12"] {
        def.sessions.push(CalendarSession {
            date: f::date(day),
            ..base.clone()
        });
    }
    let raw = serde_json::to_string(&def).unwrap();
    let pin = ArtifactPin {
        artifact_sha256: crate::gateway_v1_shadow::bytes_hash(raw.as_bytes()),
        reference_sha256: def.reference_sha256,
        calendar_version: def.calendar_version,
        symbol: def.symbol,
        first_date: def.first_date,
        last_date: def.last_date,
    };
    Plan {
        reader: r,
        calendar_json: raw,
        calendar_pin: pin,
        model_sha256: MODEL_SHA256.into(),
        first_session: f::date("2026-11-09"),
        last_session: f::date("2026-11-12"),
        max_clean_sessions: 2,
        max_session_attempts: 4,
        max_execution_lag_seconds: 300,
        qualified_oi_root: None,
    }
}
fn admission(p: &Plan) -> Admission {
    Admission {
        version: ADMISSION_VERSION.into(),
        plan_sha256: p.fingerprint().unwrap(),
        issued_at_utc: f::ts("2026-11-09", "06:30:00"),
        authorized_by: "synthetic-fixture-only-not-owner-GO".into(),
        numerical_shadow_authorized: true,
        order_emission_allowed: false,
    }
}
fn priced(p: &Plan, values: &[Value], origin: &str, day: Option<&str>) -> StreamRow {
    let mut label = values[0].as_i64().unwrap();
    if let Some(day) = day {
        label += f::ts(day, "07:00:00") - f::ts("2026-11-09", "07:00:00");
    }
    let mut row = f::row(&p.reader, label, origin);
    f::edit(&mut row, |v| {
        for (key, value) in ["o", "h", "l", "c", "v"].iter().zip(&values[1..]) {
            v["payload"][key] = value.clone();
        }
    });
    row
}
struct Fixture {
    root: tempfile::TempDir,
    plan: Plan,
    reader: Adapter,
    driver: Option<Driver>,
    rows: Vec<StreamRow>,
    audits: Vec<StreamRow>,
    outcomes: Vec<StreamRow>,
}
impl Fixture {
    fn new() -> Self {
        Self::with_plan(plan())
    }
    fn with_plan(p: Plan) -> Self {
        f::set_clock(f::ts("2026-11-09", "06:50:00"));
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let reader =
            Adapter::create_with_clock(&root.path().join("input"), p.reader.clone(), clock)
                .unwrap();
        let driver =
            Driver::create_with_clock(&root.path().join("model"), p.clone(), admission(&p), clock)
                .unwrap();
        let rows = reference()["histories"]["regular"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| priced(&p, r.as_array().unwrap(), "history", None))
            .collect();
        let mut result = Self {
            root,
            plan: p,
            reader,
            driver: Some(driver),
            rows,
            audits: vec![],
            outcomes: vec![],
        };
        result.poll();
        result
    }
    fn snapshot(&self) -> Snapshot {
        let mut s = f::snapshot(&self.plan.reader, self.rows.clone());
        for r in &self.audits {
            f::add_audit(&self.plan.reader, &mut s, r.clone());
            s.audits.last_mut().unwrap().id = r.id.clone();
        }
        for r in &self.outcomes {
            f::add_outcome(&mut s, r.clone());
            s.outcomes.last_mut().unwrap().id = r.id.clone();
        }
        s
    }
    fn poll(&mut self) {
        self.reader.accept(self.snapshot()).unwrap();
    }
    fn tick(&mut self) -> Status {
        self.driver
            .as_mut()
            .unwrap()
            .tick(&mut self.reader)
            .unwrap()
    }
    fn freeze(&mut self, day: &str) -> Status {
        f::set_clock(f::ts(day, "07:00:00"));
        self.poll();
        self.tick()
    }
    fn bar(&mut self, day: &str, n: usize) -> Status {
        let data = reference();
        let values = data["series"]["rounds"][n].as_array().unwrap();
        let label = f::ts(day, "07:00:00") + n as i64 * 600;
        f::set_clock(label + 610);
        let row = priced(&self.plan, values, "live", Some(day));
        if n == 100 {
            self.outcomes
                .push(f::outcome(&self.plan.reader, &row, "TIMELY", clock()));
        }
        self.rows.push(row);
        self.poll();
        self.tick()
    }
    fn day(&mut self, day: &str) {
        self.freeze(day);
        for n in 0..101 {
            self.bar(day, n);
        }
    }
    fn restart(&mut self) {
        drop(self.driver.take());
        self.driver = Some(
            Driver::open_with_clock(
                &self.root.path().join("model"),
                self.plan.clone(),
                admission(&self.plan),
                &self.reader,
                clock,
            )
            .unwrap(),
        );
    }
    fn outputs(&self) -> Vec<PublishedOutput> {
        let d = self.driver.as_ref().unwrap();
        (1..=d.status().sealed_transactions)
            .map(|i| d.committed_output(i).unwrap())
            .collect()
    }
}

#[test]
fn campaign_two_sessions_restart_pending_and_independent_slots_are_sealed() {
    let mut f = Fixture::new();
    f.freeze("2026-11-09");
    for n in 0..30 {
        f.bar("2026-11-09", n);
    }
    let before = f.outputs();
    let observed = f.driver.as_ref().unwrap().status().observed_model_bars;
    assert!(before
        .iter()
        .any(|o| o
            .output
            .core
            .as_ref()
            .is_some_and(|c| c.states.as_ref().is_some_and(|states| states
                .iter()
                .any(|s| !s["pending"].is_null() || !s["position"].is_null())))));
    f.restart();
    assert_eq!(f.outputs(), before);
    assert_eq!(f.tick().observed_model_bars, observed);
    for n in 30..101 {
        f.bar("2026-11-09", n);
    }
    assert_eq!(
        f.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        1
    );
    let saved = f.outputs();
    f.restart();
    assert_eq!(f.outputs(), saved);
    let s = f.freeze("2026-11-10");
    assert_eq!(s.observed_model_bars, 0);
    for n in 0..101 {
        f.bar("2026-11-10", n);
    }
    let status = f.driver.as_ref().unwrap().status();
    assert_eq!(status.arm_clean_sessions, [2, 2, 0]);
    assert!(status.completed);
    assert_eq!(status.committed_transactions, status.sealed_transactions);
    let summaries = f.driver.as_ref().unwrap().summaries();
    assert_eq!(summaries.len(), 2);
    assert!(summaries
        .values()
        .all(|s| s.price_common_clean && !s.oi_common_clean));
    for s in summaries.values() {
        assert!(s
            .states
            .as_ref()
            .unwrap()
            .iter()
            .all(|s| s["position"].is_null() && s["pending"].is_null()));
    }
    let old = f.outputs();
    f.restart();
    assert_eq!(f.outputs(), old);
    assert!(!f.tick().order_emission_allowed);
}

#[test]
fn campaign_write_crossing_queue_deadline_suppresses_records_and_clean_credit() {
    for delay in [31, 301] {
        let mut f = Fixture::new();
        f.freeze("2026-11-09");
        JUMP.with(|h| {
            *h.borrow_mut() = Some((
                f.root.path().join("model/transactions/00000002.json"),
                delay,
            ))
        });
        let s = f.bar("2026-11-09", 0);
        assert_eq!(
            s.quality,
            Some(Quality::Incomplete {
                reason: "model_durability_unproven_or_late".into()
            })
        );
        let out = f.outputs().last().unwrap().clone();
        assert!(!out.records_eligible);
        assert!(out.output.core.unwrap().records.is_empty());
        f.restart();
        assert_eq!(
            f.driver
                .as_ref()
                .unwrap()
                .status()
                .price_common_clean_sessions,
            0
        );
        f::set_clock(f::ts("2026-11-10", "06:40:00"));
        f.poll();
        f.tick();
        assert!(!f.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].price_common_clean);
    }
}

#[test]
fn campaign_unsealed_tail_is_recovered_once_without_releasing_economics() {
    let mut f = Fixture::new();
    f.freeze("2026-11-09");
    let old_head = fs::read(f.root.path().join("model/seals/HEAD.json")).unwrap();
    f.bar("2026-11-09", 0);
    let index = f.driver.as_ref().unwrap().status().sealed_transactions;
    assert_eq!(index, 2);
    drop(f.driver.take());
    fs::remove_file(f.root.path().join(format!("model/seals/{index:08}.json"))).unwrap();
    fs::write(f.root.path().join("model/seals/HEAD.json"), old_head).unwrap();
    f.driver = Some(
        Driver::open_with_clock(
            &f.root.path().join("model"),
            f.plan.clone(),
            admission(&f.plan),
            &f.reader,
            clock,
        )
        .unwrap(),
    );
    let out = f.driver.as_ref().unwrap().committed_output(index).unwrap();
    assert!(out.recovered_unsealed && !out.records_eligible);
    let before = f.outputs();
    f.restart();
    assert_eq!(f.outputs(), before);
    assert_eq!(
        f.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        0
    );
}

#[test]
fn campaign_post_finalize_flags_are_deduped_and_never_rewrite_summaries() {
    let mut f = Fixture::new();
    f.day("2026-11-09");
    let summaries = f.driver.as_ref().unwrap().summaries();
    let outputs = f.outputs();
    let now = clock();
    f::set_clock(f::ts("2026-11-09", "06:59:59"));
    let row = f
        .rows
        .iter()
        .find(|r| r.id == format!("{}-0", f::ts("2026-11-06", "08:00:00") * 1000))
        .unwrap();
    f.audits.push(f::audit(&f.plan.reader, row, "h", 101.5));
    f::set_clock(now + 15);
    f.poll();
    f.reader.transport_pause();
    let status = f.tick();
    assert_eq!(status.analytical_flags, 1);
    assert_eq!(status.price_common_clean_sessions, 1);
    assert_eq!(f.driver.as_ref().unwrap().summaries(), summaries);
    for (n, out) in outputs.iter().enumerate() {
        assert_eq!(
            &f.driver
                .as_ref()
                .unwrap()
                .committed_output(n as u64 + 1)
                .unwrap(),
            out
        );
    }
    let flags = f.driver.as_ref().unwrap().analytical_flags();
    assert_eq!(
        flags[0].class,
        "late_discovered_pre_cutoff_consumed_revision"
    );
    f.restart();
    assert_eq!(f.tick().analytical_flags, 1);
    assert_eq!(f.driver.as_ref().unwrap().summaries(), summaries);
    assert_eq!(f.driver.as_ref().unwrap().analytical_flags(), flags);
}

#[test]
fn campaign_missed_open_is_not_backdated_and_source_pause_recovers_next_day() {
    let mut f = Fixture::new();
    f.reader.transport_pause();
    f::set_clock(f::ts("2026-11-09", "07:10:00"));
    let s = f.tick();
    assert_eq!(s.session_attempts, 1);
    assert_eq!(s.price_common_clean_sessions, 0);
    assert!(matches!(
        f.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].quality,
        DayQuality::NotAdmitted { .. }
    ));
    // Raw historical recovery can seed context, never replay model decisions.
    f::set_clock(f::ts("2026-11-10", "06:50:00"));
    for n in 0..101 {
        let data = reference();
        f.rows.push(priced(
            &f.plan,
            data["series"]["rounds"][n].as_array().unwrap(),
            "history_gap",
            Some("2026-11-09"),
        ));
    }
    f.poll();
    f.restart();
    let s = f.freeze("2026-11-10");
    assert_eq!(s.quality, Some(Quality::Active));
    assert_eq!(s.observed_model_bars, 0);
    for n in 0..101 {
        f.bar("2026-11-10", n);
    }
    assert_eq!(
        f.driver
            .as_ref()
            .unwrap()
            .status()
            .price_common_clean_sessions,
        1
    );
    assert_eq!(f.driver.as_ref().unwrap().status().session_attempts, 2);
}

#[test]
fn campaign_admission_calendar_and_budgets_fail_before_owned_files() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let p = plan();
    f::set_clock(f::ts("2026-11-09", "06:50:00"));
    let mut grant = admission(&p);
    grant.numerical_shadow_authorized = false;
    assert!(
        Worker::create_with_clock(&root.path().join("invalid"), p.clone(), grant, clock).is_err()
    );
    assert!(!root.path().join("invalid").exists());
    let mut bad = p.clone();
    bad.max_execution_lag_seconds = 301;
    assert!(bad.validate().is_err());
    bad = p.clone();
    bad.last_session = f::date("2027-01-10");
    assert!(bad.validate().is_err());
    bad = p;
    bad.max_session_attempts = 5;
    assert!(bad.validate().is_err());
}

#[cfg(feature = "shadow-oi-http")]
#[tokio::test(flavor = "current_thread")]
async fn campaign_valid_oi_credit_is_independent_from_price_and_survives_restart() {
    let mut f = Fixture::new();
    drop(f.driver.take());
    fs::remove_dir_all(f.root.path().join("model")).unwrap();
    let oi = f.root.path().join("oi");
    f.plan.qualified_oi_root = Some(oi.clone());
    f.driver = Some(
        Driver::create_with_clock(
            &f.root.path().join("model"),
            f.plan.clone(),
            admission(&f.plan),
            clock,
        )
        .unwrap(),
    );
    crate::gateway_v1_shadow::components::tests::oi_tests::capture(
        &oi,
        &f.plan.session(f::date("2026-11-09")),
        110,
    )
    .await;
    f.day("2026-11-09");
    let s = f.driver.as_ref().unwrap().status();
    assert_eq!(s.arm_clean_sessions, [1, 1, 1]);
    assert!(f.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")].oi_input_valid);
    f.restart();
    f.day("2026-11-10");
    assert_eq!(
        f.driver.as_ref().unwrap().status().arm_clean_sessions,
        [2, 2, 1]
    );
    let summaries = f.driver.as_ref().unwrap().summaries();
    f.restart();
    assert_eq!(f.driver.as_ref().unwrap().summaries(), summaries);
}

#[test]
fn campaign_timely_fact_learned_next_day_is_not_operational_clean() {
    let mut f = Fixture::new();
    f.freeze("2026-11-09");
    for n in 0..100 {
        f.bar("2026-11-09", n);
    }
    let data = reference();
    f::set_clock(f::ts("2026-11-09", "23:50:10"));
    let row = priced(
        &f.plan,
        data["series"]["rounds"][100].as_array().unwrap(),
        "live",
        Some("2026-11-09"),
    );
    let deferred = f::outcome(&f.plan.reader, &row, "TIMELY", clock());
    f.rows.push(row);
    f.poll();
    let status = f.tick();
    assert_eq!(status.price_common_clean_sessions, 0);
    f::set_clock(f::ts("2026-11-10", "06:40:00"));
    f.outcomes.push(deferred);
    f.poll();
    f.restart();
    f.tick();
    let summary = &f.driver.as_ref().unwrap().summaries()[&f::date("2026-11-09")];
    assert!(!summary.price_common_clean);
    assert_eq!(
        summary.quality,
        DayQuality::Incomplete {
            reason: "terminal_proof_not_sealed".into()
        }
    );
}

#[test]
fn campaign_sealed_proof_finalizes_after_restart_pause_and_rechecks_hlc() {
    for conflict in [false, true] {
        let mut f = Fixture::new();
        f.freeze("2026-11-09");
        for n in 0..100 {
            f.bar("2026-11-09", n);
        }
        CRASH.with(|cell| {
            *cell.borrow_mut() = Some(f.root.path().join("model/seals/00000103.json"))
        });
        assert!(std::panic::catch_unwind(
            std::panic::AssertUnwindSafe(|| f.bar("2026-11-09", 100))
        )
        .is_err());
        assert_eq!(f.driver.as_ref().unwrap().status().sealed_transactions, 103);
        f::set_clock(f::ts("2026-11-10", "06:40:00"));
        f.restart();
        if conflict {
            let now = f::clock();
            f::set_clock(f::ts("2026-11-09", "06:59:59"));
            let row = f
                .rows
                .iter()
                .find(|r| r.id == format!("{}-0", f::ts("2026-11-06", "08:00:00") * 1000))
                .unwrap();
            f.audits.push(f::audit(&f.plan.reader, row, "h", 101.5));
            f::set_clock(now);
            f.poll();
        }
        f.reader.transport_pause();
        f.tick();
        let summaries = f.driver.as_ref().unwrap().summaries();
        let summary = &summaries[&f::date("2026-11-09")];
        assert_eq!(summary.price_common_clean, !conflict);
        f.restart();
        assert_eq!(f.driver.as_ref().unwrap().summaries(), summaries);
    }
}

#[test]
fn campaign_freeze_and_terminal_proof_fsync_deadlines_are_separate() {
    let mut f = Fixture::new();
    JUMP.with(|cell| {
        *cell.borrow_mut() = Some((f.root.path().join("model/transactions/00000001.json"), 601))
    });
    assert_eq!(
        f.freeze("2026-11-09").quality,
        Some(Quality::Incomplete {
            reason: "freeze_durability_unproven_or_late".into()
        })
    );
    let mut f = Fixture::new();
    f.freeze("2026-11-09");
    for n in 0..100 {
        f.bar("2026-11-09", n);
    }
    JUMP.with(|cell| {
        *cell.borrow_mut() = Some((f.root.path().join("model/transactions/00000103.json"), 31))
    });
    let s = f.bar("2026-11-09", 100);
    assert_eq!(
        s.quality,
        Some(Quality::Incomplete {
            reason: "terminal_proof_durability_unproven_or_late".into()
        })
    );
    assert_eq!(s.price_common_clean_sessions, 0);
}
