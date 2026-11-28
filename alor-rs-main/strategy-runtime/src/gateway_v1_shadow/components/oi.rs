//! One-time copy of qualified OI evidence, never a mutable file lookup on resume.
use super::*;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Decision {
    Disabled {
        reason: String,
        detail_sha256: Option<String>,
    },
    #[cfg(feature = "shadow-oi-http")]
    Qualified {
        snapshot: Box<crate::shadow_oi::collector::snapshot::Snapshot>,
    },
}
impl Decision {
    pub(super) fn capture(plan: &Plan, cal: &Calendar, root: Option<&Path>) -> Self {
        #[cfg(feature = "shadow-oi-http")]
        {
            let result = (|| {
                ensure!(
                    root.is_none_or(Path::is_absolute),
                    "absolute qualified OI root required"
                );
                let oi_plan = crate::shadow_oi::Plan::new(cal, plan.date, &plan.model_sha256)?;
                root.map(|p| crate::shadow_oi::collector::snapshot::Snapshot::capture(p, &oi_plan))
                    .transpose()
                    .map(Option::flatten)
            })();
            match result {
                Ok(Some(snapshot)) => Self::Qualified {
                    snapshot: Box::new(snapshot),
                },
                Ok(None) => Self::Disabled {
                    reason: "qualified_oi_missing".into(),
                    detail_sha256: None,
                },
                Err(error) => Self::Disabled {
                    reason: "qualified_oi_invalid".into(),
                    detail_sha256: hash(&format!("{error:#}")).ok(),
                },
            }
        }
        #[cfg(not(feature = "shadow-oi-http"))]
        {
            let _ = (plan, cal, root);
            Self::Disabled {
                reason: "oi_feature_not_compiled".into(),
                detail_sha256: None,
            }
        }
    }
    pub(super) fn evaluate(&self, plan: &Plan, cal: &Calendar) -> Result<(bool, bool, String)> {
        #[cfg(not(feature = "shadow-oi-http"))]
        let _ = (plan, cal);
        match self {
            Self::Disabled { reason, .. } => Ok((false, false, reason.clone())),
            #[cfg(feature = "shadow-oi-http")]
            Self::Qualified { snapshot } => {
                let q = snapshot.verify(&crate::shadow_oi::Plan::new(
                    cal,
                    plan.date,
                    &plan.model_sha256,
                )?)?;
                Ok((
                    q.status == crate::shadow_oi::collector::Status::AcceptedSnapshot,
                    q.allow_new_bo(),
                    serde_json::to_value(q.status)?
                        .as_str()
                        .context("OI status")?
                        .into(),
                ))
            }
        }
    }
}
