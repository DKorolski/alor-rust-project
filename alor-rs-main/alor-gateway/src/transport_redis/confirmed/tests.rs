use super::*;
use crate::{
    models::DataOrigin,
    transport::{EventSink, StreamNames, StreamTrimLimits, TransportConfig},
};
use std::{
    process::{Child, Command, Stdio},
    time::Duration,
};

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
