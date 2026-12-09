use super::*;
use crate::gateway_v1_shadow::{tests as f, RequiredWindow, Snapshot, StreamRow};

mod dependency_replay;
mod finalization;
mod independent_admission;
mod long_generation;
mod owned_gateway;
mod revision_admission;
mod timely_recovery;

fn plan(symbol: &str) -> PairPlan {
    let mut reader = f::plan(symbol);
    reader.first_label_utc = f::ts("2026-11-24", "07:00:00");
    let calendar = reader.binding.terminal.symbols.get_mut(symbol).unwrap();
    calendar.weekday_end = f::time("23:50:00");
    calendar.weekend_end = Some(f::time("19:00:00"));
    reader.binding.coverage.weekday[0].end = f::time("23:50:00");
    reader.binding.coverage.weekend = vec![RequiredWindow {
        start: f::time("10:00:00"),
        end: f::time("19:00:00"),
    }];
    let model = if symbol == "IMOEXF" {
        Config::Imoexf {
            sleeve: Sleeve::Combo,
            costs: crate::shadow_reaction::imoexf::Costs {
                point_value_rub: 10.,
                tick_value_rub: 5.,
                rate_per_component_per_side: 0.00006575119054451348,
                components: 2,
            },
        }
    } else {
        Config::Usdrubf {
            settings: crate::shadow_reaction::usdrubf::Config {
                model_id: "previous_day07_h4_w4".into(),
                family: crate::shadow_reaction::usdrubf::Family::PreviousDay,
                context_hour: 7,
                clock_hour: 7,
                mr_horizon: 4,
                bo_wait: 4,
                mr_start_delay: 0,
            },
        }
    };
    PairPlan {
        model_config_sha256: model.fingerprint().unwrap(),
        reader,
        model,
        first_session: f::date("2026-11-26"),
        max_clean_sessions: 20,
        max_session_attempts: 60,
    }
}
fn admission(p: &PairPlan) -> ModelAdmission {
    ModelAdmission {
        version: ADMISSION_VERSION.into(),
        plan_sha256: p.fingerprint().unwrap(),
        issued_at_utc: p.cutoff(p.first_session) - 3600,
        authorized_by: "synthetic-fixture-only".into(),
        numerical_shadow_authorized: true,
        order_emission_allowed: false,
    }
}
struct Fixture {
    root: tempfile::TempDir,
    plan: PairPlan,
    reader: Adapter,
    driver: PairDriver,
    rows: Vec<StreamRow>,
    facts: Vec<StreamRow>,
    audits: Vec<StreamRow>,
}
impl Fixture {
    fn new(symbol: &str) -> Self {
        let plan = plan(symbol);
        Self::with_plan(plan)
    }
    fn with_plan(plan: PairPlan) -> Self {
        Self::with_history(plan, &[])
    }
    fn with_history(plan: PairPlan, weekends: &[NaiveDate]) -> Self {
        Self::with_history_at(
            plan,
            weekends,
            &std::env::temp_dir().canonicalize().unwrap(),
        )
    }
    fn with_history_at(plan: PairPlan, weekends: &[NaiveDate], parent: &Path) -> Self {
        Self::with_edited_history_at(plan, weekends, parent, |_| {})
    }
    fn with_edited_history_at(
        plan: PairPlan,
        weekends: &[NaiveDate],
        parent: &Path,
        edit: impl FnOnce(&mut Vec<StreamRow>),
    ) -> Self {
        f::set_clock(plan.cutoff(plan.first_session) - 2400);
        let root = tempfile::tempdir_in(parent).unwrap();
        let mut reader =
            Adapter::create_with_clock(&root.path().join("input"), plan.reader.clone(), f::clock)
                .unwrap();
        let mut rows = vec![];
        let mut day = local(plan.bootstrap_start(plan.first_session).unwrap())
            .unwrap()
            .date();
        let earliest = day;
        while day < plan.first_session {
            let weekend = day.weekday().num_days_from_monday() >= 5;
            if !plan.trading(day) && !weekends.contains(&day) {
                day = day.succ_opt().unwrap();
                continue;
            }
            let start = plan.cutoff(day) + if weekend { 170 * 60 } else { 0 };
            for n in 0..if weekend { 55 } else { 101 } {
                let mut r = f::row(&plan.reader, start + n * 600, "history");
                if day == earliest {
                    f::edit(&mut r, |v| v["payload"]["c"] = json!(99.));
                }
                if weekend {
                    f::edit(&mut r, |v| {
                        v["payload"]["c"] = json!(if day.weekday() == chrono::Weekday::Sun {
                            101.5
                        } else {
                            100.5
                        });
                        if n == 0 {
                            v["payload"]["h"] = json!(110.);
                        }
                    });
                }
                rows.push(r);
            }
            day = day.succ_opt().unwrap();
        }
        edit(&mut rows);
        reader
            .accept(f::snapshot(&plan.reader, rows.clone()))
            .unwrap();
        let mut driver = PairDriver::create_with_clock(
            &root.path().join("model"),
            plan.clone(),
            admission(&plan),
            f::clock,
        )
        .unwrap();
        driver.tick(&mut reader).unwrap();
        assert!(driver.state.stores.is_some());
        Self {
            root,
            plan,
            reader,
            driver,
            rows,
            facts: vec![],
            audits: vec![],
        }
    }
    fn snapshot(&self) -> Snapshot {
        let mut s = f::snapshot(&self.plan.reader, self.rows.clone());
        for fact in &self.facts {
            s.outcome_index.push(fact.sha256.clone().unwrap());
            s.outcomes.push(fact.clone());
        }
        for audit in &self.audits {
            f::add_audit(&self.plan.reader, &mut s, audit.clone());
            s.audits.last_mut().unwrap().id = audit.id.clone();
        }
        s
    }
    fn poll_tick(&mut self) {
        self.reader.accept(self.snapshot()).unwrap();
        self.driver.tick(&mut self.reader).unwrap();
    }
    fn freeze(&mut self, day: &str) {
        f::set_clock(f::ts(day, "07:00:00"));
        self.poll_tick();
        assert_eq!(self.driver.status().active_session, Some(f::date(day)));
    }
    fn bar(&mut self, day: &str, n: i64, tick: bool) {
        self.priced_bar(day, n, tick, 101.);
    }
    fn priced_bar(&mut self, day: &str, n: i64, tick: bool, base: f64) {
        let label = f::ts(day, "07:00:00") + n * 600;
        f::set_clock(label + if n == 100 { 612 } else { 610 });
        let mut r = f::row(&self.plan.reader, label, "live");
        let delta = match n {
            0 => 0.5,
            1 => 0.6,
            2 => -0.6,
            3 => -0.4,
            4..=17 => 0.,
            _ => 4.,
        };
        let price = base + delta;
        f::edit(&mut r, |v| {
            v["payload"]["o"] = json!(price);
            v["payload"]["h"] = json!(price + 0.02);
            v["payload"]["l"] = json!(price - 0.02);
            v["payload"]["c"] = json!(price);
        });
        if n == 100 {
            self.facts
                .push(f::outcome(&self.plan.reader, &r, "TIMELY", f::clock() - 1));
        }
        self.rows.push(r);
        self.reader.accept(self.snapshot()).unwrap();
        if tick {
            self.driver.tick(&mut self.reader).unwrap();
        }
    }
    fn close(&mut self, day: &str) {
        f::set_clock(f::ts(day, "23:52:00"));
        self.poll_tick();
    }
    fn references(&self, day: &str) -> [NumericalSession; 2] {
        let stores = self.driver.state.stores.as_ref().unwrap();
        [0, 1].map(|n| {
            NumericalSession::new(&stores[n], f::date(day), self.plan.model.clone()).unwrap()
        })
    }
    fn reopen(self) -> Self {
        let Self {
            root,
            plan,
            reader,
            driver,
            rows,
            facts,
            audits,
        } = self;
        let independent = driver.independent_future;
        drop(driver);
        drop(reader);
        let reader =
            Adapter::open_with_clock(&root.path().join("input"), plan.reader.clone(), f::clock)
                .unwrap();
        let mut driver = PairDriver::open_with_clock(
            &root.path().join("model"),
            plan.clone(),
            admission(&plan),
            &reader,
            f::clock,
        )
        .unwrap();
        if independent {
            driver.enable_independent_admission().unwrap();
        }
        Self {
            root,
            plan,
            reader,
            driver,
            rows,
            facts,
            audits,
        }
    }
}

fn later_plan(symbol: &str, first: &str) -> PairPlan {
    let mut p = plan(symbol);
    p.first_session = f::date(first);
    p.reader.first_prospective_session = p.first_session;
    p.reader.first_label_utc = p.bootstrap_start(p.first_session).unwrap();
    p
}
fn expected_context() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../tests/fixtures/gateway_v1_pair_context_r2.json"
    ))
    .unwrap()
}

#[test]
fn late_regular_closing_bar_never_admits_an_older_regular_anchor_fallback() {
    let expected = expected_context();
    for symbol in ["IMOEXF", "USDRUBF"] {
        for offset in [-1, 0, 5] {
            let mut x = Fixture::new(symbol);
            x.freeze("2026-11-26");
            f::set_clock(f::ts("2026-11-26", "23:50:00"));
            for n in 0..100 {
                x.rows.push(f::row(
                    &x.plan.reader,
                    f::ts("2026-11-26", "07:00:00") + n * 600,
                    "live",
                ));
            }
            x.poll_tick();
            x.close("2026-11-26");
            f::set_clock(f::ts("2026-11-26", "23:50:12"));
            let closing = f::row(&x.plan.reader, f::ts("2026-11-26", "23:40:00"), "live");
            let fact = f::outcome(&x.plan.reader, &closing, "TIMELY", f::clock() - 1);
            f::set_clock(f::ts("2026-11-27", "07:00:00") + offset);
            x.rows.push(closing);
            x.facts.push(fact);
            x.reader.accept(x.snapshot()).unwrap();
            let input = x.reader.inputs().unwrap().pop().unwrap();
            assert!(input.source_published_at_utc < f::ts("2026-11-27", "07:00:00"));
            assert_eq!(
                input.collector_received_at_utc,
                f::ts("2026-11-27", "07:00:00") + offset
            );
            f::set_clock(f::ts("2026-11-27", "07:00:05"));
            x.poll_tick();
            assert_eq!(x.reader.status().state, super::super::SourceState::Ready);
            let frozen = x.driver.state.stores.as_ref().unwrap()[0]
                .frozen(f::date("2026-11-27"))
                .unwrap();
            let dates = json!([
                frozen.previous.as_ref().unwrap().session_date,
                frozen.previous2.as_ref().unwrap().session_date
            ]);
            assert_eq!(
                dates,
                expected["late_regular"][if offset < 0 {
                    "expected_regular"
                } else {
                    "fallback_rejected"
                }]
            );
            assert!(
                if offset < 0 {
                    x.driver.status().quality == Some(SessionQuality::Active)
                } else {
                    matches!(x.driver.status().quality,Some(SessionQuality::NotAdmitted {ref reason}) if reason=="expected_regular_context_not_ready")
                },
                "{symbol}: offset={offset}"
            );
            assert_eq!(x.driver.states().unwrap().is_none(), offset >= 0);
            assert_eq!(x.driver.status().clean_sessions, 0);
            x = x.reopen();
            assert_eq!(
                matches!(
                    x.driver.status().quality,
                    Some(SessionQuality::NotAdmitted { .. })
                ),
                offset >= 0
            );
        }
    }
}

#[test]
fn composed_weekend_to_monday_selects_distinct_anchors_without_weekend_trades() {
    let expected = expected_context();
    for symbol in ["IMOEXF", "USDRUBF"] {
        let p = later_plan(symbol, "2026-12-07");
        let mut x = Fixture::with_history(p, &[f::date("2026-12-05"), f::date("2026-12-06")]);
        assert!(x
            .reader
            .inputs()
            .unwrap()
            .iter()
            .all(|i| i.numerical_candidate(&x.plan.reader).is_none()));
        x.freeze("2026-12-07");
        let states = x.driver.states().unwrap().unwrap();
        for (arm, key) in [(0, "weekday_only"), (1, "weekend_context_no_trades")] {
            assert_eq!(
                json!([
                    states[arm]["frozen"]["previous"]["session_date"],
                    states[arm]["frozen"]["previous2"]["session_date"]
                ]),
                expected["eligible_weekend"][key]
            );
        }
        assert_eq!(states[1]["frozen"]["previous"]["high"], 110.);
        assert_eq!(states[1]["frozen"]["previous"]["distinct_bars"], 55);
        assert_eq!(x.driver.status().observed_model_bars, 0);
        for state in &states {
            assert!(state["model"]["state"]["events"]
                .as_array()
                .unwrap()
                .is_empty());
            assert!(state["model"]["state"]["trades"]
                .as_array()
                .unwrap()
                .is_empty());
        }
        x = x.reopen();
        assert_eq!(x.driver.states().unwrap().unwrap(), states);
        x.bar("2026-12-07", 0, true);
        assert_eq!(x.driver.status().observed_model_bars, 1);
    }
}

#[test]
fn excluded_moex_test_weekend_stays_raw_and_cannot_seed_monday_context() {
    let expected = expected_context();
    for symbol in ["IMOEXF", "USDRUBF"] {
        let p = later_plan(symbol, "2026-11-30");
        let mut x = Fixture::with_history(p, &[f::date("2026-11-28"), f::date("2026-11-29")]);
        assert!(x
            .reader
            .inputs()
            .unwrap()
            .iter()
            .any(|i| local(i.bar.close_time_utc).unwrap().date() == f::date("2026-11-29")));
        x.freeze("2026-11-30");
        let states = x.driver.states().unwrap().unwrap();
        for state in &states {
            assert_eq!(
                json!([
                    state["frozen"]["previous"]["session_date"],
                    state["frozen"]["previous2"]["session_date"]
                ]),
                expected["excluded_weekend"]["both_arms"]
            );
            assert_eq!(state["frozen"]["previous"]["high"], 102.);
            assert!(state["model"]["state"]["events"]
                .as_array()
                .unwrap()
                .is_empty());
        }
        x = x.reopen();
        assert_eq!(x.driver.states().unwrap().unwrap(), states);
    }
}

#[test]
fn weekday_only_canary_cannot_admit_weekend_context_pair() {
    let mut p = plan("USDRUBF");
    p.reader
        .binding
        .terminal
        .symbols
        .get_mut("USDRUBF")
        .unwrap()
        .weekend_end = None;
    assert!(p.validate().is_err());
}
#[test]
fn model_admission_is_separate_and_never_order_capable() {
    let p = plan("USDRUBF");
    f::set_clock(f::ts("2026-11-26", "06:20:00"));
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    for bad in ["missing", "orders", "plan", "legacy", "legacy_r2"] {
        let mut a = admission(&p);
        match bad {
            "missing" => a.numerical_shadow_authorized = false,
            "orders" => a.order_emission_allowed = true,
            "legacy" => a.version = "gateway_v1_paired_numerical_admission_r1".into(),
            "legacy_r2" => a.version = "gateway_v1_paired_numerical_admission_r2".into(),
            _ => a.plan_sha256 = "f".repeat(64),
        }
        assert!(
            PairDriver::create_with_clock(&root.path().join(bad), p.clone(), a, f::clock).is_err()
        );
        assert!(!root.path().join(bad).exists());
    }
}
#[test]
fn cutoff_requires_post_cutoff_poll_and_health_not_stale_ready() {
    let mut x = Fixture::new("USDRUBF");
    f::set_clock(f::ts("2026-11-26", "07:00:00"));
    x.driver.tick(&mut x.reader).unwrap();
    assert!(x.driver.status().active_session.is_none());
    let mut s = x.snapshot();
    f::edit(s.health.as_mut().unwrap(), |v| {
        v["ts_utc"] = json!(f::clock() - 1)
    });
    x.reader.accept(s).unwrap();
    x.driver.tick(&mut x.reader).unwrap();
    assert!(x.driver.status().active_session.is_none());
    x.poll_tick();
    assert_eq!(
        x.driver.status().active_session,
        Some(f::date("2026-11-26"))
    );
}
#[test]
fn complete_day_has_two_paired_traces_and_clean_eod_without_orders() {
    let mut x = Fixture::new("USDRUBF");
    x.freeze("2026-11-26");
    let mut expected = x.references("2026-11-26");
    for n in 0..101 {
        x.bar("2026-11-26", n, true);
        let bar = x
            .reader
            .inputs()
            .unwrap()
            .last()
            .unwrap()
            .numerical_candidate(&x.plan.reader)
            .unwrap();
        for e in &mut expected {
            e.observe(bar.clone(), f::clock()).unwrap();
        }
        assert_eq!(
            x.driver.states().unwrap().unwrap(),
            [expected[0].state().unwrap(), expected[1].state().unwrap()]
        );
    }
    assert_eq!(x.driver.status().observed_model_bars, 101);
    x.close("2026-11-26");
    assert_eq!(x.driver.status().clean_sessions, 1);
    let summary = &x.driver.summaries()[&f::date("2026-11-26")];
    assert_eq!(summary.quality, SessionQuality::Clean);
    for t in summary.traces.as_ref().unwrap() {
        assert!(t["model"]["position"].is_null());
        assert!(t["model"]["pending"].is_null());
        assert!(t["trades_count"].as_u64().unwrap() > 0);
    }
    assert!(!x.driver.status().order_emission_allowed);
}
#[test]
fn restart_keeps_pending_state_and_outbox_keys_without_republication() {
    let mut x = Fixture::new("IMOEXF");
    x.freeze("2026-11-26");
    x.bar("2026-11-26", 0, true);
    let expected = x.driver.states().unwrap();
    for state in expected.as_ref().unwrap() {
        assert!(
            !state["model"]["state"]["pending"].is_null(),
            "fixture must exercise a real pending MR"
        );
    }
    let index = x.driver.status().committed_transactions;
    let before = x.driver.committed_output(index).unwrap();
    let Fixture {
        root,
        plan,
        mut reader,
        driver,
        rows,
        facts,
        audits,
    } = x;
    drop(driver);
    let mut driver = PairDriver::open_with_clock(
        &root.path().join("model"),
        plan.clone(),
        admission(&plan),
        &reader,
        f::clock,
    )
    .unwrap();
    assert_eq!(driver.states().unwrap(), expected);
    assert_eq!(driver.committed_output(index).unwrap(), before);
    driver.tick(&mut reader).unwrap();
    assert_eq!(driver.status().committed_transactions, index);
    x = Fixture {
        root,
        plan,
        reader,
        driver,
        rows,
        facts,
        audits,
    };
    x.bar("2026-11-26", 1, true);
    assert_eq!(x.driver.status().observed_model_bars, 2);
    for state in x.driver.states().unwrap().unwrap() {
        assert!(!state["model"]["state"]["position"].is_null());
        assert!(state["model"]["state"]["pending"].is_null());
    }
}

#[test]
fn imoexf_and_usd_h3_pair_match_frozen_numerical_prefixes() {
    for symbol in ["IMOEXF", "USDRUBF"] {
        let mut p = plan(symbol);
        if let Config::Usdrubf { settings } = &mut p.model {
            settings.mr_horizon = 3;
            settings.model_id = "previous_day07_h3_w4".into();
            p.model_config_sha256 = p.model.fingerprint().unwrap();
        }
        let mut x = Fixture::with_plan(p);
        x.freeze("2026-11-26");
        let mut expected = x.references("2026-11-26");
        for n in 0..22 {
            x.bar("2026-11-26", n, true);
            let bar = x
                .reader
                .inputs()
                .unwrap()
                .last()
                .unwrap()
                .numerical_candidate(&x.plan.reader)
                .unwrap();
            for e in &mut expected {
                e.observe(bar.clone(), f::clock()).unwrap();
            }
            assert_eq!(
                x.driver.states().unwrap().unwrap(),
                [expected[0].state().unwrap(), expected[1].state().unwrap()]
            );
            if n == 3 {
                x = x.reopen();
                x.poll_tick();
            }
        }
    }
}

#[test]
fn reconnect_pauses_without_resetting_models_or_repeating_decisions() {
    let mut x = Fixture::new("IMOEXF");
    x.freeze("2026-11-26");
    x.bar("2026-11-26", 0, true);
    let state = x.driver.states().unwrap();
    let index = x.driver.status().committed_transactions;
    x.reader.transport_pause();
    f::set_clock(f::clock() + 10);
    x.driver.tick(&mut x.reader).unwrap();
    assert_eq!(x.driver.states().unwrap(), state);
    assert_eq!(x.driver.status().committed_transactions, index);
    x.poll_tick();
    assert_eq!(x.driver.states().unwrap(), state);
    assert_eq!(x.driver.status().committed_transactions, index);
    x.bar("2026-11-26", 1, true);
    assert_eq!(x.driver.status().observed_model_bars, 2);
}

#[test]
fn only_pre_cutoff_consumed_context_revisions_block_model_admission() {
    for (field, received_before, blocked) in
        [("v", true, false), ("h", true, true), ("h", false, false)]
    {
        let mut x = Fixture::new("USDRUBF");
        f::set_clock(f::ts(
            "2026-11-26",
            if received_before {
                "06:50:00"
            } else {
                "07:00:01"
            },
        ));
        x.audits.push(f::audit(
            &x.plan.reader,
            x.rows.last().unwrap(),
            field,
            103.,
        ));
        x.poll_tick();
        if received_before {
            x.freeze("2026-11-26");
        }
        assert_eq!(
            matches!(
                x.driver.status().quality,
                Some(SessionQuality::NotAdmitted { .. })
            ),
            blocked
        );
        assert_eq!(x.reader.status().state, super::super::SourceState::Ready);
        x = x.reopen();
        assert_eq!(
            matches!(
                x.driver.status().quality,
                Some(SessionQuality::NotAdmitted { .. })
            ),
            blocked
        );
    }
}

#[test]
fn late_discovered_pre_cutoff_revision_marks_only_current_model_day_incomplete() {
    let mut x = Fixture::new("USDRUBF");
    f::set_clock(f::ts("2026-11-26", "06:50:00"));
    let audit = f::audit(&x.plan.reader, x.rows.last().unwrap(), "h", 103.);
    x.freeze("2026-11-26");
    let frozen = x.driver.states().unwrap();
    f::set_clock(f::ts("2026-11-26", "07:00:10"));
    x.audits.push(audit);
    x.poll_tick();
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
    assert_eq!(x.driver.states().unwrap(), frozen);
    assert_eq!(x.reader.status().state, super::super::SourceState::Ready);
}

#[test]
fn context_audit_masks_follow_previous_hlc_and_only_previous2_final_close() {
    for symbol in ["IMOEXF", "USDRUBF"] {
        for (row, field, value, blocked) in [
            (120, "o", 100.25, false),
            (120, "c", 100.25, false),
            (100, "h", 103., false),
            (100, "c", 100.25, true),
            (201, "c", 100.25, true),
        ] {
            let mut x = Fixture::new(symbol);
            f::set_clock(f::ts("2026-11-26", "06:50:00"));
            x.audits
                .push(f::audit(&x.plan.reader, &x.rows[row], field, value));
            x.poll_tick();
            x.freeze("2026-11-26");
            assert_eq!(
                matches!(
                    x.driver.status().quality,
                    Some(SessionQuality::NotAdmitted { .. })
                ),
                blocked,
                "{symbol} row={row} field={field}"
            );
            assert_eq!(x.reader.status().state, super::super::SourceState::Ready);
        }
    }
}

#[test]
fn queue_expiry_between_eligibility_and_commit_is_diagnostic_not_sticky_hold() {
    let mut x = Fixture::new("IMOEXF");
    x.freeze("2026-11-26");
    x.bar("2026-11-26", 0, false);
    let received = f::clock();
    f::set_clock(received + 29);
    x.reader.accept(x.snapshot()).unwrap();
    let cache = x.reader.pair_cache().unwrap();
    let sequence = cache.inputs.last().unwrap().sequence;
    x.driver.ingest_to(&x.reader, &cache, sequence).unwrap();
    let read = x.reader.pair_read(&cache, f::clock()).unwrap().unwrap();
    f::set_clock(received + 31);
    assert!(x
        .driver
        .commit(&x.reader, &cache, Operation::Observe { sequence, read })
        .unwrap());
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
    assert_eq!(x.driver.status().observed_model_bars, 0);
    x.driver.tick(&mut x.reader).unwrap();
    x = x.reopen();
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
}

#[test]
fn expired_freeze_read_retries_original_cutoff_without_ingesting_past_barrier() {
    let mut x = Fixture::new("IMOEXF");
    f::set_clock(f::ts("2026-11-26", "07:00:00"));
    x.reader.accept(x.snapshot()).unwrap();
    let cache = x.reader.pair_cache().unwrap();
    let read = x.reader.pair_read(&cache, f::clock()).unwrap().unwrap();
    let barrier = x.reader.pair_cutoff(f::clock(), f::clock()).unwrap();
    f::set_clock(f::clock() + 31);
    assert!(!x
        .driver
        .commit(
            &x.reader,
            &cache,
            Operation::Freeze {
                day: f::date("2026-11-26"),
                barrier: barrier.clone(),
                read
            }
        )
        .unwrap());
    assert!(x.driver.status().active_session.is_none());
    x.bar("2026-11-26", 0, true);
    assert_eq!(x.driver.status().observed_model_bars, 1);
    assert_eq!(
        x.reader
            .pair_cutoff(barrier.through_utc, f::clock())
            .unwrap(),
        barrier
    );
    assert_eq!(x.driver.status().quality, Some(SessionQuality::Active));
}

#[test]
fn source_durable_model_transaction_without_seal_is_not_replayed_twice_or_clean() {
    let mut x = Fixture::new("IMOEXF");
    x.freeze("2026-11-26");
    x.bar("2026-11-26", 0, false);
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
    x.driver.log.append(&tx).unwrap(); // Simulate process loss after model HEAD, before seal.
    let index = tx.index;
    x = x.reopen();
    let output = x.driver.committed_output(index).unwrap();
    assert!(output.recovered_unsealed);
    assert_eq!(x.driver.status().observed_model_bars, 1);
    assert!(matches!(
        x.driver.status().quality,
        Some(SessionQuality::Incomplete { .. })
    ));
    x.poll_tick();
    assert_eq!(x.driver.status().committed_transactions, index);
    x = x.reopen();
    assert_eq!(x.driver.committed_output(index).unwrap(), output);
}

#[test]
fn worker_rejects_invalid_grant_before_creating_any_owned_generation() {
    let p = plan("USDRUBF");
    f::set_clock(f::ts("2026-11-26", "06:20:00"));
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("worker");
    let mut a = admission(&p);
    a.order_emission_allowed = true;
    assert!(PairWorker::create_with_clock(&path, p.clone(), a, f::clock).is_err());
    assert!(!path.exists());
    let worker = PairWorker::create_with_clock(&path, p.clone(), admission(&p), f::clock).unwrap();
    assert!(!worker.status().order_emission_allowed);
    assert!(
        PairWorker::open_with_clock(&path, p.clone(), admission(&p), f::clock).is_err(),
        "single writer must hold"
    );
    drop(worker);
    assert!(PairWorker::open_with_clock(&path, p.clone(), admission(&p), f::clock).is_ok());
}

#[test]
fn timely_source_proof_learned_after_model_deadline_cannot_make_day_clean() {
    let mut x = Fixture::new("USDRUBF");
    x.freeze("2026-11-26");
    for n in 0..100 {
        x.bar("2026-11-26", n, true);
    }
    let label = f::ts("2026-11-26", "23:40:00");
    f::set_clock(label + 612);
    let row = f::row(&x.plan.reader, label, "live");
    let fact = f::outcome(&x.plan.reader, &row, "TIMELY", f::clock() - 1);
    x.rows.push(row);
    x.poll_tick();
    assert_eq!(x.driver.status().observed_model_bars, 101);
    assert!(!x.driver.state.active.as_ref().unwrap().proof_known);
    f::set_clock(label + 721);
    x.facts.push(fact);
    x.poll_tick();
    assert_eq!(x.driver.status().clean_sessions, 0);
    assert!(matches!(
        x.driver.summaries()[&f::date("2026-11-26")].quality,
        SessionQuality::Incomplete { .. }
    ));
    assert!(!x.driver.summaries()[&f::date("2026-11-26")].economic_comparison_eligible);
    x = x.reopen();
    assert_eq!(x.driver.status().clean_sessions, 0);
}

#[test]
fn corrupted_model_wal_stops_resume_without_flat_fallback_or_file_removal() {
    let mut x = Fixture::new("IMOEXF");
    x.freeze("2026-11-26");
    x.bar("2026-11-26", 0, true);
    let path = x
        .root
        .path()
        .join("model/transactions")
        .join(format!("{:08}.json", x.driver.log.count()));
    let Fixture {
        root,
        plan,
        reader,
        driver,
        ..
    } = x;
    drop(driver);
    fs::write(&path, b"torn-synthetic-record").unwrap();
    let error = PairDriver::open_with_clock(
        &root.path().join("model"),
        plan.clone(),
        admission(&plan),
        &reader,
        f::clock,
    )
    .err()
    .expect("corrupt model state must HOLD");
    assert!(!format!("{error:#}").is_empty());
    assert_eq!(fs::read(&path).unwrap(), b"torn-synthetic-record");
    assert_eq!(reader.status().state, super::super::SourceState::Ready);
}

#[test]
fn interrupted_model_day_is_not_clean_but_next_complete_day_can_run() {
    let mut x = Fixture::new("USDRUBF");
    x.freeze("2026-11-26");
    for n in 0..101 {
        x.bar("2026-11-26", n, n == 0 || n >= 3);
    }
    x.close("2026-11-26");
    assert_eq!(x.driver.status().clean_sessions, 0);
    assert!(matches!(
        x.driver.summaries()[&f::date("2026-11-26")].quality,
        SessionQuality::Incomplete { .. }
    ));
    x.freeze("2026-11-27");
    for n in 0..101 {
        x.bar("2026-11-27", n, true);
    }
    x.close("2026-11-27");
    assert_eq!(x.driver.status().clean_sessions, 1);
    assert_eq!(x.driver.status().session_attempts, 2);
}
