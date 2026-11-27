//! G1 composed gate: native candidate/publication -> owned Redis -> reader -> pair.
//! Synthetic MD and clock, real Redis writes/ACL and durable reader/model journals.
use super::*;
use crate::gateway_v1_shadow::{
    redis_source, tests::owned_redis::OwnedRedis, RecoveryScope, SourceState,
};
use alor_gateway::{
    gateway_v1::{MdEvent, Provenance, Receipt, SubscriptionIdentity},
    models::DataOrigin as NativeOrigin,
    router::GatewayV1Qualification,
    terminal_bar::Clock,
    transport::{StreamNames, StreamTrimLimits, TransportConfig},
};
use redis::aio::MultiplexedConnection;
use std::time::Duration;

fn at(utc: i64) -> Clock {
    f::set_clock(utc);
    Clock {
        utc,
        monotonic_ms: (utc - f::ts("2026-11-20", "00:00:00")) as u64 * 1000,
    }
}
fn priced(symbol: &str, label: i64, base: f64, n: i64) -> Value {
    let price = base
        + match n {
            0 => 0.5,
            1 => 0.6,
            2 => -0.6,
            3 => -0.4,
            4..=17 => 0.,
            _ => 4.,
        };
    json!({"data":{"symbol":symbol,"time":label,"open":price,
        "high":price+0.02,"low":price-0.02,"close":price,"volume":10.}})
}

struct Chain {
    _server: OwnedRedis,
    root: tempfile::TempDir,
    plan: PairPlan,
    transport: TransportConfig,
    source: GatewayV1Qualification,
    identity: SubscriptionIdentity,
    sequence: u64,
    reader: Adapter,
    model: PairDriver,
    connection: MultiplexedConnection,
    admin: MultiplexedConnection,
    // Re-deliver the exact original quotes, not reconstructed envelopes.
    quotes: Vec<Value>,
}
impl Chain {
    async fn new(symbol: &str, scope: RecoveryScope) -> Self {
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
        let mut admin = admin.expect("new owned Redis must start");
        let mut plan = plan(symbol);
        plan.first_session = f::date("2026-11-24");
        plan.max_session_attempts = 25;
        plan.reader.first_label_utc = f::ts("2026-11-20", "07:00:00");
        plan.reader.first_prospective_session = plan.first_session;
        plan.reader.binding.terminal.first_live_session = plan.first_session;
        plan.reader.binding.coverage.recovery_scope = scope;
        let b = &plan.reader.binding;
        let key = |suffix| format!("{}.{suffix}", b.publisher);
        let mut trim = StreamTrimLimits::uniform(64);
        trim.bars = 4096;
        let transport = TransportConfig {
            redis_url: server.url(),
            source: b.publisher.clone(),
            streams: StreamNames {
                bars: b.bars_key(),
                orders: key("orders"),
                trades: key("trades"),
                positions: key("positions"),
                snapshots: key("snapshots"),
                commands: key("commands"),
                acks: key("acks"),
                health: b.health_key(),
                dlq_prefix: key("dlq"),
            },
            consumer_group: b.command_consumer_group.clone(),
            consumer_name: "fixture-publisher-no-consumer".into(),
            trim_maxlen: 4096,
            trim,
            block_ms: 100,
            claim_idle_ms: 1000,
        };
        at(f::ts("2026-11-24", "06:20:00"));
        let source = Self::source(&plan, &transport, 1).await;
        let mut acl = redis::cmd("ACL");
        acl.arg("SETUSER")
            .arg("v1reader")
            .arg("reset")
            .arg("on")
            .arg(">synthetic-reader-only");
        for name in [
            key("canary_identity"),
            key("terminal_identity"),
            key("coverage_identity"),
            b.bars_key(),
            format!("{}.audit", b.bars_key()),
            format!("{}.audit_seen", b.bars_key()),
            format!("{}.terminal_outcomes", b.bars_key()),
            format!("{}.terminal_seen", b.bars_key()),
            b.health_key(),
        ] {
            acl.arg(format!("~{name}"));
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
        let connection = server
            .client(true)
            .get_multiplexed_async_connection()
            .await
            .unwrap();
        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let reader =
            Adapter::create_with_clock(&root.path().join("input"), plan.reader.clone(), f::clock)
                .unwrap();
        let model = PairDriver::create_with_clock(
            &root.path().join("model"),
            plan.clone(),
            admission(&plan),
            f::clock,
        )
        .unwrap();
        let identity = SubscriptionIdentity {
            generation: 1,
            epoch: 1,
            guid: "fixture-sub-1-1".into(),
            symbol: symbol.into(),
            started_at_utc: f::clock(),
            from_ts: plan.reader.first_label_utc,
            history_origin: NativeOrigin::History,
        };
        let mut x = Self {
            _server: server,
            root,
            plan,
            transport,
            source,
            identity,
            sequence: 0,
            reader,
            model,
            connection,
            admin,
            quotes: vec![],
        };
        x.start().await;
        // Real subscribed history ingress; includes both DSVD dates so the legacy
        // control has no unrelated weekend hole in its retained-prefix coverage.
        for day in ["2026-11-20", "2026-11-21", "2026-11-22", "2026-11-23"] {
            let weekend = matches!(day, "2026-11-21" | "2026-11-22");
            let first = f::ts(day, if weekend { "10:00:00" } else { "07:00:00" });
            for n in 0..if weekend { 54 } else { 101 } {
                let price = if day == "2026-11-20" { 99. } else { 101. };
                let quote = json!({"data":{"symbol":symbol,"time":first+n*600,
                    "open":price,"high":102.,"low":98.,"close":price,"volume":10.}});
                x.frame(quote.clone(), f::clock() + 1, Provenance::Bootstrap)
                    .await;
                x.quotes.push(quote);
            }
        }
        x.poll().await;
        assert_eq!(x.reader.status().state, SourceState::Ready);
        assert!(
            x.model.state.stores.is_some(),
            "bootstrap must be ready before D1"
        );
        x
    }
    async fn source(
        plan: &PairPlan,
        transport: &TransportConfig,
        generation: u64,
    ) -> GatewayV1Qualification {
        GatewayV1Qualification::new(
            transport.clone(),
            serde_json::from_value(serde_json::to_value(&plan.reader.binding.terminal).unwrap())
                .unwrap(),
            serde_json::from_value(serde_json::to_value(&plan.reader.binding.coverage).unwrap())
                .unwrap(),
            &plan.reader.binding.binary_sha256,
            format!("fixture-instance-{generation}"),
            f::clock,
        )
        .await
        .unwrap()
    }
    async fn start(&mut self) {
        self.source
            .event(MdEvent::Started {
                subscription: self.identity.clone(),
                clock: at(f::clock()),
            })
            .await
            .unwrap();
        self.source.heartbeat().await.unwrap();
        let status = redis_source::poll(&mut self.connection, &mut self.reader)
            .await
            .unwrap();
        assert!(
            matches!(status.state, SourceState::Paused(_)),
            "no ACK is never Ready"
        );
        self.source
            .event(MdEvent::Ack {
                subscription: self.identity.clone(),
                clock: at(f::clock() + 1),
            })
            .await
            .unwrap();
    }
    async fn frame(&mut self, quote: Value, utc: i64, provenance: Provenance) {
        self.sequence += 1;
        self.source
            .event(MdEvent::Frame {
                value: quote,
                receipt: Receipt {
                    subscription: self.identity.clone(),
                    sequence: self.sequence,
                    received_at_utc: utc,
                    provenance,
                    is_bar: true,
                },
                clock: at(utc),
            })
            .await
            .unwrap();
    }
    async fn fence(&mut self, utc: i64) {
        self.source
            .event(MdEvent::Fence {
                subscription: self.identity.clone(),
                through_sequence: self.sequence,
                last_rx_utc: utc,
                clock: at(utc),
            })
            .await
            .unwrap();
    }
    async fn poll(&mut self) {
        self.source.heartbeat().await.unwrap();
        redis_source::poll(&mut self.connection, &mut self.reader)
            .await
            .unwrap();
        self.model.tick(&mut self.reader).unwrap();
    }
    async fn day(&mut self, day: &str, base: f64, missing: bool, model_active: bool) {
        at(f::ts(day, "07:00:00"));
        self.poll().await;
        if model_active {
            assert_eq!(self.model.status().quality, Some(SessionQuality::Active));
        }
        for n in 0..101 {
            if missing && n == 1 {
                continue;
            }
            let label = f::ts(day, "07:00:00") + n * 600;
            let quote = priced(&self.plan.reader.binding.symbol, label, base, n);
            self.frame(quote.clone(), label + 1, Provenance::Forward)
                .await;
            self.quotes.push(quote);
            if model_active {
                self.poll().await;
            }
        }
        self.fence(f::ts(day, if missing { "23:51:31" } else { "23:50:11" }))
            .await;
        self.poll().await;
        self.fence(f::ts(day, "23:52:00")).await;
        self.poll().await;
    }
    async fn snapshot(&mut self) -> Snapshot {
        redis_source::snapshot(&mut self.connection, &self.plan.reader)
            .await
            .unwrap()
    }
    fn reopen_model(self) -> Self {
        let Self {
            _server,
            root,
            plan,
            transport,
            source,
            identity,
            sequence,
            reader,
            model,
            connection,
            admin,
            quotes,
        } = self;
        let count = model.status().committed_transactions;
        let output: Vec<_> = (1..=count)
            .map(|n| model.committed_output(n).unwrap())
            .collect();
        // Drop locks before reopening the same original journals.
        drop(model);
        drop(reader);
        let reader =
            Adapter::open_with_clock(&root.path().join("input"), plan.reader.clone(), f::clock)
                .unwrap();
        let model = PairDriver::open_with_clock(
            &root.path().join("model"),
            plan.clone(),
            admission(&plan),
            &reader,
            f::clock,
        )
        .unwrap();
        assert_eq!(model.status().committed_transactions, count);
        for (n, previous) in (1..=count).zip(output) {
            assert_eq!(
                model.committed_output(n).unwrap(),
                previous,
                "restart must preserve original outbox/seals"
            );
        }
        Self {
            _server,
            root,
            plan,
            transport,
            source,
            identity,
            sequence,
            reader,
            model,
            connection,
            admin,
            quotes,
        }
    }
    async fn reconnect(mut self, restart: bool) -> Self {
        self.source
            .event(MdEvent::Disconnected { generation: 1 })
            .await
            .unwrap();
        self.poll().await;
        assert!(matches!(self.reader.status().state, SourceState::Paused(_)));
        at(f::ts("2026-11-25", "06:20:00"));
        if restart {
            self.source = Self::source(&self.plan, &self.transport, 2).await;
            self.identity.generation = 2;
            self.identity.epoch = 1;
            self.sequence = 0;
            self = self.reopen_model();
        } else {
            self.identity.epoch = 2;
        }
        self.identity.guid = format!(
            "fixture-sub-{}-{}",
            self.identity.generation, self.identity.epoch
        );
        self.identity.started_at_utc = f::clock();
        self.start().await;
        for quote in self.quotes.clone() {
            self.frame(quote, f::clock() + 1, Provenance::Recovery)
                .await;
        }
        let missing = f::ts("2026-11-24", "07:10:00");
        self.frame(
            priced(&self.plan.reader.binding.symbol, missing, 101., 1),
            f::clock() + 1,
            Provenance::Recovery,
        )
        .await;
        self.poll().await;
        self
    }
    async fn no_orders(&mut self) {
        for key in [
            &self.transport.streams.commands,
            &self.transport.streams.orders,
            &self.transport.streams.trades,
            &self.transport.streams.acks,
        ] {
            let count: u64 = redis::cmd("XLEN")
                .arg(key)
                .query_async(&mut self.admin)
                .await
                .unwrap();
            assert_eq!(count, 0);
        }
        for cmd in [
            {
                let mut c = redis::cmd("XADD");
                c.arg(&self.transport.streams.bars)
                    .arg("*")
                    .arg("payload")
                    .arg("forbidden");
                c
            },
            {
                let mut c = redis::cmd("XADD");
                c.arg(&self.transport.streams.commands)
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
                c.arg("unrelated.production");
                c
            },
        ] {
            let result: redis::RedisResult<redis::Value> =
                cmd.query_async(&mut self.connection).await;
            assert!(result.unwrap_err().to_string().contains("NOPERM"));
        }
        assert!(!self.model.status().order_emission_allowed);
    }
}

async fn scenario(symbol: &str, restart: bool, scope: RecoveryScope, second_gap: bool) {
    eprintln!("G1 fixture: symbol={symbol} restart={restart} scope={scope:?} D2_gap={second_gap}");
    let mut x = Chain::new(symbol, scope).await;
    x.day("2026-11-24", 101., true, true).await;
    let before = x.snapshot().await;
    let d1 = before.outcomes.last().expect("native D1 outcome").clone();
    assert_ne!(
        serde_json::from_str::<Value>(&d1.payload).unwrap()["status"],
        "TIMELY"
    );
    assert!(matches!(
        x.model.summaries()[&f::date("2026-11-24")].quality,
        SessionQuality::Incomplete { .. }
    ));
    x = x.reconnect(restart).await;
    let replayed = x.snapshot().await;
    assert_eq!(
        serde_json::to_value(&replayed.bars).unwrap(),
        serde_json::to_value(&before.bars).unwrap(),
        "history replay cannot rewrite canonical prefix"
    );
    assert_eq!(
        replayed.audits.len(),
        1,
        "late missing D1 remains audit-only"
    );
    assert_eq!(
        serde_json::to_value(&replayed.outcomes).unwrap(),
        serde_json::to_value(&before.outcomes).unwrap(),
        "all D1 native facts, including UNKNOWN -> LATE, must be retained"
    );
    x.day("2026-11-25", 105., second_gap, false).await;
    let d2 = x.snapshot().await;
    let outcome: Value = serde_json::from_str(&d2.outcomes.last().unwrap().payload).unwrap();
    let recoverable = scope == RecoveryScope::CurrentSession && !second_gap;
    assert_eq!(
        outcome["status"] == "TIMELY",
        recoverable,
        "scope={scope:?}, restart={restart}, gap={second_gap}"
    );
    assert_eq!(x.reader.status().state == SourceState::Ready, recoverable);
    let native: Value = serde_json::from_str(&d2.bars.last().unwrap().payload).unwrap();
    let observation = &native["gateway_evidence"]["observation"];
    assert_eq!(observation["collection_quality"] == "complete", recoverable);
    assert_eq!(observation["recovery"]["md_recovery_complete"], recoverable);
    if scope == RecoveryScope::CurrentSession {
        assert_eq!(
            observation["recovery"]["required_from_utc"],
            f::ts("2026-11-25", "00:00:00")
        );
    }
    if recoverable {
        assert!(
            matches!(
                x.model.summaries()[&f::date("2026-11-25")].quality,
                SessionQuality::NotAdmitted { .. }
            ),
            "D1 still blocks mandatory anchors"
        );
        x.day("2026-11-26", 109., false, false).await;
        assert!(
            matches!(
                x.model.summaries()[&f::date("2026-11-26")].quality,
                SessionQuality::NotAdmitted { .. }
            ),
            "D1 is still previous2"
        );
        x.day("2026-11-27", 113., false, true).await;
        let s = &x.model.summaries()[&f::date("2026-11-27")];
        assert_eq!(s.quality, SessionQuality::Clean);
        for trace in s.traces.as_ref().unwrap() {
            assert_eq!(trace["frozen"]["previous"]["session_date"], "2026-11-26");
            assert_eq!(trace["frozen"]["previous2"]["session_date"], "2026-11-25");
            assert_eq!(trace["bars_processed"], 101);
            assert!(trace["model"]["position"].is_null());
            assert!(trace["model"]["pending"].is_null());
            assert!(trace["trades_count"].as_u64().unwrap() > 0);
        }
        assert_eq!(x.model.status().clean_sessions, 1);
        let after = x.snapshot().await;
        assert_eq!(
            serde_json::to_value(&after.outcomes[..before.outcomes.len()]).unwrap(),
            serde_json::to_value(&before.outcomes).unwrap(),
            "D1 diagnosis is immutable across healthy days"
        );
        assert_eq!(
            serde_json::to_value(&after.bars[..before.bars.len()]).unwrap(),
            serde_json::to_value(&before.bars).unwrap()
        );
    } else {
        assert_eq!(x.model.status().clean_sessions, 0);
    }
    x = x.reopen_model();
    let count = x.model.status().committed_transactions;
    x.poll().await;
    assert_eq!(
        x.model.status().committed_transactions,
        count,
        "re-read after restart cannot duplicate model output"
    );
    x.no_orders().await;
    eprintln!("G1 fixture PASS: symbol={symbol} restart={restart} scope={scope:?} D2_gap={second_gap} clean_sessions={}", x.model.status().clean_sessions);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires an owned local redis-server; run explicitly with --ignored"]
async fn native_gateway_redis_pair_g1_recovers_after_two_fresh_anchors() {
    for symbol in ["USDRUBF", "IMOEXF"] {
        for restart in [false, true] {
            scenario(symbol, restart, RecoveryScope::CurrentSession, false).await;
        }
    }
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "requires an owned local redis-server; run explicitly with --ignored"]
async fn native_gateway_redis_pair_g1_keeps_legacy_and_same_day_gap_guards() {
    scenario("USDRUBF", false, RecoveryScope::RetainedPrefix, false).await;
    scenario("USDRUBF", true, RecoveryScope::CurrentSession, true).await;
}
