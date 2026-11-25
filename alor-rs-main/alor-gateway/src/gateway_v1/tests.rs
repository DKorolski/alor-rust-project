use super::*;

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
