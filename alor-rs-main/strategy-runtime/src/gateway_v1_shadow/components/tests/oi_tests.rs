//! Synthetic clock/HTTP evidence only; never a real OI qualification claim.
use super::*;
use crate::shadow_oi::{
    self,
    collector::{
        self,
        io::{Clock, ClockReading, EvidenceKind, Response, SystemDisk, Transport},
        Policy,
    },
};
use chrono::{DateTime, Duration, Utc};
use std::time::Duration as Wait;

struct FixtureClock {
    utc: DateTime<Utc>,
    mono: u64,
}
impl Clock for FixtureClock {
    fn kind(&self) -> EvidenceKind {
        EvidenceKind::LinuxKernelClock
    }
    fn read(&mut self) -> Result<ClockReading> {
        self.utc += Duration::milliseconds(1);
        self.mono += 1_000_000;
        Ok(ClockReading {
            utc: self.utc,
            monotonic_ns: self.mono,
            synchronized: true,
            offset_ms: Some(0),
            max_error_ms: Some(0),
        })
    }
    async fn sleep(&mut self, duration: Wait) {
        self.utc += Duration::from_std(duration).unwrap();
        self.mono += duration.as_nanos() as u64;
    }
}
struct FixtureResponse {
    server_date: String,
    previous: u64,
}
impl Transport for FixtureResponse {
    async fn get(&mut self, plan: &shadow_oi::Plan, _: Wait) -> Response {
        let p = plan.request_params();
        Response { status:Some(200),server_date:Some(self.server_date.clone()),failure:None,
            body:serde_json::to_vec(&json!({"history":{"columns":["BOARDID","SECID","TRADEDATE","OPENPOSITION"],
                "data":[["RFUD","IMOEXF",p["from"],100],["RFUD","IMOEXF",p["till"],self.previous]]}})).unwrap(),
            ..Response::default() }
    }
}
pub(in crate::gateway_v1_shadow::components) async fn capture(
    root: &Path,
    p: &Plan,
    previous: u64,
) {
    let cal = p.validate().unwrap();
    let oi = shadow_oi::Plan::new(&cal, p.date, &p.model_sha256).unwrap();
    let utc = DateTime::from_timestamp(cal.bounds_utc(p.date).unwrap().0 - 600, 0).unwrap();
    let q = collector::collect(
        root,
        &oi,
        &Policy::default(),
        &mut FixtureClock { utc, mono: 0 },
        &mut FixtureResponse {
            server_date: utc.to_rfc2822(),
            previous,
        },
        &mut SystemDisk,
    )
    .await
    .unwrap();
    assert_eq!(q.allow_new_bo(), previous < 100);
}

#[tokio::test]
async fn v1_components_qualified_oi_is_immutable_across_deleted_store_and_restart() {
    for previous in [90, 110] {
        let mut c = Chain::new("regular", false);
        let root = c.root.path().join("oi");
        capture(&root, &c.plan, previous).await;
        f::set_clock(f::ts("2026-11-09", "07:00:00"));
        c.poll();
        let out = c.model.freeze(&mut c.reader, Some(&root)).unwrap();
        assert_eq!(out.quality, Quality::Active);
        assert!(out.oi_input_valid);
        assert_eq!(out.oi_allows_new_bo, previous < 100);
        std::fs::remove_dir_all(root).unwrap();
        c.restart();
        assert_eq!(c.model.committed_output(1).unwrap(), out);
        let first = c.bar(&fixture()["series"]["rounds"][0], "live", 10);
        assert!(first.oi_input_valid);
        assert_eq!(first.oi_allows_new_bo, previous < 100);
    }
}

#[tokio::test]
async fn v1_components_missing_or_invalid_oi_cannot_be_enabled_by_late_file() {
    for invalid in [false, true] {
        let mut c = Chain::new("regular", false);
        let good = c.root.path().join("good");
        capture(&good, &c.plan, 90).await;
        let chosen = c.root.path().join("chosen");
        if invalid {
            std::fs::create_dir_all(chosen.join("qualified")).unwrap();
            std::fs::write(chosen.join("qualified/2026-11-09.json"), b"bad").unwrap();
        }
        f::set_clock(f::ts("2026-11-09", "07:00:00"));
        c.poll();
        let out = c.model.freeze(&mut c.reader, Some(&chosen)).unwrap();
        assert_eq!(out.quality, Quality::Active);
        assert!(!out.oi_input_valid && !out.oi_allows_new_bo);
        if invalid {
            std::fs::remove_dir_all(&chosen).unwrap();
        }
        std::fs::rename(good, &chosen).unwrap();
        c.restart();
        assert_eq!(c.model.committed_output(1).unwrap(), out);
        assert!(c.model.freeze(&mut c.reader, Some(&chosen)).is_err());
        let first = c.bar(&fixture()["series"]["rounds"][0], "live", 10);
        assert_eq!(first.quality, Quality::Active);
        assert!(!first.oi_input_valid && !first.oi_allows_new_bo);
    }
}
