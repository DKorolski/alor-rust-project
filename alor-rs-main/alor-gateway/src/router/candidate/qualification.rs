//! Opt-in synthetic ingress into the real candidate/publication/Redis path.
//! No broker client, command source, account routing or Ready override exists here.
use super::*;
use crate::{
    health::HealthState,
    transport::{EventSink, TransportConfig},
    transport_redis::RedisEventSink,
};
use parking_lot::RwLock;

pub struct GatewayV1Qualification {
    state: State,
    sink: Arc<RedisEventSink>,
    tx: mpsc::Sender<BarEvent>,
    rx: mpsc::Receiver<BarEvent>,
    accounts: AccountSenders,
    instance: String,
    now: fn() -> i64,
}

impl GatewayV1Qualification {
    /// Only a caller-owned local Unix socket and fixture namespace are accepted.
    pub async fn new(
        config: TransportConfig,
        policy: TerminalPolicy,
        coverage: CoveragePolicy,
        artifact_sha256: &str,
        instance: String,
        now: fn() -> i64,
    ) -> Result<Self> {
        let connection = redis::Client::open(config.redis_url.as_str())?;
        let redis::ConnectionAddr::Unix(socket) = &connection.get_connection_info().addr else {
            anyhow::bail!("qualification requires an owned Unix socket, never service Redis");
        };
        let socket = socket.canonicalize()?;
        let temp = std::env::temp_dir().canonicalize()?;
        ensure!(
            socket.starts_with(&temp)
                && socket.parent() != Some(temp.as_path())
                && config.source.starts_with("gateway_v1.fixture.")
                && instance.starts_with("fixture-"),
            "qualification requires a temporary fixture Redis and identity"
        );
        let sink = Arc::new(RedisEventSink::new(config)?.with_qualification_clock(now));
        sink.qualify_gateway_v1_canary().await?;
        sink.pin_gateway_v1_policy(&policy, artifact_sha256).await?;
        sink.pin_gateway_v1_coverage(&coverage).await?;
        let mut publication = Publication::new(
            sink.clone(),
            policy
                .symbols
                .keys()
                .next()
                .context("fixture symbol")?
                .clone(),
            Arc::new(RwLock::new(HealthState::default())),
        )
        .await?;
        Publication::set_test_clock(&mut publication, now);
        let state = State::new(policy, coverage, publication)?;
        let (tx, rx) = mpsc::channel(1024);
        // Receivers are intentionally absent: this harness cannot route accounts.
        let accounts = AccountSenders {
            positions: mpsc::channel(1).0,
            orders: mpsc::channel(1).0,
            stops: mpsc::channel(1).0,
            trades: mpsc::channel(1).0,
            control: mpsc::channel(1).0,
        };
        Ok(Self {
            state,
            sink,
            tx,
            rx,
            accounts,
            instance,
            now,
        })
    }

    pub async fn event(&mut self, event: MdEvent) -> Result<()> {
        match &event {
            MdEvent::Frame { receipt, .. } => ensure!(
                receipt.is_bar && receipt.provenance != Provenance::Account,
                "qualification accepts market-data fixtures only"
            ),
            MdEvent::Started { .. }
            | MdEvent::Ack { .. }
            | MdEvent::Fence { .. }
            | MdEvent::Disconnected { .. } => {}
        }
        self.state.event(event, &self.tx, &self.accounts).await?;
        while let Ok(bar) = self.rx.try_recv() {
            self.state.publication.publish(&bar).await?;
        }
        Ok(())
    }

    pub async fn heartbeat(&self) -> Result<HealthState> {
        let now = (self.now)();
        self.state.recovery(now.div_euclid(600) * 600 - 600)?;
        self.state.publication.select_day(local_date(now)?)?;
        let health = {
            let mut health = self.state.publication.health.write();
            health.gateway_instance_id = Some(self.instance.clone());
            health.ws_connected = self.state.coverage.connected;
            health.desired_subscriptions_count = 1;
            health.active_subscriptions_count = u32::from(self.state.coverage.acked);
            health.clone()
        };
        self.sink.publish_health(health.clone()).await?;
        Ok(health)
    }
}
