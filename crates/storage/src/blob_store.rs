use crate::{
    Migration, ProfileKey, Result, StorageError,
    key_provider::{atomic_write, open, seal},
};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use memoweave_domain::{Epochs, SourceRef, Validate};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_PLAINTEXT: usize = 128 << 20;
const RAW_MAGIC: &[u8; 8] = b"MWBLB01\0";
const DEFLATE_MAGIC: &[u8; 8] = b"MWBLB02\0";

pub fn compressed_blob_migration() -> Migration {
    // The registered version prevents an older reader from opening a profile
    // that can contain the new authenticated file format.
    Migration {
        owner: "STO",
        version: 3,
        tables: &[],
        sql: "SELECT 1; -- Allow authenticated lossless audio blobs",
    }
}

fn blob_aad(metadata: &BlobMetadata, magic: &[u8; 8]) -> Result<Vec<u8>> {
    let mut aad = serde_json::to_vec(metadata).map_err(|_| StorageError::Authentication)?;
    if magic == DEFLATE_MAGIC {
        aad.extend_from_slice(magic);
    }
    Ok(aad)
}

fn deflate_if_smaller(plain: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let mut codec = Compress::new(Compression::fast(), true);
    let mut packed = Zeroizing::new(vec![0; plain.len()]);
    let status = codec.compress(plain, &mut packed, FlushCompress::Finish).ok()?;
    if status != Status::StreamEnd || codec.total_in() as usize != plain.len()
        || codec.total_out() as usize >= plain.len()
    {
        return None;
    }
    packed.truncate(codec.total_out() as usize);
    Some(packed)
}

fn inflate_exact(packed: &[u8], expected: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut codec = Decompress::new(true);
    let mut plain = Zeroizing::new(vec![0; expected + 1]);
    let status = codec.decompress(packed, &mut plain, FlushDecompress::Finish)
        .map_err(|_| StorageError::Authentication)?;
    if status != Status::StreamEnd || codec.total_in() as usize != packed.len()
        || codec.total_out() as usize != expected
    {
        return Err(StorageError::Authentication);
    }
    plain.truncate(expected);
    Ok(plain)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobMetadata {
    pub schema_version: u32,
    pub blob_id: Uuid,
    pub source: SourceRef,
    pub epochs: Epochs,
    pub kind: String,
    pub plaintext_sha256: String,
    pub plaintext_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlobReceipt {
    pub metadata: BlobMetadata,
    pub relative_path: String,
    pub encrypted_sha256: String,
    pub encrypted_bytes: u64,
}

pub struct BlobStore {
    root: PathBuf,
    restored_vault: Option<PathBuf>,
    wrap_key: Zeroizing<[u8; 32]>,
    compressed_writes: bool,
}
impl BlobStore {
    pub fn new(root: impl AsRef<Path>, key: &ProfileKey) -> Result<Self> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root: root.as_ref().canonicalize()?,
            restored_vault: None,
            wrap_key: key.derive("memoweave/blob-key-wrap/v1")?,
            compressed_writes: false,
        })
    }
    /// Enable compressed writes after applying `compressed_blob_migration`.
    pub fn with_compressed_writes(mut self) -> Self {
        self.compressed_writes = true;
        self
    }
    /// A selected restore owns its originals separately from existing
    /// originals. Reads and lifecycle removal share both vaults.
    pub fn with_restored_vault(mut self, directory: impl AsRef<Path>) -> Result<Self> {
        let path = directory.as_ref().canonicalize()?;
        if !path.is_dir() || path.starts_with(&self.root) || self.root.starts_with(&path) {
            return Err(StorageError::Authentication);
        }
        self.restored_vault = Some(path);
        Ok(self)
    }
    fn relative(id: Uuid) -> String {
        format!("{}/{}.mwb", &id.simple().to_string()[..2], id)
    }
    pub fn put(
        &self,
        source: SourceRef,
        epochs: Epochs,
        kind: &str,
        plain: &[u8],
    ) -> Result<BlobReceipt> {
        self.put_inner(source, epochs, kind, plain, false)
    }
    pub fn put_compressible(
        &self,
        source: SourceRef,
        epochs: Epochs,
        kind: &str,
        plain: &[u8],
    ) -> Result<BlobReceipt> {
        self.put_inner(source, epochs, kind, plain, self.compressed_writes)
    }
    fn put_inner(
        &self,
        source: SourceRef,
        epochs: Epochs,
        kind: &str,
        plain: &[u8],
        compress: bool,
    ) -> Result<BlobReceipt> {
        source
            .validate()
            .map_err(|e| StorageError::Rejected(e.to_string()))?;
        epochs
            .validate()
            .map_err(|e| StorageError::Rejected(e.to_string()))?;
        if plain.len() > MAX_PLAINTEXT || kind.is_empty() || kind.len() > 64 {
            return Err(StorageError::Rejected("blob input limit".into()));
        }
        let metadata = BlobMetadata {
            schema_version: 1,
            blob_id: Uuid::new_v4(),
            source,
            epochs,
            kind: kind.into(),
            plaintext_sha256: format!("{:x}", Sha256::digest(plain)),
            plaintext_bytes: plain.len() as u64,
        };
        let packed = compress.then(|| deflate_if_smaller(plain)).flatten();
        let (body, magic) = packed.as_ref().map_or((plain, RAW_MAGIC), |p| (p.as_slice(), DEFLATE_MAGIC));
        let aad = blob_aad(&metadata, magic)?;
        let mut dek = Zeroizing::new([0; 32]);
        OsRng.fill_bytes(&mut dek[..]);
        let mut wrap_nonce = [0; 12];
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut wrap_nonce);
        OsRng.fill_bytes(&mut nonce);
        let wrapped = seal(&self.wrap_key, &wrap_nonce, &dek[..], &aad)?;
        let encrypted = seal(&dek, &nonce, body, &aad)?;
        let mut raw = Vec::with_capacity(80 + encrypted.len());
        raw.extend_from_slice(magic);
        raw.extend_from_slice(&wrap_nonce);
        raw.extend_from_slice(&nonce);
        raw.extend_from_slice(&wrapped);
        raw.extend_from_slice(&encrypted);
        let relative_path = Self::relative(metadata.blob_id);
        let path = self.root.join(&relative_path);
        atomic_write(&path, &raw, false)?;
        Ok(BlobReceipt {
            metadata,
            relative_path,
            encrypted_sha256: format!("{:x}", Sha256::digest(&raw)),
            encrypted_bytes: raw.len() as u64,
        })
    }
    pub fn get(&self, receipt: &BlobReceipt) -> Result<Vec<u8>> {
        if receipt.metadata.schema_version != 1
            || receipt.relative_path != Self::relative(receipt.metadata.blob_id)
        {
            return Err(StorageError::Authentication);
        }
        let resolve = |root: &Path| -> Result<PathBuf> {
            let path = root.join(&receipt.relative_path).canonicalize()?;
            if !path.starts_with(root) {
                return Err(StorageError::Authentication);
            }
            Ok(path)
        };
        let path = match resolve(&self.root) {
            Err(StorageError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                let root = self.restored_vault.as_deref().ok_or(error)?;
                resolve(root)?
            }
            result => result?,
        };
        if receipt.metadata.plaintext_bytes > MAX_PLAINTEXT as u64
            || receipt.encrypted_bytes > MAX_PLAINTEXT as u64 + 96
            || fs::metadata(&path)?.len() != receipt.encrypted_bytes
        {
            return Err(StorageError::Authentication);
        }
        let raw = fs::read(path)?;
        if raw.len() < 96
            || raw.len() as u64 != receipt.encrypted_bytes
            || format!("{:x}", Sha256::digest(&raw)) != receipt.encrypted_sha256
        {
            return Err(StorageError::Authentication);
        }
        let magic = match &raw[..8] {
            prefix if prefix == RAW_MAGIC => RAW_MAGIC,
            prefix if prefix == DEFLATE_MAGIC => DEFLATE_MAGIC,
            _ => return Err(StorageError::Authentication),
        };
        let aad = blob_aad(&receipt.metadata, magic)?;
        let wrap_nonce = raw[8..20]
            .try_into()
            .map_err(|_| StorageError::Authentication)?;
        let nonce = raw[20..32]
            .try_into()
            .map_err(|_| StorageError::Authentication)?;
        let key = Zeroizing::new(open(&self.wrap_key, &wrap_nonce, &raw[32..80], &aad)?);
        let key: &[u8; 32] = key
            .as_slice()
            .try_into()
            .map_err(|_| StorageError::Authentication)?;
        let body = Zeroizing::new(open(key, &nonce, &raw[80..], &aad)?);
        let mut plain = if magic == DEFLATE_MAGIC {
            inflate_exact(&body, receipt.metadata.plaintext_bytes as usize)?
        } else {
            body
        };
        if plain.len() as u64 != receipt.metadata.plaintext_bytes
            || format!("{:x}", Sha256::digest(&plain)) != receipt.metadata.plaintext_sha256
        {
            return Err(StorageError::Authentication);
        }
        Ok(std::mem::take(&mut *plain))
    }
    /// Remove one identified encrypted blob, idempotently. Lifecycle/owner decides
    /// authority; paths cannot be supplied independently of the UUID receipt.
    pub fn remove(&self, receipt: &BlobReceipt) -> Result<()> {
        if receipt.metadata.schema_version != 1
            || receipt.relative_path != Self::relative(receipt.metadata.blob_id)
        {
            return Err(StorageError::Authentication);
        }
        self.remove_at(&self.root, &receipt.relative_path)?;
        if let Some(root) = &self.restored_vault {
            self.remove_at(root, &receipt.relative_path)?;
        }
        Ok(())
    }
    fn remove_at(&self, root: &Path, relative_path: &str) -> Result<()> {
        let path = root.join(relative_path);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(StorageError::Authentication);
        }
        let resolved = path.canonicalize()?;
        if !resolved.starts_with(root) {
            return Err(StorageError::Authentication);
        }
        // Delete the original checked entry, never recursively traverse a path.
        fs::remove_file(path)?;
        Ok(())
    }
    /// Inspection only; lifecycle decides whether and when unreferenced encrypted files may be removed.
    pub fn inspect_orphans(
        &self,
        referenced: &std::collections::BTreeSet<Uuid>,
    ) -> Result<Vec<String>> {
        let mut result = vec![];
        for dir in fs::read_dir(&self.root)? {
            let dir = dir?;
            if !dir.file_type()?.is_dir() {
                continue;
            }
            let path = dir.path().canonicalize()?;
            if !path.starts_with(&self.root) {
                return Err(StorageError::Authentication);
            }
            for item in fs::read_dir(path)? {
                let item = item?;
                if !item.file_type()?.is_file() {
                    continue;
                }
                let name = item.file_name().to_string_lossy().into_owned();
                let partial = name
                    .strip_prefix(".partial-")
                    .is_some_and(|s| Uuid::parse_str(s).is_ok());
                let complete = name
                    .strip_suffix(".mwb")
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .is_some_and(|id| !referenced.contains(&id));
                if partial || complete {
                    result.push(
                        item.path()
                            .strip_prefix(&self.root)
                            .map_err(|_| StorageError::Authentication)?
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        result.sort();
        Ok(result)
    }
}
