//! Portable AEAD envelope: independent random backup data key, wrapped by an
//! explicitly supplied recovery key. Keys never enter manifests or receipts.
use crate::{
    export::{bounded_read, owned_directory, publish, validate_manifest, verified_read},
    *,
};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use memoweave_domain::*;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub struct RecoveryKey(Zeroizing<[u8; 32]>);
impl RecoveryKey {
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0; 32]);
        OsRng.fill_bytes(&mut *key);
        Self(key)
    }
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }
    /// Root exposes this only in the separate recovery-key save flow. No Debug,
    /// Serialize, implicit disk write, profile-key reuse or network operation.
    pub fn expose_for_separate_storage(&self) -> &[u8; 32] {
        &self.0
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    id: RunId,
    key_nonce: [u8; 12],
    wrapped_key: Vec<u8>,
    manifest_nonce: [u8; 12],
    encrypted_manifest: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupIndex {
    manifest: ExportManifest,
    files: Vec<BackupFile>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupFile {
    logical_path: String,
    stored_name: String,
    nonce: [u8; 12],
    cipher_sha256: String,
    cipher_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupReceipt {
    pub backup_id: RunId,
    pub directory: PathBuf,
    pub envelope_sha256: String,
    pub files: u64,
    pub memory_seq: u64,
    pub deletion_epoch: u64,
    pub recovery_key_saved: bool,
    pub production_restore_enabled: bool,
}
pub struct RecoveredBackup {
    pub(crate) backup_id: RunId,
    manifest: ExportManifest,
    files: BTreeMap<String, Zeroizing<Vec<u8>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupArchiveIdentity {
    pub backup_id: RunId,
    pub manifest_sha256: String,
    pub epochs: Epochs,
    pub memory_seq: u64,
}

impl RecoveredBackup {
    pub fn manifest(&self) -> &ExportManifest {
        &self.manifest
    }
    pub fn file(&self, logical_path: &str) -> Option<&[u8]> {
        self.files.get(logical_path).map(|b| b.as_slice())
    }

    pub fn identity(&self) -> Result<BackupArchiveIdentity, LifecycleError> {
        Ok(BackupArchiveIdentity {
            backup_id: self.backup_id,
            manifest_sha256: manifest_digest(&self.manifest)?,
            epochs: self.manifest.epochs.clone(),
            memory_seq: self.manifest.memory_seq,
        })
    }
}

pub(crate) fn manifest_digest(manifest: &ExportManifest) -> Result<String, LifecycleError> {
    Ok(sha256(
        &serde_json::to_vec(manifest).map_err(|_| LifecycleError::Invalid)?,
    ))
}
fn aad(id: RunId, kind: &str) -> Vec<u8> {
    format!("memoweave/portable-backup/v1/{id}/{kind}").into_bytes()
}
fn encrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    data: &[u8],
    context: &[u8],
) -> Result<Vec<u8>, LifecycleError> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| LifecycleError::Invalid)?
        .encrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: data,
                aad: context,
            },
        )
        .map_err(|_| LifecycleError::Persistence)
}
fn decrypt(
    key: &[u8; 32],
    nonce: &[u8; 12],
    data: &[u8],
    context: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LifecycleError> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| LifecycleError::Invalid)?
        .decrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: data,
                aad: context,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| LifecycleError::NotAuthorized)
}
fn nonce() -> [u8; 12] {
    let mut value = [0; 12];
    OsRng.fill_bytes(&mut value);
    value
}

impl ExportPlan {
    pub fn write_backup(
        &self,
        root: &Path,
        recovery_key: &RecoveryKey,
        guard: impl Fn() -> bool,
    ) -> Result<BackupReceipt, LifecycleError> {
        if !guard() || !self.check_current() {
            return Err(LifecycleError::NotAuthorized);
        }
        validate_manifest(&self.manifest)?;
        let id = RunId::new();
        let directory = owned_directory(root)?.join(format!("backup-{id}"));
        fs::create_dir(&directory).map_err(|_| LifecycleError::Persistence)?;
        let mut data_key = Zeroizing::new([0; 32]);
        OsRng.fill_bytes(&mut *data_key);
        let mut index = BackupIndex {
            manifest: self.manifest.clone(),
            files: vec![],
        };
        let mut written = Vec::new();
        let result = (|| {
            for (i, (logical_path, body)) in self.files.iter().enumerate() {
                if !guard() || !self.check_current() {
                    return Err(LifecycleError::NotAuthorized);
                }
                let stored_name = format!("{i:08}.bin");
                let n = nonce();
                let cipher = encrypt(&data_key, &n, body, &aad(id, logical_path))?;
                publish(&directory.join(&stored_name), &cipher)?;
                written.push(directory.join(&stored_name));
                index.files.push(BackupFile {
                    logical_path: logical_path.clone(),
                    stored_name,
                    nonce: n,
                    cipher_sha256: sha256(&cipher),
                    cipher_bytes: cipher.len() as u64,
                });
            }
            if !guard() || !self.check_current() {
                return Err(LifecycleError::NotAuthorized);
            }
            let key_nonce = nonce();
            let manifest_nonce = nonce();
            let plain =
                Zeroizing::new(serde_json::to_vec(&index).map_err(|_| LifecycleError::Invalid)?);
            if plain.len() > 16 * 1024 * 1024 {
                return Err(LifecycleError::Invalid);
            }
            let envelope = Envelope {
                version: 1,
                id,
                key_nonce,
                wrapped_key: encrypt(
                    &recovery_key.0,
                    &key_nonce,
                    &*data_key,
                    &aad(id, "data-key"),
                )?,
                manifest_nonce,
                encrypted_manifest: encrypt(
                    &data_key,
                    &manifest_nonce,
                    &plain,
                    &aad(id, "manifest"),
                )?,
            };
            let bytes = serde_json::to_vec(&envelope).map_err(|_| LifecycleError::Invalid)?;
            publish(&directory.join("envelope.json"), &bytes)?;
            written.push(directory.join("envelope.json"));
            if !guard() || !self.check_current() {
                return Err(LifecycleError::NotAuthorized);
            }
            Ok(BackupReceipt {
                backup_id: id,
                directory: directory.clone(),
                envelope_sha256: sha256(&bytes),
                files: index.files.len() as u64,
                memory_seq: self.manifest.memory_seq,
                deletion_epoch: self.manifest.epochs.deletion,
                recovery_key_saved: false,
                production_restore_enabled: false,
            })
        })();
        if result.is_err() {
            for path in written {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(&directory);
        }
        result
    }
}
pub fn open_backup(
    directory: &Path,
    recovery_key: Option<&RecoveryKey>,
) -> Result<RecoveredBackup, LifecycleError> {
    let key = recovery_key.ok_or(LifecycleError::NotAuthorized)?;
    let directory = owned_directory(directory)?;
    let envelope_path = directory.join("envelope.json");
    let envelope: Envelope =
        serde_json::from_slice(&bounded_read(&envelope_path, 64 * 1024 * 1024)?)
            .map_err(|_| LifecycleError::Invalid)?;
    if envelope.version != 1
        || envelope.wrapped_key.len() != 48
        || envelope.encrypted_manifest.len() > 16 * 1024 * 1024 + 16
    {
        return Err(LifecycleError::Invalid);
    }
    let data_key = decrypt(
        &key.0,
        &envelope.key_nonce,
        &envelope.wrapped_key,
        &aad(envelope.id, "data-key"),
    )?;
    let key_bytes: &[u8; 32] = data_key
        .as_slice()
        .try_into()
        .map_err(|_| LifecycleError::Invalid)?;
    let plain = decrypt(
        key_bytes,
        &envelope.manifest_nonce,
        &envelope.encrypted_manifest,
        &aad(envelope.id, "manifest"),
    )?;
    let index: BackupIndex = serde_json::from_slice(&plain).map_err(|_| LifecycleError::Invalid)?;
    validate_manifest(&index.manifest)?;
    let expected = index
        .manifest
        .objects
        .iter()
        .map(|i| (&i.relative_path, (i.bytes, i.sha256.as_str())))
        .chain(
            index
                .manifest
                .originals
                .iter()
                .map(|i| (&i.relative_path, (i.bytes, i.sha256.as_str()))),
        )
        .collect::<BTreeMap<_, _>>();
    if index.files.len() != expected.len() {
        return Err(LifecycleError::Invalid);
    }
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for (i, file) in index.files.iter().enumerate() {
        if file.stored_name != format!("{i:08}.bin") || files.contains_key(&file.logical_path) {
            return Err(LifecycleError::Invalid);
        }
        let (bytes, hash) = expected
            .get(&file.logical_path)
            .ok_or(LifecycleError::Invalid)?;
        if file.cipher_bytes != *bytes + 16 {
            return Err(LifecycleError::Invalid);
        }
        let cipher = verified_read(
            &directory.join(&file.stored_name),
            file.cipher_bytes,
            &file.cipher_sha256,
        )?;
        let body = decrypt(
            key_bytes,
            &file.nonce,
            &cipher,
            &aad(envelope.id, &file.logical_path),
        )?;
        total = total
            .checked_add(body.len())
            .ok_or(LifecycleError::Invalid)?;
        if body.len() as u64 != *bytes || sha256(&body) != *hash || total > 256 * 1024 * 1024 {
            return Err(LifecycleError::Invalid);
        }
        files.insert(file.logical_path.clone(), body);
    }
    Ok(RecoveredBackup {
        backup_id: envelope.id,
        manifest: index.manifest,
        files,
    })
}
