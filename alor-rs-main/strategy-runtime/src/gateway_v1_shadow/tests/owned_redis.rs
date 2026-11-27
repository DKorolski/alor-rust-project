//! Explicit test against a new local Unix-socket Redis, never a service Redis.
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

use super::*;

pub(crate) struct OwnedRedis {
    child: Child,
    _root: tempfile::TempDir,
    socket: PathBuf,
}
impl Drop for OwnedRedis {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl OwnedRedis {
    pub(crate) fn start() -> Self {
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let socket = root.path().join("redis.sock");
        let child = Command::new(
            std::env::var("REDIS_SERVER_BINARY").unwrap_or_else(|_| "redis-server".into()),
        )
        .args([
            "--port",
            "0",
            "--save",
            "",
            "--appendonly",
            "no",
            "--maxmemory",
            "64mb",
            "--maxmemory-policy",
            "noeviction",
            "--unixsocket",
        ])
        .arg(&socket)
        .args(["--unixsocketperm", "700"])
        .current_dir(root.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
        Self {
            child,
            _root: root,
            socket,
        }
    }
    pub(crate) fn url(&self) -> String {
        format!("unix://{}", self.socket.display())
    }
    pub(crate) fn client(&self, reader: bool) -> redis::Client {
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
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires an owned local redis-server; run explicitly with --ignored"]
async fn read_only_acl_and_native_snapshot_on_owned_redis() {
    let server = OwnedRedis::start();
    let mut admin = None;
    for _ in 0..100 {
        if let Ok(c) = server
            .client(false)
            .get_multiplexed_async_connection()
            .await
        {
            admin = Some(c);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut admin = admin.expect("owned Redis must start");
    let p = plan("USDRUBF");
    set_clock(p.first_label_utc + 610);
    let s = snapshot(&p, vec![row(&p, p.first_label_utc, "live")]);
    let b = &p.binding;
    let bars = b.bars_key();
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
            .query_async(&mut admin)
            .await
            .unwrap();
    }
    let _: String = redis::cmd("XADD")
        .arg(&bars)
        .arg(&s.bars[0].id)
        .arg("payload")
        .arg(&s.bars[0].payload)
        .query_async(&mut admin)
        .await
        .unwrap();
    let _: String = redis::cmd("XADD")
        .arg(b.health_key())
        .arg("*")
        .arg("payload")
        .arg(&s.health.unwrap().payload)
        .query_async(&mut admin)
        .await
        .unwrap();
    let mut acl = redis::cmd("ACL");
    acl.arg("SETUSER")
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
        acl.arg(format!("~{key}"));
    }
    acl.arg(&[
        "+ping",
        "+get",
        "+xrange",
        "+xrevrange",
        "+smembers",
        "+multi",
        "+exec",
        "+client|setinfo",
    ]);
    let _: String = acl.query_async(&mut admin).await.unwrap();
    let mut reader = server
        .client(true)
        .get_multiplexed_async_connection()
        .await
        .unwrap();
    let (_root, mut a) = create(&p);
    assert_eq!(
        redis_source::poll(&mut reader, &mut a).await.unwrap().state,
        SourceState::Ready
    );
    assert_eq!(a.inputs().unwrap().len(), 1);
    redis_source::poll(&mut reader, &mut a).await.unwrap();
    assert_eq!(a.inputs().unwrap().len(), 1);
    for forbidden in [
        {
            let mut c = redis::cmd("XADD");
            c.arg(&bars).arg("*").arg("payload").arg("forbidden");
            c
        },
        {
            let mut c = redis::cmd("XADD");
            c.arg(format!("{}.commands", b.publisher))
                .arg("*")
                .arg("payload")
                .arg("forbidden");
            c
        },
        {
            let mut c = redis::cmd("GET");
            c.arg("production.unrelated");
            c
        },
        {
            let mut c = redis::cmd("EVAL");
            c.arg("return redis.call('SET',KEYS[1],'forbidden')")
                .arg(1)
                .arg(&bars);
            c
        },
        {
            let mut c = redis::cmd("XTRIM");
            c.arg(&bars).arg("MAXLEN").arg(0);
            c
        },
    ] {
        let result: redis::RedisResult<redis::Value> = forbidden.query_async(&mut reader).await;
        assert!(result.unwrap_err().to_string().contains("NOPERM"));
    }
    let count: u64 = redis::cmd("XLEN")
        .arg(&bars)
        .query_async(&mut admin)
        .await
        .unwrap();
    assert_eq!(count, 1);
    // An actual socket loss is a recoverable local PAUSE, not a FAILED ledger.
    let mut server = server;
    server.child.kill().unwrap();
    server.child.wait().unwrap();
    assert!(redis_source::poll(&mut reader, &mut a).await.is_err());
    assert!(matches!(a.status().state, SourceState::Paused(_)));
    assert_eq!(a.inputs().unwrap().len(), 1);
}
