//! Read-only revision witnesses for the new component campaign. No R2a changes.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ComponentRevision {
    pub audit_sha256: String,
    pub label_utc: i64,
    pub received_at_utc: i64,
    pub source_transaction: u64,
    pub changed_fields: u8,
}
impl Adapter {
    pub(crate) fn component_audit_count_at(&self, source_transaction: u64) -> usize {
        self.data
            .audit_transactions
            .values()
            .filter(|&&tx| tx <= source_transaction)
            .count()
    }
    pub(crate) fn component_revisions(
        &self,
        labels: &BTreeMap<i64, u8>,
        source_transaction: u64,
    ) -> Result<Vec<ComponentRevision>> {
        let mut result = vec![];
        for (id, row) in &self.data.audits {
            let tx = self.data.audit_transactions[id];
            if tx > source_transaction {
                continue;
            }
            let v: Value = serde_json::from_str(&row.payload)?;
            let label = v["label"].as_i64().context("component revision label")?;
            let Some(&consumed) = labels.get(&label) else {
                continue;
            };
            let changed = if v["original"].is_null() {
                31
            } else {
                let a: GatewayBar = serde_json::from_value(v["original"].clone())?;
                let b: GatewayBar = serde_json::from_value(v["observed"].clone())?;
                [a.o != b.o, a.h != b.h, a.l != b.l, a.c != b.c, a.v != b.v]
                    .into_iter()
                    .enumerate()
                    .fold(0, |mask, (i, different)| mask | (u8::from(different) << i))
            };
            if changed & consumed != 0 {
                result.push(ComponentRevision {
                    audit_sha256: id.clone(),
                    label_utc: label,
                    received_at_utc: v["received_at_utc"]
                        .as_i64()
                        .context("component revision clock")?,
                    source_transaction: tx,
                    changed_fields: changed,
                });
            }
        }
        result.sort_by(|a, b| {
            (&a.source_transaction, &a.audit_sha256).cmp(&(&b.source_transaction, &b.audit_sha256))
        });
        Ok(result)
    }
}
