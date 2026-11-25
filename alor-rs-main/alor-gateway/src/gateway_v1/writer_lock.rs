//! Kernel-owned lock: no stale PID/TTL and no broker-side lease.
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};

pub struct WriterLock {
    _file: File,
    path: PathBuf,
}

impl WriterLock {
    pub fn acquire(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        ensure!(path.is_absolute(), "V1 writer lock path must be absolute");
        let parent = path
            .parent()
            .context("writer lock parent missing")?
            .canonicalize()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                parent.metadata()?.permissions().mode() & 0o022 == 0,
                "writer lock directory must not be group/world writable"
            );
        }
        let path = parent.join(path.file_name().context("writer lock filename missing")?);
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "unsafe writer lock file"
            );
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&path)?;
        ensure!(file.metadata()?.is_file(), "writer lock is not regular");
        file.try_lock()
            .context("another V1 writer holds the lock")?;
        Ok(Self { _file: file, path })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflicting_process_is_excluded_and_lock_releases_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("writer.lock");
        let owner = WriterLock::acquire(&path).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "gateway_v1::writer_lock::tests::child_conflicting_lock",
            ])
            .env("ALOR_OWNED_LOCK_FIXTURE", &path)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(WriterLock::acquire(&path).is_err());
        drop(owner);
        assert!(WriterLock::acquire(path).is_ok());
    }
    #[test]
    fn child_conflicting_lock() {
        if let Some(path) = std::env::var_os("ALOR_OWNED_LOCK_FIXTURE") {
            assert!(WriterLock::acquire(PathBuf::from(path)).is_err());
        }
    }
}
