use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::RedisEventSink;
use crate::models::BarEvent;

mod outcomes;

// Explicit label IDs reconcile uncertain XADD results without a second append.
// This is opt-in and only valid for a dedicated one-instrument candidate stream.
const APPEND: &str = r#"
local kind = redis.call('TYPE', KEYS[1]).ok
if kind ~= 'none' and kind ~= 'stream' then return redis.error_reply('invalid candidate stream type') end
local existing = redis.call('XRANGE', KEYS[1], ARGV[1], ARGV[1], 'COUNT', 1)
if #existing > 0 then return existing[1][2][2] end
redis.call('XADD', KEYS[1], 'MAXLEN', '~', ARGV[3], ARGV[1], 'payload', ARGV[2])
return ARGV[2]
"#;

impl RedisEventSink {
    pub async fn pin_gateway_v1_writer_lock(&self, path: &std::path::Path) -> Result<()> {
        ensure!(path.is_absolute(), "writer lock identity must be absolute");
        let path = path.to_str().context("writer lock path must be UTF-8")?;
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let _: String = redis::Script::new(
            r#"
if redis.call('EXISTS',KEYS[1])==0 then return redis.error_reply('candidate not qualified') end
local old=redis.call('GET',KEYS[2])
if old and old~=ARGV[1] then return redis.error_reply('publisher writer lock identity changed') end
if not old then redis.call('SET',KEYS[2],ARGV[1]) end
return ARGV[1]
"#,
        )
        .key(format!("{}.canary_identity", self.config.source))
        .key(format!("{}.writer_lock_identity", self.config.source))
        .arg(path)
        .invoke_async(&mut conn)
        .await?;
        Ok(())
    }
    pub(crate) async fn check_candidate_audit(&self) -> Result<usize> {
        use std::collections::BTreeSet;
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let rows: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
            .arg(format!("{}.audit", self.config.streams.bars))
            .arg("-")
            .arg("+")
            .arg("COUNT")
            .arg(2049)
            .query_async(&mut conn)
            .await?;
        let hashes: BTreeSet<String> = redis::cmd("SMEMBERS")
            .arg(format!("{}.audit_seen", self.config.streams.bars))
            .query_async(&mut conn)
            .await?;
        ensure!(
            rows.ids.len() <= 2048 && rows.ids.len() == hashes.len(),
            "candidate audit/index integrity or budget"
        );
        let mut seen = BTreeSet::new();
        for row in rows.ids {
            ensure!(row.map.len() == 1, "audit entry fields");
            let raw: String = row.get("payload").context("audit payload missing")?;
            let value: Value = serde_json::from_str(&raw)?;
            let original: Option<BarEvent> = serde_json::from_value(value["original"].clone())?;
            let observed: BarEvent = serde_json::from_value(value["observed"].clone())?;
            let quote = |b: &BarEvent| {
                serde_json::json!([b.symbol, b.close_time_utc, b.o, b.h, b.l, b.c, b.v])
            };
            let identity = serde_json::json!({"original":original.as_ref().map(quote),"observed":quote(&observed)});
            let hash = crate::gateway_v1::digest(&identity)?;
            ensure!(
                value["version"] == "gateway_v1_audit"
                    && value["canonical_rewritten"] == false
                    && value["identity_sha256"] == hash
                    && hashes.contains(&hash)
                    && seen.insert(hash),
                "candidate audit fact integrity"
            );
        }
        Ok(seen.len())
    }
    pub async fn pin_gateway_v1_coverage(
        &self,
        policy: &crate::gateway_v1::CoveragePolicy,
    ) -> Result<()> {
        policy.validate()?;
        let identity = serde_json::to_string(policy)?;
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let _:String=redis::Script::new(r#"
if redis.call('EXISTS',KEYS[1])==0 then return redis.error_reply('candidate not qualified') end
local old=redis.call('GET',KEYS[2])
if old and old~=ARGV[1] then return redis.error_reply('coverage policy changed; new cohort required') end
if not old then redis.call('SET',KEYS[2],ARGV[1]) end
return ARGV[1]
"#).key(format!("{}.canary_identity",self.config.source))
            .key(format!("{}.coverage_identity",self.config.source)).arg(identity).invoke_async(&mut conn).await?;
        Ok(())
    }
    pub async fn pin_gateway_v1_policy(
        &self,
        policy: &crate::terminal_bar::TerminalPolicy,
        artifact_sha256: &str,
    ) -> Result<()> {
        policy.validate()?;
        ensure!(
            artifact_sha256.len() == 64 && artifact_sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "candidate artifact hash required"
        );
        let identity = serde_json::to_string(
            &serde_json::json!({"policy":policy,"artifact_sha256":artifact_sha256}),
        )?;
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let _:String=redis::Script::new(r#"
if not redis.call('EXISTS', KEYS[1]) or redis.call('EXISTS', KEYS[1]) == 0 then
    return redis.error_reply('candidate Redis not qualified')
end
local old = redis.call('GET', KEYS[2])
if old and old ~= ARGV[1] then return redis.error_reply('candidate artifact/policy changed; new namespace required') end
if not old then redis.call('SET', KEYS[2], ARGV[1]) end
return ARGV[1]
"#).key(format!("{}.canary_identity",self.config.source))
            .key(format!("{}.terminal_identity",self.config.source)).arg(identity).invoke_async(&mut conn).await?;
        Ok(())
    }

    pub(super) async fn confirmed_audit(
        &self,
        bar: BarEvent,
        received: i64,
        generation: u64,
    ) -> Result<bool> {
        let id = format!(
            "{}-0",
            bar.close_time_utc
                .checked_mul(1000)
                .context("audit label overflow")?
        );
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let rows: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
            .arg(&self.config.streams.bars)
            .arg(&id)
            .arg(&id)
            .arg("COUNT")
            .arg(1)
            .query_async(&mut conn)
            .await?;
        let original = if let Some(row) = rows.ids.first() {
            let raw: String = row
                .get("payload")
                .context("audit canonical payload missing")?;
            Some(checked(
                &serde_json::from_str::<Value>(&raw)?,
                &self.config.source,
            )?)
        } else {
            None
        };
        let quote =
            |b: &BarEvent| serde_json::json!([b.symbol, b.close_time_utc, b.o, b.h, b.l, b.c, b.v]);
        if original
            .as_ref()
            .is_some_and(|old| quote(old) == quote(&bar))
        {
            return Ok(false);
        }
        let identity =
            serde_json::json!({"original":original.as_ref().map(quote),"observed":quote(&bar)});
        use sha2::{Digest, Sha256};
        let hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&identity)?));
        let event = serde_json::json!({"version":"gateway_v1_audit","identity_sha256":hash,
            "label":bar.close_time_utc,"original":original,"observed":bar,"received_at_utc":received,
            "generation":generation,"canonical_rewritten":false});
        let inserted:i64=redis::Script::new(r#"
local a = redis.call('TYPE', KEYS[1]).ok
local b = redis.call('TYPE', KEYS[2]).ok
if a ~= 'none' and a ~= 'stream' then return redis.error_reply('invalid audit stream') end
if b ~= 'none' and b ~= 'set' then return redis.error_reply('invalid audit index') end
if redis.call('XLEN', KEYS[1]) ~= redis.call('SCARD', KEYS[2]) then
    return redis.error_reply('candidate audit/index integrity mismatch')
end
if redis.call('SISMEMBER', KEYS[2], ARGV[1]) == 1 then return 0 end
if redis.call('SCARD', KEYS[2]) >= 2048 then return redis.error_reply('candidate audit maintenance required') end
redis.call('XADD', KEYS[1], '*', 'payload', ARGV[2])
redis.call('SADD', KEYS[2], ARGV[1])
return 1
"#).key(format!("{}.audit",self.config.streams.bars))
            .key(format!("{}.audit_seen",self.config.streams.bars))
            .arg(hash).arg(serde_json::to_string(&event)?).invoke_async(&mut conn).await?;
        Ok(inserted == 1)
    }

    /// Canary qualification precedes OAuth/WS/CWS startup. The gateway remains
    /// fully command-capable; its Redis must not contain somebody else's flow.
    pub async fn qualify_gateway_v1_canary(&self) -> Result<()> {
        validate_canary_transport(&self.config)?;
        let prefix = format!("{}.", self.config.source);
        let identity = serde_json::to_string(&serde_json::json!({
            "version":"gateway_v1_canary","publisher":self.config.source,
            "bars":self.config.streams.bars,"commands":self.config.streams.commands,
            "consumer_group":self.config.consumer_group,
        }))?;
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let _: String = redis::Script::new(
            r#"
local old = redis.call('GET', KEYS[1])
if old then
    if old ~= ARGV[1] then return redis.error_reply('candidate identity changed') end
elseif redis.call('DBSIZE') ~= 0 then
    return redis.error_reply('candidate requires fresh dedicated Redis')
end
if redis.call('XLEN', KEYS[2]) ~= 0 then
    return redis.error_reply('candidate command history is not empty')
end
if not old then redis.call('SET', KEYS[1], ARGV[1]) end
return ARGV[1]
"#,
        )
        .key(format!("{prefix}canary_identity"))
        .key(&self.config.streams.commands)
        .arg(identity)
        .invoke_async(&mut conn)
        .await?;
        Ok(())
    }

    pub(super) async fn confirmed_head(&self) -> Result<Option<BarEvent>> {
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let rows: redis::streams::StreamRangeReply = redis::cmd("XREVRANGE")
            .arg(&self.config.streams.bars)
            .arg("+")
            .arg("-")
            .arg("COUNT")
            .arg(1)
            .query_async(&mut conn)
            .await?;
        let Some(row) = rows.ids.first() else {
            return Ok(None);
        };
        ensure!(row.map.len() == 1, "candidate head field mismatch");
        let raw: String = row.get("payload").context("candidate payload missing")?;
        let envelope: Value = serde_json::from_str(&raw)?;
        let bar = checked(&envelope, &self.config.source)?;
        ensure!(
            row.id
                == format!(
                    "{}-0",
                    bar.close_time_utc
                        .checked_mul(1000)
                        .context("candidate head overflow")?
                ),
            "candidate head identity mismatch"
        );
        Ok(Some(bar))
    }

    pub(super) async fn confirmed_publish(
        &self,
        event: BarEvent,
        evidence: Value,
    ) -> Result<String> {
        ensure!(
            event.close_time_utc > 0
                && event.close_time_utc % 600 == 0
                && self.config.trim.bars > 0,
            "invalid candidate publication label/retention"
        );
        let id = format!(
            "{}-0",
            event
                .close_time_utc
                .checked_mul(1000)
                .context("bar ID overflow")?
        );
        let envelope = serde_json::json!({
            "schema_version":1,"msg_type":"bar","source":self.config.source,
            "ts_utc":chrono::Utc::now().timestamp(),"payload":event,
            "gateway_evidence":{"version":"gateway_v1","observation":evidence}
        });
        let raw = serde_json::to_string(&envelope)?;
        ensure!(raw.len() <= 16384, "candidate publication byte budget");
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let accepted: String = redis::Script::new(APPEND)
            .key(&self.config.streams.bars)
            .arg(&id)
            .arg(&raw)
            .arg(self.config.trim.bars)
            .invoke_async(&mut conn)
            .await?;
        let accepted: Value = serde_json::from_str(&accepted)?;
        checked(&accepted, &self.config.source)?;
        ensure!(
            accepted["payload"] == envelope["payload"]
                && accepted["gateway_evidence"] == envelope["gateway_evidence"],
            "candidate label already contains different quote/provenance"
        );
        Ok(id)
    }
}

fn validate_canary_transport(config: &crate::transport::TransportConfig) -> Result<()> {
    let prefix = format!("{}.", config.source);
    ensure!(
        config.source.starts_with("gateway_v1.")
            && config.source.len() <= 128
            && config
                .source
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && config.consumer_group.starts_with(&prefix),
        "explicit stable gateway_v1 publisher/group required"
    );
    let streams = &config.streams;
    let keys = [
        &streams.bars,
        &streams.orders,
        &streams.trades,
        &streams.positions,
        &streams.snapshots,
        &streams.commands,
        &streams.acks,
        &streams.health,
        &streams.dlq_prefix,
    ];
    ensure!(
        keys.iter().all(|key| key.starts_with(&prefix))
            && keys
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == 9,
        "gateway_v1 streams must be distinct and isolated under the publisher prefix"
    );
    Ok(())
}

pub(super) fn checked(value: &Value, publisher: &str) -> Result<BarEvent> {
    ensure!(
        value["schema_version"] == 1
            && value["msg_type"] == "bar"
            && value["source"] == publisher
            && value["gateway_evidence"]["version"] == "gateway_v1"
            && value["gateway_evidence"]["observation"].is_object(),
        "candidate publisher/schema/evidence mismatch"
    );
    Ok(serde_json::from_value(value["payload"].clone())?)
}

#[cfg(test)]
mod tests;
