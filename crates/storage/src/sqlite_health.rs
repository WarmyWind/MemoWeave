//! Point-in-time SQLite `VACUUM INTO` snapshot, health diagnostics & WAL maintenance.
use crate::{DatabaseKey, Result, Storage, StorageError, connect};
use std::{fs, path::Path};

#[derive(Debug, Clone)]
pub struct SqliteHealthSnapshot {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    pub page_count: u64,
    pub freelist_pages: u64,
    pub integrity_ok: bool,
    pub integrity_message: String,
}

#[derive(Debug, Clone)]
pub struct SqliteMaintenanceResult {
    pub before_db_bytes: u64,
    pub after_db_bytes: u64,
    pub before_wal_bytes: u64,
    pub after_wal_bytes: u64,
    pub integrity_ok: bool,
    pub integrity_message: String,
    pub checkpoint_busy: bool,
}

fn file_len_or_zero(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn companion_path(db: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

fn collect_check_rows(conn: &rusqlite::Connection, pragma: &str) -> Result<(bool, String)> {
    let mut stmt = conn.prepare(pragma)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let ok = rows.len() == 1 && rows[0].eq_ignore_ascii_case("ok");
    let msg = if rows.is_empty() {
        "empty".into()
    } else {
        rows.join("; ")
    };
    Ok((ok, msg))
}

pub fn verify_sqlite_file(
    path: &Path,
    key: &DatabaseKey,
    full_integrity: bool,
) -> Result<(bool, String)> {
    let conn = connect(path, key, true)?;
    let pragma = if full_integrity {
        "PRAGMA integrity_check"
    } else {
        "PRAGMA quick_check"
    };
    let (ok, msg) = collect_check_rows(&conn, pragma)?;
    if !ok {
        return Ok((false, msg));
    }
    let mut stmt = conn.prepare("PRAGMA cipher_integrity_check")?;
    let mut rows = stmt.query([])?;
    if rows.next()?.is_some() {
        return Ok((false, "cipher_integrity_check failed".into()));
    }
    Ok((true, msg))
}

impl Storage {
    /// Create a consistent point-in-time SQLite snapshot using `VACUUM INTO` on a dedicated
    /// connection so the live writer connection is never blocked or corrupted.
    pub fn vacuum_into(&self, dest: &Path) -> Result<()> {
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }
        let Some(dest_str) = dest.to_str() else {
            return Err(StorageError::Rejected("invalid snapshot target path".into()));
        };
        let conn = connect(&self.shared.path, &self.shared.key, false)?;
        conn.execute("VACUUM INTO ?1", rusqlite::params![dest_str])?;
        Ok(())
    }

    pub fn db_health(&self) -> Result<SqliteHealthSnapshot> {
        let db_path = &self.shared.path;
        let wal_path = companion_path(db_path, "-wal");
        let shm_path = companion_path(db_path, "-shm");
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        let page_count: u64 = conn.pragma_query_value(None, "page_count", |r| r.get::<_, i64>(0))?
            .max(0) as u64;
        let freelist_pages: u64 =
            conn.pragma_query_value(None, "freelist_count", |r| r.get::<_, i64>(0))?
                .max(0) as u64;
        let (integrity_ok, integrity_message) = collect_check_rows(&conn, "PRAGMA quick_check")?;
        drop(conn);
        Ok(SqliteHealthSnapshot {
            db_bytes: file_len_or_zero(db_path),
            wal_bytes: file_len_or_zero(&wal_path),
            shm_bytes: file_len_or_zero(&shm_path),
            page_count,
            freelist_pages,
            integrity_ok,
            integrity_message,
        })
    }

    pub fn run_maintenance(&self) -> Result<SqliteMaintenanceResult> {
        let db_path = &self.shared.path;
        let wal_path = companion_path(db_path, "-wal");
        let before_db_bytes = file_len_or_zero(db_path);
        let before_wal_bytes = file_len_or_zero(&wal_path);
        // Evict idle pooled read connections BEFORE checkpointing so they do not hold stale
        // WAL read-marks or pre-ANALYZE prepared-statement plans.
        let _ = self.invalidate_read_cache();
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        // Refresh SQLite query planner statistics (`sqlite_stat1`) with bounded cost across ALL tables
        // (including read-only queried tables that never ran SELECT on the writer connection) BEFORE
        // truncating WAL so the final WAL stays clean (0 bytes).
        let _ = conn.execute_batch("PRAGMA analysis_limit=400; ANALYZE; PRAGMA analysis_limit=0;");
        let (busy, _, _): (i64, i64, i64) =
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let (integrity_ok, integrity_message) = collect_check_rows(&conn, "PRAGMA quick_check")?;
        drop(conn);
        // Also evict any reader leased during maintenance so fresh readers load updated `sqlite_stat1`.
        let _ = self.invalidate_read_cache();
        Ok(SqliteMaintenanceResult {
            before_db_bytes,
            after_db_bytes: file_len_or_zero(db_path),
            before_wal_bytes,
            after_wal_bytes: file_len_or_zero(&wal_path),
            integrity_ok,
            integrity_message,
            checkpoint_busy: busy != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DatabaseKey, MigrationRegistry, Storage};

    #[test]
    fn vacuum_into_and_health_and_maintenance_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("main.db");
        let key_bytes = [0x42u8; 32];
        let storage = Storage::open(
            &db_path,
            DatabaseKey::from_bytes(key_bytes),
            &MigrationRegistry::default(),
        )
        .unwrap();
        let health = storage.db_health().unwrap();
        assert!(health.integrity_ok);
        assert!(health.page_count >= 1);
        assert!(health.db_bytes > 0);

        let snap_path = dir.path().join("snap.db");
        storage.vacuum_into(&snap_path).unwrap();
        let (ok, msg) = verify_sqlite_file(&snap_path, &DatabaseKey::from_bytes(key_bytes), true).unwrap();
        assert!(ok, "verify failed: {msg}");

        let maint = storage.run_maintenance().unwrap();
        assert!(maint.integrity_ok);
        assert_eq!(maint.after_wal_bytes, 0);
    }
}
