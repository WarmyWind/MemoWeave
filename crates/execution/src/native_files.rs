//! Local NTFS output capability. Pin every ancestor without following reparse
//! points and deny write/delete sharing before opening the next component.
//! The leaf directory permits child writes but denies rename; child files are
//! opened/renamed relative to its handle, never by resolving its path again.
use crate::verification::ArtifactError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub volume: u32,
    pub index: String,
}
pub fn valid_leaf(name: &str) -> bool {
    if name.is_empty()
        || name.encode_utf16().count() > 240
        || name.trim() != name
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
        || name.chars().any(char::is_control)
        || matches!(name, "." | "..")
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "COM¹"
            | "COM²"
            | "COM³"
            | "LPT¹"
            | "LPT²"
            | "LPT³"
    )
}
#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::OsStr,
        fs::File,
        io::{Read, Write},
        mem::{size_of, zeroed},
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            io::{AsRawHandle, FromRawHandle},
        },
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Foundation::{
            GetLastError, HANDLE, INVALID_HANDLE_VALUE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE,
            RtlNtStatusToDosError, UNICODE_STRING,
        },
        Storage::FileSystem::*,
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_CREATE, FILE_DELETE_ON_CLOSE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
                FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT, FileRenameInformation,
                NtCreateFile, NtSetInformationFile,
            },
        },
        Win32::System::IO::IO_STATUS_BLOCK,
    };
    use zeroize::Zeroizing;
    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(Some(0)).collect()
    }
    fn native() -> ArtifactError {
        let code = unsafe { GetLastError() };
        if matches!(code, 80 | 183) {
            ArtifactError::Collision
        } else {
            ArtifactError::Native(code)
        }
    }
    fn open(
        path: &Path,
        access: u32,
        share: u32,
        disposition: u32,
        flags: u32,
    ) -> Result<File, ArtifactError> {
        let encoded = wide(path.as_os_str());
        let handle = unsafe {
            CreateFileW(
                encoded.as_ptr(),
                access,
                share,
                null_mut(),
                disposition,
                flags | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(native());
        }
        Ok(unsafe { File::from_raw_handle(handle) })
    }
    fn identity(file: &File) -> Result<FileIdentity, ArtifactError> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(native());
        }
        Ok(FileIdentity {
            volume: info.dwVolumeSerialNumber,
            index: format!("{:08x}{:08x}", info.nFileIndexHigh, info.nFileIndexLow),
        })
    }
    fn relative_file(parent: HANDLE, leaf: &str, create: bool) -> Result<File, ArtifactError> {
        if !valid_leaf(leaf) {
            return Err(ArtifactError::InvalidPath);
        }
        let mut encoded = OsStr::new(leaf).encode_wide().collect::<Vec<_>>();
        let mut name = UNICODE_STRING {
            Length: (encoded.len() * 2) as u16,
            MaximumLength: (encoded.len() * 2) as u16,
            Buffer: encoded.as_mut_ptr(),
        };
        let object = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent,
            ObjectName: &mut name,
            Attributes: OBJ_DONT_REPARSE | OBJ_CASE_INSENSITIVE,
            SecurityDescriptor: null_mut(),
            SecurityQualityOfService: null_mut(),
        };
        let mut handle = null_mut();
        let mut status: IO_STATUS_BLOCK = unsafe { zeroed() };
        let result = unsafe {
            NtCreateFile(
                &mut handle,
                if create { 0xC011_0000 } else { 0x8010_0000 },
                &object,
                &mut status,
                std::ptr::null(),
                FILE_ATTRIBUTE_NORMAL,
                if create {
                    FILE_SHARE_READ
                } else {
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
                },
                if create { FILE_CREATE } else { FILE_OPEN },
                FILE_NON_DIRECTORY_FILE
                    | FILE_SYNCHRONOUS_IO_NONALERT
                    | FILE_OPEN_REPARSE_POINT
                    | if create { FILE_DELETE_ON_CLOSE } else { 0 },
                std::ptr::null(),
                0,
            )
        };
        if result != 0 {
            return Err(if result == 0xC0000035u32 as i32 {
                ArtifactError::Collision
            } else {
                ArtifactError::Native(unsafe { RtlNtStatusToDosError(result) })
            });
        }
        Ok(unsafe { File::from_raw_handle(handle) })
    }
    fn attributes(file: &File) -> Result<u32, ArtifactError> {
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(native());
        }
        Ok(info.dwFileAttributes)
    }
    fn final_path(file: &File) -> Result<PathBuf, ArtifactError> {
        let mut buffer = vec![0u16; 32768];
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                VOLUME_NAME_GUID,
            )
        };
        if count == 0 || count as usize >= buffer.len() {
            return Err(native());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &buffer[..count as usize],
        )))
    }
    fn set_info<T>(
        file: &File,
        class: FILE_INFO_BY_HANDLE_CLASS,
        value: &T,
    ) -> Result<(), ArtifactError> {
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                class,
                (value as *const T).cast(),
                size_of::<T>() as u32,
            )
        } == 0
        {
            Err(native())
        } else {
            Ok(())
        }
    }
    pub struct OutputRoot {
        path: PathBuf,
        identity: FileIdentity,
    }
    pub struct PinnedRoot {
        path: PathBuf,
        identity: FileIdentity,
        _ancestors: Vec<File>,
    }
    pub struct StagedFile {
        file: File,
        path: PathBuf,
        pin: PinnedRoot,
        committed: bool,
        write_started: bool,
        written_hash: Option<String>,
        verified: bool,
    }
    fn pin_path(path: &Path) -> Result<Vec<File>, ArtifactError> {
        let mut paths = path
            .ancestors()
            .filter(|p| p.has_root())
            .map(Path::to_path_buf)
            .collect::<Vec<_>>();
        paths.reverse();
        if paths.is_empty() || paths.len() > 64 {
            return Err(ArtifactError::InvalidPath);
        }
        let mut held = Vec::new();
        for part in paths {
            let access = FILE_LIST_DIRECTORY
                | FILE_READ_ATTRIBUTES
                | if part == path { FILE_ADD_FILE } else { 0 };
            let file = open(
                &part,
                access,
                FILE_SHARE_READ | if part == path { FILE_SHARE_WRITE } else { 0 },
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
            )?;
            if attributes(&file)? & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                != FILE_ATTRIBUTE_DIRECTORY
            {
                return Err(ArtifactError::RootChanged);
            }
            held.push(file);
        }
        Ok(held)
    }
    impl OutputRoot {
        pub fn register(chosen: &Path) -> Result<Self, ArtifactError> {
            let value = chosen.as_os_str().to_string_lossy();
            if value.len() > 4096
                || value.contains('\0')
                || value.starts_with("\\\\")
                || value.starts_with("//")
                || !chosen.is_absolute()
                || chosen.components().any(|p| {
                    matches!(
                        p,
                        std::path::Component::ParentDir | std::path::Component::CurDir
                    )
                })
            {
                return Err(ArtifactError::InvalidPath);
            }
            let prefix = value.as_bytes();
            if prefix.len() < 3
                || !prefix[0].is_ascii_alphabetic()
                || prefix[1] != b':'
                || !matches!(prefix[2], b'\\' | b'/')
            {
                return Err(ArtifactError::InvalidPath);
            }
            let drive = wide(OsStr::new(&value[..3]));
            if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3
            /* DRIVE_FIXED */
            {
                return Err(ArtifactError::Unsupported);
            }
            let mut volume = [0u16; 64];
            if unsafe {
                GetVolumeNameForVolumeMountPointW(
                    drive.as_ptr(),
                    volume.as_mut_ptr(),
                    volume.len() as u32,
                )
            } == 0
            {
                return Err(native());
            }
            let length = volume
                .iter()
                .position(|v| *v == 0)
                .ok_or(ArtifactError::InvalidPath)?;
            let path =
                PathBuf::from(std::ffi::OsString::from_wide(&volume[..length])).join(&value[3..]);
            let held = pin_path(&path)?;
            let file = held.last().ok_or(ArtifactError::InvalidPath)?;
            let mut fs = [0u16; 64];
            if unsafe {
                GetVolumeInformationByHandleW(
                    file.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    fs.as_mut_ptr(),
                    fs.len() as u32,
                )
            } == 0
            {
                return Err(native());
            }
            let length = fs.iter().position(|x| *x == 0).unwrap_or(fs.len());
            if String::from_utf16_lossy(&fs[..length]) != "NTFS" {
                return Err(ArtifactError::Unsupported);
            }
            Ok(Self {
                path: final_path(file)?,
                identity: identity(file)?,
            })
        }
        pub fn identity(&self) -> &FileIdentity {
            &self.identity
        }
        pub fn canonical_path(&self) -> &Path {
            &self.path
        }
        pub fn pin(&self) -> Result<PinnedRoot, ArtifactError> {
            let held = pin_path(&self.path)?;
            let last = held.last().ok_or(ArtifactError::InvalidPath)?;
            if identity(last)? != self.identity || final_path(last)? != self.path {
                return Err(ArtifactError::RootChanged);
            }
            Ok(PinnedRoot {
                path: self.path.clone(),
                identity: self.identity.clone(),
                _ancestors: held,
            })
        }
    }
    impl PinnedRoot {
        pub fn create(self, leaf: &str) -> Result<StagedFile, ArtifactError> {
            if !valid_leaf(leaf) {
                return Err(ArtifactError::InvalidPath);
            }
            let path = self.path.join(leaf);
            let file = relative_file(
                self._ancestors
                    .last()
                    .ok_or(ArtifactError::RootChanged)?
                    .as_raw_handle(),
                leaf,
                true,
            )?;
            if attributes(&file)? & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
                || final_path(&file)? != path
            {
                return Err(ArtifactError::RootChanged);
            }
            Ok(StagedFile {
                file,
                path,
                pin: self,
                committed: false,
                write_started: false,
                written_hash: None,
                verified: false,
            })
        }
        pub fn read(
            &self,
            leaf: &str,
        ) -> Result<(FileIdentity, Zeroizing<Vec<u8>>), ArtifactError> {
            if !valid_leaf(leaf) {
                return Err(ArtifactError::InvalidPath);
            }
            let path = self.path.join(leaf);
            if identity(self._ancestors.last().ok_or(ArtifactError::RootChanged)?)? != self.identity
            {
                return Err(ArtifactError::RootChanged);
            }
            let file = relative_file(
                self._ancestors
                    .last()
                    .ok_or(ArtifactError::RootChanged)?
                    .as_raw_handle(),
                leaf,
                false,
            )?;
            if final_path(&file)? != path
                || attributes(&file)? & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
                    != 0
            {
                return Err(ArtifactError::RootChanged);
            }
            let id = identity(&file)?;
            let mut bytes = Zeroizing::new(Vec::new());
            file.take((8 << 20) + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| ArtifactError::Verification)?;
            if bytes.len() > 8 << 20 {
                return Err(ArtifactError::Verification);
            }
            Ok((id, bytes))
        }
    }
    impl StagedFile {
        pub fn identity(&self) -> Result<FileIdentity, ArtifactError> {
            identity(&self.file)
        }
        pub fn write(
            &mut self,
            bytes: &[u8],
            live: &dyn Fn() -> bool,
        ) -> Result<(), ArtifactError> {
            if self.write_started || bytes.is_empty() || bytes.len() > 8 << 20 {
                return Err(ArtifactError::Verification);
            }
            self.write_started = true;
            for chunk in bytes.chunks(64 << 10) {
                if !live() {
                    return Err(ArtifactError::Stale);
                }
                self.file.write_all(chunk).map_err(|_| native())?;
            }
            self.file.sync_all().map_err(|_| native())?;
            self.written_hash = Some(crate::verification::hash(bytes));
            Ok(())
        }
        pub fn readback(&mut self) -> Result<Zeroizing<Vec<u8>>, ArtifactError> {
            let leaf = self
                .path
                .file_name()
                .ok_or(ArtifactError::InvalidPath)?
                .to_str()
                .ok_or(ArtifactError::InvalidPath)?;
            let (id, bytes) = self.pin.read(leaf)?;
            if id != identity(&self.file)? {
                return Err(ArtifactError::Verification);
            }
            if self
                .written_hash
                .as_ref()
                .is_none_or(|expected| *expected != crate::verification::hash(&bytes))
            {
                return Err(ArtifactError::Verification);
            }
            self.verified = true;
            Ok(bytes)
        }
        pub fn commit(
            mut self,
            leaf: &str,
            live: &dyn Fn() -> bool,
        ) -> Result<(FileIdentity, Zeroizing<Vec<u8>>), ArtifactError> {
            if !valid_leaf(leaf) {
                return Err(ArtifactError::InvalidPath);
            }
            if !self.verified {
                return Err(ArtifactError::Verification);
            }
            if !live() {
                return Err(ArtifactError::Stale);
            }
            let target = self.pin.path.join(leaf);
            let encoded = OsStr::new(leaf).encode_wide().collect::<Vec<_>>();
            // FILE_RENAME_INFO is variably sized and must be pointer-aligned.
            let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
            let size =
                (size_of::<FILE_RENAME_INFO>() + encoded.len() * 2).max(offset + encoded.len() * 2);
            let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
            let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
            unsafe {
                (*info).RootDirectory = self
                    .pin
                    ._ancestors
                    .last()
                    .ok_or(ArtifactError::RootChanged)?
                    .as_raw_handle();
                (*info).FileNameLength = (encoded.len() * 2) as u32;
                std::ptr::copy_nonoverlapping(
                    encoded.as_ptr(),
                    (*info).FileName.as_mut_ptr(),
                    encoded.len(),
                );
            }
            if !live() {
                let _ = set_info(
                    &self.file,
                    FileDispositionInfo,
                    &FILE_DISPOSITION_INFO { DeleteFile: true },
                );
                return Err(ArtifactError::Stale);
            }
            let mut status: IO_STATUS_BLOCK = unsafe { zeroed() };
            let result = unsafe {
                NtSetInformationFile(
                    self.file.as_raw_handle(),
                    &mut status,
                    info.cast(),
                    size as u32,
                    FileRenameInformation,
                )
            };
            if result != 0 {
                let error = if result == 0xC0000035u32 as i32 {
                    ArtifactError::Collision
                } else {
                    ArtifactError::Native(unsafe { RtlNtStatusToDosError(result) })
                };
                let _ = set_info(
                    &self.file,
                    FileDispositionInfo,
                    &FILE_DISPOSITION_INFO { DeleteFile: true },
                );
                return Err(error);
            }
            // Rename while delete-on-close is still armed: process death before
            // this point or before disarming cannot leave a plaintext staging
            // file. After disarming, a complete output may remain and the
            // ledger must reconcile it before any retry.
            set_info(
                &self.file,
                FileDispositionInfoEx,
                &FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_FLAG_ON_CLOSE,
                },
            )?;
            self.committed = true;
            self.path = target;
            let id = identity(&self.file)?;
            let read = self.readback()?;
            Ok((id, read))
        }
    }
    impl Drop for StagedFile {
        fn drop(&mut self) {
            if !self.committed {
                let _ = set_info(
                    &self.file,
                    FileDispositionInfo,
                    &FILE_DISPOSITION_INFO { DeleteFile: true },
                );
            }
        }
    }
}
#[cfg(windows)]
pub use windows::{OutputRoot, PinnedRoot, StagedFile};
