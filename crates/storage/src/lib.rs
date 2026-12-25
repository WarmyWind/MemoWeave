//! SQLCipher single-writer substrate. Inference/import workers never receive DatabaseKey.
pub mod backup_crypto;
pub mod blob_store;
pub mod key_provider;
pub mod outbox;
pub mod snapshots;
pub mod sqlite_health;
pub mod writer;
pub mod zip_extract;
pub use blob_store::*;
pub use key_provider::*;
pub use outbox::*;
pub use rusqlite;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use sha2::{Digest, Sha256};
pub use snapshots::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};
pub use writer::*;
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct DatabaseKey([u8; 32]);
impl DatabaseKey {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
    fn pragma_value(&self) -> zeroize::Zeroizing<String> {
        zeroize::Zeroizing::new(format!(
            "x'{}'",
            self.0
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("migration registration rejected: {0}")]
    Migration(String),
    #[error("database requires a migration unavailable in this build")]
    UnavailableMigration,
    #[error("SQLCipher encryption is unavailable")]
    EncryptionUnavailable,
    #[error("single writer is unavailable")]
    WriterUnavailable,
    #[error("command rejected: {0}")]
    Rejected(String),
    #[error("revision or idempotency conflict")]
    Conflict,
    #[error("domain command panicked; transaction rolled back")]
    CommandPanicked,
    #[error("storage I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("encrypted data authentication or format failed")]
    Authentication,
}
pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Clone)]
pub struct Migration {
    pub owner: &'static str,
    pub version: u32,
    pub tables: &'static [&'static str],
    pub sql: &'static str,
}

pub struct MigrationRegistry {
    migrations: BTreeMap<(&'static str, u32), Migration>,
    owners: BTreeMap<&'static str, &'static str>,
}

impl Default for MigrationRegistry {
    fn default() -> Self {
        let mut registry = Self {
            migrations: BTreeMap::new(),
            owners: BTreeMap::new(),
        };
        registry
            .register(writer::migration())
            .expect("static storage migration is valid");
        registry
    }
}

impl MigrationRegistry {
    pub fn register(&mut self, m: Migration) -> Result<()> {
        if m.version == 0 || m.owner.len() != 3 || !m.owner.bytes().all(|c| c.is_ascii_uppercase())
        {
            return Err(StorageError::Migration("invalid owner/version".into()));
        }
        if self.migrations.contains_key(&(m.owner, m.version)) {
            return Err(StorageError::Migration(format!(
                "duplicate {} version {}",
                m.owner, m.version
            )));
        }
        let prefix = m.owner.to_lowercase() + "_";
        for table in m.tables {
            if self.owners.get(table).is_some_and(|o| *o != m.owner) {
                return Err(StorageError::Migration(format!(
                    "table ownership conflict: {table}"
                )));
            }
            if !table.starts_with(&prefix)
                || !table
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err(StorageError::Migration(format!(
                    "table outside owner namespace: {table}"
                )));
            }
        }
        for table in m.tables {
            self.owners.insert(table, m.owner);
        }
        self.migrations.insert((m.owner, m.version), m);
        Ok(())
    }
    fn apply(&self, conn: &mut Connection) -> Result<()> {
        let mut versions: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
        for (owner, version) in self.migrations.keys() {
            versions.entry(owner).or_default().insert(*version);
        }
        for (owner, items) in versions {
            if items.iter().copied().ne(1..=items.len() as u32) {
                return Err(StorageError::Migration(format!(
                    "non-contiguous versions: {owner}"
                )));
            }
        }
        // Publish the schema changes and their catalog as one upgrade. If a
        // later migration fails, the previous build can still open the vault.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS sto_migrations(owner TEXT NOT NULL, version INTEGER NOT NULL, checksum TEXT NOT NULL, PRIMARY KEY(owner,version));")?;
        {
            let mut statement = tx.prepare("SELECT owner,version,checksum FROM sto_migrations")?;
            let applied = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in applied {
                let (owner, version, checksum) = row?;
                let Some(migration) = self.migrations.get(&(owner.as_str(), version)) else {
                    return Err(StorageError::UnavailableMigration);
                };
                if checksum != format!("{:x}", Sha256::digest(migration.sql.as_bytes())) {
                    return Err(StorageError::Migration(
                        "applied migration checksum differs".into(),
                    ));
                }
            }
        }
        for ((owner, version), m) in &self.migrations {
            let checksum = format!("{:x}", Sha256::digest(m.sql.as_bytes()));
            let applied = tx.query_row(
                "SELECT checksum FROM sto_migrations WHERE owner=?1 AND version=?2",
                rusqlite::params![owner, version],
                |r| r.get::<_, String>(0),
            );
            match applied {
                Ok(old) if old == checksum => continue,
                Ok(_) => {
                    return Err(StorageError::Migration(format!(
                        "applied migration changed: {owner}/{version}"
                    )));
                }
                Err(rusqlite::Error::QueryReturnedNoRows) => (),
                Err(e) => return Err(e.into()),
            }
            tx.execute_batch(m.sql)?;
            tx.execute(
                "INSERT INTO sto_migrations(owner,version,checksum) VALUES(?1,?2,?3)",
                rusqlite::params![owner, version, checksum],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// Default writer SQLite page cache (8 MiB) — cuts SQLCipher AES page decryptions
/// on hot B-tree and FTS5 paths while keeping Windows working-set lock pressure moderate.
const WRITER_CACHE_SIZE_KIB: i64 = -8_192;
/// Default pooled reader SQLite page cache (4 MiB per idle reader connection).
const READER_CACHE_SIZE_KIB: i64 = -4_096;
/// Bounded LRU prepared-statement cache capacity per connection.
const STATEMENT_CACHE_CAPACITY: usize = 64;
/// WAL auto-checkpoint threshold in 4 KiB pages (~4 MiB).
const WAL_AUTOCHECKPOINT_PAGES: i64 = 1_000;
/// Cap retained WAL file size after checkpoints (~32 MiB).
const WAL_JOURNAL_SIZE_LIMIT_BYTES: i64 = 32 * 1024 * 1024;
/// Trigger an opportunistic non-blocking passive checkpoint every N commits
/// when WAL exceeds 8 MiB and no interactive writers are waiting.
const PASSIVE_CHECKPOINT_COMMIT_INTERVAL: u64 = 128;
const PASSIVE_CHECKPOINT_WAL_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Default)]
struct PriorityState {
    interactive_waiters: usize,
    consecutive_interactive: usize,
}

#[derive(Default)]
struct TelemetryCounters {
    interactive_commits: AtomicU64,
    background_commits: AtomicU64,
    background_yields: AtomicU64,
    passive_checkpoints: AtomicU64,
    commits_since_checkpoint: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteTelemetry {
    pub interactive_commits: u64,
    pub background_commits: u64,
    pub background_yields: u64,
    pub passive_checkpoints: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WalCheckpointStatus {
    pub busy: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

struct Shared {
    path: PathBuf,
    key: DatabaseKey,
    connection: Mutex<Connection>,
    owners: BTreeMap<String, String>,
    readers: Mutex<ReadPool>,
    priority_state: Mutex<PriorityState>,
    priority_cv: Condvar,
    interactive_waiters_hint: AtomicUsize,
    telemetry: TelemetryCounters,
}
#[derive(Default)]
struct ReadPool {
    generation: u64,
    idle: Vec<Connection>,
}
struct ReadLease<'a> {
    shared: &'a Shared,
    generation: u64,
    connection: Option<Connection>,
}
impl Drop for ReadLease<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        if let Ok(mut pool) = self.shared.readers.lock()
            && pool.generation == self.generation
            && pool.idle.len() < 8
            && let Some(connection) = self.connection.take()
        {
            pool.idle.push(connection);
        }
    }
}

pub struct Storage {
    shared: Arc<Shared>,
}
pub struct ReadView {
    shared: Arc<Shared>,
}

pub struct ReadContext<'a> {
    connection: &'a Connection,
}
impl ReadContext<'_> {
    pub fn query_row<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        let mut stmt = self.connection.prepare_cached(sql)?;
        stmt.query_row(params, map)
    }
    pub fn query_map<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        let mut stmt = self.connection.prepare_cached(sql)?;
        let rows = stmt.query_map(params, map)?;
        rows.collect()
    }
}

fn connect(path: &Path, key: &DatabaseKey, readonly: bool) -> Result<Connection> {
    let flags = if readonly {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    };
    let conn = Connection::open_with_flags(path, flags)?;
    conn.pragma_update(None, "key", key.pragma_value().as_str())?;
    let version = conn
        .pragma_query_value(None, "cipher_version", |r| r.get::<_, String>(0))
        .map_err(|_| StorageError::EncryptionUnavailable)?;
    if version.is_empty() {
        return Err(StorageError::EncryptionUnavailable);
    }
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // Keep temporary B-trees/sorts in RAM and size page cache for SQLCipher decryption reuse.
    // Never set `mmap_size`, which is unsupported under SQLCipher.
    let _ = conn.pragma_update(None, "temp_store", "MEMORY");
    let _ = conn.pragma_update(
        None,
        "cache_size",
        if readonly {
            READER_CACHE_SIZE_KIB
        } else {
            WRITER_CACHE_SIZE_KIB
        },
    );
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE_CAPACITY);
    if readonly {
        conn.pragma_update(None, "query_only", true)?;
    }
    Ok(conn)
}

impl Storage {
    /// Only the OPS composition root holds this writer. Consumers receive read views or scoped commands.
    pub fn open(
        path: impl AsRef<Path>,
        key: DatabaseKey,
        migrations: &MigrationRegistry,
    ) -> Result<Self> {
        let mut connection = connect(path.as_ref(), &key, false)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        let _ = connection.pragma_update(None, "wal_autocheckpoint", WAL_AUTOCHECKPOINT_PAGES);
        let _ = connection.pragma_update(None, "journal_size_limit", WAL_JOURNAL_SIZE_LIMIT_BYTES);
        migrations.apply(&mut connection)?;
        Ok(Self {
            shared: Arc::new(Shared {
                path: path.as_ref().to_owned(),
                key,
                connection: Mutex::new(connection),
                owners: migrations
                    .owners
                    .iter()
                    .map(|(table, owner)| (table.to_string(), owner.to_string()))
                    .collect(),
                readers: Mutex::new(ReadPool::default()),
                priority_state: Mutex::new(PriorityState::default()),
                priority_cv: Condvar::new(),
                interactive_waiters_hint: AtomicUsize::new(0),
                telemetry: TelemetryCounters::default(),
            }),
        })
    }
    pub fn write_telemetry(&self) -> WriteTelemetry {
        WriteTelemetry {
            interactive_commits: self
                .shared
                .telemetry
                .interactive_commits
                .load(Ordering::Relaxed),
            background_commits: self
                .shared
                .telemetry
                .background_commits
                .load(Ordering::Relaxed),
            background_yields: self
                .shared
                .telemetry
                .background_yields
                .load(Ordering::Relaxed),
            passive_checkpoints: self
                .shared
                .telemetry
                .passive_checkpoints
                .load(Ordering::Relaxed),
        }
    }
    /// Non-blocking `PASSIVE` WAL checkpoint that folds committed WAL pages back
    /// into the main database without waiting on active readers.
    pub fn passive_checkpoint(&self) -> Result<WalCheckpointStatus> {
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
            conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        self.shared
            .telemetry
            .passive_checkpoints
            .fetch_add(1, Ordering::Relaxed);
        Ok(WalCheckpointStatus {
            busy: busy != 0,
            log_frames,
            checkpointed_frames,
        })
    }
    pub fn read_view(&self) -> ReadView {
        ReadView {
            shared: self.shared.clone(),
        }
    }
    /// Close idle read caches and prevent active old leases from returning to
    /// the pool. No permission decisions or query results are cached here.
    pub fn invalidate_read_cache(&self) -> Result<usize> {
        let mut readers = self
            .shared
            .readers
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        readers.generation = readers.generation.wrapping_add(1);
        let count = readers.idle.len();
        readers.idle.clear();
        Ok(count)
    }
    pub fn cipher_version(&self) -> Result<String> {
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        Ok(conn.pragma_query_value(None, "cipher_version", |r| r.get(0))?)
    }
    pub fn features(&self) -> Result<Vec<String>> {
        let conn = self
            .shared
            .connection
            .lock()
            .map_err(|_| StorageError::WriterUnavailable)?;
        let mut statement = conn.prepare("PRAGMA compile_options")?;
        Ok(statement
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

impl ReadView {
    /// SQLite itself enforces read-only access, independent of a statement's spelling.
    /// ```compile_fail
    /// use memoweave_storage::ReadView;
    /// fn forbidden(view: ReadView) { view.transaction(|_| Ok(())); }
    /// ```
    pub fn query<T>(&self, f: impl FnOnce(&ReadContext<'_>) -> rusqlite::Result<T>) -> Result<T> {
        let (generation, pooled) = {
            let mut pool = self
                .shared
                .readers
                .lock()
                .map_err(|_| StorageError::WriterUnavailable)?;
            (pool.generation, pool.idle.pop())
        };
        let conn = match pooled {
            Some(connection) => connection,
            None => read_connection(&self.shared.path, &self.shared.key)?,
        };
        // Do not hold the pool lock during SQL or the callback: nested reads
        // acquire another connection rather than waiting on themselves.
        let lease = ReadLease {
            shared: &self.shared,
            generation,
            connection: Some(conn),
        };
        Ok(f(&ReadContext {
            connection: lease.connection.as_ref().unwrap(),
        })?)
    }
}
fn read_connection(path: &Path, key: &DatabaseKey) -> Result<Connection> {
    let conn = connect(path, key, true)?;
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    conn.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Read { .. } | AuthAction::Select | AuthAction::Recursive => {
            Authorization::Allow
        }
        AuthAction::Pragma {
            pragma_name,
            pragma_value: None,
        } if pragma_name.eq_ignore_ascii_case("data_version") => Authorization::Allow,
        AuthAction::Function { function_name }
            if ![
                "readfile",
                "writefile",
                "load_extension",
                "sqlcipher_export",
            ]
            .contains(&function_name) =>
        {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }))?;
    Ok(conn)
}
