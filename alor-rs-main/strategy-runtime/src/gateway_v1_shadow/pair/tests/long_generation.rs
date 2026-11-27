//! Explicit synthetic retained-generation test, never a source/model soak day.
use super::*;
use std::time::Instant;

fn sizes(root: &Path) -> (u64, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        if ty.is_dir() {
            let (n, b) = sizes(&entry.path());
            files += n;
            bytes += b;
        } else {
            assert!(ty.is_file());
            files += 1;
            bytes += entry.metadata().unwrap().len();
        }
    }
    (files, bytes)
}
fn rss() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        Some(
            fs::read_to_string("/proc/self/status")
                .ok()?
                .lines()
                .filter(|l| l.starts_with("VmHWM:") || l.starts_with("VmRSS:"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::process::Command::new("/bin/ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                format!(
                    "current_rss_kib={}",
                    String::from_utf8_lossy(&o.stdout).trim()
                )
            })
    }
}

#[test]
#[ignore = "explicit 20-session fsync/restart benchmark; requires NEW owned V1_PAIR_BENCH_ROOT, no Redis or broker"]
fn v1_pair_twenty_session_retained_generation() {
    let parent = std::path::PathBuf::from(
        std::env::var_os("V1_PAIR_BENCH_ROOT").expect("owned existing output parent required"),
    );
    assert!(parent.is_absolute() && parent.canonicalize().unwrap() == parent);
    let started = Instant::now();
    for symbol in ["USDRUBF", "IMOEXF"] {
        let case = parent.join(symbol.to_lowercase());
        fs::create_dir(&case).expect("NEW benchmark output required; never reuse a previous run");
        let mut x = Fixture::with_history_at(plan(symbol), &[], &case);
        let mut date = x.plan.first_session;
        let mut last_close = 101.;
        let mut restores = vec![];
        let mut max_tick_ms = 0;
        let mut trades = [0_u64; 2];
        let mut checkpoints = 0;
        while x.driver.status().clean_sessions < 20 {
            let day = date.to_string();
            if x.plan.trading(date) {
                x.freeze(&day);
                let states = x.driver.states().unwrap().unwrap();
                let base = states[0]["frozen"]["previous"]["close"].as_f64().unwrap();
                for n in 0..101 {
                    let at = Instant::now();
                    x.priced_bar(&day, n, true, base);
                    max_tick_ms = max_tick_ms.max(at.elapsed().as_millis());
                    if n == 1 && x.driver.status().clean_sessions == 9 {
                        let states = x.driver.states().unwrap();
                        let at = Instant::now();
                        x = x.reopen();
                        restores.push(json!({"after_clean_sessions":9,"mid_session":true,"milliseconds":at.elapsed().as_millis()}));
                        assert_eq!(x.driver.states().unwrap(), states);
                        x.poll_tick();
                        assert_eq!(x.driver.states().unwrap(), states);
                        checkpoints += 1;
                    }
                }
                last_close = base + 4.;
                x.close(&day);
                println!(
                    "{}",
                    json!({"benchmark_progress":true,"symbol":symbol,"clean_markers":x.driver.status().clean_sessions,"date":date,"wall_ms":started.elapsed().as_millis(),"real_soak_sessions":0})
                );
                let summary = &x.driver.summaries()[&date];
                assert_eq!(summary.quality, SessionQuality::Clean);
                for (arm, trace) in summary.traces.as_ref().unwrap().iter().enumerate() {
                    assert!(
                        trace["model"]["position"].is_null() && trace["model"]["pending"].is_null()
                    );
                    trades[arm] += trace["trades_count"].as_u64().unwrap();
                }
            } else {
                let attempts = x.driver.status().session_attempts;
                let start = x.plan.cutoff(date) + 170 * 60;
                f::set_clock(start + 54 * 600 + 612);
                for n in 0..55 {
                    let mut row = f::row(&x.plan.reader, start + n * 600, "live");
                    f::edit(&mut row, |v| {
                        v["payload"]["o"] = json!(last_close);
                        v["payload"]["h"] = json!(last_close + 2.);
                        v["payload"]["l"] = json!(last_close - 2.);
                        v["payload"]["c"] = json!(last_close);
                    });
                    if n == 54 {
                        x.facts
                            .push(f::outcome(&x.plan.reader, &row, "TIMELY", f::clock() - 1));
                    }
                    x.rows.push(row);
                }
                x.poll_tick();
                assert_eq!(x.driver.status().session_attempts, attempts);
                assert!(x.driver.status().active_session.is_none());
            }
            date = date.succ_opt().unwrap();
        }
        assert!(x.driver.status().completed);
        assert_eq!(x.driver.status().session_attempts, 20);
        assert!(
            trades.iter().all(|&n| n >= 20),
            "benchmark must include actual model trades in both arms"
        );
        let summaries = x.driver.summaries().clone();
        let head = x.driver.status().committed_transactions;
        let outbox = x.driver.committed_output(head).unwrap();
        let collected = x.reader.inputs().unwrap().len();
        let next = x.plan.next(date.pred_opt().unwrap()).unwrap();
        x.priced_bar(&next.to_string(), 0, true, last_close);
        assert_eq!(x.reader.inputs().unwrap().len(), collected + 1);
        assert_eq!(
            x.driver.status().committed_transactions,
            head,
            "model budget completion must not stop raw collection or emit model records"
        );
        let at = Instant::now();
        x = x.reopen();
        let final_restore_ms = at.elapsed().as_millis();
        assert_eq!(x.driver.summaries(), &summaries);
        assert_eq!(x.driver.committed_output(head).unwrap(), outbox);
        assert_eq!(x.driver.status().committed_transactions, head);
        let mut ids = BTreeSet::new();
        for index in 1..=head {
            let output = x.driver.committed_output(index).unwrap();
            assert!(!output.output.order_emission_allowed);
            for record in output.output.records {
                assert!(ids.insert(record.id), "duplicate outbox event/trade ID");
            }
        }
        let (files, bytes) = sizes(x.root.path());
        let report = json!({"symbol":symbol,"worker_version":VERSION,"clock":"synthetic",
            "real_soak_sessions":0,"clean_session_markers":20,"session_attempts":20,
            "trades_by_arm":trades,"unique_record_ids":ids.len(),"mid_session_restarts":checkpoints,
            "restore_samples":restores,"final_restore_ms":final_restore_ms,
            "max_accept_and_tick_ms":max_tick_ms,"timings_include_fixture_snapshot_cost":true,
            "files":files,"bytes":bytes,"rss_observation":rss(),"generation_path":x.root.path(),
            "model_transactions":head,"model_wal_bytes":x.driver.log.bytes(),"seal_wal_bytes":x.driver.seals.bytes(),
            "source_status":x.reader.status(),"order_emission_allowed":false,
            "model_admission_granted":false,"target_performance_acceptance_requires_native_measurement":true});
        fs::write(
            case.join("report.json"),
            serde_json::to_vec_pretty(&report).unwrap(),
        )
        .unwrap();
        println!("{}", report);
        let Fixture {
            root,
            reader,
            driver,
            ..
        } = x;
        drop(driver);
        drop(reader);
        let _ = root.keep(); // Retain owned synthetic evidence; never treated as VPS soak.
    }
    fs::write(parent.join("completed.json"),serde_json::to_vec_pretty(&json!({"wall_ms":started.elapsed().as_millis(),"completed":true,"real_soak_sessions":0,"orders":0})).unwrap()).unwrap();
}
