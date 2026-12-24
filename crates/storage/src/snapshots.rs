//! Ciphertext snapshots at a pinned SQLite read transaction. LIF decides
//! authorization, deletion watermarks and restore eligibility, never this layer.
use crate::{Result, Storage, StorageError, connect};
use rusqlite::{
    Connection,
    backup::{Backup, StepResult},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMigration {
    pub owner: String,
    pub version: u32,
    pub checksum: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotReceipt {
    pub schema_version: u32,
    pub id: Uuid,
    pub path: PathBuf,
    pub memory_seq: u64,
    pub migrations: Vec<SnapshotMigration>,
    pub encrypted_sha256: String,
    pub encrypted_bytes: u64,
    pub elapsed_ms: u64,
}

fn scalar_head(connection: &Connection) -> Result<u64> {
    let head = connection.query_row(
        "SELECT memory_seq FROM sto_commit_state WHERE singleton=1",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    u64::try_from(head).map_err(|_| StorageError::Authentication)
}
fn verify(connection: &Connection) -> Result<()> {
    if connection.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))? != "ok" {
        return Err(StorageError::Authentication);
    }
    for pragma in ["PRAGMA cipher_integrity_check", "PRAGMA foreign_key_check"] {
        let mut statement = connection.prepare(pragma)?;
        let mut rows = statement.query([])?;
        if rows.next()?.is_some() {
            return Err(StorageError::Authentication);
        }
    }
    Ok(())
}
fn pinned_read(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Keep the exact main-file object readable and prevent replacement or
        // mutation while hashing and SQLCipher validation use its path.
        options.share_mode(1);
    }
    Ok(options.open(path)?)
}
fn digest_file(file: &mut File) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hash.finalize()), total))
}
impl Storage {
    pub fn migration_catalog(&self) -> Result<Vec<SnapshotMigration>> {
        self.read_view().query(|db| {
            db.query_map(
                "SELECT owner,version,checksum FROM sto_migrations ORDER BY owner,version",
                [],
                |row| {
                    Ok(SnapshotMigration {
                        owner: row.get(0)?,
                        version: row.get(1)?,
                        checksum: row.get(2)?,
                    })
                },
            )
        })
    }
    /// Real SQLite allocation ceiling for isolated fault tests. Not available
    /// in production builds; never changes the host volume or user quotas.
    #[cfg(feature = "fault-injection")]
    pub fn set_test_page_limit(&self, pages: Option<u32>) -> Result<()> {
        let connection = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        let pages = match pages {
            Some(value) => value,
            None => connection.query_row("PRAGMA page_count", [], |row| row.get::<_, u32>(0))?,
        };
        connection.pragma_update(None, "max_page_count", pages)?;
        Ok(())
    }
    /// `directory` is a Root-owned snapshot directory. Never overwrites a file.
    /// Both connections use the existing database key; this is not a portable
    /// recovery-key package, a blob backup, or a restore authorization.
    /// The guard must be nonblocking and deny on a policy/deletion change.
    pub fn create_snapshot(
        &self,
        directory: &Path,
        guard: impl Fn() -> Result<()>,
    ) -> Result<SnapshotReceipt> {
        guard()?;
        let info = fs::symlink_metadata(directory)?;
        if !info.is_dir() || info.file_type().is_symlink() {
            return Err(StorageError::Rejected(
                "snapshot directory unavailable".into(),
            ));
        }
        let directory = directory.canonicalize()?;
        let id = Uuid::new_v4();
        let partial = directory.join(format!("{id}.partial"));
        let final_path = directory.join(format!("{id}.db"));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?
            .sync_all()?;
        let began = Instant::now();
        let mut published = false;
        let result = (|| {
            let mut source = connect(&self.shared.path, &self.shared.key, true)?;
            let read = source.transaction()?;
            // This first read pins the WAL snapshot before any pages are copied.
            let memory_seq = scalar_head(&read)?;
            let migrations = read
                .prepare(
                    "SELECT owner,version,checksum FROM sto_migrations ORDER BY owner,version",
                )?
                .query_map([], |r| {
                    Ok(SnapshotMigration {
                        owner: r.get(0)?,
                        version: r.get(1)?,
                        checksum: r.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut target = connect(&partial, &self.shared.key, false)?;
            target.pragma_update(None, "synchronous", "FULL")?;
            {
                let backup = Backup::new(&read, &mut target)?;
                loop {
                    guard()?;
                    if began.elapsed() > Duration::from_secs(120) {
                        return Err(StorageError::Rejected("snapshot deadline exceeded".into()));
                    }
                    match backup.step(128)? {
                        StepResult::Done => break,
                        StepResult::More => {}
                        StepResult::Busy | StepResult::Locked => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        _ => {
                            return Err(StorageError::Rejected("snapshot step unavailable".into()));
                        }
                    }
                }
            }
            if scalar_head(&target)? != memory_seq {
                return Err(StorageError::Authentication);
            }
            verify(&target)?;
            target.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA journal_mode=DELETE;")?;
            drop(target);
            read.commit()?;
            OpenOptions::new().write(true).open(&partial)?.sync_all()?;
            let (encrypted_sha256, encrypted_bytes) = digest_file(&mut pinned_read(&partial)?)?;
            guard()?;
            // Atomic no-replace publication on the same filesystem. No partial
            // snapshot is ever named by a successful receipt.
            fs::hard_link(&partial, &final_path)?;
            published = true;
            if let Err(error) = OpenOptions::new()
                .write(true)
                .open(&final_path)
                .and_then(|file| file.sync_all())
            {
                let _ = fs::remove_file(&final_path);
                return Err(error.into());
            }
            guard()?;
            fs::remove_file(&partial)?;
            Ok(SnapshotReceipt {
                schema_version: 1,
                id,
                path: final_path.clone(),
                memory_seq,
                migrations,
                encrypted_sha256,
                encrypted_bytes,
                elapsed_ms: began.elapsed().as_millis().min(u64::MAX as u128) as u64,
            })
        })();
        if result.is_err() {
            if published {
                let _ = fs::remove_file(&final_path);
            }
            // Exact UUID-owned files only; no recursive deletion or user paths.
            for path in [
                &partial,
                &PathBuf::from(format!("{}-wal", partial.display())),
                &PathBuf::from(format!("{}-shm", partial.display())),
                &PathBuf::from(format!("{}-journal", partial.display())),
            ] {
                let _ = fs::remove_file(path);
            }
        }
        result
    }
    pub fn verify_snapshot(&self, receipt: &SnapshotReceipt) -> Result<()> {
        let mut pinned = pinned_read(&receipt.path)?;
        if receipt.schema_version != 1
            || digest_file(&mut pinned)?
                != (receipt.encrypted_sha256.clone(), receipt.encrypted_bytes)
        {
            return Err(StorageError::Authentication);
        }
        let connection = connect(&receipt.path, &self.shared.key, true)?;
        verify(&connection)?;
        if scalar_head(&connection)? != receipt.memory_seq {
            return Err(StorageError::Authentication);
        }
        let migrations = connection
            .prepare("SELECT owner,version,checksum FROM sto_migrations ORDER BY owner,version")?
            .query_map([], |r| {
                Ok(SnapshotMigration {
                    owner: r.get(0)?,
                    version: r.get(1)?,
                    checksum: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if migrations != receipt.migrations {
            return Err(StorageError::Authentication);
        }
        Ok(())
    }
}
