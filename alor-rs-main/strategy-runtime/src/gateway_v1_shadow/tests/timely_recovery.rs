use super::*;

#[test]
fn timely_recovery_is_opt_in_and_default_wire_hash_is_unchanged() {
    let p = plan("USDRUBF");
    let legacy = serde_json::to_value(&p).unwrap();
    assert!(legacy.get("input_admission_policy").is_none());
    let mut explicit = legacy.clone();
    explicit["input_admission_policy"] = json!("forward_only");
    let default: ReaderPlan = serde_json::from_value(explicit).unwrap();
    assert_eq!(hash(&default).unwrap(), hash(&p).unwrap());
    let mut opt_in = p;
    opt_in.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    assert_ne!(hash(&opt_in).unwrap(), hash(&default).unwrap());
}

#[test]
fn timely_recovery_provenance_coverage_ack_epoch_and_deadlines_are_not_relaxed() {
    for case in [
        "good",
        "bootstrap",
        "ambiguous",
        "ack",
        "epoch",
        "generation",
        "missing",
        "incomplete",
        "undrained",
        "irreversible",
        "truncated",
        "late_recovery",
        "queue",
        "late",
        "terminal",
        "terminal_unproven",
    ] {
        let mut p = plan("USDRUBF");
        p.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
        if case == "late" {
            p.max_ordinary_model_lateness_seconds = 60;
        }
        let label = p.first_label_utc + if case.starts_with("terminal") { 600 } else { 0 };
        set_clock(p.first_label_utc + 604);
        let mut prefix = if case.starts_with("terminal") {
            vec![row(&p, p.first_label_utc, "history")]
        } else {
            vec![]
        };
        set_clock(label + 604);
        if case == "late_recovery" {
            set_clock(label + 901);
        }
        if case == "late" {
            set_clock(label + 661);
        }
        let mut r = row(
            &p,
            label,
            if case == "bootstrap" {
                "history"
            } else if case == "terminal_unproven" {
                "live"
            } else {
                "history_gap"
            },
        );
        edit(&mut r, |v| {
            let o = &mut v["gateway_evidence"]["observation"];
            match case {
                "ambiguous" => o["receipt"]["provenance"] = json!("ambiguous"),
                "ack" => o["recovery"]["acked"] = json!(false),
                "epoch" => o["recovery"]["epoch"] = json!(2),
                "generation" => o["recovery"]["generation"] = json!(2),
                "missing" => o["recovery"]["missing_labels"] = json!([label]),
                "incomplete" => o["recovery"]["md_recovery_complete"] = json!(false),
                "undrained" => o["recovery"]["publication_queue_drained"] = json!(false),
                "irreversible" => o["recovery"]["irreversible_missing_labels"] = json!([label]),
                "late_recovery" => o["collection_quality"] = json!("diagnostic_gap"),
                "truncated" => o["recovery"]["range_truncated"] = json!(true),
                "terminal_unproven" => o["forward_terminal"] = json!(false),
                _ => (),
            }
        });
        if case == "queue" {
            set_clock(label + 635);
        }
        if case == "terminal_unproven" {
            set_clock(label + 610);
        }
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let mut adapter =
            Adapter::create_with_clock(&root.path().join("input"), p.clone(), clock).unwrap();
        // Invalid wire evidence may fail earlier than model admission; both are safe.
        prefix.push(r);
        match adapter.accept(snapshot(&p, prefix)) {
            Ok(_) => {
                let inputs = adapter.inputs().unwrap();
                let accepted = inputs.last().unwrap().numerical_candidate(&p).is_some();
                assert_eq!(accepted, case == "good", "{case}");
                if case == "good" {
                    assert_eq!(inputs[0].bar.origin, DataOrigin::HistoryGap);
                    assert!(!inputs[0].forward_complete);
                }
            }
            Err(_) => assert_ne!(case, "good"),
        }
    }
}

#[test]
fn timely_recovery_cannot_upgrade_an_existing_generation_or_accepted_prefix() {
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 604);
    let (root, mut reader) = create(&p);
    reader
        .accept(snapshot(
            &p,
            vec![row(&p, p.first_label_utc, "history_gap")],
        ))
        .unwrap();
    let before = serde_json::to_value(reader.inputs().unwrap()).unwrap();
    drop(reader);
    let mut opt_in = p.clone();
    opt_in.input_admission_policy = InputAdmissionPolicy::TimelyOrdinaryRecovery;
    assert!(Adapter::open_with_clock(&root.path().join("generation"), opt_in, clock).is_err());
    let reader = Adapter::open_with_clock(&root.path().join("generation"), p, clock).unwrap();
    assert_eq!(
        serde_json::to_value(reader.inputs().unwrap()).unwrap(),
        before
    );
    assert!(reader.inputs().unwrap()[0]
        .numerical_candidate(reader.plan())
        .is_none());
}

/// Exact private capsule, not a source qualification or production admission.
pub(crate) struct Incident {
    pub value: Value,
    pub plan: ReaderPlan,
}
impl Incident {
    pub fn load(symbol: &str) -> Self {
        let path = std::env::var("ALOR_RECOVERY_INCIDENT_CAPSULE")
            .expect("private incident capsule required");
        let raw = std::fs::read(path).unwrap();
        assert_eq!(
            bytes_hash(&raw),
            "2a1472394a92bd35e3d14eacc8f623f3bca82aaf2b19c3b6081d60522eabd5e0"
        );
        let all: Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(all["diagnostic_only"], true);
        let value = all["contours"][symbol].clone();
        let plan = serde_json::from_value(value["plan"]["reader"].clone()).unwrap();
        Self { value, plan }
    }
    pub fn source(&self) -> Vec<Value> {
        self.value["source"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["value"]["payload"].clone())
            .collect()
    }
    pub fn model_times(&self) -> Vec<i64> {
        self.value["model"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                let p = &v["value"]["payload"];
                p["processed_at_utc"]
                    .as_i64()
                    .or_else(|| p["at_utc"].as_i64())
                    .unwrap()
            })
            .collect()
    }
    pub fn snapshot(&self, p: &ReaderPlan, through: usize) -> Snapshot {
        let source = self.source();
        let tx = &source[through];
        let mut s = snapshot(
            p,
            source[..=through]
                .iter()
                .flat_map(|t| t["bars"].as_array().unwrap())
                .map(|v| serde_json::from_value(v.clone()).unwrap())
                .collect(),
        );
        for t in &source[..=through] {
            for (key, rows, index) in [
                ("audits", &mut s.audits, &mut s.audit_index),
                ("outcomes", &mut s.outcomes, &mut s.outcome_index),
            ] {
                for v in t[key].as_array().unwrap() {
                    let r: StreamRow = serde_json::from_value(v.clone()).unwrap();
                    index.push(if key == "audits" {
                        super::super::contract::audit_hash(&p.binding, &r, clock()).unwrap()
                    } else {
                        r.sha256.clone().unwrap()
                    });
                    rows.push(r);
                }
            }
        }
        if tx["source_state"]["state"] == "ready" {
            edit(s.health.as_mut().unwrap(), |v| {
                v["payload"]["gateway_instance_id"] = tx["source_instance"].clone()
            });
        } else {
            s.health = None;
        }
        s
    }
}

#[test]
#[ignore = "requires exact private read-only Dec 2 incident capsule"]
fn timely_recovery_actual_usd_imo_envelopes_old_and_new_policy() {
    for symbol in ["USDRUBF", "IMOEXF"] {
        let incident = Incident::load(symbol);
        let source = incident.source();
        let through = source
            .iter()
            .position(|t| {
                t["bars"].as_array().unwrap().iter().any(|v| {
                    let frame: Value =
                        serde_json::from_str(v["payload"].as_str().unwrap()).unwrap();
                    frame["payload"]["close_time_utc"] == json!(1796198400)
                })
            })
            .unwrap();
        for policy in [
            InputAdmissionPolicy::ForwardOnly,
            InputAdmissionPolicy::TimelyOrdinaryRecovery,
        ] {
            let mut p = incident.plan.clone();
            p.input_admission_policy = policy;
            set_clock(source[0]["observed_at_utc"].as_i64().unwrap());
            let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let mut adapter =
                Adapter::create_with_clock(&root.path().join("input"), p.clone(), clock).unwrap();
            for (n, t) in source.iter().enumerate().take(through + 1) {
                set_clock(t["observed_at_utc"].as_i64().unwrap());
                adapter.accept(incident.snapshot(&p, n)).unwrap();
            }
            let inputs = adapter.inputs().unwrap();
            let input = inputs
                .iter()
                .find(|i| i.bar.close_time_utc == 1796198400)
                .unwrap();
            assert_eq!(input.bar.origin, DataOrigin::HistoryGap);
            assert!(!input.forward_complete);
            assert_eq!(
                input.collector_durable_at_utc - 1796199000,
                if symbol == "USDRUBF" { 4 } else { 7 }
            );
            assert_eq!(
                input.numerical_candidate(&p).is_some(),
                policy == InputAdmissionPolicy::TimelyOrdinaryRecovery
            );
            println!(
                "actual {symbol}: origin=history_gap policy={policy:?} receipt={} durable={}",
                input.collector_received_at_utc, input.collector_durable_at_utc
            );
        }
    }
}

#[test]
#[ignore = "requires isolated consistent pre-patch WAL copies, never production paths"]
fn timely_recovery_prepatch_wals_default_open_without_credit_rewrite() {
    let root = std::path::PathBuf::from(
        std::env::var("ALOR_RECOVERY_LEGACY_FIXTURE_ROOT").expect("owned legacy fixture required"),
    );
    assert!(root.is_absolute() && root.to_string_lossy().contains("alor-timely-recovery-"));
    let load = |symbol: &str, name: &str| -> Value {
        serde_json::from_slice(&std::fs::read(root.join(symbol).join(name)).unwrap()).unwrap()
    };
    let p: pair::PairPlan = serde_json::from_value(load("usd", "plan.json")).unwrap();
    assert_eq!(
        p.reader.input_admission_policy,
        InputAdmissionPolicy::ForwardOnly
    );
    let worker = pair::PairWorker::open(
        &root.join("usd/generation"),
        p,
        serde_json::from_value(load("usd", "ADMISSION.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(worker.status().observed_model_bars, 24);
    assert_eq!(worker.status().clean_sessions, 0);
    assert!(matches!(
        worker.status().quality,
        Some(pair::SessionQuality::Incomplete { .. })
    ));
    assert!(worker.status().input_audit.is_none());
    drop(worker);
    let p: components::campaign::Plan = serde_json::from_value(load("imo", "plan.json")).unwrap();
    assert_eq!(
        p.reader.input_admission_policy,
        InputAdmissionPolicy::ForwardOnly
    );
    let worker = components::campaign::Worker::open(
        &root.join("imo/generation"),
        p,
        serde_json::from_value(load("imo", "ADMISSION.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(worker.status().observed_model_bars, 24);
    assert_eq!(worker.status().price_common_clean_sessions, 0);
    assert!(matches!(
        worker.status().quality,
        Some(components::Quality::Incomplete { .. })
    ));
    assert!(worker.status().input_audit.is_none());
    println!("pre-patch USD/IMO WALs: prefix/output/state/seals verified, sticky INCOMPLETE and clean=0 unchanged");
}
