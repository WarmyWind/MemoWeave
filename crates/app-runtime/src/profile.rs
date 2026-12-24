//! Real local profile bootstrap. No fixture keys, model readiness, automatic
//! permissions or captured work are created by opening a profile.
use memoweave_domain::*;
use memoweave_lifecycle::{LifecycleError, managed_backup::ManagedBackups, retention::RetentionStore};
use memoweave_policy::{Channel, DataRoute, PolicyService, Resource, ScopeQuery, Stage, UseScope};
use memoweave_storage::{BlobStore, ProfileKey, ProtectedDocument, Storage, StorageError};
use publication::{PublishedPrimary, PublishedSourceRules, PublishedWorkAccess};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::windows::{
        fs::OpenOptionsExt,
        io::{FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc,Mutex},
};
use uuid::Uuid;
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError, WIN32_ERROR},
        System::Threading::{CreateMutexExW, SYNCHRONIZATION_SYNCHRONIZE},
    },
    core::PCWSTR,
};
use zeroize::Zeroizing;

#[path = "profile_migration.rs"]
pub mod migration;
#[path = "profile_publication.rs"]
mod publication;
#[path = "profile_retirement.rs"]
mod retirement;

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("profile path must be a local absolute directory")]
    InvalidPath,
    #[error("profile is already open")]
    AlreadyOpen,
    #[error("profile bootstrap is incomplete or incompatible")]
    Incomplete,
    #[error("profile authentication failed")]
    Authentication,
    #[error("profile storage could not be opened")]
    Storage,
    #[error("profile database schema is unsupported by this build")]
    UnsupportedSchema,
    #[error("current profile control records must be recovered")]
    ControlRecoveryRequired,
    #[error("the primary profile has been retired")]
    PrimaryRetired,
    #[error("profile metadata could not be read or written")]
    Io,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema_version: u32,
    profile: Uuid,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReadyProfile {
    Initial(Header),
    Activated(Box<PublishedPrimary>),
}

struct ProfileFiles {
    directory: PathBuf,
    header: Header,
    identity: ProfileIdentity,
    key: ProfileKey,
    ready_file: ProtectedDocument,
    ready: Option<ReadyProfile>,
    lock: File,
    instance: OwnedHandle,
}

struct ActiveStorage {
    publication: PublishedPrimary,
    directory: PathBuf,
    source_rules: PublishedSourceRules,
    work: Option<PublishedWorkAccess>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileIdentity {
    pub schema_version: u32,
    pub profile: Uuid,
    pub device: DeviceId,
    pub owner: EntityId,
}
pub(crate) type DerivedRoute=Arc<dyn Fn(&memoweave_ingestion::SourceRecord,&str)->bool+Send+Sync>;
pub struct LocalProfile {
    derived_route:Mutex<Option<DerivedRoute>>,
    storage_reservations: Mutex<u64>,
    #[cfg(test)]
    pub(crate) storage_budget_bytes: std::sync::atomic::AtomicU64,
    directory: PathBuf,
    identity: ProfileIdentity,
    key: ProfileKey,
    active: Option<ActiveStorage>,
    storage: Storage,
    policy: Arc<PolicyService>,
    retention: Arc<RetentionStore>,
    // Keep this Arc<LocalProfile> alive until all its workers/services stop.
    // Windows releases this handle even when the process exits abruptly.
    _lock: File,
    _profile_instance: OwnedHandle,
}
fn claim_profile_instance(key: &ProfileKey) -> Result<OwnedHandle, ProfileError> {
    // The directory lock alone cannot see another copy at a different path.
    // A dedicated key purpose gives both copies an opaque, host-wide name.
    let identity = key
        .derive("memoweave/profile-instance/v1")
        .map_err(|_| ProfileError::Authentication)?;
    let name = Zeroizing::new(format!(
        "Global\\MemoWeave.profile.{:x}",
        Sha256::digest(identity.as_slice())
    ));
    let name = Zeroizing::new(name.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
    // Keep the object's original handle alive, independent of thread ownership.
    let (handle, existed) = unsafe {
        SetLastError(WIN32_ERROR(0));
        let handle = CreateMutexExW(
            None,
            PCWSTR(name.as_ptr()),
            0,
            SYNCHRONIZATION_SYNCHRONIZE.0,
        )
        .map_err(|_| ProfileError::Io)?;
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        (OwnedHandle::from_raw_handle(handle.0), existed)
    };
    if existed {
        return Err(ProfileError::AlreadyOpen);
    }
    Ok(handle)
}
fn local(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}
pub fn memory_resource() -> Resource {
    Resource {
        channel: Channel::MemorySource,
        id: "memoweave-profile-memory".into(),
    }
}

fn memory_allowed(policy: &PolicyService, stage: Stage) -> bool {
    policy.cache_stamp().is_ok_and(|stamp| {
        policy
            .decide(
                &ScopeQuery {
                    stage,
                    resource: memory_resource(),
                    purpose: "work_memory".into(),
                    use_scope: UseScope::LongTerm,
                    route: DataRoute::LocalProcess,
                    epochs: stamp.epochs.clone(),
                },
                chrono::Utc::now(),
            )
            .is_ok_and(|decision| decision.allowed)
            && policy.cache_is_current(&stamp)
    })
}
fn header(path: &Path) -> Result<Header, ProfileError> {
    if fs::metadata(path).map_err(|_| ProfileError::Io)?.len() > 4096 {
        return Err(ProfileError::Incomplete);
    }
    let value: Header = serde_json::from_slice(&fs::read(path).map_err(|_| ProfileError::Io)?)
        .map_err(|_| ProfileError::Incomplete)?;
    if value.schema_version != 1 || value.profile.is_nil() {
        return Err(ProfileError::Incomplete);
    }
    Ok(value)
}
fn bootstrap(root: &Path) -> Result<Header, ProfileError> {
    let final_path = root.join("profile-header.json");
    if final_path.exists() {
        return header(&final_path);
    }
    if fs::read_dir(root)
        .map_err(|_| ProfileError::Io)?
        .any(|entry| {
            entry.map_or(true, |e| {
                !["profile.lock", "profile-header.pending"]
                    .iter()
                    .any(|allowed| e.file_name() == *allowed)
            })
        })
    {
        return Err(ProfileError::Incomplete);
    }
    let pending = root.join("profile-header.pending");
    if pending.exists() {
        // This path contains only this module's bootstrap UUID. Never delete
        // database/key/identity files in an attempt to repair a profile.
        if let Ok(value) = header(&pending) {
            fs::rename(&pending, &final_path).map_err(|_| ProfileError::Io)?;
            return Ok(value);
        }
        fs::remove_file(&pending).map_err(|_| ProfileError::Io)?;
    }
    let value = Header {
        schema_version: 1,
        profile: Uuid::new_v4(),
    };
    let bytes = serde_json::to_vec(&value).map_err(|_| ProfileError::Incomplete)?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&pending)
        .map_err(|_| ProfileError::Io)?;
    file.write_all(&bytes).map_err(|_| ProfileError::Io)?;
    file.sync_all().map_err(|_| ProfileError::Io)?;
    drop(file);
    fs::rename(&pending, &final_path).map_err(|_| ProfileError::Io)?;
    Ok(value)
}
impl ProfileFiles {
    fn policy_document(&self) -> Result<ProtectedDocument, ProfileError> {
        if let Some(ReadyProfile::Activated(selected)) = &self.ready {
            let current = selected.directory(&self.directory, &self.identity)?;
            publication::active_policy(&self.key, &current)
        } else {
            retirement::policy_document(&self.key, &self.directory)
        }
    }

    fn open(directory: &Path, allow_bootstrap: bool) -> Result<Self, ProfileError> {
        if !local(directory) {
            return Err(ProfileError::InvalidPath);
        }
        if allow_bootstrap {
            fs::create_dir_all(directory).map_err(|_| ProfileError::Io)?;
        }
        let directory = directory.canonicalize().map_err(|_| ProfileError::Io)?;
        if !local(&directory) {
            return Err(ProfileError::InvalidPath);
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(allow_bootstrap)
            .truncate(false)
            .share_mode(0)
            .open(directory.join("profile.lock"))
            .map_err(|e| {
                if matches!(e.raw_os_error(), Some(32 | 33)) {
                    ProfileError::AlreadyOpen
                } else if !allow_bootstrap && e.kind() == std::io::ErrorKind::NotFound {
                    ProfileError::ControlRecoveryRequired
                } else {
                    ProfileError::Io
                }
            })?;
        crate::backup_recovery::apply_pending_restore_if_present(&directory);
        let h = if allow_bootstrap {
            bootstrap(&directory)?
        } else {
            for name in [
                "profile-key.dpapi",
                "identity.aead",
                "profile-ready.aead",
            ] {
                if !directory.join(name).is_file() {
                    return Err(ProfileError::ControlRecoveryRequired);
                }
            }
            header(&directory.join("profile-header.json"))?
        };
        let db_exists = directory.join("main.db").exists();
        let runtime_data = fs::read_dir(&directory)
            .map_err(|_| ProfileError::Io)?
            .any(|entry| {
                entry.map_or(true, |e| {
                    ![
                        "profile.lock",
                        "profile-header.json",
                        "profile-header.pending",
                        "profile-key.dpapi",
                        "identity.aead",
                    ]
                    .iter()
                    .any(|allowed| e.file_name() == *allowed)
                })
            });
        if !directory.join("profile-key.dpapi").exists()
            && (runtime_data || directory.join("identity.aead").exists())
        {
            return Err(ProfileError::Incomplete);
        }
        for name in ["profile-key.dpapi", "identity.aead", "profile-ready.aead"] {
            if fs::metadata(directory.join(name)).is_ok_and(|m| m.len() > 8192) {
                return Err(ProfileError::Authentication);
            }
        }
        let key = ProfileKey::load_or_create_dpapi(&directory, h.profile)
            .map_err(|_| ProfileError::Authentication)?;
        let profile_instance = claim_profile_instance(&key)?;
        let identity_file = key
            .protected_document(directory.join("identity.aead"), "OPS-profile-identity-v1")
            .map_err(|_| ProfileError::Authentication)?;
        let identity: ProfileIdentity = match identity_file
            .read()
            .map_err(|_| ProfileError::Authentication)?
        {
            Some(raw) => serde_json::from_slice(&raw).map_err(|_| ProfileError::Incomplete)?,
            None if runtime_data => return Err(ProfileError::Incomplete),
            None => {
                let identity = ProfileIdentity {
                    schema_version: 1,
                    profile: h.profile,
                    device: DeviceId::new(),
                    owner: EntityId::new(),
                };
                identity_file
                    .write(&serde_json::to_vec(&identity).map_err(|_| ProfileError::Incomplete)?)
                    .map_err(|_| ProfileError::Io)?;
                identity
            }
        };
        if identity.schema_version != 1 || identity.profile != h.profile {
            return Err(ProfileError::Authentication);
        }
        let ready_file = completed_document(&key, &directory)?;
        let ready: Option<ReadyProfile> = ready_file
            .read()
            .map_err(|_| ProfileError::Authentication)?
            .map(|bytes| serde_json::from_slice(&bytes))
            .transpose()
            .map_err(|_| ProfileError::Incomplete)?;
        match &ready {
            Some(ReadyProfile::Initial(completed))
                if completed.schema_version != 1 || completed.profile != h.profile =>
            {
                return Err(ProfileError::Authentication);
            }
            Some(ReadyProfile::Activated(active)) => {
                active.directory(&directory, &identity)?;
            }
            _ => {}
        }
        let original = !matches!(ready, Some(ReadyProfile::Activated(_)));
        if original && !db_exists && (ready.is_some() || runtime_data) {
            return Err(ProfileError::Incomplete);
        }
        if original && !allow_bootstrap && !directory.join("policy.aead").is_file() {
            return Err(ProfileError::ControlRecoveryRequired);
        }
        Ok(Self {
            directory,
            header: h,
            identity,
            key,
            ready_file,
            ready,
            lock,
            instance: profile_instance,
        })
    }
}

fn completed_document(key: &ProfileKey, directory: &Path) -> Result<ProtectedDocument, ProfileError> {
    key.protected_document(directory.join("profile-ready.aead"), "OPS-profile-ready-v1")
        .map_err(|_| ProfileError::Authentication)
}

impl LocalProfile {
    pub fn open(directory: &Path) -> Result<Arc<Self>, ProfileError> {
        Self::open_inner(directory, true)
    }

    fn open_inner(directory: &Path, allow_bootstrap: bool) -> Result<Arc<Self>, ProfileError> {
        let files = ProfileFiles::open(directory, allow_bootstrap)?;
        let policy_document = files.policy_document()?;
        retirement::ensure_policy_active(&policy_document)?;
        let publication = match (&files.ready, retirement::host_anchor(&files.key)?) {
            (_, Some(retirement::HostAnchor::Retirement(_))) => return Err(ProfileError::PrimaryRetired),
            (Some(ReadyProfile::Activated(selected)), Some(retirement::HostAnchor::Activation(anchor)))
                if selected == &anchor => Some(*anchor),
            (Some(ReadyProfile::Activated(_)), _) | (_, Some(retirement::HostAnchor::Activation(_))) => {
                return Err(ProfileError::ControlRecoveryRequired);
            }
            (_, None) => None,
        };
        Self::open_files(files, publication, policy_document)
    }

    fn open_files(
        files: ProfileFiles,
        selected: Option<PublishedPrimary>,
        policy_document: ProtectedDocument,
    ) -> Result<Arc<Self>, ProfileError> {
        let ProfileFiles {
            directory,
            header,
            identity,
            key,
            ready_file,
            ready,
            lock,
            instance,
        } = files;
        let active = selected.map(|publication| {
            let selected_directory = publication.directory(&directory, &identity)?;
            let source_rules = publication.source_rules(&key, &selected_directory)?;
            let work = publication.work_access(&key, &directory, &selected_directory)?;
            publication::verify_path(selected_directory.join("blobs"), false)?;
            Ok(ActiveStorage { publication, directory: selected_directory, source_rules, work })
        }).transpose()?;
        let database = match &active {
            Some(active) => active.publication.database(&active.directory)?,
            None => directory.join("main.db"),
        };
        let storage = Storage::open(
            database,
            key.database_key()
                .map_err(|_| ProfileError::Authentication)?,
            &crate::schema::registry().map_err(|_| ProfileError::Storage)?,
        )
        .map_err(|error| match error {
            StorageError::UnavailableMigration => ProfileError::UnsupportedSchema,
            _ => ProfileError::Storage,
        })?;
        let policy = Arc::new(
            PolicyService::open(
                storage
                    .module_writer("POL")
                    .map_err(|_| ProfileError::Storage)?,
                storage.read_view(),
                policy_document,
            )
            .map_err(|error| match error {
                memoweave_policy::PolicyError::InvalidLedger => ProfileError::ControlRecoveryRequired,
                _ => ProfileError::Storage,
            })?,
        );
        if let Some(active) = &active {
            active.publication.check_head(&storage, &policy, false)?;
        }
        let retention_policy = policy.clone();
        let retention_control = policy.clone();
        let retention = Arc::new(
            RetentionStore::new(
                storage
                    .module_writer("LIF")
                    .map_err(|_| ProfileError::Storage)?,
                storage.read_view(),
                Arc::new(|| chrono::Utc::now().timestamp_millis()),
                Arc::new(move || memory_allowed(&retention_policy, Stage::Persist)),
            )
            .map_err(|_| ProfileError::Storage)?
            .with_policy_change_gate(Arc::new(move || retention_control.cache_stamp().is_ok())),
        );
        if ready.is_none() {
            ready_file
                .write(&serde_json::to_vec(&header).map_err(|_| ProfileError::Incomplete)?)
                .map_err(|_| ProfileError::Io)?;
        }
        Ok(Arc::new(Self {
            derived_route:Mutex::new(None),
            storage_reservations: Mutex::new(0),
            #[cfg(test)]
            storage_budget_bytes: std::sync::atomic::AtomicU64::new(
                crate::profile_capacity::PROFILE_BUDGET_BYTES,
            ),
            directory,
            identity,
            key,
            active,
            storage,
            policy,
            retention,
            _lock: lock,
            _profile_instance: instance,
        }))
    }
    pub fn identity(&self) -> &ProfileIdentity {
        &self.identity
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
    /// Export profile UUID + master key strictly for AEAD-encrypted recovery backup archives.
    pub(crate) fn backup_key_material(&self) -> (Uuid, Zeroizing<[u8; 32]>) {
        (self.identity.profile, self.key.master_bytes_for_backup())
    }
    fn policy_document(&self) -> Result<ProtectedDocument, ProfileError> {
        let directory = self.active.as_ref().map_or(self.directory(), |active| &active.directory);
        retirement::policy_document(&self.key, directory)
    }
    fn publication(&self) -> Option<&PublishedPrimary> {
        self.active.as_ref().map(|active| &active.publication)
    }
    pub(crate) fn published_work(&self) -> Option<&PublishedWorkAccess> {
        self.active.as_ref()?.work.as_ref()
    }
    pub(crate) fn source_custody_allows(&self, record: &memoweave_ingestion::SourceRecord) -> bool {
        self.active
            .as_ref()
            .and_then(|active| active.source_rules.get(&record.source.idempotency_key()))
            .is_none_or(|rule| rule.matches(record) && self.retention.before_deadline(rule.permission_until))
    }
    fn source_custody_deadline(&self, record: &memoweave_ingestion::SourceRecord) -> Option<i64> {
        self.active
            .as_ref()?
            .source_rules
            .get(&record.source.idempotency_key())?
            .permission_until
    }
    fn reserve_storage(&self, bytes: u64) -> Result<crate::profile_capacity::StorageReservation<'_>, crate::profile_capacity::CapacityError> {
        #[cfg(test)]
        let limit = self.storage_budget_bytes.load(std::sync::atomic::Ordering::Acquire);
        #[cfg(not(test))]
        let limit = crate::profile_capacity::PROFILE_BUDGET_BYTES;
        crate::profile_capacity::reserve(&self.storage_reservations, &self.directory, bytes, limit)
    }
    pub(crate) fn reserve_import_storage(
        &self,
        bytes: u64,
    ) -> Result<crate::profile_capacity::StorageReservation<'_>, memoweave_desktop::UiError> {
        self.reserve_storage(bytes).map_err(crate::profile_capacity::CapacityError::import_error)
    }
    pub(crate) fn reserve_capture_storage(
        &self,
        bytes: u64,
    ) -> Result<crate::profile_capacity::StorageReservation<'_>, memoweave_desktop::UiError> {
        self.reserve_storage(bytes).map_err(crate::profile_capacity::CapacityError::capture_error)
    }
    pub(crate) fn reserve_backup_storage(
        &self, bytes: u64,
    ) -> Result<crate::profile_capacity::StorageReservation<'_>, memoweave_desktop::UiError> {
        self.reserve_storage(bytes).map_err(|_| memoweave_desktop::error("backup_capacity", "本机存储空间不足或暂时无法核对，未能建立备份。"))
    }
    pub fn storage(&self) -> &Storage {
        &self.storage
    }
    pub fn policy(&self) -> &Arc<PolicyService> {
        &self.policy
    }
    pub fn memory_allowed(&self, stage: Stage) -> bool {
        memory_allowed(&self.policy, stage)
    }
    pub(crate) fn install_derived_route(&self,route:DerivedRoute)->Result<(),ProfileError>{
        let mut current=self.derived_route.lock().map_err(|_|ProfileError::Storage)?;
        if current.is_some(){return Err(ProfileError::Incomplete)}*current=Some(route);Ok(())
    }
    pub(crate) fn derived_route_allowed(&self,record:&memoweave_ingestion::SourceRecord,provider:&str)->bool{
        let route=self.derived_route.lock().ok().and_then(|r|r.clone());
        route.is_some_and(|route|route(record,provider))
    }
    pub fn retention(&self) -> &Arc<RetentionStore> {
        &self.retention
    }

    pub(crate) fn open_managed_backups(
        &self,
    ) -> Result<ManagedBackups, LifecycleError> {
        let document = self
            .protected_document("managed-backups.aead", "LIF-managed-backups-v1")
            .map_err(|_| LifecycleError::Persistence)?;
        ManagedBackups::open(
            self.directory.join("managed-backups"),
            document,
            self.retention.clone(),
        )
    }
    pub fn blobs(&self) -> Result<BlobStore, ProfileError> {
        let store = BlobStore::new(self.directory.join("blobs"), &self.key)
            .map_err(|_| ProfileError::Storage)?
            .with_compressed_writes();
        if let Some(active) = &self.active {
            let directory = publication::verify_path(active.directory.join("blobs"), false)?;
            store.with_restored_vault(directory).map_err(|_| ProfileError::Storage)
        } else {
            Ok(store)
        }
    }
    pub fn protected_document(
        &self,
        name: &str,
        purpose: &str,
    ) -> Result<ProtectedDocument, ProfileError> {
        let lower = name.to_ascii_lowercase();
        let stem = lower
            .strip_suffix(".aead")
            .ok_or(ProfileError::InvalidPath)?;
        if name.is_empty()
            || name.len() > 64
            || stem.is_empty()
            || !stem
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || [
                "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
                "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8",
                "lpt9",
            ]
            .contains(&stem)
            || [
                "profile-header.json",
                "profile-header.pending",
                "identity.aead",
                "profile-key.dpapi",
                "main.db",
                "profile.lock",
                "policy.aead",
                "profile-ready.aead",
            ]
            .contains(&lower.as_str())
        {
            return Err(ProfileError::InvalidPath);
        }
        self.key
            .protected_document(self.directory.join(name), purpose)
            .map_err(|_| ProfileError::Authentication)
    }
}

#[cfg(test)]
mod schema_compatibility_tests {
    use super::*;
    use memoweave_desktop::{DesktopAction, DesktopView, IpcRequest};
    use memoweave_storage::Migration;

    #[test]
    fn unsupported_profile_schema_reports_version_and_preserves_the_encrypted_database() {
        let directory = tempfile::tempdir().unwrap();
        let profile = LocalProfile::open(directory.path()).unwrap();
        let migration_key = profile.key.database_key().unwrap();
        let readback_key = profile.key.database_key().unwrap();
        drop(profile);

        let mut newer = crate::schema::registry().unwrap();
        newer
            .register(Migration {
                owner: "TST",
                version: 1,
                tables: &["tst_version_fixture"],
                sql: "CREATE TABLE tst_version_fixture(value TEXT NOT NULL);
                      INSERT INTO tst_version_fixture VALUES('retained compatibility fixture');",
            })
            .unwrap();
        let path = directory.path().join("main.db");
        let migrated = Storage::open(&path, migration_key, &newer).unwrap();
        let before = migrated.memory_seq().unwrap();
        drop(migrated);

        let core = crate::desktop_root::startup(
            [
                "--profile".to_owned(),
                directory.path().to_str().unwrap().to_owned(),
            ],
            None,
        );
        let handle = |action| {
            core.handle(&IpcRequest {
                schema_version: 1,
                request_id: RunId::new(),
                action,
            })
        };
        let DesktopView::Status { status } = handle(DesktopAction::GetStatus {}).unwrap() else {
            panic!("expected the available startup status");
        };
        assert!(!status.core_ready && !status.memory_ready);
        let unavailable = handle(DesktopAction::GetDataSettings { after: None }).unwrap_err();
        assert_eq!(unavailable.code, "profile_schema_unsupported");
        assert_eq!(status.detail, unavailable.message);
        assert!(status.detail.contains("资料库版本"));
        drop(core);

        let reopened = Storage::open(&path, readback_key, &newer).unwrap();
        assert_eq!(reopened.memory_seq().unwrap(), before);
        let preserved: String = reopened
            .read_view()
            .query(|db| {
                db.query_row("SELECT value FROM tst_version_fixture", [], |row| row.get(0))
            })
            .unwrap();
        assert_eq!(preserved, "retained compatibility fixture");
        println!("PROFILE_COMPATIBILITY actual_dpapi_sqlcipher=true operational_reads_denied=true schema_error=profile_schema_unsupported commit_delta=0 fixture_preserved=true");
    }
}
