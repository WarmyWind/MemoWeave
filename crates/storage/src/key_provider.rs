use crate::{DatabaseKey, Result, StorageError};
use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use rand::{RngCore, rngs::OsRng};
use sha2::Sha256;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub struct ProfileKey {
    profile: Uuid,
    master: Zeroizing<[u8; 32]>,
}
impl ProfileKey {
    /// Low-level constructor for explicit key providers; the application uses load_or_create_dpapi.
    pub fn from_bytes(profile: Uuid, master: [u8; 32]) -> Self {
        Self {
            profile,
            master: Zeroizing::new(master),
        }
    }
    /// Export master key bytes strictly for inclusion inside AEAD-encrypted recovery backups.
    pub fn master_bytes_for_backup(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.master)
    }
    #[cfg(windows)]
    /// Re-seal a verified backup master key with this machine's Windows DPAPI for cross-machine restore.
    pub fn write_dpapi_key(root: &Path, profile: Uuid, master: &[u8; 32]) -> Result<()> {
        fs::create_dir_all(root)?;
        let sealed = dpapi(&master[..], profile.as_bytes(), true)?;
        atomic_write(&root.join("profile-key.dpapi"), &sealed, true)
    }
    pub fn derive(&self, purpose: &str) -> Result<Zeroizing<[u8; 32]>> {
        let mut key = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(Some(self.profile.as_bytes()), &self.master[..])
            .expand(purpose.as_bytes(), &mut key[..])
            .map_err(|_| StorageError::Authentication)?;
        Ok(key)
    }
    pub fn database_key(&self) -> Result<DatabaseKey> {
        Ok(DatabaseKey::from_bytes(
            *self.derive("memoweave/sqlcipher/v1")?,
        ))
    }
    pub fn protected_document(&self, path: PathBuf, purpose: &str) -> Result<ProtectedDocument> {
        Ok(ProtectedDocument {
            path,
            key: self.derive(&format!("memoweave/document/v1/{purpose}"))?,
            aad: format!("{}:{purpose}", self.profile).into_bytes(),
        })
    }
    #[cfg(windows)]
    pub fn load_or_create_dpapi(root: &Path, profile: Uuid) -> Result<Self> {
        fs::create_dir_all(root)?;
        let path = root.join("profile-key.dpapi");
        if !path.exists() {
            let mut master = Zeroizing::new([0u8; 32]);
            OsRng.fill_bytes(&mut master[..]);
            let sealed = dpapi(&master[..], profile.as_bytes(), true)?;
            match atomic_write(&path, &sealed, false) {
                Ok(()) => (),
                Err(StorageError::Io(error))
                    if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let sealed = fs::read(&path)?;
        if sealed.len() > 1 << 20 {
            return Err(StorageError::Authentication);
        }
        let plain = Zeroizing::new(dpapi(&sealed, profile.as_bytes(), false)?);
        if plain.len() != 32 {
            return Err(StorageError::Authentication);
        }
        let mut key = [0; 32];
        key.copy_from_slice(&plain);
        Ok(Self::from_bytes(profile, key))
    }
}

pub struct ProtectedDocument {
    path: PathBuf,
    key: Zeroizing<[u8; 32]>,
    aad: Vec<u8>,
}
impl ProtectedDocument {
    pub fn read(&self) -> Result<Option<Vec<u8>>> {
        match fs::metadata(&self.path) {
            Ok(m) if m.len() > 32 << 20 => return Err(StorageError::Authentication),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let raw = match fs::read(&self.path) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if raw.len() < 36 || &raw[..8] != b"MWDOC01\0" {
            return Err(StorageError::Authentication);
        }
        let nonce: [u8; 12] = raw[8..20]
            .try_into()
            .map_err(|_| StorageError::Authentication)?;
        Ok(Some(open(&self.key, &nonce, &raw[20..], &self.aad)?))
    }
    pub fn write(&self, plain: &[u8]) -> Result<()> {
        self.write_checked(plain, || true)
    }

    /// Check current authority after the encrypted file is flushed, directly
    /// before it can replace the existing protected document.
    pub fn write_checked(&self, plain: &[u8], live: impl Fn() -> bool) -> Result<()> {
        if plain.len() > 16 << 20 {
            return Err(StorageError::Rejected("protected document limit".into()));
        }
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut nonce);
        let cipher = seal(&self.key, &nonce, plain, &self.aad)?;
        let mut raw = Vec::with_capacity(20 + cipher.len());
        raw.extend_from_slice(b"MWDOC01\0");
        raw.extend_from_slice(&nonce);
        raw.extend_from_slice(&cipher);
        atomic_write_checked(&self.path, &raw, true, live)
    }
}

pub(crate) fn seal(key: &[u8; 32], nonce: &[u8; 12], data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| StorageError::Authentication)?
        .encrypt(&Nonce::from(*nonce), Payload { msg: data, aad })
        .map_err(|_| StorageError::Authentication)
}
pub(crate) fn open(key: &[u8; 32], nonce: &[u8; 12], data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| StorageError::Authentication)?
        .decrypt(&Nonce::from(*nonce), Payload { msg: data, aad })
        .map_err(|_| StorageError::Authentication)
}

pub(crate) fn atomic_write(path: &Path, data: &[u8], replace: bool) -> Result<()> {
    atomic_write_checked(path, data, replace, || true)
}

fn atomic_write_checked(
    path: &Path,
    data: &[u8],
    replace: bool,
    live: impl Fn() -> bool,
) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| StorageError::Rejected("missing parent directory".into()))?;
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(".partial-{}", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    file.write_all(data)?;
    blob_failpoint("after_write");
    file.sync_all()?;
    drop(file);
    blob_failpoint("before_rename");
    if !live() {
        let _ = fs::remove_file(&temp);
        return Err(StorageError::Rejected(
            "protected-document-publication-revoked".into(),
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        let source: Vec<_> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
        let target: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let flags = MOVEFILE_WRITE_THROUGH
            | if replace {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        let mut last_err = None;
        for attempt in 0..6u32 {
            if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), flags) } != 0 {
                last_err = None;
                break;
            }
            let e = std::io::Error::last_os_error();
            let transient = replace && matches!(e.raw_os_error(), Some(5 | 32 | 33));
            last_err = Some(e);
            if !transient || attempt == 5 || !live() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10 * u64::from(attempt + 1)));
        }
        if let Some(e) = last_err {
            let _ = fs::remove_file(&temp);
            return Err(e.into());
        }
    }
    #[cfg(not(windows))]
    {
        if !replace && path.exists() {
            fs::remove_file(&temp)?;
            return Err(
                std::io::Error::new(std::io::ErrorKind::AlreadyExists, "target exists").into(),
            );
        }
        fs::rename(&temp, path)?;
    }
    blob_failpoint("after_rename");
    Ok(())
}

#[cfg(feature = "fault-injection")]
fn blob_failpoint(point: &str) {
    if std::env::var("MEMOWEAVE_BLOB_FAILPOINT").as_deref() == Ok(point) {
        std::process::exit(72);
    }
}
#[cfg(not(feature = "fault-injection"))]
fn blob_failpoint(_: &str) {}

#[cfg(windows)]
fn dpapi(input: &[u8], entropy: &[u8], protect: bool) -> Result<Vec<u8>> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: input
            .len()
            .try_into()
            .map_err(|_| StorageError::Authentication)?,
        pbData: input.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy
            .len()
            .try_into()
            .map_err(|_| StorageError::Authentication)?,
        pbData: entropy.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let result = unsafe {
        if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if result == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let data =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        std::ptr::write_bytes(output.pbData, 0, output.cbData as usize);
        LocalFree(output.pbData.cast());
    }
    Ok(data)
}
