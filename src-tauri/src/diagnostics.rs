//! Local T04 evidence shared by the two transports. Callers own all protocol
//! decisions. A file stays partial until the complete byte stream is read back.
use std::{
    fmt::Write as _,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::TempPath;
use tokio::{
    fs,
    io::{AsyncWriteExt, BufWriter},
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
    Metadata,
    Storage,
    Verify,
}

type Result<T> = std::result::Result<T, Failure>;

pub fn version(label: &str) -> Result<&str> {
    let label = label.trim();
    if label.is_empty() {
        return Ok("未知");
    }
    if label.chars().count() > 32
        || label
            .chars()
            .any(|c| !c.is_alphanumeric() && !" ._+-".contains(c))
        || (label.replace(['-', ' ', '.'], "").len() == 12
            && label
                .chars()
                .all(|c| c.is_ascii_hexdigit() || "- .".contains(c)))
    {
        return Err(Failure::Metadata);
    }
    Ok(label)
}

pub fn hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(hex, "{b:02X}").unwrap();
    }
    hex
}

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

pub struct Journal {
    path: PathBuf,
    writer: BufWriter<fs::File>,
    hash: Sha256,
    records: u64,
    origin: Instant,
    last_record: Option<Instant>,
    out_of_order: bool,
}

impl Journal {
    pub async fn create(root: &Path, stem: &str, origin: Instant) -> Result<Self> {
        if !stem.starts_with("T04-")
            || !stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(Failure::Metadata);
        }
        fs::create_dir_all(root)
            .await
            .map_err(|_| Failure::Storage)?;
        checked_directory(root)?;
        let path = root.join(format!("{stem}.partial"));
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .map_err(|_| Failure::Storage)?;
        Ok(Self {
            path,
            writer: BufWriter::with_capacity(32768, file),
            hash: Sha256::new(),
            records: 0,
            origin,
            last_record: None,
            out_of_order: false,
        })
    }

    pub fn out_of_order(&self, time: Arrival) -> bool {
        self.out_of_order || self.last_record.is_some_and(|last| time.at < last)
    }

    pub async fn append(&mut self, time: Arrival, mut event: Value) -> Result<()> {
        if self.last_record.is_some_and(|last| time.at < last) {
            event["outOfOrder"] = true.into();
            self.out_of_order = true;
        }
        self.last_record = self.last_record.max(Some(time.at));
        event["recordNo"] = (self.records + 1).to_string().into();
        event["rxNs"] = time
            .at
            .duration_since(self.origin)
            .as_nanos()
            .to_string()
            .into();
        event["unixMs"] = time.unix_ms().into();
        let mut line = serde_json::to_vec(&event).map_err(|_| Failure::Storage)?;
        line.push(b'\n');
        self.writer
            .write_all(&line)
            .await
            .map_err(|_| Failure::Storage)?;
        self.hash.update(&line);
        self.records += 1;
        Ok(())
    }

    pub async fn flush(&mut self) -> Result<()> {
        self.writer.flush().await.map_err(|_| Failure::Storage)
    }

    pub async fn publish(mut self, complete: bool) -> Result<String> {
        self.flush().await?;
        self.writer
            .get_ref()
            .sync_all()
            .await
            .map_err(|_| Failure::Storage)?;
        drop(self.writer);
        let path = self.path;
        tokio::task::spawn_blocking(move || {
            checked_directory(path.parent().ok_or(Failure::Storage)?)?;
            verify_file(&path, self.hash)?;
            let destination = path.with_extension(if complete {
                "jsonl"
            } else {
                "incomplete.jsonl"
            });
            let name = destination
                .file_name()
                .ok_or(Failure::Storage)?
                .to_string_lossy()
                .into_owned();
            // On failure preserve both the partial file and any pre-existing destination.
            let mut pending = TempPath::try_from_path(path).map_err(|_| Failure::Storage)?;
            pending.disable_cleanup(true);
            pending
                .persist_noclobber(destination)
                .map_err(|_| Failure::Storage)?;
            Ok(name)
        })
        .await
        .map_err(|_| Failure::Verify)?
    }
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

// In developer tests only, check the real Rust writer against the independent
// Node reader. These files never leave the test's private temporary directory.
#[cfg(test)]
pub fn run_fixture(path: &Path, name: &str) -> std::process::Output {
    use std::process::Command;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("diagnostics");
    std::fs::create_dir(&dir).unwrap();
    std::fs::copy(path.join(name), dir.join(name)).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../verification/sample-evidence.mjs");
    Command::new("node")
        .arg(script)
        .arg(name)
        .env("SMARTSOLE_DATA_DIR", root.path())
        .output()
        .expect("Node.js is required for the T04 handoff contract")
}

#[cfg(test)]
pub fn check_fixture(path: &Path, name: &str, complete: bool) -> Value {
    let output = run_fixture(path, name);
    assert_eq!(
        output.status.code(),
        Some(if complete { 0 } else { 2 }),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["hardwareVerified"], false);
    assert_eq!(result["sha256"].as_str().unwrap().len(), 64);
    assert!(!result.to_string().contains("hex"));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn never_overwrite_or_publish_corrupt_evidence() {
        let root = tempfile::tempdir().unwrap();
        let start = Arrival::now();
        for stem in ["T04-../../escape", "T04-X.txt", "other"] {
            assert!(Journal::create(root.path(), stem, start.at).await.is_err());
        }
        let mut file = Journal::create(root.path(), "T04-demo", start.at)
            .await
            .unwrap();
        file.append(start, serde_json::json!({"type":"header"}))
            .await
            .unwrap();
        assert!(
            Journal::create(root.path(), "T04-demo", start.at)
                .await
                .is_err()
        );
        let original = root.path().join("T04-demo.jsonl");
        std::fs::write(&original, "existing").unwrap();
        assert_eq!(file.publish(true).await, Err(Failure::Storage));
        assert_eq!(std::fs::read(original).unwrap(), b"existing");
        assert!(root.path().join("T04-demo.partial").exists());
        let mut file = Journal::create(root.path(), "T04-bad", start.at)
            .await
            .unwrap();
        file.append(start, serde_json::json!({"type":"header"}))
            .await
            .unwrap();
        file.flush().await.unwrap();
        std::fs::write(&file.path, "modified").unwrap();
        assert_eq!(file.publish(true).await, Err(Failure::Verify));
        assert!(root.path().join("T04-bad.partial").exists());
        assert!(!root.path().join("T04-bad.jsonl").exists());
    }
}
