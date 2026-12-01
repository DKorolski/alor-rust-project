//! Synthetic stores only. Never reissue or rewrite production PIT evidence.
use super::*;

const ROOT_CA_SHA: &str = "936a43fea6e8e525bcc0f81acd9c3d21b4fc4b9b68acea7906d698005afc6504";

async fn fixture(prior: u64) -> (tempfile::TempDir, Plan, Qualification) {
    let root = tempfile::tempdir().unwrap();
    let p = plan();
    let q = collect(
        root.path(),
        &p,
        &Policy::default(),
        &mut KernelFixtureClock(FakeClock::new()),
        &mut FakeTransport::new(vec![response(prior)]),
        &mut FakeDisk::default(),
    )
    .await
    .unwrap();
    (root, p, q)
}

fn attempt_path(root: &Path, p: &Plan) -> PathBuf {
    attempt_directory(root, p).join("1.json")
}

fn with_metadata(root: &Path, p: &Plan, metadata: serde_json::Value, bind: bool) -> Vec<u8> {
    let path = attempt_path(root, p);
    let mut attempt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (key, value) in metadata.as_object().unwrap() {
        attempt[key] = value.clone();
    }
    let bytes = serde_json::to_vec(&attempt).unwrap();
    std::fs::write(path, &bytes).unwrap();
    if bind {
        // Only this temporary producer fixture receives its matching certificate.
        let path = qualification_path(root, p);
        let mut q: Qualification = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        q.selected_attempt_sha256 = Some(digest(&bytes));
        std::fs::write(path, serde_json::to_vec(&q).unwrap()).unwrap();
    }
    bytes
}

#[tokio::test]
async fn legacy_attempt_serialization_remains_byte_identical_without_metadata() {
    let (root, p, _) = fixture(90).await;
    let original = std::fs::read(attempt_path(root.path(), &p)).unwrap();
    let a: Attempt = serde_json::from_slice(&original).unwrap();
    assert!(a.failure_detail.is_none() && a.additional_root_ca_sha256.is_none());
    assert_eq!(serde_json::to_vec(&a).unwrap(), original);
    let value: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert!(value.get("failure_detail").is_none());
    assert!(value.get("additional_root_ca_sha256").is_none());
    assert!(load_qualified(root.path(), &p)
        .unwrap()
        .unwrap()
        .allow_new_bo());
}

#[tokio::test]
async fn tls_audit_metadata_preserves_decision_and_frozen_raw_bytes_on_restart() {
    for prior in [90, 110] {
        let (root, p, old) = fixture(prior).await;
        let bytes = with_metadata(
            root.path(),
            &p,
            json!({"additional_root_ca_sha256":ROOT_CA_SHA,"failure_detail":null}),
            true,
        );
        let actual = load_qualified(root.path(), &p).unwrap().unwrap();
        assert_eq!(actual.status, old.status);
        assert_eq!(actual.allow_new_bo(), old.allow_new_bo());
        assert_eq!(actual.last_validation, old.last_validation);
        let saved = snapshot::Snapshot::capture(root.path(), &p)
            .unwrap()
            .unwrap();
        let v = serde_json::to_value(&saved).unwrap();
        let frozen: Vec<u8> =
            serde_json::from_value(v["files"]["attempts/2026-11-16/1.json"].clone()).unwrap();
        assert_eq!(frozen, bytes);
        let serialized = serde_json::to_vec(&saved).unwrap();
        std::fs::remove_dir_all(root.path()).unwrap();
        let restored: snapshot::Snapshot = serde_json::from_slice(&serialized).unwrap();
        assert_eq!(
            restored.verify(&p).unwrap().allow_new_bo(),
            old.allow_new_bo()
        );
    }
}

#[tokio::test]
async fn audit_metadata_tamper_still_requires_original_attempt_hash() {
    let (root, p, _) = fixture(90).await;
    with_metadata(
        root.path(),
        &p,
        json!({"additional_root_ca_sha256":ROOT_CA_SHA}),
        false,
    );
    let error = load_qualified(root.path(), &p).unwrap_err();
    assert!(format!("{error:#}").contains("selected attempt changed"));
    assert!(snapshot::Snapshot::capture(root.path(), &p).is_err());
}

#[tokio::test]
async fn audit_metadata_does_not_disable_unknown_field_rejection() {
    let (root, p, _) = fixture(90).await;
    with_metadata(
        root.path(),
        &p,
        json!({"additional_root_ca_sha256":ROOT_CA_SHA,"unreviewed_override":true}),
        true,
    );
    let error = load_qualified(root.path(), &p).unwrap_err();
    assert!(format!("{error:#}").contains("unknown field `unreviewed_override`"));
}

#[tokio::test]
async fn malformed_optional_transport_metadata_is_rejected() {
    for fields in [
        json!({"additional_root_ca_sha256":"invalid"}),
        json!({"additional_root_ca_sha256":"g".repeat(64)}),
        json!({"additional_root_ca_sha256":123}),
        json!({"failure_detail":"x".repeat(1025)}),
        json!({"failure_detail":["not a string"]}),
    ] {
        let (root, p, _) = fixture(90).await;
        with_metadata(root.path(), &p, fields, true);
        assert!(load_qualified(root.path(), &p).is_err());
    }
}

#[tokio::test]
async fn optional_metadata_accepts_null_legacy_and_bounded_details() {
    for fields in [
        json!({"additional_root_ca_sha256":null,"failure_detail":null}),
        json!({"additional_root_ca_sha256":ROOT_CA_SHA,"failure_detail":"x".repeat(1024)}),
    ] {
        let (root, p, old) = fixture(90).await;
        with_metadata(root.path(), &p, fields, true);
        assert_eq!(
            load_qualified(root.path(), &p)
                .unwrap()
                .unwrap()
                .allow_new_bo(),
            old.allow_new_bo()
        );
    }
}

#[tokio::test]
async fn tls_metadata_does_not_relax_binding_deadline_or_offline_guards() {
    let (root, p, _) = fixture(90).await;
    with_metadata(
        root.path(),
        &p,
        json!({"additional_root_ca_sha256":ROOT_CA_SHA}),
        true,
    );
    let path = qualification_path(root.path(), &p);
    let original = std::fs::read(&path).unwrap();
    for change in ["model", "calendar", "deadline", "offline"] {
        let mut q: serde_json::Value = serde_json::from_slice(&original).unwrap();
        match change {
            "model" => q["plan"]["model_sha256"] = json!("c".repeat(64)),
            "calendar" => q["plan"]["calendar_sha256"] = json!("c".repeat(64)),
            "deadline" => q["data_durable_at"]["utc"] = json!(p.at(6, 55).to_rfc3339()),
            "offline" => q["evidence_kind"] = json!("offline_fixture"),
            _ => unreachable!(),
        }
        std::fs::write(&path, serde_json::to_vec(&q).unwrap()).unwrap();
        assert!(load_qualified(root.path(), &p).is_err(), "guard {change}");
        assert!(
            snapshot::Snapshot::capture(root.path(), &p).is_err(),
            "snapshot guard {change}"
        );
    }
}
