//! Opt-in read-only V1 input journal and separately admitted numerical pairs.
//! No Runtime, Strategy, order publisher, broker credential or automatic migration.
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod adapter;
pub mod components;
mod contract;
mod input_admission;
pub mod pair;
pub mod redis_source;
mod revision_admission;

pub use adapter::{
    AcceptedInput, Adapter, DayQuality, ReaderPlan, ReaderStatus, Snapshot, SourceState,
};
pub use contract::{
    Binding, CoveragePolicy, GatewayBar, RecoveryScope, RequiredWindow, SessionCalendar,
    TerminalPolicy,
};
pub use input_admission::{InputAdmissionPolicy, InputContinuity, SessionInputAudit};
pub use revision_admission::{RevisionAdmissionPolicy, RevisionAnalytics, RevisionAudit};

pub(crate) fn hash(value: &impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
pub(crate) fn bytes_hash(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}
pub(crate) fn local(ts: i64) -> Result<chrono::NaiveDateTime> {
    DateTime::from_timestamp(ts, 0)
        .and_then(|t| t.naive_utc().checked_add_signed(Duration::hours(3)))
        .context("V1 reader timestamp")
}
pub(crate) fn is_hash(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StreamRow {
    pub id: String,
    pub payload: String,
    pub sha256: Option<String>,
}
impl StreamRow {
    fn validate_size(&self) -> Result<()> {
        ensure!(
            self.id.len() <= 64 && self.payload.len() <= 64 * 1024,
            "V1 row budget"
        );
        crate::ri_context::ingress::redis_source::stream_id(&self.id)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
