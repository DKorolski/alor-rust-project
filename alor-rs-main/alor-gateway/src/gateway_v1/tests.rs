use super::*;

#[test]
fn recovery_scope_is_explicit_and_legacy_policy_bytes_do_not_change() {
    let encoded = r#"{"ordinary_gap_recovery_seconds":300,"weekday":[{"start":"07:00:00","end":"23:50:00"}],"weekend":[],"overrides":{}}"#;
    let legacy: CoveragePolicy = serde_json::from_str(encoded).unwrap();
    assert_eq!(legacy.recovery_scope, RecoveryScope::RetainedPrefix);
    assert_eq!(serde_json::to_string(&legacy).unwrap(), encoded);
    let mut value: Value = serde_json::from_str(encoded).unwrap();
    value["recovery_scope"] = serde_json::json!("current_session");
    let scoped: CoveragePolicy = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(scoped.recovery_scope, RecoveryScope::CurrentSession);
    assert_ne!(digest(&legacy).unwrap(), digest(&scoped).unwrap());
    assert_eq!(serde_json::to_value(&scoped).unwrap(), value);
    value["recovery_scope"] = serde_json::json!("ignore_gaps");
    assert!(serde_json::from_value::<CoveragePolicy>(value).is_err());
}

#[test]
fn ordinary_gap_budget_is_explicit_bounded_and_independent_of_terminal_budget() {
    let value = serde_json::json!({"weekday":[{"start":"07:00:00","end":"23:50:00"}]});
    let policy: CoveragePolicy = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(policy.ordinary_gap_recovery_seconds, 300);
    policy.validate().unwrap();
    for budget in [0, -1, 301] {
        let mut invalid = value.clone();
        invalid["ordinary_gap_recovery_seconds"] = serde_json::json!(budget);
        assert!(
            serde_json::from_value::<CoveragePolicy>(invalid)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    let mut shorter = value;
    shorter["ordinary_gap_recovery_seconds"] = serde_json::json!(45);
    serde_json::from_value::<CoveragePolicy>(shorter)
        .unwrap()
        .validate()
        .unwrap();
}

#[test]
fn required_windows_exclude_breaks_weekends_and_overrides() {
    let coverage: CoveragePolicy = serde_json::from_value(serde_json::json!({"weekday":[
        {"start":"23:10:00","end":"23:20:00"},{"start":"23:30:00","end":"23:50:00"}]}))
    .unwrap();
    let policy:TerminalPolicy=serde_json::from_value(serde_json::json!({"enabled":true,"first_live_session":"2026-11-24",
        "grace_seconds":10,"max_lateness_seconds":90,"max_heartbeat_age_seconds":45,"max_clock_step_seconds":5,
        "symbols":{"TEST":{"weekday_end":"23:50:00"}}})).unwrap();
    let ts = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().timestamp();
    let from = ts("2026-11-24T23:10:00+03:00");
    let labels = coverage.labels(&policy, "TEST", from, from + 1800).unwrap();
    assert_eq!(labels, BTreeSet::from([from, from + 1200, from + 1800]));
}
