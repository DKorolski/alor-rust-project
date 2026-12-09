//! Freeze-local revision semantics. This never repairs or replaces source bars.
use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::Adapter;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionAdmissionPolicy {
    #[default]
    StrictSelectedContextV0,
    AsObservedWithRevisionAudit,
}
impl RevisionAdmissionPolicy {
    pub fn parse(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("strict_selected_context_v0") => Ok(Self::StrictSelectedContextV0),
            Some("as_observed_with_revision_audit") => Ok(Self::AsObservedWithRevisionAudit),
            _ => bail!("unknown shadow revision admission policy"),
        }
    }
    pub fn as_observed(self) -> bool {
        self == Self::AsObservedWithRevisionAudit
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionAudit {
    pub policy: RevisionAdmissionPolicy,
    pub as_of_source_transaction: u64,
    pub selected_context_revision_count: usize,
    pub operational_clean: bool,
    pub strict_revision_free_eligible: bool,
}
impl RevisionAudit {
    pub(crate) fn observed(
        adapter: &Adapter,
        selected: &BTreeMap<i64, u8>,
        source_transaction: u64,
        clean: bool,
    ) -> Result<Self> {
        let count = adapter
            .component_revisions(selected, source_transaction)?
            .into_iter()
            .map(|r| r.audit_sha256)
            .collect::<BTreeSet<_>>()
            .len();
        Ok(Self {
            policy: RevisionAdmissionPolicy::AsObservedWithRevisionAudit,
            as_of_source_transaction: source_transaction,
            selected_context_revision_count: count,
            operational_clean: clean,
            strict_revision_free_eligible: clean && count == 0,
        })
    }
    pub(crate) fn finish(&mut self, clean: bool) {
        self.operational_clean = clean;
        self.strict_revision_free_eligible = clean && self.selected_context_revision_count == 0;
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RevisionFreeCounters {
    pub assessed_sessions: usize,
    pub operational_clean_sessions: usize,
    pub selected_revision_sessions: usize,
    pub strict_revision_free_clean_sessions: usize,
    pub operational_clean_dates: Vec<NaiveDate>,
    pub strict_revision_free_dates: Vec<NaiveDate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_x1_rub_sensitivity: Option<RevisionSensitivity>,
}
#[derive(Clone, Debug, Default, Serialize)]
pub struct RevisionSensitivity {
    pub operational_clean: f64,
    pub strict_revision_free_clean: f64,
    pub selected_revision_clean: f64,
}
impl RevisionFreeCounters {
    pub(crate) fn record(&mut self, date: NaiveDate, clean: bool, revised: bool) {
        self.assessed_sessions += 1;
        self.selected_revision_sessions += usize::from(revised);
        if clean {
            self.operational_clean_sessions += 1;
            self.operational_clean_dates.push(date);
            if !revised {
                self.strict_revision_free_clean_sessions += 1;
                self.strict_revision_free_dates.push(date);
            }
        }
    }
    /// Cohort-selection sensitivity, not a replay with revised prices.
    pub(crate) fn record_net_x1_rub(&mut self, clean: bool, revised: bool, net: f64) {
        let economics = self
            .net_x1_rub_sensitivity
            .get_or_insert_with(Default::default);
        if clean {
            economics.operational_clean += net;
            if revised {
                economics.selected_revision_clean += net;
            } else {
                economics.strict_revision_free_clean += net;
            }
        }
    }
}

/// A separate as-of analytical projection; late flags never rewrite Finalize.
/// Only new-policy sessions are assessed. The strict prefix stays identifiable.
#[derive(Clone, Debug, Serialize)]
pub struct RevisionAnalytics {
    pub policy: RevisionAdmissionPolicy,
    pub historical_strict_or_unfrozen_sessions: usize,
    pub arms: BTreeMap<String, RevisionFreeCounters>,
    pub price_common: RevisionFreeCounters,
    pub oi_common: Option<RevisionFreeCounters>,
}
impl RevisionAnalytics {
    pub(crate) fn new() -> Self {
        Self {
            policy: RevisionAdmissionPolicy::AsObservedWithRevisionAudit,
            historical_strict_or_unfrozen_sessions: 0,
            arms: BTreeMap::new(),
            price_common: RevisionFreeCounters::default(),
            oi_common: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_observed_revision_policy_is_exact_opt_in_and_never_a_price_tolerance() {
        assert_eq!(
            RevisionAdmissionPolicy::parse(None).unwrap(),
            RevisionAdmissionPolicy::StrictSelectedContextV0
        );
        assert!(
            RevisionAdmissionPolicy::parse(Some("as_observed_with_revision_audit"))
                .unwrap()
                .as_observed()
        );
        for value in [
            "",
            "true",
            "as_observed",
            "strict",
            "as_observed_with_revision_audit ",
        ] {
            assert!(RevisionAdmissionPolicy::parse(Some(value)).is_err());
        }
    }

    #[test]
    fn as_observed_operational_credit_and_revision_free_selection_are_independent() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let mut counters = RevisionFreeCounters::default();
        counters.record(day, true, true);
        assert_eq!(counters.operational_clean_dates, vec![day]);
        assert_eq!(counters.selected_revision_sessions, 1);
        assert_eq!(counters.strict_revision_free_clean_sessions, 0);
        counters.record_net_x1_rub(true, true, 12.5);
        counters.record_net_x1_rub(true, false, -2.);
        counters.record_net_x1_rub(false, false, 999.);
        let economics = counters.net_x1_rub_sensitivity.unwrap();
        assert_eq!(economics.operational_clean, 10.5);
        assert_eq!(economics.strict_revision_free_clean, -2.);
        assert_eq!(economics.selected_revision_clean, 12.5);
        let mut audit = RevisionAudit {
            policy: RevisionAdmissionPolicy::AsObservedWithRevisionAudit,
            as_of_source_transaction: 10,
            selected_context_revision_count: 0,
            operational_clean: false,
            strict_revision_free_eligible: false,
        };
        audit.finish(false);
        assert!(!audit.strict_revision_free_eligible);
        audit.finish(true);
        assert!(audit.strict_revision_free_eligible);
        audit.selected_context_revision_count = 1;
        audit.finish(true);
        assert!(audit.operational_clean && !audit.strict_revision_free_eligible);
    }
}
