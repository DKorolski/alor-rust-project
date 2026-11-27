use super::*;
use crate::{
    models::DataOrigin,
    transport::{EventSink, StreamNames, StreamTrimLimits, TransportConfig},
};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};

#[tokio::test]
#[ignore = "explicit owned Redis only"]
async fn owned_redis_complete_canary_acl_runs_real_io_but_denies_command_production() {
    let r = OwnedRedis::start().await;
    let mut root = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let prefix = "gateway_v1.fixture";
    let event_keys = [
        "bars",
        "orders",
        "trades",
        "positions",
        "snapshots",
        "acks",
        "health",
        "dlq",
        "bars.audit",
        "bars.terminal_outcomes",
    ];
    let xadd = format!(
        "(+xadd {})",
        event_keys
            .iter()
            .map(|key| format!("~{prefix}.{key}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let _:()=redis::cmd("ACL").arg("SETUSER").arg("gwv1").arg("reset").arg("on").arg(">owned-test")
        .arg("~gateway_v1.fixture.*").arg("+@connection").arg("+eval").arg("+evalsha").arg("+script|load")
        .arg("+get").arg("+exists").arg("+type").arg("+dbsize").arg("+xlen").arg("+xrange").arg("+xrevrange")
        .arg("+xinfo").arg("+smembers").arg("+scard").arg("+sismember")
        .arg("(+set ~gateway_v1.fixture.canary_identity ~gateway_v1.fixture.terminal_identity ~gateway_v1.fixture.coverage_identity ~gateway_v1.fixture.writer_lock_identity)")
        .arg(xadd).arg("(+sadd ~gateway_v1.fixture.bars.audit_seen ~gateway_v1.fixture.bars.terminal_seen)")
        .arg("(+xgroup +xreadgroup +xack +xautoclaim ~gateway_v1.fixture.commands)")
        .query_async(&mut root).await.unwrap();
    let mut cfg = r.sink.config.clone();
    cfg.redis_url.push_str("?user=gwv1&pass=owned-test");
    let sink = RedisEventSink::new(cfg.clone()).unwrap();
    sink.qualify_gateway_v1_canary().await.unwrap();
    sink.pin_gateway_v1_policy(&policy(), &"a".repeat(64))
        .await
        .unwrap();
    let coverage: crate::gateway_v1::CoveragePolicy = serde_json::from_value(
        serde_json::json!({"weekday":[{"start":"07:00:00","end":"23:50:00"}]}),
    )
    .unwrap();
    sink.pin_gateway_v1_coverage(&coverage).await.unwrap();
    sink.pin_gateway_v1_writer_lock(std::path::Path::new("/owned/fixture.lock"))
        .await
        .unwrap();
    assert!(
        sink.pin_gateway_v1_writer_lock(std::path::Path::new("/owned/other.lock"))
            .await
            .is_err()
    );
    sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    sink.record_terminal_outcome(terminal_fact(crate::gateway_v1::outcome::Status::Timely))
        .await
        .unwrap();
    let mut changed = bar();
    changed.c = 82.30;
    sink.audit_bar_observation(changed, bar().close_time_utc + 601, 1)
        .await
        .unwrap();
    assert_eq!(sink.gateway_v1_audit_rows().await.unwrap(), 1);
    assert_eq!(sink.terminal_outcomes().await.unwrap().len(), 1);
    let mut conn = sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    for key in [
        "orders",
        "trades",
        "positions",
        "snapshots",
        "acks",
        "health",
        "dlq",
    ] {
        let _: String = redis::cmd("XADD")
            .arg(format!("{prefix}.{key}"))
            .arg("*")
            .arg("payload")
            .arg("owned-fixture")
            .query_async(&mut conn)
            .await
            .unwrap();
    }
    let mut source = crate::transport_redis::RedisCommandSource::new(cfg).unwrap();
    assert!(
        crate::transport::CommandSource::next_command(&mut source)
            .await
            .unwrap()
            .is_none()
    );
    let denied: redis::RedisResult<String> = redis::cmd("XADD")
        .arg(&sink.config.streams.commands)
        .arg("*")
        .arg("payload")
        .arg("forbidden")
        .query_async(&mut conn)
        .await;
    assert!(denied.is_err());
    let denied: redis::RedisResult<String> = redis::cmd("SET")
        .arg(&sink.config.streams.commands)
        .arg("forbidden")
        .query_async(&mut conn)
        .await;
    assert!(denied.is_err());
    let denied: redis::RedisResult<String> =
        redis::Script::new("return redis.call('XADD',KEYS[1],'*','payload','forbidden')")
            .key(&sink.config.streams.commands)
            .invoke_async(&mut conn)
            .await;
    assert!(denied.is_err());
}

fn terminal_fact(
    status: crate::gateway_v1::outcome::Status,
) -> crate::gateway_v1::outcome::Outcome {
    use crate::gateway_v1::{
        Provenance, Receipt, RecoveryEvidence, SubscriptionIdentity, outcome::*,
    };
    let label = bar().close_time_utc;
    Outcome {
        version: "gateway_v1_terminal_outcome_r1".into(),
        source: "gateway_v1.fixture".into(),
        symbol: "USDRUBF".into(),
        session_date: crate::gateway_v1::local_date(label).unwrap(),
        label,
        canonical_id: Some(format!("{}-0", label * 1000)),
        canonical_sha256: Some(canonical_hash(&bar(), &proof()).unwrap()),
        canonical_observed: true,
        receipt: serde_json::to_value(Receipt {
            subscription: SubscriptionIdentity {
                generation: 1,
                epoch: 1,
                guid: "fixture".into(),
                symbol: "USDRUBF".into(),
                started_at_utc: label - 1200,
                from_ts: label - 1200,
                history_origin: DataOrigin::HistoryGap,
            },
            sequence: 1,
            received_at_utc: label + 601,
            provenance: Provenance::Forward,
            is_bar: true,
        })
        .unwrap(),
        cutoff_utc: Some(label + 610),
        confirmation_observed_at_utc: Some(label + 612),
        observed_at_utc: label + 612,
        deadline_utc: label + 690,
        recovery: Some(RecoveryEvidence {
            epoch: 1,
            generation: 1,
            acked: true,
            md_recovery_complete: true,
            publication_queue_drained: true,
            required_from_utc: label,
            required_through_utc: label,
            producer_sequence: 1,
            ..Default::default()
        }),
        status,
        reason: "owned_terminal_fact".into(),
    }
}

#[tokio::test]
#[ignore = "explicit owned Redis only"]
async fn owned_redis_terminal_facts_survive_restart_bind_canonical_and_deduplicate() {
    use crate::gateway_v1::outcome::Status;
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let fact = terminal_fact(Status::Timely);
    r.sink.record_terminal_outcome(fact.clone()).await.unwrap();
    r.sink.record_terminal_outcome(fact).await.unwrap();
    let restarted = RedisEventSink::new(r.sink.config.clone()).unwrap();
    let facts = restarted.terminal_outcomes().await.unwrap();
    assert_eq!(facts.len(), 1);
    assert_eq!(facts[0].status, Status::Timely);
    let mut corrupt = terminal_fact(Status::Timely);
    corrupt.canonical_sha256 = Some("a".repeat(64));
    assert!(restarted.record_terminal_outcome(corrupt).await.is_err());
}

#[tokio::test]
#[ignore = "explicit owned Redis only"]
async fn owned_redis_terminal_index_loss_is_not_silently_repaired() {
    use crate::gateway_v1::outcome::Status;
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    r.sink
        .record_terminal_outcome(terminal_fact(Status::Timely))
        .await
        .unwrap();
    let mut conn = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: i64 = redis::cmd("DEL")
        .arg(format!("{}.terminal_seen", r.sink.config.streams.bars))
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!(r.sink.terminal_outcomes().await.is_err());
    assert!(
        r.sink
            .record_terminal_outcome(terminal_fact(Status::Timely))
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "explicit owned Redis only"]
async fn owned_redis_audit_index_loss_is_a_visible_integrity_failure() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let mut changed = bar();
    changed.c = 82.30;
    r.sink
        .audit_bar_observation(changed.clone(), bar().close_time_utc + 600, 1)
        .await
        .unwrap();
    let mut conn = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: i64 = redis::cmd("DEL")
        .arg(format!("{}.audit_seen", r.sink.config.streams.bars))
        .query_async(&mut conn)
        .await
        .unwrap();
    changed.c = 82.31;
    assert!(
        r.sink
            .audit_bar_observation(changed, bar().close_time_utc + 601, 1)
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "explicit owned Redis only"]
async fn owned_redis_coverage_policy_is_pinned_per_cohort() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    let coverage: crate::gateway_v1::CoveragePolicy = serde_json::from_value(
        serde_json::json!({"weekday":[{"start":"07:00:00","end":"23:50:00"}]}),
    )
    .unwrap();
    r.sink.pin_gateway_v1_coverage(&coverage).await.unwrap();
    let mut changed = coverage.clone();
    changed.weekday[0].start = "09:00:00".parse().unwrap();
    assert!(r.sink.pin_gateway_v1_coverage(&changed).await.is_err());
    let mut scoped = coverage.clone();
    scoped.recovery_scope = crate::gateway_v1::RecoveryScope::CurrentSession;
    assert!(r.sink.pin_gateway_v1_coverage(&scoped).await.is_err());
    let fresh = OwnedRedis::start().await;
    fresh.sink.qualify_gateway_v1_canary().await.unwrap();
    fresh.sink.pin_gateway_v1_coverage(&scoped).await.unwrap();
    fresh.sink.pin_gateway_v1_coverage(&scoped).await.unwrap();
    assert!(fresh.sink.pin_gateway_v1_coverage(&coverage).await.is_err());
}

fn config(url: String) -> TransportConfig {
    let prefix = "gateway_v1.fixture";
    TransportConfig {
        redis_url: url,
        source: prefix.into(),
        consumer_group: format!("{prefix}.consumer"),
        consumer_name: "owned-test".into(),
        trim_maxlen: 100,
        trim: StreamTrimLimits::uniform(100),
        block_ms: 10,
        claim_idle_ms: 100,
        streams: StreamNames {
            bars: format!("{prefix}.bars"),
            orders: format!("{prefix}.orders"),
            trades: format!("{prefix}.trades"),
            positions: format!("{prefix}.positions"),
            snapshots: format!("{prefix}.snapshots"),
            commands: format!("{prefix}.commands"),
            acks: format!("{prefix}.acks"),
            health: format!("{prefix}.health"),
            dlq_prefix: format!("{prefix}.dlq"),
        },
    }
}
fn bar() -> BarEvent {
    BarEvent {
        symbol: "USDRUBF".into(),
        close_time_utc: 1795552800,
        o: 82.29,
        h: 82.32,
        l: 82.28,
        c: 82.29,
        v: 398.,
        origin: DataOrigin::Live,
    }
}
fn proof() -> Value {
    serde_json::json!({"kind":"session_boundary_ws","received_at_utc":1795553400})
}

fn policy() -> crate::terminal_bar::TerminalPolicy {
    serde_json::from_value(serde_json::json!({"enabled":true,"first_live_session":"2026-11-25",
        "grace_seconds":10,"max_lateness_seconds":90,"max_heartbeat_age_seconds":45,"max_clock_step_seconds":5,
        "symbols":{"USDRUBF":{"weekday_end":"23:50:00"}}})).unwrap()
}

struct OwnedRedis {
    process: Child,
    _dir: tempfile::TempDir,
    sink: RedisEventSink,
}
impl Drop for OwnedRedis {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
impl OwnedRedis {
    async fn start() -> Self {
        let executable = std::env::var_os("ALOR_TEST_REDIS_SERVER")
            .expect("explicit ALOR_TEST_REDIS_SERVER required");
        let dir = tempfile::Builder::new()
            .prefix("gwv1-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = dir.path().join("redis.sock");
        let process = Command::new(executable)
            .args([
                "--port",
                "0",
                "--save",
                "",
                "--appendonly",
                "no",
                "--unixsocket",
            ])
            .arg(&socket)
            .args(["--unixsocketperm", "700", "--daemonize", "no"])
            .arg("--dir")
            .arg(dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let sink =
            RedisEventSink::new(config(format!("redis+unix://{}", socket.display()))).unwrap();
        let owner = Self {
            process,
            _dir: dir,
            sink,
        };
        for _ in 0..100 {
            if owner
                .sink
                .client
                .get_multiplexed_async_connection()
                .await
                .is_ok()
            {
                return owner;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("owned Unix-socket Redis did not start");
    }
    async fn length(&self) -> u64 {
        redis::cmd("XLEN")
            .arg(&self.sink.config.streams.bars)
            .query_async(
                &mut self
                    .sink
                    .client
                    .get_multiplexed_async_connection()
                    .await
                    .unwrap(),
            )
            .await
            .unwrap()
    }
}

#[test]
fn canary_transport_rejects_live_names_and_unstable_default_publisher() {
    let mut cfg = config("redis://unused.invalid/".into());
    assert!(validate_canary_transport(&cfg).is_ok());
    cfg.streams.commands = "cmd.orders.live".into();
    assert!(validate_canary_transport(&cfg).is_err());
    cfg = config("redis://unused.invalid/".into());
    cfg.source = "gateway-random-process".into();
    assert!(validate_canary_transport(&cfg).is_err());
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_repeated_publication_reconciles_one_terminal_row() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    let id = r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let retry = r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    assert_eq!(id, retry);
    assert_eq!(r.length().await, 1);
    assert_eq!(
        r.sink
            .confirmed_bar_head()
            .await
            .unwrap()
            .unwrap()
            .close_time_utc,
        bar().close_time_utc
    );
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_quote_or_provenance_conflict_is_not_rewritten() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let mut changed = bar();
    changed.c = 82.30;
    assert!(
        r.sink
            .publish_confirmed_bar(changed, proof())
            .await
            .is_err()
    );
    assert!(
        r.sink
            .publish_confirmed_bar(bar(), serde_json::json!({"kind":"forged"}))
            .await
            .is_err()
    );
    assert_eq!(r.length().await, 1);
    assert_eq!(r.sink.confirmed_bar_head().await.unwrap().unwrap().c, 82.29);
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_restart_restores_actual_prefix_and_rejects_another_publisher() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let restarted = RedisEventSink::new(r.sink.config.clone()).unwrap();
    restarted.qualify_gateway_v1_canary().await.unwrap();
    assert_eq!(
        restarted
            .confirmed_bar_head()
            .await
            .unwrap()
            .unwrap()
            .close_time_utc,
        bar().close_time_utc
    );
    let mut other = r.sink.config.clone();
    other.source = "gateway_v1.another".into();
    assert!(
        RedisEventSink::new(other)
            .unwrap()
            .confirmed_bar_head()
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_foreign_database_or_command_history_blocks_canary_start() {
    let r = OwnedRedis::start().await;
    let mut connection = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("SET")
        .arg("unrelated-live-state")
        .arg("retain")
        .query_async(&mut connection)
        .await
        .unwrap();
    assert!(r.sink.qualify_gateway_v1_canary().await.is_err());
    let kept: String = redis::cmd("GET")
        .arg("unrelated-live-state")
        .query_async(&mut connection)
        .await
        .unwrap();
    assert_eq!(kept, "retain");
    drop(r);
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    let _: String = redis::cmd("XADD")
        .arg(&r.sink.config.streams.commands)
        .arg("*")
        .arg("payload")
        .arg("fixture-no-broker-command")
        .query_async(
            &mut r
                .sink
                .client
                .get_multiplexed_async_connection()
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(r.sink.qualify_gateway_v1_canary().await.is_err());
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_standard_bar_envelope_remains_compatible() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    let id = r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    let rows: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
        .arg(&r.sink.config.streams.bars)
        .arg(&id)
        .arg(&id)
        .query_async(
            &mut r
                .sink
                .client
                .get_multiplexed_async_connection()
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    let payload: String = rows.ids[0].get("payload").unwrap();
    let standard: alor_protocol::Envelope<BarEvent> = serde_json::from_str(&payload).unwrap();
    assert_eq!(standard.payload.close_time_utc, bar().close_time_utc);
    assert_eq!(standard.payload.symbol, "USDRUBF");
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_acl_allows_events_but_denies_command_xadd() {
    let r = OwnedRedis::start().await;
    let mut root = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("ACL")
        .arg("SETUSER")
        .arg("candidate")
        .arg("reset")
        .arg("on")
        .arg(">fixture-password")
        .arg("~gateway_v1.fixture.*")
        .arg("+@connection")
        .arg("+eval")
        .arg("+evalsha")
        .arg("+script|load")
        .arg("+get")
        .arg("+set")
        .arg("+dbsize")
        .arg("+xlen")
        .arg("+xrange")
        .arg("+xrevrange")
        .arg("+xgroup")
        .arg("(+xadd ~gateway_v1.fixture.bars ~gateway_v1.fixture.health ~gateway_v1.fixture.acks)")
        .query_async(&mut root)
        .await
        .unwrap();
    let mut user = r
        .sink
        .client
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let _: () = redis::cmd("AUTH")
        .arg("candidate")
        .arg("fixture-password")
        .query_async(&mut user)
        .await
        .unwrap();
    let allowed: redis::RedisResult<String> = redis::cmd("XADD")
        .arg(&r.sink.config.streams.bars)
        .arg("*")
        .arg("payload")
        .arg("fixture")
        .query_async(&mut user)
        .await;
    assert!(allowed.is_ok());
    let denied: redis::RedisResult<String> = redis::cmd("XADD")
        .arg(&r.sink.config.streams.commands)
        .arg("*")
        .arg("payload")
        .arg("fixture")
        .query_async(&mut user)
        .await;
    assert!(denied.is_err());
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_late_correction_is_deduplicated_audit_not_canonical_rewrite() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    r.sink.publish_confirmed_bar(bar(), proof()).await.unwrap();
    assert!(
        !r.sink
            .audit_bar_observation(bar(), 1795553500, 2)
            .await
            .unwrap()
    );
    let mut changed = bar();
    changed.c = 82.30;
    assert!(
        r.sink
            .audit_bar_observation(changed.clone(), 1795553501, 2)
            .await
            .unwrap()
    );
    assert!(
        !r.sink
            .audit_bar_observation(changed, 1795553600, 3)
            .await
            .unwrap()
    );
    assert_eq!(r.length().await, 1);
    assert_eq!(r.sink.confirmed_bar_head().await.unwrap().unwrap().c, 82.29);
    let audit: u64 = redis::cmd("XLEN")
        .arg(format!("{}.audit", r.sink.config.streams.bars))
        .query_async(
            &mut r
                .sink
                .client
                .get_multiplexed_async_connection()
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(audit, 1);
}

#[tokio::test]
#[ignore = "explicit owned Redis executable; no existing server or broker connection"]
async fn owned_redis_artifact_or_calendar_change_requires_a_new_namespace() {
    let r = OwnedRedis::start().await;
    r.sink.qualify_gateway_v1_canary().await.unwrap();
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    r.sink.pin_gateway_v1_policy(&policy(), &a).await.unwrap();
    r.sink.pin_gateway_v1_policy(&policy(), &a).await.unwrap();
    assert!(r.sink.pin_gateway_v1_policy(&policy(), &b).await.is_err());
    let mut changed = policy();
    changed.grace_seconds = 15;
    assert!(r.sink.pin_gateway_v1_policy(&changed, &a).await.is_err());
}
