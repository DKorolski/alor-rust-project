//! Explicit, file-pinned trust for the fixed ISS client; never changes OS roots.
use std::io::Read;
use std::path::PathBuf;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::super::digest;

pub const MAX_ROOT_CA_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TlsConfig {
    pub additional_root_ca: Option<RootCaPin>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootCaPin {
    pub path: PathBuf,
    pub sha256: String,
}

impl TlsConfig {
    pub fn validate(&self) -> Result<()> {
        self.certificate().map(|_| ())
    }

    pub(super) fn certificate(&self) -> Result<Option<reqwest::Certificate>> {
        let Some(pin) = &self.additional_root_ca else {
            return Ok(None);
        };
        ensure!(
            pin.sha256.len() == 64
                && pin
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "additional root CA requires an explicit lowercase SHA256"
        );
        ensure!(
            pin.path.is_absolute() && pin.path.canonicalize()? == pin.path,
            "additional root CA requires an absolute canonical path without symlinks"
        );
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(&pin.path).context("open additional root CA")?;
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file(),
            "additional root CA must be a regular file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                metadata.permissions().mode() & 0o022 == 0,
                "additional root CA must not be group/world writable"
            );
        }
        let mut raw = Vec::new();
        file.take((MAX_ROOT_CA_BYTES + 1) as u64)
            .read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= MAX_ROOT_CA_BYTES,
            "additional root CA size bound"
        );
        ensure!(
            digest(&raw) == pin.sha256,
            "additional root CA SHA256 mismatch"
        );
        let pem = std::str::from_utf8(&raw).context("additional root CA must be PEM")?;
        ensure!(
            pem.trim().starts_with("-----BEGIN CERTIFICATE-----")
                && pem.trim().ends_with("-----END CERTIFICATE-----")
                && pem.matches("-----BEGIN").count() == 1
                && pem.matches("-----END").count() == 1,
            "exactly one reviewed PEM root CA required"
        );
        let mut certificates =
            reqwest::Certificate::from_pem_bundle(&raw).context("parse additional root CA PEM")?;
        ensure!(
            certificates.len() == 1,
            "exactly one reviewed root CA required"
        );
        use rustls::pki_types::pem::PemObject;
        let der = rustls::pki_types::CertificateDer::from_pem_slice(&raw)?;
        rustls::RootCertStore::empty()
            .add(der)
            .context("parse additional root CA X509")?;
        Ok(certificates.pop())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow_oi::collector::io::IssTransport;

    const ROOT: &[u8] = include_bytes!("../../../fixtures/oi_tls/test_root.crt");

    fn fixture(raw: &[u8]) -> (tempfile::TempDir, TlsConfig) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap().join("root.crt");
        std::fs::write(&path, raw).unwrap();
        let tls = TlsConfig {
            additional_root_ca: Some(RootCaPin {
                path,
                sha256: digest(raw),
            }),
        };
        (directory, tls)
    }

    #[test]
    fn explicit_pinned_root_builds_only_the_fixed_https_iss_request() {
        let (_directory, tls) = fixture(ROOT);
        tls.validate().unwrap();
        IssTransport::with_tls(&tls).unwrap();
        assert!(TlsConfig::default().certificate().unwrap().is_none());
        assert_eq!(
            serde_json::from_str::<TlsConfig>("{}").unwrap(),
            TlsConfig::default()
        );
        assert!(
            serde_json::from_str::<TlsConfig>(r#"{"danger_accept_invalid_certs":true}"#).is_err()
        );
    }

    #[test]
    fn wrong_pin_or_changed_ca_is_rejected_before_client_setup() {
        let (_directory, mut tls) = fixture(ROOT);
        tls.additional_root_ca.as_mut().unwrap().sha256 = "a".repeat(64);
        assert!(IssTransport::with_tls(&tls).is_err());
        tls.additional_root_ca.as_mut().unwrap().sha256 = "A".repeat(64);
        assert!(tls.validate().is_err());
    }

    #[test]
    fn malformed_oversize_or_multiple_ca_files_are_rejected() {
        for raw in [
            b"not a certificate".to_vec(),
            b"-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n".to_vec(),
            vec![b'x'; MAX_ROOT_CA_BYTES + 1],
            [ROOT, ROOT].concat(),
        ] {
            let (_directory, tls) = fixture(&raw);
            assert!(tls.validate().is_err());
        }
    }

    #[test]
    fn root_path_must_be_absolute_and_canonical() {
        let (_directory, mut tls) = fixture(ROOT);
        tls.additional_root_ca.as_mut().unwrap().path = PathBuf::from("root.crt");
        assert!(tls.validate().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_writable_root_ca_are_rejected() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (directory, mut tls) = fixture(ROOT);
        let pin = tls.additional_root_ca.as_mut().unwrap();
        let original = pin.path.clone();
        let alias = directory.path().canonicalize().unwrap().join("alias.crt");
        symlink(&original, &alias).unwrap();
        pin.path = alias;
        assert!(tls.validate().is_err());
        tls.additional_root_ca.as_mut().unwrap().path = original.clone();
        std::fs::set_permissions(original, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert!(tls.validate().is_err());
    }
}
