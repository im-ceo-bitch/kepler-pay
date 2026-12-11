//! Immutable local sandbox checkpoints. External trusted anchor publication is mandatory.
//! No production data or auto-restore. Unix private directory on encrypted storage only.
use spyderpay_domain::cards_payments::{
    security::{Anchor, MAX_SNAPSHOT_BYTES},
    CardLab, Fault,
};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointError {
    Config,
    Io,
    Domain(Fault),
}
impl From<Fault> for CheckpointError {
    fn from(e: Fault) -> Self {
        Self::Domain(e)
    }
}
impl From<std::io::Error> for CheckpointError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}
pub struct Checkpoints {
    root: PathBuf,
}
impl Checkpoints {
    pub fn open(root: &Path) -> Result<Self, CheckpointError> {
        let meta = fs::symlink_metadata(root)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(CheckpointError::Config);
        }
        #[cfg(unix)]
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(CheckpointError::Config);
        }
        #[cfg(not(unix))]
        return Err(CheckpointError::Config);
        #[cfg(unix)]
        Ok(Self {
            root: root.canonicalize()?,
        })
    }
    fn path(&self, generation: u64) -> PathBuf {
        self.root.join(format!("sandbox-{generation:020}.snapshot"))
    }
    /// A generation cannot be overwritten. An interrupted write is never accepted
    /// by restore; stop and investigate rather than overwriting it or guessing latest.
    pub fn save(
        &self,
        lab: &CardLab,
        key: &[u8; 32],
        previous: Option<Anchor>,
    ) -> Result<Anchor, CheckpointError> {
        let (bytes, anchor) = lab.checkpoint(key, previous)?;
        if let Some(prev) = previous {
            self.restore(key, prev)?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut f = options.open(self.path(anchor.generation))?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        File::open(&self.root)?.sync_all()?;
        Ok(anchor)
    }
    pub fn restore(&self, key: &[u8; 32], expected: Anchor) -> Result<CardLab, CheckpointError> {
        let path = self.path(expected.generation);
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file()
            || meta.file_type().is_symlink()
            || meta.len() > MAX_SNAPSHOT_BYTES as u64
        {
            return Err(CheckpointError::Config);
        }
        #[cfg(unix)]
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(CheckpointError::Config);
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_SNAPSHOT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(CardLab::restore(&bytes, key, expected)?)
    }
}
