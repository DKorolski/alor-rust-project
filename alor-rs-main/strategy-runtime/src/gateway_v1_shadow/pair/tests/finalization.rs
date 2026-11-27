//! G2: a sealed EOD prefix is not a clean day until Finalize checks its view.
use super::*;

fn pending_eod(symbol: &str) -> Fixture {
    let mut x = Fixture::new(symbol);
    x.freeze("2026-11-26");
    for n in 0..101 {
        x.bar("2026-11-26", n, true);
    }
    let day = x.driver.state.active.as_ref().unwrap();
    assert_eq!(day.next_slot, DAY_BARS);
    assert!(day.proof_known && day.quality == SessionQuality::Active);
    assert!(day
        .sessions
        .as_ref()
        .unwrap()
        .iter()
        .all(|s| s.complete().is_ok()));
    assert!(x.driver.summaries().is_empty());
    x
}

fn committed(x: &Fixture) -> Vec<PublishedOutput> {
    (1..=x.driver.status().committed_transactions)
        .map(|n| x.driver.committed_output(n).unwrap())
        .collect()
}

#[test]
fn finalize_after_restart_checks_durable_audits_even_when_source_is_paused() {
    for symbol in ["USDRUBF", "IMOEXF"] {
        for (field, value, before_cutoff, paused, blocked) in [
            ("h", 103., true, false, true),
            ("h", 103., true, true, true),
            ("c", 100.25, true, false, true),
            ("o", 100.25, true, false, false),
            ("v", 900., true, false, false),
            ("h", 103., false, false, false),
        ] {
            let mut x = pending_eod(symbol);
            let traces = x.driver.state.active.as_ref().unwrap().traces().unwrap();
            let prefix = committed(&x);
            // The broker/source knew this revision earlier; this collector only
            // learns it on its first poll after the next-day process restart.
            f::set_clock(f::ts(
                "2026-11-26",
                if before_cutoff {
                    "06:50:00"
                } else {
                    "07:00:01"
                },
            ));
            let audit = f::audit(&x.plan.reader, &x.rows[201], field, value);
            f::set_clock(f::ts("2026-11-27", "06:40:00"));
            x = x.reopen();
            assert_eq!(committed(&x), prefix);
            x.audits.push(audit);
            let mut snapshot = x.snapshot();
            if paused {
                f::edit(snapshot.health.as_mut().unwrap(), |v| {
                    v["payload"]["ws_connected"] = json!(false)
                });
            }
            x.reader.accept(snapshot).unwrap();
            let cache = x.reader.pair_cache().unwrap();
            assert_eq!(
                x.reader.pair_read(&cache, f::clock()).unwrap().is_none(),
                paused
            );
            x.driver.tick(&mut x.reader).unwrap();
            let summary = x.driver.summaries()[&f::date("2026-11-26")].clone();
            assert_eq!(
                summary.economic_comparison_eligible, !blocked,
                "{symbol} field={field} pre_cutoff={before_cutoff} paused={paused}"
            );
            assert_eq!(summary.traces, traces);
            if blocked {
                assert_eq!(
                    summary.quality,
                    SessionQuality::Incomplete {
                        reason: "late_selected_context_revision".into(),
                        label: None,
                    }
                );
            } else {
                assert_eq!(summary.quality, SessionQuality::Clean);
            }
            for (n, old) in prefix.iter().enumerate() {
                assert_eq!(x.driver.committed_output(n as u64 + 1).unwrap(), *old);
            }
            let finalized = committed(&x);
            assert_eq!(finalized.len(), prefix.len() + 1);
            assert!(finalized.last().unwrap().output.records.is_empty());
            x = x.reopen();
            assert_eq!(x.driver.summaries()[&f::date("2026-11-26")], summary);
            assert_eq!(committed(&x), finalized);
            assert!(!x.driver.status().order_emission_allowed);
        }
    }
}

#[test]
fn audit_discovered_after_committed_finalize_does_not_rewrite_old_summary() {
    for symbol in ["USDRUBF", "IMOEXF"] {
        let mut x = pending_eod(symbol);
        x.close("2026-11-26");
        let summary = x.driver.summaries()[&f::date("2026-11-26")].clone();
        assert_eq!(summary.quality, SessionQuality::Clean);
        let prefix = committed(&x);
        f::set_clock(f::ts("2026-11-26", "06:50:00"));
        let audit = f::audit(&x.plan.reader, &x.rows[201], "h", 103.);
        f::set_clock(f::ts("2026-11-27", "06:40:00"));
        x.audits.push(audit);
        x.reader.accept(x.snapshot()).unwrap();
        x.driver.tick(&mut x.reader).unwrap();
        assert_eq!(x.driver.summaries()[&f::date("2026-11-26")], summary);
        assert_eq!(committed(&x), prefix);
        x = x.reopen();
        assert_eq!(x.driver.summaries()[&f::date("2026-11-26")], summary);
        assert_eq!(committed(&x), prefix);
    }
}
