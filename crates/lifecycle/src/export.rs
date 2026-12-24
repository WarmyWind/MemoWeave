//! Portable, per-object files. Root owns the scope and destination; providers
//! own serialization. No private business table is read by this coordinator.
use crate::LifecycleError;
use memoweave_domain::{ports::*, *};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PortableSchemaVersion {
    pub owner: String,
    pub version: u32,
    pub checksum: String,
}
pub const MAX_PORTABLE_BYTES: usize = 4 * 1024 * 1024;
pub type ExportGate = Arc<dyn Fn(&LifecycleCommand) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportManifest {
    pub schema_version: u32,
    pub operation: RunId,
    pub epochs: Epochs,
    pub memory_seq: u64,
    pub schema: Vec<PortableSchemaVersion>,
    pub created_at: TimeMark,
    pub targets: Vec<SourceRef>,
    pub objects: Vec<ExportObject>,
    pub originals: Vec<ExportOriginal>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportObject {
    pub module_id: String,
    pub kind: PortableKind,
    pub revision: RevisionRef,
    pub sha256: String,
    pub bytes: u64,
    pub relative_path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportOriginal {
    pub source: SourceRef,
    pub source_revision: RevisionRef,
    pub sha256: String,
    pub bytes: u64,
    pub relative_path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportItemState {
    Written,
    VerifiedExisting,
    Failed { code: String },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportItemResult {
    pub relative_path: String,
    pub state: ExportItemState,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExportProgress {
    pub operation: RunId,
    pub directory: PathBuf,
    pub manifest: Option<PathBuf>,
    pub complete: bool,
    pub items: Vec<ExportItemResult>,
    pub independently_copied: true_marker::Independent,
}
mod true_marker {
    use schemars::JsonSchema;
    use serde::{Deserialize, Serialize};
    #[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
    #[serde(rename_all = "snake_case")]
    pub enum Independent {
        OutsideManagedDeletionBoundary,
    }
}
pub struct ExportPlan {
    pub(crate) manifest: ExportManifest,
    pub(crate) files: BTreeMap<String, Zeroizing<Vec<u8>>>,
    command: LifecycleCommand,
    gate: ExportGate,
}
pub struct OriginalInput {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub bytes: Vec<u8>,
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_revision(r: &RevisionRef) -> bool {
    r.number > 0 && r.number <= MAX_WIRE_INTEGER
}
fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
pub(crate) fn safe_relative(value: &str) -> bool {
    let p = Path::new(value);
    !p.is_absolute()
        && value.len() < 200
        && !value.contains('\\')
        && !value.contains(':')
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}
fn guard(command: &LifecycleCommand, gate: &ExportGate) -> Result<(), LifecycleError> {
    if !matches!(command.action, LifecycleAction::Export)
        || command.targets.is_empty()
        || command.targets.len() > 10000
        || command.scope.epochs.validate().is_err()
        || command
            .targets
            .iter()
            .any(|s| s.validate().is_err() || !command.scope.allowed_sources.contains(s))
        || !(gate)(command)
    {
        return Err(LifecycleError::NotAuthorized);
    }
    Ok(())
}
impl ExportPlan {
    pub(crate) fn check_current(&self) -> bool {
        guard(&self.command, &self.gate).is_ok()
    }
    pub fn collect(
        command: LifecycleCommand,
        providers: &[Arc<dyn LifecycleParticipant>],
        memory_seq: u64,
        schema: Vec<memoweave_storage::SnapshotMigration>,
        created_at: TimeMark,
        gate: ExportGate,
    ) -> Result<Self, LifecycleError> {
        guard(&command, &gate)?;
        if memory_seq > MAX_WIRE_INTEGER || created_at.validate().is_err() || providers.len() > 32 {
            return Err(LifecycleError::Invalid);
        }
        let mut seen = BTreeSet::new();
        let mut files = BTreeMap::new();
        let mut objects = Vec::new();
        let mut modules = BTreeSet::new();
        let mut total = 0usize;
        for provider in providers {
            let module = provider.module_id();
            if !modules.insert(module) || !provider.capabilities().export {
                return Err(LifecycleError::Unsupported);
            }
            let mut cursor = None;
            let mut cursors = BTreeSet::new();
            loop {
                guard(&command, &gate)?;
                let page = provider
                    .export(&command, cursor.as_deref(), 128)
                    .map_err(|_| LifecycleError::Persistence)?;
                if page.objects.len() > 128 {
                    return Err(LifecycleError::Invalid);
                }
                for object in page.objects {
                    if object.module_id != module
                        || !valid_revision(&object.revision)
                        || object.sources.len() > 10000
                        || object.related_entities.len() > 4096
                        || object.sources.iter().any(|s| !command.targets.contains(s))
                        || !seen.insert(object.revision.revision_id)
                    {
                        return Err(LifecycleError::NotAuthorized);
                    }
                    let mut body =
                        serde_json::to_vec(&object).map_err(|_| LifecycleError::Invalid)?;
                    body.push(b'\n');
                    total = total
                        .checked_add(body.len())
                        .ok_or(LifecycleError::Invalid)?;
                    if body.len() > MAX_PORTABLE_BYTES
                        || objects.len() >= 100000
                        || total > 256 * 1024 * 1024
                    {
                        return Err(LifecycleError::Invalid);
                    }
                    let relative_path =
                        format!("objects/{}-{}.jsonl", module, object.revision.revision_id);
                    objects.push(ExportObject {
                        module_id: module.into(),
                        kind: object.kind,
                        revision: object.revision,
                        sha256: sha256(&body),
                        bytes: body.len() as u64,
                        relative_path: relative_path.clone(),
                    });
                    files.insert(relative_path, Zeroizing::new(body));
                }
                if let Some(next) = page.next {
                    if next.len() > 256 || !cursors.insert(next.clone()) {
                        return Err(LifecycleError::Invalid);
                    }
                    cursor = Some(next)
                } else {
                    break;
                }
            }
        }
        guard(&command, &gate)?;
        objects.sort_by_key(|o| o.relative_path.clone());
        let manifest = ExportManifest {
            schema_version: 1,
            operation: command.operation_id,
            epochs: command.scope.epochs.clone(),
            memory_seq,
            schema: schema
                .into_iter()
                .map(|s| PortableSchemaVersion {
                    owner: s.owner,
                    version: s.version,
                    checksum: s.checksum,
                })
                .collect(),
            created_at,
            targets: command.targets.clone(),
            objects,
            originals: vec![],
        };
        Ok(Self {
            manifest,
            files,
            command,
            gate,
        })
    }
    /// Root must independently authorize every original. Missing originals are
    /// reported by its ING adapter, never synthesized from representation text.
    pub fn add_original(&mut self, input: OriginalInput) -> Result<(), LifecycleError> {
        guard(&self.command, &self.gate)?;
        if !self.command.targets.contains(&input.source)
            || !valid_revision(&input.revision)
            || input.bytes.len() > 32 * 1024 * 1024
            || self
                .files
                .values()
                .map(|v| v.len())
                .sum::<usize>()
                .saturating_add(input.bytes.len())
                > 256 * 1024 * 1024
            || self
                .manifest
                .originals
                .iter()
                .any(|o| o.source == input.source)
        {
            return Err(LifecycleError::Invalid);
        }
        let source = self
            .manifest
            .objects
            .iter()
            .find(|o| {
                o.kind == PortableKind::Source
                    && o.revision == input.revision
                    && o.module_id == "ING"
            })
            .ok_or(LifecycleError::Invalid)?;
        let stored: PortableObject = serde_json::from_slice(
            self.files
                .get(&source.relative_path)
                .ok_or(LifecycleError::Invalid)?,
        )
        .map_err(|_| LifecycleError::Invalid)?;
        let record = &stored.body["record"];
        if record["source"]
            != serde_json::to_value(&input.source).map_err(|_| LifecycleError::Invalid)?
            || record["content_sha256"].as_str() != Some(sha256(&input.bytes).as_str())
            || record["content_bytes"].as_u64() != Some(input.bytes.len() as u64)
        {
            return Err(LifecycleError::Invalid);
        }
        let relative_path = format!("originals/{}.bin", input.revision.revision_id);
        self.manifest.originals.push(ExportOriginal {
            source: input.source,
            source_revision: input.revision,
            sha256: sha256(&input.bytes),
            bytes: input.bytes.len() as u64,
            relative_path: relative_path.clone(),
        });
        self.files
            .insert(relative_path, Zeroizing::new(input.bytes));
        Ok(())
    }
    pub fn manifest(&self) -> &ExportManifest {
        &self.manifest
    }
    pub fn write(&self, root: &Path) -> Result<ExportProgress, LifecycleError> {
        guard(&self.command, &self.gate)?;
        let directory = owned_directory(root)?.join(self.command.operation_id.to_string());
        match fs::create_dir(&directory) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                checked_dir(&directory)?;
            }
            Err(_) => return Err(LifecycleError::Persistence),
        }
        for name in ["objects", "originals"] {
            let path = directory.join(name);
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    checked_dir(&path)?;
                }
                Err(_) => return Err(LifecycleError::Persistence),
            }
        }
        let mut items = Vec::new();
        let mut complete = true;
        for (relative, bytes) in &self.files {
            if guard(&self.command, &self.gate).is_err() {
                items.push(ExportItemResult {
                    relative_path: relative.clone(),
                    state: ExportItemState::Failed {
                        code: "scope_changed".into(),
                    },
                });
                complete = false;
                continue;
            }
            let path = directory.join(relative);
            let state = match verified_read(&path, bytes.len() as u64, &sha256(bytes)) {
                Ok(_) => ExportItemState::VerifiedExisting,
                Err(_) if !path.exists() => match publish(&path, bytes) {
                    Ok(()) => ExportItemState::Written,
                    Err(_) => ExportItemState::Failed {
                        code: "write_failed".into(),
                    },
                },
                Err(_) => ExportItemState::Failed {
                    code: "existing_file_mismatch".into(),
                },
            };
            if matches!(state, ExportItemState::Failed { .. }) {
                complete = false
            }
            items.push(ExportItemResult {
                relative_path: relative.clone(),
                state,
            });
        }
        let mut manifest = None;
        if complete && guard(&self.command, &self.gate).is_ok() {
            let path = directory.join("manifest.json");
            let body =
                serde_json::to_vec_pretty(&self.manifest).map_err(|_| LifecycleError::Invalid)?;
            if verified_read(&path, body.len() as u64, &sha256(&body)).is_ok()
                || (!path.exists() && publish(&path, &body).is_ok())
            {
                manifest = Some(path)
            } else {
                complete = false
            }
        } else {
            complete = false
        }
        Ok(ExportProgress {
            operation: self.command.operation_id,
            directory,
            manifest,
            complete,
            items,
            independently_copied: true_marker::Independent::OutsideManagedDeletionBoundary,
        })
    }
}
fn checked_dir(path: &Path) -> Result<(), LifecycleError> {
    let m = fs::symlink_metadata(path).map_err(|_| LifecycleError::Persistence)?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err(LifecycleError::Invalid);
    }
    Ok(())
}
pub(crate) fn owned_directory(path: &Path) -> Result<PathBuf, LifecycleError> {
    checked_dir(path)?;
    path.canonicalize().map_err(|_| LifecycleError::Persistence)
}
pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<(), LifecycleError> {
    let parent = path.parent().ok_or(LifecycleError::Invalid)?;
    checked_dir(parent)?;
    let temporary = parent.join(format!("{}.partial", RunId::new()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|_| LifecycleError::Persistence)?;
        file.write_all(bytes)
            .map_err(|_| LifecycleError::Persistence)?;
        file.sync_all().map_err(|_| LifecycleError::Persistence)?;
        drop(file);
        fs::hard_link(&temporary, path).map_err(|_| LifecycleError::Persistence)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result
}
pub(crate) fn bounded_read(path: &Path, limit: u64) -> Result<Vec<u8>, LifecycleError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| LifecycleError::Persistence)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > limit {
        return Err(LifecycleError::Invalid);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let file = options
        .open(path)
        .map_err(|_| LifecycleError::Persistence)?;
    let mut body = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut body)
        .map_err(|_| LifecycleError::Persistence)?;
    if body.len() as u64 > limit {
        return Err(LifecycleError::Invalid);
    }
    Ok(body)
}
pub(crate) fn verified_read(
    path: &Path,
    bytes: u64,
    hash: &str,
) -> Result<Vec<u8>, LifecycleError> {
    if bytes > 32 * 1024 * 1024 + 16 || !valid_hash(hash) {
        return Err(LifecycleError::Invalid);
    }
    let body = bounded_read(path, bytes)?;
    if body.len() as u64 != bytes || sha256(&body) != hash {
        return Err(LifecycleError::Invalid);
    }
    Ok(body)
}
/// Isolated portable library. Import is transactional and never grants query,
/// capture or execution permission to a production profile.
pub fn import_isolated(
    directory: &Path,
    storage: &memoweave_storage::Storage,
) -> Result<u64, LifecycleError> {
    require_isolated_storage(storage)?;
    let directory = owned_directory(directory)?;
    checked_dir(&directory.join("objects"))?;
    checked_dir(&directory.join("originals"))?;
    let raw = bounded_read(&directory.join("manifest.json"), 16 * 1024 * 1024)?;
    let manifest: ExportManifest =
        serde_json::from_slice(&raw).map_err(|_| LifecycleError::Invalid)?;
    store_isolated(
        storage,
        &manifest,
        sha256(&raw),
        |path, bytes, hash| verified_read(&directory.join(path), bytes, hash),
        || true,
    )
}

// Query schema metadata only. Both portable tables must exist in a database
// without any operational module's tables.
const ISOLATED_SCHEMA: &str = "SELECT
    (SELECT count(*) FROM sqlite_master WHERE type='table'
        AND name IN ('lif_imported_objects', 'lif_imported_originals')) = 2
    AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table'
        AND name NOT GLOB 'sqlite_*' AND name NOT GLOB 'sto_*' AND name NOT GLOB 'lif_*')";
const ISOLATION_CHANGED: &str = "portable import requires isolated storage";

pub(crate) fn require_isolated_storage(
    storage: &memoweave_storage::Storage,
) -> Result<(), LifecycleError> {
    let isolated = storage
        .read_view()
        .query(|db| db.query_row(ISOLATED_SCHEMA, [], |row| row.get::<_, bool>(0)))
        .map_err(|_| LifecycleError::Persistence)?;
    if !isolated {
        return Err(LifecycleError::NotAuthorized);
    }
    Ok(())
}

pub(crate) fn read_portable_object(
    manifest: &ExportManifest,
    item: &ExportObject,
    body: &[u8],
) -> Result<PortableObject, LifecycleError> {
    let object: PortableObject = serde_json::from_slice(body).map_err(|_| LifecycleError::Invalid)?;
    if object.revision != item.revision
        || object.kind != item.kind
        || object.module_id != item.module_id
        || object.sources.len() > 10000
        || object.related_entities.len() > 4096
        || object.sources.iter().any(|source| !manifest.targets.contains(source))
    {
        return Err(LifecycleError::Invalid);
    }
    Ok(object)
}

pub(crate) fn store_isolated<B: AsRef<[u8]>>(
    storage: &memoweave_storage::Storage,
    manifest: &ExportManifest,
    manifest_sha256: String,
    read_verified: impl Fn(&str, u64, &str) -> Result<B, LifecycleError>,
    live: impl Fn() -> bool,
) -> Result<u64, LifecycleError> {
    if !live() {
        return Err(LifecycleError::NotAuthorized);
    }
    validate_manifest(manifest)?;
    let mut objects = Vec::new();
    for item in &manifest.objects {
        let body = read_verified(&item.relative_path, item.bytes, &item.sha256)?;
        read_portable_object(manifest, item, body.as_ref())?;
        objects.push((item, body));
    }
    let mut originals = Vec::new();
    for item in &manifest.originals {
        let bytes = read_verified(&item.relative_path, item.bytes, &item.sha256)?;
        originals.push((item, bytes));
    }
    let writer = storage
        .module_writer("LIF")
        .map_err(|_| LifecycleError::Persistence)?;
    const REVOKED: &str = "isolated import authorization ended";
    writer
        .command(
            &memoweave_storage::CommandSpec {
                idempotency_key: format!("lif:import:{}", manifest.operation),
                input_hash: manifest_sha256,
                epochs: manifest.epochs.clone(),
                compare_and_swap: vec![],
            },
            || {
                if live() {
                    Ok(())
                } else {
                    Err(memoweave_storage::StorageError::Rejected(REVOKED.into()))
                }
            },
            |tx| {
                if !tx.query_row(ISOLATED_SCHEMA, [], |row| row.get::<_, bool>(0))? {
                    return Err(memoweave_storage::StorageError::Rejected(
                        ISOLATION_CHANGED.into(),
                    ));
                }
                for (item, body) in &objects {
                    tx.execute(
                        "INSERT INTO lif_imported_objects VALUES(?1,?2,?3,?4,?5,?6,?7)",
                        rusqlite::params![
                            manifest.operation.to_string(),
                            item.revision.revision_id.to_string(),
                            item.module_id,
                            item.revision.entity_id.to_string(),
                            item.revision.number as i64,
                            item.sha256,
                            String::from_utf8_lossy(body.as_ref()).as_ref()
                        ],
                    )?;
                }
                for (item, body) in &originals {
                    tx.execute(
                        "INSERT INTO lif_imported_originals VALUES(?1,?2,?3,?4)",
                        rusqlite::params![
                            manifest.operation.to_string(),
                            item.source_revision.revision_id.to_string(),
                            item.sha256,
                            body.as_ref()
                        ],
                    )?;
                }
                tx.emit(
                    "lifecycle.portable_imported",
                    serde_json::json!({"operation":manifest.operation,"objects":objects.len()}),
                )?;
                Ok(serde_json::json!({"objects":objects.len()}))
            },
        )
        .map_err(|error| match error {
            memoweave_storage::StorageError::Rejected(reason)
                if reason == REVOKED || reason == ISOLATION_CHANGED =>
            {
                LifecycleError::NotAuthorized
            }
            memoweave_storage::StorageError::Conflict => LifecycleError::Stale,
            _ => LifecycleError::Persistence,
        })?;
    Ok(objects.len() as u64)
}
pub fn portable_migration() -> memoweave_storage::Migration {
    memoweave_storage::Migration {
        owner: "LIF",
        version: 2,
        tables: &["lif_imported_objects", "lif_imported_originals"],
        sql: "CREATE TABLE lif_imported_objects(operation_id TEXT NOT NULL,revision_id TEXT NOT NULL,module_id TEXT NOT NULL,entity_id TEXT NOT NULL,number INTEGER NOT NULL,sha256 TEXT NOT NULL,body_json TEXT NOT NULL,PRIMARY KEY(operation_id,revision_id)); CREATE TABLE lif_imported_originals(operation_id TEXT NOT NULL,revision_id TEXT NOT NULL,sha256 TEXT NOT NULL,body BLOB NOT NULL,PRIMARY KEY(operation_id,revision_id));",
    }
}
pub(crate) fn validate_manifest(m: &ExportManifest) -> Result<(), LifecycleError> {
    if m.schema_version != 1
        || m.epochs.validate().is_err()
        || m.created_at.validate().is_err()
        || m.memory_seq > MAX_WIRE_INTEGER
        || m.objects.len() > 100000
        || m.targets.len() > 10000
        || m.originals.len() > 10000
        || m.schema.len() > 4096
        || m.targets.is_empty()
        || m.targets.iter().any(|s| s.validate().is_err())
        || m.targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>()
            .len()
            != m.targets.len()
        || m.objects
            .iter()
            .map(|o| o.bytes)
            .chain(m.originals.iter().map(|o| o.bytes))
            .try_fold(0u64, |a, b| a.checked_add(b))
            .is_none_or(|total| total > 256 * 1024 * 1024)
    {
        return Err(LifecycleError::Invalid);
    }
    let mut names = BTreeSet::new();
    let mut revisions = BTreeSet::new();
    for o in &m.objects {
        if o.module_id.len() != 3
            || !o.module_id.bytes().all(|b| b.is_ascii_uppercase())
            || o.relative_path
                != format!("objects/{}-{}.jsonl", o.module_id, o.revision.revision_id)
            || !safe_relative(&o.relative_path)
            || !names.insert(o.relative_path.clone())
            || !revisions.insert(o.revision.revision_id)
            || !valid_revision(&o.revision)
            || !valid_hash(&o.sha256)
            || o.bytes > MAX_PORTABLE_BYTES as u64
        {
            return Err(LifecycleError::Invalid);
        }
    }
    for o in &m.originals {
        if o.relative_path != format!("originals/{}.bin", o.source_revision.revision_id)
            || !safe_relative(&o.relative_path)
            || !names.insert(o.relative_path.clone())
            || !valid_revision(&o.source_revision)
            || !m.targets.contains(&o.source)
            || !valid_hash(&o.sha256)
            || o.bytes > 32 * 1024 * 1024
        {
            return Err(LifecycleError::Invalid);
        }
    }
    Ok(())
}
