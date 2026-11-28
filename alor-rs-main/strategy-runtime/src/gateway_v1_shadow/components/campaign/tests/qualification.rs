//! Owned Redis/native worker qualification, not real broker/PIT/soak evidence.
use super::*;
use crate::gateway_v1_shadow::RecoveryScope;
use crate::shadow_component_reaction::{BoGate, Engine};
use crate::{BarEvent, DataOrigin};
use std::{
    io::Write,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server {
    child: Child,
    root: PathBuf,
    socket: PathBuf,
}
impl Server {
    fn start(root: &Path) -> Self {
        fs::create_dir(root).unwrap();
        let socket = root.join("redis.sock");
        let child = Self::spawn(root, &socket);
        Self {
            child,
            root: root.into(),
            socket,
        }
    }
    fn spawn(root: &Path, socket: &Path) -> Child {
        Command::new(std::env::var("REDIS_SERVER_BINARY").expect("explicit owned Redis binary"))
            .args([
                "--port",
                "0",
                "--save",
                "",
                "--appendonly",
                "yes",
                "--appendfsync",
                "always",
                "--maxmemory",
                "96mb",
                "--maxmemory-policy",
                "noeviction",
                "--unixsocket",
            ])
            .arg(socket)
            .args(["--unixsocketperm", "700", "--dir"])
            .arg(root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }
    fn client(&self, reader: bool) -> redis::Client {
        redis::Client::open(redis::ConnectionInfo {
            addr: redis::ConnectionAddr::Unix(self.socket.clone()),
            redis: redis::RedisConnectionInfo {
                db: 0,
                username: reader.then(|| "v1reader".into()),
                password: reader.then(|| "synthetic-reader-only".into()),
            },
        })
        .unwrap()
    }
    async fn admin(&self) -> redis::aio::MultiplexedConnection {
        for _ in 0..1500 {
            if let Ok(mut c) = self.client(false).get_multiplexed_async_connection().await {
                // A connected socket does not prove that AOF loading has finished.
                if redis::cmd("PING")
                    .query_async::<_, String>(&mut c)
                    .await
                    .is_ok_and(|v| v == "PONG")
                {
                    return c;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("owned Redis did not start");
    }
    async fn restart(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
        let _ = fs::remove_file(&self.socket);
        // Keep this owned fault longer than the normal worker's five-second poll.
        tokio::time::sleep(Duration::from_secs(7)).await;
        self.child = Self::spawn(&self.root, &self.socket);
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn native_plan() -> Plan {
    let mut p = plan();
    p.first_session = f::date("2026-10-29");
    p.last_session = f::date("2026-11-27");
    p.reader.first_prospective_session = p.first_session;
    p.reader.first_label_utc = f::ts("2026-10-23", "07:00:00");
    p.reader.binding.terminal.first_live_session = p.first_session;
    p.reader.generation = "fixture-imo-campaign-native-r1".into();
    p.reader.binding.publisher = "gateway_v1.fixture.imo_campaign_native_r1".into();
    p.reader.binding.command_consumer_group = format!("{}.consumer", p.reader.binding.publisher);
    p.reader.binding.coverage.recovery_scope = RecoveryScope::CurrentSession;
    p.reader
        .binding
        .terminal
        .symbols
        .get_mut("IMOEXF")
        .unwrap()
        .overrides = BTreeMap::from([(f::date("2026-11-28"), None), (f::date("2026-11-29"), None)]);
    p.reader.binding.coverage.overrides = BTreeMap::from([
        (f::date("2026-11-28"), vec![]),
        (f::date("2026-11-29"), vec![]),
    ]);
    p.max_clean_sessions = 20;
    p.max_session_attempts = 22;
    if std::env::var_os("IMO_CAMPAIGN_QUAL_SMALL").is_some() {
        p.last_session = f::date("2026-11-04");
        p.max_clean_sessions = 3;
        p.max_session_attempts = 5;
    }
    let mut def: Definition = serde_json::from_value(reference()["definition"].clone()).unwrap();
    def.first_date = f::date("2026-10-23");
    def.last_date = p.last_session;
    def.calendar_version = "synthetic-native-campaign-r1-not-MOEX-calendar".into();
    def.sessions.clear();
    let mut day = def.first_date;
    while day <= def.last_date {
        let weekend = day.weekday().num_days_from_monday() >= 5;
        def.sessions.push(CalendarSession {
            date: day,
            exchange_trade_date: None,
            kind: if weekend {
                SessionKind::Dsvd
            } else {
                SessionKind::Regular
            },
            context_open_minute: Some(if weekend { 590 } else { 420 }),
            close_minute: Some(if weekend { 1140 } else { 1430 }),
            main_open_minute: Some(600),
            main_close_minute: Some(1140),
            breaks: vec![],
            note: "synthetic qualification date, zero real soak credit".into(),
        });
        day = day.succ_opt().unwrap();
    }
    let raw = serde_json::to_string(&def).unwrap();
    p.calendar_json = raw.clone();
    p.calendar_pin = ArtifactPin {
        artifact_sha256: crate::gateway_v1_shadow::bytes_hash(raw.as_bytes()),
        reference_sha256: def.reference_sha256,
        calendar_version: def.calendar_version,
        symbol: def.symbol,
        first_date: def.first_date,
        last_date: def.last_date,
    };
    p.validate().unwrap();
    p
}
fn native_grant(p: &Plan) -> Admission {
    Admission {
        issued_at_utc: p
            .first_session
            .and_hms_opt(6, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp()
            - 10800,
        ..admission(p)
    }
}
async fn acl(admin: &mut redis::aio::MultiplexedConnection, p: &Plan) {
    let b = &p.reader.binding;
    let bars = b.bars_key();
    let mut cmd = redis::cmd("ACL");
    cmd.arg("SETUSER")
        .arg("v1reader")
        .arg("reset")
        .arg("on")
        .arg(">synthetic-reader-only");
    for key in [
        format!("{}.canary_identity", b.publisher),
        format!("{}.terminal_identity", b.publisher),
        format!("{}.coverage_identity", b.publisher),
        bars.clone(),
        format!("{bars}.audit"),
        format!("{bars}.audit_seen"),
        format!("{bars}.terminal_outcomes"),
        format!("{bars}.terminal_seen"),
        b.health_key(),
    ] {
        cmd.arg(format!("~{key}"));
    }
    let _: String = cmd
        .arg(&[
            "+ping",
            "+get",
            "+xrange",
            "+xrevrange",
            "+smembers",
            "+multi",
            "+exec",
            "+client|setinfo",
        ])
        .query_async(admin)
        .await
        .unwrap();
}
async fn initialize(admin: &mut redis::aio::MultiplexedConnection, p: &Plan) {
    let s = f::snapshot(&p.reader, vec![]);
    let b = &p.reader.binding;
    for (key, value) in [
        (
            format!("{}.canary_identity", b.publisher),
            s.canary_identity,
        ),
        (
            format!("{}.terminal_identity", b.publisher),
            s.terminal_identity,
        ),
        (
            format!("{}.coverage_identity", b.publisher),
            s.coverage_identity,
        ),
    ] {
        let _: String = redis::cmd("SET")
            .arg(key)
            .arg(value)
            .query_async(admin)
            .await
            .unwrap();
    }
    acl(admin, p).await;
}
async fn append(admin: &mut redis::aio::MultiplexedConnection, key: &str, row: &StreamRow) {
    let mut cmd = redis::cmd("XADD");
    cmd.arg(key).arg(&row.id).arg("payload").arg(&row.payload);
    if let Some(sha) = &row.sha256 {
        cmd.arg("sha256").arg(sha);
    }
    let _: String = cmd.query_async(admin).await.unwrap();
}
async fn heartbeat(admin: &mut redis::aio::MultiplexedConnection, p: &Plan) {
    let mut row = f::snapshot(&p.reader, vec![]).health.unwrap();
    row.id = "*".into();
    append(admin, &p.reader.binding.health_key(), &row).await;
    let _: i64 = redis::cmd("XTRIM")
        .arg(p.reader.binding.health_key())
        .arg("MAXLEN")
        .arg(256)
        .query_async(admin)
        .await
        .unwrap();
}
async fn terminal(admin: &mut redis::aio::MultiplexedConnection, p: &Plan, row: &StreamRow) {
    let mut fact = f::outcome(&p.reader, row, "TIMELY", clock());
    fact.id = "*".into();
    append(
        admin,
        &format!("{}.terminal_outcomes", p.reader.binding.bars_key()),
        &fact,
    )
    .await;
    let _: i64 = redis::cmd("SADD")
        .arg(format!("{}.terminal_seen", p.reader.binding.bars_key()))
        .arg(fact.sha256.unwrap())
        .query_async(admin)
        .await
        .unwrap();
}
async fn audit_row(admin: &mut redis::aio::MultiplexedConnection, p: &Plan, row: &StreamRow) {
    let id =
        crate::gateway_v1_shadow::contract::audit_hash(&p.reader.binding, row, clock()).unwrap();
    let mut row = row.clone();
    row.id = "*".into();
    append(
        admin,
        &format!("{}.audit", p.reader.binding.bars_key()),
        &row,
    )
    .await;
    let _: i64 = redis::cmd("SADD")
        .arg(format!("{}.audit_seen", p.reader.binding.bars_key()))
        .arg(id)
        .query_async(admin)
        .await
        .unwrap();
}
fn save(root: &Path, name: &str, value: &impl Serialize) {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(root.join(name))
        .unwrap();
    serde_json::to_writer(&mut file, value).unwrap();
    file.write_all(b"\n").unwrap();
    file.sync_all().unwrap();
}
fn plain_bar(row: &StreamRow) -> BarEvent {
    let v: Value = serde_json::from_str(&row.payload).unwrap();
    let p = &v["payload"];
    BarEvent {
        symbol: "IMOEXF".into(),
        close_time_utc: p["close_time_utc"].as_i64().unwrap(),
        o: p["o"].as_f64().unwrap(),
        h: p["h"].as_f64().unwrap(),
        l: p["l"].as_f64().unwrap(),
        close: p["c"].as_f64().unwrap(),
        v: p["v"].as_f64().unwrap(),
        origin: DataOrigin::Replay,
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "explicit owned Linux Redis campaign; NEW IMO_CAMPAIGN_QUAL_ROOT; no broker/service Redis"]
async fn imo_component_campaign_native_owned_redis() {
    assert!(std::env::var_os("REDIS_URL").is_none());
    assert!(std::env::var_os("ALOR_REFRESH_TOKEN").is_none());
    let root = PathBuf::from(
        std::env::var("IMO_CAMPAIGN_QUAL_ROOT").expect("NEW owned qualification root required"),
    );
    assert!(
        root.is_absolute()
            && root.parent().unwrap().canonicalize().unwrap() == root.parent().unwrap()
    );
    assert!(root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .contains("qualification"));
    fs::create_dir(&root).unwrap();
    let p = native_plan();
    let cal = p.validate().unwrap();
    f::set_clock(p.cutoff(&cal, p.first_session) - 2400);
    let mut server = Server::start(&root.join("redis"));
    let mut admin = server.admin().await;
    initialize(&mut admin, &p).await;
    let mut reader = server
        .client(true)
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    for command in [
        {
            let mut c = redis::cmd("XADD");
            c.arg(p.reader.binding.bars_key())
                .arg("*")
                .arg("payload")
                .arg("forbidden");
            c
        },
        {
            let mut c = redis::cmd("XADD");
            c.arg(format!("{}.commands", p.reader.binding.publisher))
                .arg("*")
                .arg("payload")
                .arg("forbidden");
            c
        },
        {
            let mut c = redis::cmd("EVAL");
            c.arg("return 1").arg(0);
            c
        },
        {
            let mut c = redis::cmd("GET");
            c.arg("production.unrelated");
            c
        },
        {
            let mut c = redis::cmd("XTRIM");
            c.arg(p.reader.binding.bars_key()).arg("MAXLEN").arg(0);
            c
        },
    ] {
        let result: redis::RedisResult<redis::Value> = command.query_async(&mut reader).await;
        assert!(result.unwrap_err().to_string().contains("NOPERM"));
    }
    let mut worker =
        Worker::create_with_clock(&root.join("worker"), p.clone(), native_grant(&p), clock)
            .unwrap();
    let mut raw_rows = vec![];
    let mut day = cal.horizon().0;
    while day < p.first_session {
        for label in cal.expected_labels_utc(day) {
            raw_rows.push(f::row(&p.reader, label, "history"));
        }
        if day != cal.horizon().0 {
            let weekend = day.weekday().num_days_from_monday() >= 5;
            let label = day
                .and_hms_opt(
                    if weekend { 9 } else { 6 },
                    if weekend { 40 } else { 50 },
                    0,
                )
                .unwrap()
                .and_utc()
                .timestamp()
                - 10800;
            raw_rows.push(f::row(&p.reader, label, "history"));
        }
        day = day.succ_opt().unwrap();
    }
    raw_rows.sort_by_key(|r| r.id.split('-').next().unwrap().parse::<u64>().unwrap());
    for row in &raw_rows {
        append(&mut admin, &p.reader.binding.bars_key(), row).await;
    }
    let original = raw_rows
        .iter()
        .find(|r| r.id == format!("{}-0", f::ts("2026-10-28", "08:00:00") * 1000))
        .unwrap();
    for n in 0..268 {
        let row = f::audit(&p.reader, original, "v", 100. + f64::from(n));
        audit_row(&mut admin, &p, &row).await;
    }
    heartbeat(&mut admin, &p).await;
    assert!(worker.poll(&mut reader).await.unwrap());
    worker.tick().unwrap();
    let mut traces = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(root.join("paired-state-traces.jsonl"))
        .unwrap();
    let mut timings = vec![];
    let mut restarts = vec![];
    let mut model_day = 0usize;
    let mut regular_base = 101.0;
    let data = reference();
    while day <= p.last_session {
        let regular = cal.session(day).kind == SessionKind::Regular;
        let cutoff = cal.bounds_utc(day).unwrap().0;
        f::set_clock(cutoff);
        heartbeat(&mut admin, &p).await;
        if regular && model_day == 0 {
            f::set_clock(cutoff + 601);
            heartbeat(&mut admin, &p).await;
        }
        assert!(worker.poll(&mut reader).await.unwrap());
        worker.tick().unwrap();
        let contexts = worker.qualification_contexts();
        let mut controls = contexts.as_ref().map(|c| {
            [
                Engine::new(c[0].clone(), BoGate::Off).unwrap(),
                Engine::new(c[1].clone(), BoGate::Off).unwrap(),
                Engine::new(
                    c[2].clone(),
                    BoGate::observed(&c[2], false, "f".repeat(64)).unwrap(),
                )
                .unwrap(),
            ]
        });
        let early = day
            .and_hms_opt(
                if regular { 6 } else { 9 },
                if regular { 50 } else { 40 },
                0,
            )
            .unwrap()
            .and_utc()
            .timestamp()
            - 10800;
        if model_day != 0 || !regular {
            f::set_clock(cutoff + 10);
            let service = f::row(&p.reader, early, "live");
            append(&mut admin, &p.reader.binding.bars_key(), &service).await;
            raw_rows.push(service);
            heartbeat(&mut admin, &p).await;
            assert!(worker.poll(&mut reader).await.unwrap());
            worker.tick().unwrap();
        }
        for (n, label) in cal.expected_labels_utc(day).into_iter().enumerate() {
            f::set_clock(label + 610);
            let row = if regular {
                let mut values = data["series"]["rounds"][n].as_array().unwrap().clone();
                values[0] = json!(label);
                for value in &mut values[1..=4] {
                    *value = json!(regular_base + (value.as_f64().unwrap() - 100.0) * 0.4);
                }
                priced(&p, &values, "live", None)
            } else {
                f::row(&p.reader, label, "live")
            };
            append(&mut admin, &p.reader.binding.bars_key(), &row).await;
            raw_rows.push(row.clone());
            if label == cal.bounds_utc(day).unwrap().1 - 600 {
                terminal(&mut admin, &p, &row).await;
            }
            heartbeat(&mut admin, &p).await;
            if regular && model_day == 1 && n == 40 {
                continue;
            }
            let before = worker.status();
            let started = Instant::now();
            assert!(worker.poll(&mut reader).await.unwrap());
            let read_ns = started.elapsed().as_nanos();
            worker.tick().unwrap();
            let total = started.elapsed().as_nanos();
            let after = worker.status();
            if regular {
                timings.push(json!({"poll_commit_tick_ns":total,"poll_ns":read_ns,"model_tick_ns":total-read_ns,
                "accepted_bars":worker.input_status().accepted_bars,"model_day":model_day,
                "active_model":after.observed_model_bars>before.observed_model_bars||after.price_common_clean_sessions>before.price_common_clean_sessions}));
            }
            if let Some(controls) = &mut controls {
                if model_day != 1 || n < 40 {
                    for e in controls.iter_mut() {
                        e.observe(plain_bar(&row), clock()).unwrap();
                    }
                }
                for index in before.sealed_transactions + 1..=after.sealed_transactions {
                    let out = worker.committed_output(index).unwrap();
                    if let Some(core) = &out.output.core {
                        if let (Some(actual), true) = (&core.states, out.records_eligible) {
                            let expected = [
                                serde_json::to_value(controls[0].state()).unwrap(),
                                serde_json::to_value(controls[1].state()).unwrap(),
                                serde_json::to_value(controls[2].state()).unwrap(),
                            ];
                            assert_eq!(actual, &expected);
                            writeln!(traces,"{}",json!({"date":day,"label":label,"outbox_id":out.output.outbox_id,
                            "actual":core.states,"expected":expected,"frozen_sha256":hash(contexts.as_ref().unwrap()).unwrap(),
                            "final_clean_day_required":true})).unwrap();
                        }
                    }
                }
            }
            if regular && model_day >= 2 && n == 30 && model_day % 5 == 2 {
                let count = worker.status().sealed_transactions;
                let old = worker.committed_output(count).unwrap();
                drop(worker);
                let started = Instant::now();
                worker = Worker::open_with_clock(
                    &root.join("worker"),
                    p.clone(),
                    native_grant(&p),
                    clock,
                )
                .unwrap();
                restarts.push(json!({"model_day":model_day,"elapsed_seconds":started.elapsed().as_secs_f64(),"same_sealed_tail":worker.committed_output(count).unwrap()==old}));
                assert_eq!(worker.committed_output(count).unwrap(), old);
            }
        }
        if regular {
            model_day += 1;
            regular_base -= 1.2;
        }
        day = day.succ_opt().unwrap();
    }
    traces.sync_all().unwrap();
    assert_eq!(
        worker.status().price_common_clean_sessions,
        usize::from(p.max_clean_sessions)
    );
    assert_eq!(
        worker.status().session_attempts,
        usize::from(p.max_session_attempts)
    );
    assert_eq!(worker.status().oi_common_clean_sessions, 0);
    let before = worker.summaries();
    let now = clock();
    f::set_clock(f::ts("2026-11-04", "06:59:59"));
    let original = raw_rows
        .iter()
        .find(|r| r.id == format!("{}-0", f::ts("2026-11-03", "08:00:00") * 1000))
        .unwrap();
    let revision = f::audit(&p.reader, original, "h", 111.);
    f::set_clock(now);
    audit_row(&mut admin, &p, &revision).await;
    heartbeat(&mut admin, &p).await;
    worker.poll(&mut reader).await.unwrap();
    worker.tick().unwrap();
    assert_eq!(worker.summaries(), before);
    assert!(!worker.analytical_flags().is_empty());
    let count = worker.input_status().accepted_bars;
    if std::env::var_os("IMO_CAMPAIGN_QUAL_SMALL").is_none() {
        assert!((3200..4096).contains(&count));
    }
    save(&root, "plan.json", &p);
    save(&root, "admission-fixture-only.json", &native_grant(&p));
    save(&root, "model-passports.json", &p.model_passports().unwrap());
    save(&root, "summaries.json", &before);
    save(&root, "analytical-flags.json", &worker.analytical_flags());
    save(&root, "active-timings.json", &timings);
    save(&root, "mid-session-restarts.json", &restarts);
    save(&root, "prepared-status.json", &worker.status());
    let last = worker.status().sealed_transactions;
    let outbox = worker.committed_output(last).unwrap();
    drop(worker);
    f::set_clock(Utc::now().timestamp());
    heartbeat(&mut admin, &p).await;
    save(
        &root,
        "PREPARED.json",
        &json!({"accepted_bars":count,"model_attempts":p.max_session_attempts,"price_common_clean":p.max_clean_sessions,
        "real_soak_sessions":0,"worker_root":"worker","socket":"redis/redis.sock","order_emission_allowed":false,
        "small_fixture":std::env::var_os("IMO_CAMPAIGN_QUAL_SMALL").is_some(),
        "last_output":outbox,"source":"synthetic V1 wire fixture; gateway unchanged","native_ready_for_release_resume":true}),
    );
    if std::env::var_os("IMO_CAMPAIGN_QUAL_SERVE").is_none() {
        return;
    }
    let mut serial = 0u64;
    loop {
        f::set_clock(Utc::now().timestamp());
        if let Ok(raw) = fs::read(root.join("CONTROL.json")) {
            let v: Value = serde_json::from_slice(&raw).unwrap();
            let next = v["serial"].as_u64().unwrap();
            if next > serial {
                serial = next;
                match v["action"].as_str().unwrap() {
                    "stop" => break,
                    "redis_restart" => {
                        server.restart().await;
                        admin = server.admin().await;
                        acl(&mut admin, &p).await;
                        save(
                            &root,
                            &format!("redis-restarted-{serial}.json"),
                            &json!({"at_utc":clock(),"prefix_kept":true}),
                        );
                    }
                    _ => panic!("unknown owned fixture control"),
                }
            }
        }
        heartbeat(&mut admin, &p).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
