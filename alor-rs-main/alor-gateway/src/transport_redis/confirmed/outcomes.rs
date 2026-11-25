use std::collections::BTreeSet;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{RedisEventSink, checked};
use crate::{
    gateway_v1::outcome::{Outcome, canonical_hash},
    models::BarEvent,
};

impl RedisEventSink {
    pub(crate) async fn read_candidate_bar(&self, label: i64) -> Result<Option<(BarEvent, Value)>> {
        let id = format!(
            "{}-0",
            label.checked_mul(1000).context("canonical ID overflow")?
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
        let Some(row) = rows.ids.first() else {
            return Ok(None);
        };
        ensure!(
            row.id == id && row.map.len() == 1,
            "canonical readback fields"
        );
        let raw: String = row.get("payload").context("canonical readback payload")?;
        let envelope: Value = serde_json::from_str(&raw)?;
        let bar = checked(&envelope, &self.config.source)?;
        ensure!(bar.close_time_utc == label, "canonical readback label");
        Ok(Some((
            bar,
            envelope["gateway_evidence"]["observation"].clone(),
        )))
    }

    pub(crate) async fn load_terminal_outcomes(&self) -> Result<Vec<Outcome>> {
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let rows: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
            .arg(format!("{}.terminal_outcomes", self.config.streams.bars))
            .arg("-")
            .arg("+")
            .arg("COUNT")
            .arg(4097)
            .query_async(&mut conn)
            .await?;
        let hashes: BTreeSet<String> = redis::cmd("SMEMBERS")
            .arg(format!("{}.terminal_seen", self.config.streams.bars))
            .query_async(&mut conn)
            .await?;
        ensure!(
            rows.ids.len() <= 4096 && hashes.len() == rows.ids.len(),
            "terminal ledger/index integrity or budget"
        );
        let first: redis::streams::StreamRangeReply = redis::cmd("XRANGE")
            .arg(&self.config.streams.bars)
            .arg("-")
            .arg("+")
            .arg("COUNT")
            .arg(1)
            .query_async(&mut conn)
            .await?;
        let mut facts = Vec::new();
        let mut seen = BTreeSet::new();
        for row in rows.ids {
            ensure!(row.map.len() == 2, "terminal ledger fields");
            let raw: String = row.get("payload").context("terminal ledger payload")?;
            let fact: Outcome = serde_json::from_str(&raw)?;
            ensure!(
                fact.source == self.config.source,
                "terminal ledger publisher"
            );
            let hash = fact.id()?;
            ensure!(
                row.get::<String>("sha256").as_ref() == Some(&hash)
                    && hashes.contains(&hash)
                    && seen.insert(hash),
                "terminal ledger fact integrity"
            );
            if fact.canonical_observed {
                if let Some((bar, evidence)) = self.read_candidate_bar(fact.label).await? {
                    ensure!(
                        Some(canonical_hash(&bar, &evidence)?) == fact.canonical_sha256,
                        "terminal fact/canonical mismatch"
                    );
                } else {
                    let id = format!("{}-0", fact.label * 1000);
                    ensure!(
                        first.ids.first().is_some_and(|row| row.id > id),
                        "terminal canonical row missing inside retained prefix"
                    );
                }
            }
            facts.push(fact);
        }
        Ok(facts)
    }

    pub(crate) async fn append_terminal_outcome(&self, fact: Outcome) -> Result<()> {
        ensure!(
            fact.source == self.config.source,
            "terminal outcome publisher mismatch"
        );
        if fact.canonical_observed {
            let (bar, evidence) = self
                .read_candidate_bar(fact.label)
                .await?
                .context("terminal canonical row not confirmed")?;
            ensure!(
                Some(canonical_hash(&bar, &evidence)?) == fact.canonical_sha256,
                "terminal outcome canonical binding mismatch"
            );
        }
        let hash = fact.id()?;
        let raw = serde_json::to_string(&fact)?;
        ensure!(raw.len() <= 65536, "terminal fact byte budget");
        let mut conn = self.client.get_multiplexed_async_connection().await?;
        let _:i64=redis::Script::new(r#"
local a=redis.call('TYPE',KEYS[1]).ok
local b=redis.call('TYPE',KEYS[2]).ok
if a~='none' and a~='stream' then return redis.error_reply('terminal ledger type') end
if b~='none' and b~='set' then return redis.error_reply('terminal index type') end
if redis.call('XLEN',KEYS[1])~=redis.call('SCARD',KEYS[2]) then
    return redis.error_reply('terminal ledger/index integrity mismatch')
end
if redis.call('SISMEMBER',KEYS[2],ARGV[1])==1 then return 0 end
if redis.call('SCARD',KEYS[2])>=4096 then return redis.error_reply('terminal ledger maintenance required') end
redis.call('XADD',KEYS[1],'*','sha256',ARGV[1],'payload',ARGV[2])
redis.call('SADD',KEYS[2],ARGV[1])
return 1
"#).key(format!("{}.terminal_outcomes",self.config.streams.bars))
            .key(format!("{}.terminal_seen",self.config.streams.bars)).arg(hash).arg(raw).invoke_async(&mut conn).await?;
        Ok(())
    }
}
