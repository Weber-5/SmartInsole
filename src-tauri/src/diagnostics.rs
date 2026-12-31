//! Arrival timestamps and local file integrity checks shared by recording and calibration.
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read},
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug)]
pub struct Arrival {
    pub at: Instant,
    pub wall: SystemTime,
}

impl Arrival {
    pub fn now() -> Self {
        Self {
            at: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    pub fn unix_ms(self) -> String {
        self.wall
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
            .to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Storage,
    Verify,
}

type Result<T> = std::result::Result<T, Failure>;

pub fn checked_directory(root: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(root).map_err(|_| Failure::Storage)?;
    if !meta.is_dir() || redirected(&meta) {
        return Err(Failure::Storage);
    }
    Ok(())
}

pub(crate) fn redirected(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

pub fn verify_file(path: &Path, hash: Sha256) -> Result<()> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| Failure::Verify)?;
    if !meta.is_file() || redirected(&meta) {
        return Err(Failure::Verify);
    }
    let mut file = std::fs::File::open(path).map_err(|_| Failure::Verify)?;
    let mut check = Sha256::new();
    let mut buffer = [0; 32768];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => check.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Failure::Verify),
        }
    }
    if check.finalize() != hash.finalize() {
        return Err(Failure::Verify);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_readback_rejects_missing_or_corrupt_files() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("calibration.json");
        let hash = Sha256::new().chain_update(b"original");
        assert_eq!(verify_file(&file, hash.clone()), Err(Failure::Verify));
        std::fs::write(&file, "original").unwrap();
        assert_eq!(verify_file(&file, hash.clone()), Ok(()));
        std::fs::write(&file, "changed").unwrap();
        assert_eq!(verify_file(&file, hash), Err(Failure::Verify));
    }
}
