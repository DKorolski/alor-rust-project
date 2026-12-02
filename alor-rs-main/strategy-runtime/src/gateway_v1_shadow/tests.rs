use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

use chrono::{NaiveDate, NaiveTime};
use serde_json::{json, Value};

use super::contract::{BarEnvelope, Outcome};
use super::*;
use crate::{
    shadow_reaction::{self, Config, NumericalSession, Sleeve},
    shadow_session_context::{Barrier, Identity, Policy, Receipt, Store},
    DataOrigin,
};

pub(crate) mod owned_redis;
pub(crate) mod timely_recovery;

thread_local! {static CLOCK:Cell<i64>=const {Cell::new(0)};}
pub(super) fn clock() -> i64 {
    CLOCK.with(Cell::get)
}
pub(super) fn set_clock(t: i64) {
    CLOCK.with(|c| c.set(t));
}
pub(super) fn date(s: &str) -> NaiveDate {
    s.parse().unwrap()
}
pub(super) fn time(s: &str) -> NaiveTime {
    s.parse().unwrap()
}
pub(super) fn ts(d: &str, t: &str) -> i64 {
    date(d).and_time(time(t)).and_utc().timestamp() - 10800
}

pub(super) fn plan(symbol: &str) -> ReaderPlan {
    ReaderPlan {
        generation: format!("fixture-{}-v1", symbol.to_lowercase()),
        binding: Binding {
            publisher: format!("gateway_v1.fixture.{}", symbol.to_lowercase()),
            symbol: symbol.into(),
            command_consumer_group: "gateway_v1.fixture.".to_string()
                + &symbol.to_lowercase()
                + ".consumer",
            binary_sha256: "a".repeat(64),
            target_manifest_sha256: "b".repeat(64),
            terminal: TerminalPolicy {
                enabled: true,
                first_live_session: date("2026-11-26"),
                grace_seconds: 10,
                max_lateness_seconds: 90,
                max_heartbeat_age_seconds: 45,
                max_clock_step_seconds: 5,
                symbols: BTreeMap::from([(
                    symbol.into(),
                    SessionCalendar {
                        weekday_end: time("07:20:00"),
                        weekend_end: None,
                        overrides: BTreeMap::new(),
                    },
                )]),
            },
            coverage: CoveragePolicy {
                ordinary_gap_recovery_seconds: 300,
                weekday: vec![RequiredWindow {
                    start: time("07:00:00"),
                    end: time("07:20:00"),
                }],
                weekend: vec![],
                overrides: BTreeMap::new(),
                recovery_scope: RecoveryScope::RetainedPrefix,
            },
        },
        first_label_utc: ts("2026-11-26", "07:00:00"),
        first_prospective_session: date("2026-11-26"),
        excluded_dates: BTreeSet::from([date("2026-11-28"), date("2026-11-29")]),
        max_health_age_seconds: 45,
        max_queue_age_seconds: 30,
        max_ordinary_model_lateness_seconds: 360,
        max_terminal_model_lateness_seconds: 120,
        input_admission_policy: InputAdmissionPolicy::ForwardOnly,
    }
}
pub(super) fn row(p: &ReaderPlan, label: i64, origin: &str) -> StreamRow {
    let terminal = p.binding.terminal.symbols[&p.binding.symbol]
        .terminal_label(local(label).unwrap().date())
        == Some(label)
        && local(label).unwrap().date() >= p.binding.terminal.first_live_session;
    let cutoff = if origin == "live" {
        label + 600 + if terminal { 10 } else { 7 }
    } else {
        clock()
    };
    let received = if origin == "live" {
        label + 599
    } else {
        cutoff
    };
    let started = if origin == "live" {
        label - 600
    } else {
        received - 1
    };
    let payload = json!({"schema_version":1,"msg_type":"bar","source":p.binding.publisher,"ts_utc":cutoff,
        "payload":{"symbol":p.binding.symbol,"close_time_utc":label,"o":100.0,"h":102.0,"l":98.0,"c":101.0,"v":10.0,"origin":origin},
        "gateway_evidence":{"version":"gateway_v1","observation":{
            "md_contract":"gateway_v1_r1","kind":if terminal {"session_boundary_ws"} else {"next_timestamp_or_closed_history"},
            "receipt":{"subscription":{"generation":1,"epoch":1,"guid":"fixture-subscription","symbol":p.binding.symbol,
                "started_at_utc":started,"from_ts":p.first_label_utc,"history_origin":"history"},
                "sequence":42,"received_at_utc":received,"provenance":match origin {"live"=>"forward","history_gap"=>"recovery",_=>"bootstrap"},"is_bar":true},
            "terminal_policy_sha256":hash(&p.binding.terminal).unwrap(),"coverage_policy_sha256":hash(&p.binding.coverage).unwrap(),
            "first_received_at_utc":if origin=="live" {label} else {received},"last_received_at_utc":received,
            "observation_cutoff_utc":cutoff,"recovery":{"epoch":1,"generation":1,"acked":true,"md_recovery_complete":true,
                "required_from_utc":p.first_label_utc,"requested_from_utc":p.first_label_utc,"range_truncated":false,"required_through_utc":label,
                "missing_labels":[],"irreversible_missing_labels":[],"producer_sequence":43,"publication_queue_drained":true},
            "ordinary_gap_recovery_seconds":300,"collection_quality":"complete","forward_terminal":terminal&&origin=="live","terminal":terminal}}});
    let mut payload = payload;
    if terminal {
        payload["gateway_evidence"]["observation"]["publication_deadline_utc"] = json!(label + 690);
    }
    StreamRow {
        id: format!("{}-0", label * 1000),
        payload: payload.to_string(),
        sha256: None,
    }
}
pub(super) fn edit(row: &mut StreamRow, f: impl FnOnce(&mut Value)) {
    let mut v: Value = serde_json::from_str(&row.payload).unwrap();
    f(&mut v);
    row.payload = v.to_string();
}
pub(super) fn snapshot(p: &ReaderPlan, bars: Vec<StreamRow>) -> Snapshot {
    Snapshot {canary_identity:json!({"version":"gateway_v1_canary","publisher":p.binding.publisher,
        "bars":p.binding.bars_key(),"commands":format!("{}.commands",p.binding.publisher),"consumer_group":p.binding.command_consumer_group}).to_string(),
        terminal_identity:json!({"artifact_sha256":p.binding.binary_sha256,"policy":p.binding.terminal}).to_string(),
        coverage_identity:serde_json::to_string(&p.binding.coverage).unwrap(),bars,audits:vec![],audit_index:vec![],outcomes:vec![],outcome_index:vec![],
        health:Some(StreamRow {id:format!("{}-0",clock()*1000),sha256:None,payload:json!({"schema_version":1,"msg_type":"health",
            "source":p.binding.publisher,"ts_utc":clock(),"payload":{"gateway_instance_id":"fixture-instance","ws_connected":true,
                "active_subscriptions_count":5,"desired_subscriptions_count":5,"gateway_v1":{"publication_failed":false,
                    "md_recovery_complete":true,"recovery_range_truncated":false,"missing_required_count":0}}}).to_string()})}
}
pub(super) fn outcome(
    p: &ReaderPlan,
    bar: &StreamRow,
    status: &str,
    confirmation: i64,
) -> StreamRow {
    let e = BarEnvelope::parse(&p.binding, bar, clock()).unwrap();
    let o = &e.gateway_evidence.observation;
    let v = json!({"version":"gateway_v1_terminal_outcome_r1","source":p.binding.publisher,"symbol":p.binding.symbol,
        "session_date":local(e.payload.close_time_utc).unwrap().date(),"label":e.payload.close_time_utc,
        "canonical_id":bar.id,"canonical_sha256":e.canonical_hash().unwrap(),"canonical_observed":true,
        "receipt":o.receipt,"cutoff_utc":o.observation_cutoff_utc,"confirmation_observed_at_utc":confirmation,
        "observed_at_utc":clock(),"deadline_utc":e.payload.close_time_utc+690,"recovery":o.recovery,"status":status,"reason":"fixture"});
    let typed: Outcome = serde_json::from_value(v).unwrap();
    StreamRow {
        id: format!("{}-0", clock() * 1000),
        payload: serde_json::to_string(&typed).unwrap(),
        sha256: Some(hash(&typed).unwrap()),
    }
}
pub(super) fn add_outcome(s: &mut Snapshot, mut row: StreamRow) {
    row.id = format!("{}-{}", clock() * 1000, s.outcomes.len());
    s.outcome_index.push(row.sha256.clone().unwrap());
    s.outcomes.push(row);
}
pub(super) fn audit(p: &ReaderPlan, original: &StreamRow, field: &str, value: f64) -> StreamRow {
    let old: Value = serde_json::from_str(&original.payload).unwrap();
    let mut changed = old["payload"].clone();
    changed[field] = json!(value);
    let quote = |b: &Value| {
        json!([
            b["symbol"],
            b["close_time_utc"],
            b["o"],
            b["h"],
            b["l"],
            b["c"],
            b["v"]
        ])
    };
    let id = hash(&json!({"original":quote(&old["payload"]),"observed":quote(&changed)})).unwrap();
    let row=StreamRow {id:format!("{}-0",clock()*1000),sha256:None,payload:json!({"version":"gateway_v1_audit","identity_sha256":id,
        "label":old["payload"]["close_time_utc"],"original":old["payload"],"observed":changed,"received_at_utc":clock(),"generation":2,"canonical_rewritten":false}).to_string()};
    contract::audit_hash(&p.binding, &row, clock()).unwrap();
    row
}
pub(super) fn add_audit(p: &ReaderPlan, s: &mut Snapshot, mut row: StreamRow) {
    row.id = format!("{}-{}", clock() * 1000, s.audits.len());
    s.audit_index
        .push(contract::audit_hash(&p.binding, &row, clock()).unwrap());
    s.audits.push(row);
}
pub(super) fn create(p: &ReaderPlan) -> (tempfile::TempDir, Adapter) {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let a = Adapter::create_with_clock(&root.path().join("generation"), p.clone(), clock).unwrap();
    (root, a)
}

#[test]
fn gateway_v1_native_wire_hashes_match_without_gateway_runtime_linkage_in_reader() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 611);
    let r = row(&p, p.first_label_utc + 600, "live");
    set_clock(p.first_label_utc + 1212);
    let e = BarEnvelope::parse(&p.binding, &r, clock()).unwrap();
    let native: alor_gateway::models::BarEvent =
        serde_json::from_value(serde_json::to_value(&e.payload).unwrap()).unwrap();
    let policy: alor_gateway::terminal_bar::TerminalPolicy =
        serde_json::from_value(serde_json::to_value(&p.binding.terminal).unwrap()).unwrap();
    let coverage: alor_gateway::gateway_v1::CoveragePolicy =
        serde_json::from_value(serde_json::to_value(&p.binding.coverage).unwrap()).unwrap();
    assert_eq!(
        hash(&p.binding.terminal).unwrap(),
        alor_gateway::gateway_v1::digest(&policy).unwrap()
    );
    assert_eq!(
        hash(&p.binding.coverage).unwrap(),
        alor_gateway::gateway_v1::digest(&coverage).unwrap()
    );
    assert_eq!(
        e.canonical_hash().unwrap(),
        alor_gateway::gateway_v1::outcome::canonical_hash(
            &native,
            &serde_json::to_value(&e.gateway_evidence.observation).unwrap()
        )
        .unwrap()
    );
    let f = outcome(&p, &r, "TIMELY", clock() - 1);
    let native: alor_gateway::gateway_v1::outcome::Outcome =
        serde_json::from_str(&f.payload).unwrap();
    assert_eq!(f.sha256, Some(native.id().unwrap()));
}

#[test]
fn original_publication_and_real_durable_receipt_are_distinct() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
        .unwrap();
    let input = a.inputs().unwrap().remove(0);
    assert_eq!(input.original_received_at_utc, p.first_label_utc + 599);
    assert_eq!(input.source_published_at_utc, p.first_label_utc + 607);
    assert_eq!(input.collector_received_at_utc, clock());
    assert_eq!(input.collector_durable_at_utc, clock());
    assert!(input.numerical_candidate(&p).is_some());
    assert!(!a.status().model_admitted && !a.status().order_emission_allowed);
}

#[test]
fn recovery_scope_is_pinned_and_default_native_hashes_stay_compatible() {
    let legacy = plan("USDRUBF");
    set_clock(legacy.first_label_utc + 610);
    let value = serde_json::to_value(&legacy.binding.coverage).unwrap();
    assert!(value.get("recovery_scope").is_none());
    let native: alor_gateway::gateway_v1::CoveragePolicy = serde_json::from_value(value).unwrap();
    assert_eq!(
        hash(&legacy.binding.coverage).unwrap(),
        alor_gateway::gateway_v1::digest(&native).unwrap()
    );
    let mut scoped = legacy.clone();
    scoped.binding.coverage.recovery_scope = RecoveryScope::CurrentSession;
    let native: alor_gateway::gateway_v1::CoveragePolicy =
        serde_json::from_value(serde_json::to_value(&scoped.binding.coverage).unwrap()).unwrap();
    assert_eq!(
        hash(&scoped.binding.coverage).unwrap(),
        alor_gateway::gateway_v1::digest(&native).unwrap()
    );
    assert_ne!(
        hash(&legacy.binding.coverage).unwrap(),
        hash(&scoped.binding.coverage).unwrap()
    );
    let (_root, mut reader) = create(&scoped);
    let old = snapshot(&legacy, vec![row(&legacy, legacy.first_label_utc, "live")]);
    assert!(
        reader.accept(old).is_err(),
        "new scope must never accept an old cohort's pins"
    );
    assert_eq!(reader.status().accepted_bars, 0);
}
#[test]
fn old_forward_readback_never_becomes_timely_model_input() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 4000);
    let (_root, mut a) = create(&p);
    a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
        .unwrap();
    assert!(a.inputs().unwrap()[0].numerical_candidate(&p).is_none());
}
#[test]
fn bootstrap_and_recovery_remain_context_only() {
    for origin in ["history", "history_gap"] {
        let p = plan("USDRUBF");
        set_clock(p.first_label_utc + 610);
        let (_root, mut a) = create(&p);
        a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, origin)]))
            .unwrap();
        assert!(a.inputs().unwrap()[0].numerical_candidate(&p).is_none());
    }
}

#[test]
fn auction_and_service_bars_stay_in_raw_journal_not_model_handoff() {
    let mut p = plan("USDRUBF");
    p.first_label_utc = ts("2026-11-26", "06:50:00");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
        .unwrap();
    let input = a.inputs().unwrap().remove(0);
    assert_eq!(input.bar.close_time_utc, p.first_label_utc);
    assert!(input.numerical_candidate(&p).is_none());
}
#[test]
fn duplicate_poll_does_not_duplicate_receipts_or_fill_journal_with_health() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    let count = a.status().committed_transactions;
    set_clock(clock() + 5);
    a.accept(snapshot(&p, vec![r])).unwrap();
    assert_eq!(a.status().committed_transactions, count);
    assert_eq!(a.inputs().unwrap().len(), 1);
}

#[test]
fn healthy_gateway_without_required_prefix_is_not_reader_ready() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    assert!(matches!(
        a.accept(snapshot(&p, vec![])).unwrap().state,
        SourceState::Paused(_)
    ));
    assert_eq!(
        a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
            .unwrap()
            .state,
        SourceState::Ready
    );
}
#[test]
fn reconnect_recovery_pauses_then_resumes_on_same_generation() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    let mut s = snapshot(&p, vec![r.clone()]);
    edit(s.health.as_mut().unwrap(), |v| {
        v["payload"]["ws_connected"] = json!(false)
    });
    assert!(matches!(a.accept(s).unwrap().state, SourceState::Paused(_)));
    set_clock(clock() + 5);
    let mut s = snapshot(&p, vec![r.clone()]);
    edit(s.health.as_mut().unwrap(), |v| {
        v["payload"]["gateway_v1"]["md_recovery_complete"] = json!(false)
    });
    assert!(matches!(a.accept(s).unwrap().state, SourceState::Paused(_)));
    set_clock(clock() + 5);
    assert_eq!(
        a.accept(snapshot(&p, vec![r])).unwrap().state,
        SourceState::Ready
    );
    assert_eq!(a.inputs().unwrap().len(), 1);
}
#[test]
fn prefix_mutation_is_sticky_local_hold_not_flat_fallback() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (root, mut a) = create(&p);
    let mut r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    edit(&mut r, |v| v["payload"]["c"] = json!(100.5));
    assert!(a.accept(snapshot(&p, vec![r])).is_err());
    assert!(a.inputs().is_err());
    drop(a);
    assert!(Adapter::open_with_clock(&root.path().join("generation"), p, clock).is_err());
}
#[test]
fn missing_resume_cursor_cannot_skip_forward() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
        .unwrap();
    set_clock(p.first_label_utc + 1212);
    assert!(a
        .accept(snapshot(&p, vec![row(&p, p.first_label_utc + 600, "live")]))
        .is_err());
}
#[test]
fn reader_restart_revalidates_prefix_and_preserves_receipts() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (root, mut a) = create(&p);
    let r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    let before = serde_json::to_value(a.inputs().unwrap()).unwrap();
    drop(a);
    set_clock(clock() + 300);
    let mut a =
        Adapter::open_with_clock(&root.path().join("generation"), p.clone(), clock).unwrap();
    assert!(matches!(a.status().state, SourceState::Paused(_)));
    assert_eq!(serde_json::to_value(a.inputs().unwrap()).unwrap(), before);
    a.accept(snapshot(&p, vec![r])).unwrap();
    assert_eq!(a.status().state, SourceState::Ready);
}

#[test]
fn source_head_without_accepted_tail_recovers_with_current_receipt_clock() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (root, mut a) = create(&p);
    a.accept(snapshot(&p, vec![row(&p, p.first_label_utc, "live")]))
        .unwrap();
    drop(a);
    let path = root.path().join("generation");
    // Inject the durable-source / not-yet-committed-accepted-input boundary.
    for name in ["00000001.raw.json", "00000001.commit.json"] {
        std::fs::remove_file(path.join("accepted").join(name)).unwrap();
    }
    set_clock(p.first_label_utc + 4000);
    let a = Adapter::open_with_clock(&path, p.clone(), clock).unwrap();
    let input = a.inputs().unwrap().remove(0);
    assert_eq!(input.collector_received_at_utc, clock());
    assert_eq!(input.source_published_at_utc, p.first_label_utc + 607);
    assert!(input.numerical_candidate(&p).is_none());
}

#[test]
fn audit_original_cannot_contradict_accepted_canonical() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    let mut fake = r.clone();
    edit(&mut fake, |v| v["payload"]["c"] = json!(100.5));
    let mut s = snapshot(&p, vec![r]);
    add_audit(&p, &mut s, audit(&p, &fake, "v", 11.));
    assert!(a.accept(s).is_err());
}
#[test]
fn revisions_are_audited_without_rewriting_or_unconditional_hold() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let r = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![r.clone()])).unwrap();
    let before = a.inputs().unwrap()[0].canonical_sha256.clone();
    let mut s = snapshot(&p, vec![r.clone()]);
    add_audit(&p, &mut s, audit(&p, &r, "v", 11.));
    a.accept(s.clone()).unwrap();
    let selected = BTreeSet::from([p.first_label_utc]);
    assert!(a
        .context_revision_conflicts(&selected, 15)
        .unwrap()
        .is_empty());
    assert_eq!(
        a.context_revision_conflicts(&selected, 16).unwrap(),
        vec![p.first_label_utc]
    );
    add_audit(&p, &mut s, audit(&p, &r, "h", 103.));
    a.accept(s).unwrap();
    assert_eq!(
        a.context_revision_conflicts(&selected, 15).unwrap(),
        vec![p.first_label_utc]
    );
    assert!(a
        .context_revision_conflicts(&BTreeSet::new(), 31)
        .unwrap()
        .is_empty());
    assert_eq!(a.inputs().unwrap()[0].canonical_sha256, before);
    assert_eq!(a.status().state, SourceState::Ready);
}
#[test]
fn terminal_outcome_is_bound_to_native_canonical_and_late_readback_is_not_promoted() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let first = row(&p, p.first_label_utc, "live");
    a.accept(snapshot(&p, vec![first.clone()])).unwrap();
    set_clock(p.first_label_utc + 1212);
    let terminal = row(&p, p.first_label_utc + 600, "live");
    let fact = outcome(&p, &terminal, "TIMELY", clock() - 1);
    let mut s = snapshot(&p, vec![first, terminal]);
    add_outcome(&mut s, fact);
    a.accept(s.clone()).unwrap();
    set_clock(p.first_label_utc + 1290);
    a.accept(snapshot_with_fresh_health(&p, s)).unwrap();
    assert_eq!(
        a.day_quality(date("2026-11-26")).unwrap(),
        DayQuality::CompleteInputCandidate
    );
}
fn snapshot_with_fresh_health(p: &ReaderPlan, mut s: Snapshot) -> Snapshot {
    s.health = snapshot(p, vec![]).health;
    s
}
#[test]
fn incomplete_d1_does_not_prevent_complete_d2_collection() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let (_root, mut a) = create(&p);
    let first = row(&p, p.first_label_utc, "live");
    let mut retained = vec![first];
    a.accept(snapshot(&p, retained.clone())).unwrap();
    set_clock(ts("2026-11-27", "07:10:10"));
    retained.push(row(&p, ts("2026-11-27", "07:00:00"), "live"));
    a.accept(snapshot(&p, retained.clone())).unwrap();
    set_clock(ts("2026-11-27", "07:20:12"));
    let terminal = row(&p, ts("2026-11-27", "07:10:00"), "live");
    let fact = outcome(&p, &terminal, "TIMELY", clock() - 1);
    retained.push(terminal);
    let mut s = snapshot(&p, retained);
    add_outcome(&mut s, fact);
    a.accept(s).unwrap();
    set_clock(ts("2026-11-27", "07:21:30"));
    assert!(matches!(
        a.day_quality(date("2026-11-26")).unwrap(),
        DayQuality::Incomplete { .. }
    ));
    assert_eq!(
        a.day_quality(date("2026-11-27")).unwrap(),
        DayQuality::CompleteInputCandidate
    );
    assert!(!a.status().model_admitted);
}
#[test]
fn moex_test_dates_remain_diagnostic_even_with_price_data() {
    let p = plan("USDRUBF");
    set_clock(ts("2026-11-30", "12:00:00"));
    let (_root, a) = create(&p);
    for day in ["2026-11-28", "2026-11-29"] {
        assert_eq!(
            a.day_quality(date(day)).unwrap(),
            DayQuality::ExcludedDiagnostic
        );
    }
}
#[test]
fn unknown_contract_and_relabelled_history_are_rejected() {
    for bad in ["contract", "forward"] {
        let p = plan("USDRUBF");
        set_clock(p.first_label_utc + 610);
        let (_root, mut a) = create(&p);
        let mut r = row(&p, p.first_label_utc, "live");
        edit(&mut r, |v| {
            if bad == "contract" {
                v["gateway_evidence"]["observation"]["md_contract"] = json!("v2");
            } else {
                v["gateway_evidence"]["observation"]["receipt"]["provenance"] = json!("bootstrap");
            }
        });
        assert!(a.accept(snapshot(&p, vec![r])).is_err());
    }
}

#[test]
fn redis_loading_and_socket_loss_are_transient_but_acl_and_schema_are_not() {
    let loading: anyhow::Error =
        redis::RedisError::from((redis::ErrorKind::BusyLoadingError, "fixture loading")).into();
    let socket: redis::RedisError =
        std::io::Error::from(std::io::ErrorKind::ConnectionReset).into();
    let acl: anyhow::Error =
        redis::RedisError::from((redis::ErrorKind::ResponseError, "NOPERM fixture")).into();
    assert!(redis_source::transient(&loading));
    assert!(redis_source::transient(&socket.into()));
    assert!(!redis_source::transient(&acl));
    assert!(!redis_source::transient(&anyhow::anyhow!(
        "V1 schema fixture"
    )));
}
#[test]
fn bounded_reader_checks_artifact_and_index_before_acceptance() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    for bad in ["artifact", "index"] {
        let (_root, mut a) = create(&p);
        let mut s = snapshot(&p, vec![row(&p, p.first_label_utc, "live")]);
        if bad == "artifact" {
            s.terminal_identity =
                json!({"artifact_sha256":"c".repeat(64),"policy":p.binding.terminal}).to_string();
        } else {
            s.audit_index.push("c".repeat(64));
        }
        assert!(a.accept(s).is_err());
    }
}

#[test]
fn mismatched_terminal_canonical_and_fake_timely_confirmation_are_rejected() {
    for bad in ["canonical", "late"] {
        let p = plan("USDRUBF");
        set_clock(p.first_label_utc + 1212);
        let (_root, mut a) = create(&p);
        let first = row(&p, p.first_label_utc, "live");
        let terminal = row(&p, p.first_label_utc + 600, "live");
        let mut fact = outcome(&p, &terminal, "TIMELY", clock() - 1);
        edit(&mut fact, |v| {
            if bad == "canonical" {
                v["canonical_sha256"] = json!("f".repeat(64));
            } else {
                v["confirmation_observed_at_utc"] = json!(p.first_label_utc + 1300);
            }
        });
        let f: Outcome = serde_json::from_str(&fact.payload).unwrap();
        fact.sha256 = Some(hash(&f).unwrap());
        let mut s = snapshot(&p, vec![first, terminal]);
        add_outcome(&mut s, fact);
        assert!(a.accept(s).is_err());
    }
}

#[test]
fn reordered_ledger_and_future_receipt_are_rejected() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let r = row(&p, p.first_label_utc, "live");
    let (_root, mut a) = create(&p);
    let mut s = snapshot(&p, vec![r.clone()]);
    add_audit(&p, &mut s, audit(&p, &r, "v", 11.));
    add_audit(&p, &mut s, audit(&p, &r, "h", 103.));
    s.audits.reverse();
    assert!(a.accept(s).is_err());
    let (_other, mut a) = create(&p);
    let mut r = r;
    edit(&mut r, |v| v["ts_utc"] = json!(clock() + 60));
    assert!(a.accept(snapshot(&p, vec![r])).is_err());
}

#[test]
fn unchanged_frozen_models_receive_identical_ohlcv_and_state_trajectory() {
    for symbol in ["IMOEXF", "USDRUBF"] {
        let mut p = plan(symbol);
        p.first_label_utc = ts("2026-11-24", "07:00:00");
        p.binding
            .terminal
            .symbols
            .get_mut(symbol)
            .unwrap()
            .weekday_end = time("23:50:00");
        p.binding.coverage.weekday[0].end = time("23:50:00");
        let configs = if symbol == "IMOEXF" {
            vec![Config::Imoexf {
                sleeve: Sleeve::Combo,
                costs: shadow_reaction::imoexf::Costs {
                    point_value_rub: 10.,
                    tick_value_rub: 5.,
                    rate_per_component_per_side: 0.00006575119054451348,
                    components: 2,
                },
            }]
        } else {
            [3, 4]
                .into_iter()
                .map(|h| Config::Usdrubf {
                    settings: shadow_reaction::usdrubf::Config {
                        model_id: format!("previous_day07_h{h}_w4"),
                        family: shadow_reaction::usdrubf::Family::PreviousDay,
                        context_hour: 7,
                        clock_hour: 7,
                        mr_horizon: h,
                        bo_wait: 4,
                        mr_start_delay: 0,
                    },
                })
                .collect()
        };
        set_clock(ts("2026-11-26", "06:30:00"));
        let (root, mut a) = create(&p);
        let mut all = vec![];
        for day in ["2026-11-24", "2026-11-25"] {
            for n in 0..101 {
                let mut r = row(&p, ts(day, "07:00:00") + n * 600, "history");
                if day == "2026-11-24" {
                    edit(&mut r, |v| v["payload"]["c"] = json!(99.));
                }
                all.push(r);
            }
        }
        a.accept(snapshot(&p, all.clone())).unwrap();
        let mut models = vec![];
        for (ci, cfg) in configs.iter().enumerate() {
            for policy in [Policy::WeekdayOnly, Policy::WeekendContextNoTrades] {
                let identity = Identity {
                    profile: cfg.profile().unwrap(),
                    symbol: symbol.into(),
                    model_config_sha256: cfg.fingerprint().unwrap(),
                    receipt_stream: format!(
                        "fixture-{ci}-{}",
                        if policy == Policy::WeekdayOnly {
                            "weekday"
                        } else {
                            "weekend"
                        }
                    ),
                    policy,
                    excluded_dates: p.excluded_dates.clone(),
                };
                let mut store = Store::new(identity.clone()).unwrap();
                let receipts: Vec<_> = a
                    .inputs()
                    .unwrap()
                    .into_iter()
                    .map(|i| Receipt {
                        sequence: i.sequence,
                        source_id: i.source_id,
                        bar: i.bar.model_bar(),
                        received_at_utc: Some(i.collector_received_at_utc),
                        durable_at_utc: Some(i.collector_durable_at_utc),
                    })
                    .collect();
                store
                    .bootstrap(&receipts, date("2026-11-26"), clock())
                    .unwrap();
                set_clock(ts("2026-11-26", "07:00:00"));
                let barrier = Barrier {
                    receipt_stream: identity.receipt_stream.clone(),
                    through_utc: clock(),
                    last_sequence: receipts.len() as u64,
                    ingress_sha256: hash(&receipts).unwrap(),
                    attested_at_utc: clock(),
                };
                let file = root.path().join(format!(
                    "freeze-{ci}-{}.json",
                    if policy == Policy::WeekdayOnly {
                        "a"
                    } else {
                        "b"
                    }
                ));
                store
                    .freeze_and_save_new(date("2026-11-26"), clock(), &barrier, &file)
                    .unwrap();
                let expected =
                    NumericalSession::new(&store, date("2026-11-26"), cfg.clone()).unwrap();
                models.push((expected.clone(), expected));
                // Each context import is prepared before the same real cutoff.
                set_clock(ts("2026-11-26", "06:30:00"));
            }
        }
        for n in 0..101 {
            let label = ts("2026-11-26", "07:00:00") + n * 600;
            set_clock(label + if n == 100 { 612 } else { 610 });
            let delta = match n {
                0 => 0.5,
                1 => 0.6,
                2 => -0.6,
                3 => -0.4,
                4..=17 => 0.,
                _ => 4.,
            };
            let price = 101. + delta;
            let mut r = row(&p, label, "live");
            edit(&mut r, |v| {
                v["payload"]["o"] = json!(price);
                v["payload"]["h"] = json!(price + 0.02);
                v["payload"]["l"] = json!(price - 0.02);
                v["payload"]["c"] = json!(price);
            });
            let mut direct: crate::BarEvent = serde_json::from_value(
                serde_json::from_str::<Value>(&r.payload).unwrap()["payload"].clone(),
            )
            .unwrap();
            direct.origin = DataOrigin::Replay;
            all.push(r);
            a.accept(snapshot(&p, all.clone())).unwrap();
            let delivered = a.inputs().unwrap().pop().unwrap();
            let projected = delivered.numerical_candidate(&p).unwrap();
            for (expected, actual) in &mut models {
                expected.observe(direct.clone(), clock()).unwrap();
                actual.observe(projected.clone(), clock()).unwrap();
                assert_eq!(actual.state().unwrap(), expected.state().unwrap());
            }
        }
        for (expected, actual) in models {
            expected.complete().unwrap();
            actual.complete().unwrap();
            assert!(
                !actual.state().unwrap()["model"]["state"]["trades"]
                    .as_array()
                    .unwrap()
                    .is_empty(),
                "fixture must exercise actual trades"
            );
        }
    }
}
