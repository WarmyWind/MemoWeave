//! Encrypted `.mwbackup` (`MWBK/1`) archive primitives using PBKDF2-HMAC-SHA256 + HKDF + AES-256-GCM.
use crate::{
    Result, StorageError,
    key_provider::{atomic_write, open, seal},
};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use hkdf::Hkdf;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub const BACKUP_MAGIC_BYTES: &[u8; 8] = b"MWBK0001";
pub const BUNDLE_MAGIC_BYTES: &[u8; 8] = b"MWBD0001";
pub const BACKUP_FORMAT_TAG: &str = "MWBK/1";
pub const DEFAULT_KDF_ITERATIONS: u32 = 60_000;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_PLAINTEXT_BUNDLE_BYTES: usize = 512 << 20;
const KEY_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupArchiveHeader {
    pub magic: String,
    pub schema_version: u32,
    pub backup_id: String,
    pub created_at_ms: i64,
    pub app_version: String,
    pub kdf: String,
    pub kdf_iterations: u32,
    pub cipher: String,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub key_fingerprint: String,
    pub file_count: u32,
    pub plaintext_bytes: u64,
    pub plaintext_sha256: String,
    pub ciphertext_bytes: u64,
    pub ciphertext_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FastManifestVerification {
    pub header: BackupArchiveHeader,
    pub archive_bytes: u64,
    pub archive_sha256: String,
    pub ciphertext_verified: bool,
}

#[derive(Debug, Clone)]
pub struct BundleFile {
    pub rel_path: String,
    pub bytes: Vec<u8>,
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return Err(StorageError::Authentication);
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let raw = s.as_bytes();
    for pair in raw.chunks_exact(2) {
        let hi = hex_nibble(pair[0]).ok_or(StorageError::Authentication)?;
        let lo = hex_nibble(pair[1]).ok_or(StorageError::Authentication)?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Generate a human-readable Recovery Key (`MW-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`, ~139.4 bits entropy).
pub fn generate_recovery_key() -> Zeroizing<String> {
    let mut chars = Vec::with_capacity(24);
    let limit = (256usize / KEY_ALPHABET.len()) * KEY_ALPHABET.len();
    let mut buf = [0u8; 64];
    while chars.len() < 24 {
        OsRng.fill_bytes(&mut buf);
        for &b in &buf {
            if (b as usize) < limit {
                chars.push(KEY_ALPHABET[(b as usize) % KEY_ALPHABET.len()] as char);
                if chars.len() == 24 {
                    break;
                }
            }
        }
    }
    let mut out = String::from("MW");
    for group in chars.chunks_exact(4) {
        out.push('-');
        for &ch in group {
            out.push(ch);
        }
    }
    Zeroizing::new(out)
}

pub fn validate_recovery_key(key: &str) -> Result<Zeroizing<String>> {
    let trimmed = key.trim();
    let len = trimmed.chars().count();
    if !(12..=256).contains(&len) || trimmed.chars().any(char::is_control) {
        return Err(StorageError::Rejected("invalid recovery key length".into()));
    }
    Ok(Zeroizing::new(trimmed.to_owned()))
}

pub fn recovery_key_fingerprint(key: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"memoweave/recovery-key-fp/v1:");
    h.update(key.trim().as_bytes());
    hex_encode(&h.finalize()[..8])
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block[i];
        opad[i] ^= block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> Zeroizing<[u8; 32]> {
    let mut msg = Vec::with_capacity(salt.len() + 4);
    msg.extend_from_slice(salt);
    msg.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &msg);
    let mut out = Zeroizing::new(u);
    for _ in 1..iterations.max(1) {
        u = hmac_sha256(password, &u);
        for (dst, src) in out.iter_mut().zip(u.iter()) {
            *dst ^= *src;
        }
    }
    out
}

fn derive_aead_key(recovery_key: &str, salt: &[u8; 16], iterations: u32) -> Result<Zeroizing<[u8; 32]>> {
    let stretched = pbkdf2_hmac_sha256(recovery_key.trim().as_bytes(), salt, iterations);
    let mut aead_key = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(salt), &stretched[..])
        .expand(b"memoweave/mwbk/v1/aes-256-gcm", &mut aead_key[..])
        .map_err(|_| StorageError::Authentication)?;
    Ok(aead_key)
}

pub fn validate_bundle_rel_path(rel: &str) -> Result<()> {
    if rel.is_empty()
        || rel.len() > 256
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.contains(':')
        || rel.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(StorageError::Rejected(format!("invalid bundle path: {rel}")));
    }
    Ok(())
}

fn pack_bundle(files: &[BundleFile]) -> Result<Zeroizing<Vec<u8>>> {
    let mut raw = Vec::new();
    raw.extend_from_slice(BUNDLE_MAGIC_BYTES);
    raw.extend_from_slice(&(files.len() as u32).to_be_bytes());
    for file in files {
        validate_bundle_rel_path(&file.rel_path)?;
        let path_bytes = file.rel_path.as_bytes();
        raw.extend_from_slice(&(path_bytes.len() as u16).to_be_bytes());
        raw.extend_from_slice(path_bytes);
        raw.extend_from_slice(&(file.bytes.len() as u64).to_be_bytes());
        raw.extend_from_slice(&file.bytes);
        raw.extend_from_slice(&Sha256::digest(&file.bytes));
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw)?;
    Ok(Zeroizing::new(enc.finish()?))
}

fn unpack_bundle(compressed: &[u8]) -> Result<Vec<BundleFile>> {
    let dec = ZlibDecoder::new(compressed);
    let mut raw = Zeroizing::new(Vec::new());
    dec.take((MAX_PLAINTEXT_BUNDLE_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| StorageError::Authentication)?;
    if raw.len() > MAX_PLAINTEXT_BUNDLE_BYTES || raw.len() < 12 || &raw[..8] != BUNDLE_MAGIC_BYTES {
        return Err(StorageError::Authentication);
    }
    let count = u32::from_be_bytes(raw[8..12].try_into().unwrap()) as usize;
    let mut pos = 12usize;
    let mut files = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        if pos + 2 > raw.len() {
            return Err(StorageError::Authentication);
        }
        let plen = u16::from_be_bytes(raw[pos..pos + 2].try_into().unwrap()) as usize;
        pos += 2;
        if pos + plen + 8 > raw.len() {
            return Err(StorageError::Authentication);
        }
        let rel_path = std::str::from_utf8(&raw[pos..pos + plen])
            .map_err(|_| StorageError::Authentication)?
            .to_owned();
        validate_bundle_rel_path(&rel_path)?;
        pos += plen;
        let blen = u64::from_be_bytes(raw[pos..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + blen + 32 > raw.len() {
            return Err(StorageError::Authentication);
        }
        let bytes = raw[pos..pos + blen].to_vec();
        pos += blen;
        let expected = &raw[pos..pos + 32];
        pos += 32;
        if Sha256::digest(&bytes).as_slice() != expected {
            return Err(StorageError::Authentication);
        }
        files.push(BundleFile { rel_path, bytes });
    }
    if pos != raw.len() {
        return Err(StorageError::Authentication);
    }
    Ok(files)
}

fn header_aad(h: &BackupArchiveHeader) -> Result<Vec<u8>> {
    serde_json::to_vec(&serde_json::json!({
        "magic": h.magic,
        "schema_version": h.schema_version,
        "backup_id": h.backup_id,
        "created_at_ms": h.created_at_ms,
        "app_version": h.app_version,
        "kdf": h.kdf,
        "kdf_iterations": h.kdf_iterations,
        "cipher": h.cipher,
        "salt_hex": h.salt_hex,
        "nonce_hex": h.nonce_hex,
        "file_count": h.file_count,
        "plaintext_bytes": h.plaintext_bytes,
        "plaintext_sha256": h.plaintext_sha256,
    }))
    .map_err(|_| StorageError::Authentication)
}

pub fn write_encrypted_archive(
    output_path: &Path,
    backup_id: &str,
    created_at_ms: i64,
    app_version: &str,
    recovery_key: &str,
    files: &[BundleFile],
) -> Result<(BackupArchiveHeader, u64, String)> {
    let key = validate_recovery_key(recovery_key)?;
    let plaintext = pack_bundle(files)?;
    let plaintext_sha256 = hex_encode(&Sha256::digest(&plaintext));
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce);
    let mut header = BackupArchiveHeader {
        magic: BACKUP_FORMAT_TAG.into(),
        schema_version: 1,
        backup_id: backup_id.into(),
        created_at_ms,
        app_version: app_version.into(),
        kdf: "pbkdf2-hmac-sha256".into(),
        kdf_iterations: DEFAULT_KDF_ITERATIONS,
        cipher: "aes-256-gcm".into(),
        salt_hex: hex_encode(&salt),
        nonce_hex: hex_encode(&nonce),
        key_fingerprint: recovery_key_fingerprint(&key),
        file_count: files.len() as u32,
        plaintext_bytes: plaintext.len() as u64,
        plaintext_sha256,
        ciphertext_bytes: 0,
        ciphertext_sha256: String::new(),
    };
    let aead_key = derive_aead_key(&key, &salt, header.kdf_iterations)?;
    let aad = header_aad(&header)?;
    let ciphertext = seal(&aead_key, &nonce, &plaintext, &aad)?;
    header.ciphertext_bytes = ciphertext.len() as u64;
    header.ciphertext_sha256 = hex_encode(&Sha256::digest(&ciphertext));
    let header_json = serde_json::to_vec(&header).map_err(|_| StorageError::Authentication)?;
    if header_json.len() > MAX_HEADER_BYTES {
        return Err(StorageError::Rejected("backup header too large".into()));
    }
    let mut archive = Vec::with_capacity(12 + header_json.len() + ciphertext.len());
    archive.extend_from_slice(BACKUP_MAGIC_BYTES);
    archive.extend_from_slice(&(header_json.len() as u32).to_be_bytes());
    archive.extend_from_slice(&header_json);
    archive.extend_from_slice(&ciphertext);
    let archive_sha256 = hex_encode(&Sha256::digest(&archive));
    let archive_bytes = archive.len() as u64;
    atomic_write(output_path, &archive, true)?;
    Ok((header, archive_bytes, archive_sha256))
}

pub fn open_encrypted_archive(
    path: &Path,
    recovery_key: &str,
) -> Result<(BackupArchiveHeader, Vec<BundleFile>)> {
    let raw = fs::read(path)?;
    if raw.len() < 12 || &raw[..8] != BACKUP_MAGIC_BYTES {
        return Err(StorageError::Authentication);
    }
    let hdr_len = u32::from_be_bytes(raw[8..12].try_into().unwrap()) as usize;
    if hdr_len == 0 || hdr_len > MAX_HEADER_BYTES || raw.len() < 12 + hdr_len + 16 {
        return Err(StorageError::Authentication);
    }
    let header: BackupArchiveHeader =
        serde_json::from_slice(&raw[12..12 + hdr_len]).map_err(|_| StorageError::Authentication)?;
    if header.magic != BACKUP_FORMAT_TAG || header.schema_version != 1 {
        return Err(StorageError::Authentication);
    }
    let ciphertext = &raw[12 + hdr_len..];
    if ciphertext.len() as u64 != header.ciphertext_bytes
        || hex_encode(&Sha256::digest(ciphertext)) != header.ciphertext_sha256
    {
        return Err(StorageError::Authentication);
    }
    let salt: [u8; 16] = hex_decode(&header.salt_hex)?
        .try_into()
        .map_err(|_| StorageError::Authentication)?;
    let nonce: [u8; 12] = hex_decode(&header.nonce_hex)?
        .try_into()
        .map_err(|_| StorageError::Authentication)?;
    let aead_key = derive_aead_key(recovery_key, &salt, header.kdf_iterations)?;
    let aad = header_aad(&header)?;
    let plaintext = Zeroizing::new(open(&aead_key, &nonce, ciphertext, &aad)?);
    if plaintext.len() as u64 != header.plaintext_bytes
        || hex_encode(&Sha256::digest(&plaintext)) != header.plaintext_sha256
    {
        return Err(StorageError::Authentication);
    }
    let files = unpack_bundle(&plaintext)?;
    if files.len() as u32 != header.file_count {
        return Err(StorageError::Authentication);
    }
    Ok((header, files))
}

fn is_valid_hex_len(s: &str, expected_bytes: usize) -> bool {
    s.len() == expected_bytes * 2 && s.as_bytes().iter().all(|b| hex_nibble(*b).is_some())
}

/// O(1)-RAM streaming manifest & ciphertext SHA-256 verification for `.mwbackup` archives.
/// Streams the archive in a fixed 64 KiB stack buffer without PBKDF2 derivation or full-file
/// heap allocation, rejecting truncated, bit-rotted, or structurally malformed archives in
/// milliseconds so background backup rotation never stalls interactive UI.
pub fn verify_archive_fast_manifest(path: &Path) -> Result<FastManifestVerification> {
    let mut file = fs::File::open(path)?;
    let mut prefix = [0u8; 12];
    if let Err(err) = file.read_exact(&mut prefix) {
        return if err.kind() == std::io::ErrorKind::UnexpectedEof {
            Err(StorageError::Authentication)
        } else {
            Err(err.into())
        };
    }
    if &prefix[..8] != BACKUP_MAGIC_BYTES {
        return Err(StorageError::Authentication);
    }
    let hdr_len = u32::from_be_bytes(prefix[8..12].try_into().unwrap()) as usize;
    if hdr_len == 0 || hdr_len > MAX_HEADER_BYTES {
        return Err(StorageError::Authentication);
    }
    let mut hdr_buf = vec![0u8; hdr_len];
    if let Err(err) = file.read_exact(&mut hdr_buf) {
        return if err.kind() == std::io::ErrorKind::UnexpectedEof {
            Err(StorageError::Authentication)
        } else {
            Err(err.into())
        };
    }
    let header: BackupArchiveHeader =
        serde_json::from_slice(&hdr_buf).map_err(|_| StorageError::Authentication)?;
    if header.magic != BACKUP_FORMAT_TAG
        || header.schema_version != 1
        || header.backup_id.trim().is_empty()
        || header.file_count == 0
        || header.ciphertext_bytes < 16
        || header.kdf != "pbkdf2-hmac-sha256"
        || header.kdf_iterations == 0
        || header.cipher != "aes-256-gcm"
        || !is_valid_hex_len(&header.salt_hex, 16)
        || !is_valid_hex_len(&header.nonce_hex, 12)
        || !is_valid_hex_len(&header.plaintext_sha256, 32)
        || !is_valid_hex_len(&header.ciphertext_sha256, 32)
    {
        return Err(StorageError::Authentication);
    }

    let mut archive_hasher = Sha256::new();
    archive_hasher.update(prefix);
    archive_hasher.update(&hdr_buf);
    let mut cipher_hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut cipher_bytes = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        cipher_bytes = cipher_bytes.saturating_add(n as u64);
        if cipher_bytes > header.ciphertext_bytes {
            return Err(StorageError::Authentication);
        }
        archive_hasher.update(&buf[..n]);
        cipher_hasher.update(&buf[..n]);
    }
    if cipher_bytes != header.ciphertext_bytes {
        return Err(StorageError::Authentication);
    }
    let actual_cipher_sha = hex_encode(&cipher_hasher.finalize());
    if !actual_cipher_sha.eq_ignore_ascii_case(&header.ciphertext_sha256) {
        return Err(StorageError::Authentication);
    }
    let archive_sha256 = hex_encode(&archive_hasher.finalize());
    let archive_bytes = 12u64
        .saturating_add(hdr_len as u64)
        .saturating_add(cipher_bytes);
    Ok(FastManifestVerification {
        header,
        archive_bytes,
        archive_sha256,
        ciphertext_verified: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_manifest_verifies_valid_archive_and_rejects_bitrot_truncation_and_trailing_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("sample.mwbackup");
        let payload = vec![0x5Au8; 200 * 1024]; // spans multiple 64 KiB streaming chunks
        let files = vec![
            BundleFile {
                rel_path: "_meta/backup-manifest.json".into(),
                bytes: br#"{"schema_version":1}"#.to_vec(),
            },
            BundleFile {
                rel_path: "main.db".into(),
                bytes: payload,
            },
        ];
        let key = generate_recovery_key();
        let (written_hdr, written_bytes, written_sha) = write_encrypted_archive(
            &archive_path,
            "bk-fast-manifest-test",
            1_766_600_000_000,
            "0.2.0",
            &key,
            &files,
        )
        .unwrap();

        let fast = verify_archive_fast_manifest(&archive_path).unwrap();
        assert!(fast.ciphertext_verified);
        assert_eq!(fast.header.backup_id, written_hdr.backup_id);
        assert_eq!(fast.header.file_count, 2);
        assert_eq!(fast.archive_bytes, written_bytes);
        assert_eq!(fast.archive_sha256, written_sha);

        let raw = fs::read(&archive_path).unwrap();

        // 1-byte ciphertext bit-rot
        let bitrot = dir.path().join("bitrot.mwbackup");
        let mut bad = raw.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0x01;
        fs::write(&bitrot, &bad).unwrap();
        assert!(verify_archive_fast_manifest(&bitrot).is_err());

        // Truncated by 1 byte
        let truncated = dir.path().join("truncated.mwbackup");
        fs::write(&truncated, &raw[..raw.len() - 1]).unwrap();
        assert!(verify_archive_fast_manifest(&truncated).is_err());

        // Trailing garbage byte
        let trailing = dir.path().join("trailing.mwbackup");
        let mut extra = raw.clone();
        extra.push(0x00);
        fs::write(&trailing, &extra).unwrap();
        assert!(verify_archive_fast_manifest(&trailing).is_err());

        // Bad magic header
        let bad_magic = dir.path().join("bad-magic.mwbackup");
        let mut wrong = raw;
        wrong[0] = b'X';
        fs::write(&bad_magic, &wrong).unwrap();
        assert!(verify_archive_fast_manifest(&bad_magic).is_err());
    }
}
