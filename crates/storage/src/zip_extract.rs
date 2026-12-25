//! Pure-Rust verified ZIP extractor (Stored & Deflate) with SHA-256 & zip-slip guards.
use crate::{Result, StorageError, backup_crypto::hex_encode};
use flate2::read::{DeflateDecoder, ZlibDecoder};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_ZIP_FILES: usize = 32_768;
const MAX_TOTAL_UNCOMPRESSED: u64 = 4 * 1024 * 1024 * 1024;
const EOCD_SIG: u32 = 0x0605_4b50;
const CD_SIG: u32 = 0x0201_4b50;
const LFH_SIG: u32 = 0x0403_4b50;

#[derive(Debug, Clone)]
pub struct ZipExtractReceipt {
    pub archive_sha256: String,
    pub archive_bytes: u64,
    pub extracted_files: u32,
    pub extracted_bytes: u64,
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn rd_u16(b: &[u8], o: usize) -> Result<u16> {
    let s: [u8; 2] = b.get(o..o + 2).ok_or(StorageError::Authentication)?.try_into().unwrap();
    Ok(u16::from_le_bytes(s))
}

fn rd_u32(b: &[u8], o: usize) -> Result<u32> {
    let s: [u8; 4] = b.get(o..o + 4).ok_or(StorageError::Authentication)?.try_into().unwrap();
    Ok(u32::from_le_bytes(s))
}

pub fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex_encode(&hasher.finalize()), total))
}

fn sanitize_zip_entry_path(raw: &str) -> Result<Option<PathBuf>> {
    if raw.is_empty() || raw.contains('\0') || raw.contains(':') {
        return Err(StorageError::Rejected("unsafe_archive_path".into()));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(StorageError::Rejected("unsafe_archive_path".into()));
    }
    let is_dir = normalized.ends_with('/');
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut rel = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(StorageError::Rejected("unsafe_archive_path".into()));
        }
        rel.push(seg);
    }
    if is_dir { Ok(None) } else { Ok(Some(rel)) }
}

fn find_eocd(file: &mut File, file_len: u64) -> Result<(u64, u16, u32)> {
    let tail_len = file_len.min(65_557) as usize;
    if tail_len < 22 {
        return Err(StorageError::Authentication);
    }
    file.seek(SeekFrom::Start(file_len - tail_len as u64))?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail)?;
    for i in (0..=tail_len - 22).rev() {
        if rd_u32(&tail, i)? == EOCD_SIG {
            let entries = rd_u16(&tail, i + 10)?;
            let cd_size = rd_u32(&tail, i + 12)?;
            let cd_offset = rd_u32(&tail, i + 16)? as u64;
            if cd_offset.saturating_add(cd_size as u64) <= file_len {
                return Ok((cd_offset, entries, cd_size));
            }
        }
    }
    Err(StorageError::Authentication)
}

/// Verify SHA-256 of `zip_path`, enforce strict zip-slip checks, and extract atomically to `dest_dir`.
pub fn extract_zip_safely(
    zip_path: &Path,
    dest_dir: &Path,
    expected_sha256: &str,
) -> Result<ZipExtractReceipt> {
    let (actual_sha256, archive_bytes) = sha256_file(zip_path)?;
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256.trim()) {
        return Err(StorageError::Rejected("sha256_mismatch".into()));
    }
    let parent = dest_dir
        .parent()
        .ok_or_else(|| StorageError::Rejected("invalid destination".into()))?;
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!(".staging-hydrate-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)?;
    let res = extract_into_dir(zip_path, archive_bytes, &staging);
    match res {
        Ok((extracted_files, extracted_bytes)) => {
            if dest_dir.exists() {
                let backup_old = parent.join(format!(".old-hydrate-{}", Uuid::new_v4()));
                fs::rename(dest_dir, &backup_old)?;
                if let Err(err) = fs::rename(&staging, dest_dir) {
                    let _ = fs::rename(&backup_old, dest_dir);
                    let _ = fs::remove_dir_all(&staging);
                    return Err(err.into());
                }
                let _ = fs::remove_dir_all(&backup_old);
            } else {
                fs::rename(&staging, dest_dir)?;
            }
            Ok(ZipExtractReceipt {
                archive_sha256: actual_sha256,
                archive_bytes,
                extracted_files,
                extracted_bytes,
            })
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            Err(err)
        }
    }
}

fn extract_into_dir(zip_path: &Path, file_len: u64, staging: &Path) -> Result<(u32, u64)> {
    let mut file = File::open(zip_path)?;
    let (cd_offset, entry_count, cd_size) = find_eocd(&mut file, file_len)?;
    if entry_count as usize > MAX_ZIP_FILES {
        return Err(StorageError::Rejected("too_many_archive_entries".into()));
    }
    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)?;
    let canonical_staging = staging.canonicalize()?;
    let mut pos = 0usize;
    let mut extracted_files = 0u32;
    let mut extracted_bytes = 0u64;
    for _ in 0..entry_count {
        if pos + 46 > cd.len() || rd_u32(&cd, pos)? != CD_SIG {
            return Err(StorageError::Authentication);
        }
        let method = rd_u16(&cd, pos + 10)?;
        let expected_crc = rd_u32(&cd, pos + 16)?;
        let comp_size = rd_u32(&cd, pos + 20)? as u64;
        let uncomp_size = rd_u32(&cd, pos + 24)? as u64;
        let name_len = rd_u16(&cd, pos + 28)? as usize;
        let extra_len = rd_u16(&cd, pos + 30)? as usize;
        let comment_len = rd_u16(&cd, pos + 32)? as usize;
        let ext_attr = rd_u32(&cd, pos + 38)?;
        let local_off = rd_u32(&cd, pos + 42)? as u64;
        let name_start = pos + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd.len() {
            return Err(StorageError::Authentication);
        }
        // Reject Unix symlinks (S_IFLNK = 0o120000 in upper 16 bits of external attributes).
        if ((ext_attr >> 16) & 0o170000) == 0o120000 {
            return Err(StorageError::Rejected("unsafe_archive_path".into()));
        }
        let name = std::str::from_utf8(&cd[name_start..name_end])
            .map_err(|_| StorageError::Authentication)?;
        pos = name_end + extra_len + comment_len;
        let Some(rel) = sanitize_zip_entry_path(name)? else {
            continue;
        };
        extracted_bytes = extracted_bytes.saturating_add(uncomp_size);
        if extracted_bytes > MAX_TOTAL_UNCOMPRESSED {
            return Err(StorageError::Rejected("archive_size_limit".into()));
        }
        file.seek(SeekFrom::Start(local_off))?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh)?;
        if rd_u32(&lfh, 0)? != LFH_SIG {
            return Err(StorageError::Authentication);
        }
        let lfh_skip = rd_u16(&lfh, 26)? as u64 + rd_u16(&lfh, 28)? as u64;
        file.seek(SeekFrom::Current(lfh_skip as i64))?;
        let mut compressed = vec![0u8; comp_size as usize];
        file.read_exact(&mut compressed)?;
        let plain = match method {
            0 => compressed,
            8 => {
                let dec = DeflateDecoder::new(compressed.as_slice());
                let mut out = Vec::with_capacity(uncomp_size.min(64 << 20) as usize);
                dec.take(uncomp_size + 1).read_to_end(&mut out)?;
                out
            }
            _ => return Err(StorageError::Rejected("unsupported_zip_method".into())),
        };
        if plain.len() as u64 != uncomp_size || crc32(&plain) != expected_crc {
            return Err(StorageError::Authentication);
        }
        let target = canonical_staging.join(&rel);
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
            if !p.canonicalize()?.starts_with(&canonical_staging) {
                return Err(StorageError::Rejected("unsafe_archive_path".into()));
            }
        }
        fs::write(&target, &plain)?;
        extracted_files += 1;
    }
    Ok((extracted_files, extracted_bytes))
}

const MAX_READONLY_CD_BYTES: u32 = 8 * 1024 * 1024;

/// Decompresses a zlib (or raw deflate fallback) stream with a strict upper bound so
/// malformed or hostile compressed streams cannot exhaust memory.
pub fn inflate_zlib_bounded(data: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let limit = max_bytes.saturating_add(1) as u64;
    let mut out = Vec::new();
    if ZlibDecoder::new(data).take(limit).read_to_end(&mut out).is_ok() && !out.is_empty() {
        if out.len() > max_bytes {
            return Err(StorageError::Rejected("decompressed_size_limit".into()));
        }
        return Ok(out);
    }
    out.clear();
    DeflateDecoder::new(data)
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|_| StorageError::Authentication)?;
    if out.len() > max_bytes {
        return Err(StorageError::Rejected("decompressed_size_limit".into()));
    }
    Ok(out)
}

fn open_zip_readonly_shared(path: &Path) -> Result<File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004);
    }
    Ok(opts.open(path)?)
}

/// Strictly read-only, bounded in-memory lookup of a single ZIP member (for example
/// `word/document.xml` inside a `.docx`). Enforces zip-slip sanitization, symlink rejection,
/// CRC-32 verification, and `max_uncompressed` decompression-bomb bounds without writing to disk.
pub fn read_zip_member_bytes(
    zip_path: &Path,
    target_member: &str,
    max_uncompressed: usize,
) -> Result<Option<Vec<u8>>> {
    let want = target_member.replace('\\', "/");
    let want = want.trim_start_matches('/');
    if want.is_empty() || max_uncompressed == 0 {
        return Ok(None);
    }
    let mut file = open_zip_readonly_shared(zip_path)?;
    let file_len = file.metadata()?.len();
    let (cd_offset, entry_count, cd_size) = find_eocd(&mut file, file_len)?;
    if entry_count as usize > MAX_ZIP_FILES || cd_size > MAX_READONLY_CD_BYTES {
        return Err(StorageError::Rejected("too_many_archive_entries".into()));
    }
    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)?;
    let max_comp = (max_uncompressed as u64)
        .saturating_mul(2)
        .max(2 * 1024 * 1024);
    let mut pos = 0usize;
    for _ in 0..entry_count {
        if pos + 46 > cd.len() || rd_u32(&cd, pos)? != CD_SIG {
            return Err(StorageError::Authentication);
        }
        let method = rd_u16(&cd, pos + 10)?;
        let expected_crc = rd_u32(&cd, pos + 16)?;
        let comp_size = rd_u32(&cd, pos + 20)? as u64;
        let uncomp_size = rd_u32(&cd, pos + 24)? as u64;
        let name_len = rd_u16(&cd, pos + 28)? as usize;
        let extra_len = rd_u16(&cd, pos + 30)? as usize;
        let comment_len = rd_u16(&cd, pos + 32)? as usize;
        let ext_attr = rd_u32(&cd, pos + 38)?;
        let local_off = rd_u32(&cd, pos + 42)? as u64;
        let name_start = pos + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd.len() {
            return Err(StorageError::Authentication);
        }
        pos = name_end + extra_len + comment_len;
        if ((ext_attr >> 16) & 0o170000) == 0o120000 {
            continue;
        }
        let Ok(name) = std::str::from_utf8(&cd[name_start..name_end]) else {
            continue;
        };
        let Some(rel) = sanitize_zip_entry_path(name)? else {
            continue;
        };
        let norm = rel.to_string_lossy().replace('\\', "/");
        if !norm.eq_ignore_ascii_case(want) {
            continue;
        }
        if uncomp_size > max_uncompressed as u64 || comp_size > max_comp {
            return Err(StorageError::Rejected("archive_size_limit".into()));
        }
        file.seek(SeekFrom::Start(local_off))?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh)?;
        if rd_u32(&lfh, 0)? != LFH_SIG {
            return Err(StorageError::Authentication);
        }
        let lfh_skip = rd_u16(&lfh, 26)? as u64 + rd_u16(&lfh, 28)? as u64;
        file.seek(SeekFrom::Current(lfh_skip as i64))?;
        let mut compressed = vec![0u8; comp_size as usize];
        file.read_exact(&mut compressed)?;
        let plain = match method {
            0 => compressed,
            8 => {
                let dec = DeflateDecoder::new(compressed.as_slice());
                let mut out = Vec::with_capacity(uncomp_size.min(1024 * 1024) as usize);
                dec.take(uncomp_size + 1).read_to_end(&mut out)?;
                out
            }
            _ => return Err(StorageError::Rejected("unsupported_zip_method".into())),
        };
        if plain.len() as u64 != uncomp_size || crc32(&plain) != expected_crc {
            return Err(StorageError::Authentication);
        }
        return Ok(Some(plain));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder, write::ZlibEncoder};
    use std::io::Write as _;

    fn build_minimal_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, plain, use_deflate) in entries {
            let local_off = out.len() as u32;
            let crc = crc32(plain);
            let (method, payload) = if use_deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
                enc.write_all(plain).unwrap();
                (8u16, enc.finish().unwrap())
            } else {
                (0u16, plain.to_vec())
            };
            let name_b = name.as_bytes();
            // Local file header
            out.extend_from_slice(&LFH_SIG.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(plain.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_b);
            out.extend_from_slice(&payload);

            // Central directory header
            cd.extend_from_slice(&CD_SIG.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(plain.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name_b);
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&EOCD_SIG.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn read_zip_member_bytes_handles_stored_deflate_missing_and_size_bound() {
        let dir = tempfile::tempdir().unwrap();
        let docx = dir.path().join("sample.docx");
        let xml = b"<w:document><w:body><w:p><w:r><w:t>Hello MemoWeave</w:t></w:r></w:p></w:body></w:document>";
        let stored_meta = b"meta-stored";
        let raw = build_minimal_zip(&[
            ("meta.txt", stored_meta, false),
            ("word/document.xml", xml, true),
        ]);
        fs::write(&docx, &raw).unwrap();

        assert_eq!(
            read_zip_member_bytes(&docx, "word/document.xml", 64 * 1024)
                .unwrap()
                .as_deref(),
            Some(xml.as_slice())
        );
        assert_eq!(
            read_zip_member_bytes(&docx, "meta.txt", 64 * 1024)
                .unwrap()
                .as_deref(),
            Some(stored_meta.as_slice())
        );
        assert_eq!(
            read_zip_member_bytes(&docx, "word/missing.xml", 64 * 1024).unwrap(),
            None
        );
        // Enforces decompression-bomb upper bound
        assert!(read_zip_member_bytes(&docx, "word/document.xml", 16).is_err());

        // Bounded zlib inflate helper
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(b"BT (MemoWeave PDF Text) Tj ET").unwrap();
        let zbytes = z.finish().unwrap();
        assert_eq!(
            inflate_zlib_bounded(&zbytes, 1024).unwrap(),
            b"BT (MemoWeave PDF Text) Tj ET"
        );
        assert!(inflate_zlib_bounded(&zbytes, 8).is_err());
    }
}
