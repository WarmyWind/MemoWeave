//! Windows profile capacity checks for new persistent input.
use memoweave_desktop::{UiError, error};
use std::{
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    sync::Mutex,
};
use windows::{
    Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDiskFreeSpaceExW},
    core::PCWSTR,
};

pub(crate) const PROFILE_BUDGET_BYTES: u64 = 10_000_000_000;
// Keep working space for encrypted database pages, parsing and recovery.
const WORKSPACE_RESERVE_BYTES: u64 = 128 << 20;

#[derive(Debug)]
pub(crate) enum CapacityError {
    Unavailable,
    VolumeFull,
    BudgetReached,
}

impl CapacityError {
    pub(crate) fn import_error(self) -> UiError {
        let message = match self {
            Self::Unavailable => "暂无法核对本机资料库空间，请稍后重试。",
            Self::VolumeFull => "本机磁盘可用空间不足，暂不能导入。已有资料仍可查看。",
            Self::BudgetReached => "本机资料库已接近存储上限，暂不能导入。已有资料仍可查看。",
        };
        error(self.code(), message)
    }

    pub(crate) fn capture_error(self) -> UiError {
        let message = match self {
            Self::Unavailable => "暂无法核对本机资料库空间，采集暂不可用。",
            Self::VolumeFull => "本机磁盘可用空间不足，暂不能采集。已有资料仍可查看。",
            Self::BudgetReached => "本机资料库已接近存储上限，暂不能采集。已有资料仍可查看。",
        };
        error(self.code(), message)
    }

    fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "profile_capacity_unavailable",
            Self::VolumeFull => "profile_volume_full",
            Self::BudgetReached => "profile_budget_reached",
        }
    }

    pub(crate) fn blocked_capture(error: &UiError) -> bool {
        [Self::Unavailable, Self::VolumeFull, Self::BudgetReached]
            .iter()
            .any(|reason| error.code == reason.code())
    }
}

fn profile_bytes(directory: &Path) -> io::Result<u64> {
    let mut pending = vec![directory.to_path_buf()];
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(io::Error::other("unexpected profile reparse point"));
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if metadata.is_file() {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

pub(crate) struct StorageReservation<'a> {
    reserved: &'a Mutex<u64>,
    remaining: u64,
}

impl StorageReservation<'_> {
    pub(crate) fn release(&mut self, bytes: u64) {
        let released = self.remaining.min(bytes);
        if released > 0 && let Ok(mut reserved) = self.reserved.lock() {
            *reserved -= released;
            self.remaining -= released;
        }
    }
}

impl Drop for StorageReservation<'_> {
    fn drop(&mut self) {
        self.release(self.remaining);
    }
}

pub(crate) fn reserve<'a>(
    reservations: &'a Mutex<u64>,
    directory: &Path,
    payload_bytes: u64,
    budget_bytes: u64,
) -> Result<StorageReservation<'a>, CapacityError> {
    let mut reserved = reservations.lock().map_err(|_| CapacityError::Unavailable)?;
    let total = reserved.checked_add(payload_bytes).ok_or(CapacityError::BudgetReached)?;
    check(directory, total, budget_bytes)?;
    *reserved = total;
    Ok(StorageReservation { reserved: reservations, remaining: payload_bytes })
}

fn check(
    directory: &Path,
    payload_bytes: u64,
    budget_bytes: u64,
) -> Result<(), CapacityError> {
    let path = directory
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let mut free = 0u64;
    // LocalProfile supplies a canonical, local Windows directory.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None) }
        .map_err(|_| CapacityError::Unavailable)?;
    let required = payload_bytes.saturating_add(WORKSPACE_RESERVE_BYTES);
    if free < required {
        return Err(CapacityError::VolumeFull);
    }
    let used = profile_bytes(directory).map_err(|_| CapacityError::Unavailable)?;
    if used.saturating_add(required) > budget_bytes {
        return Err(CapacityError::BudgetReached);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_and_committed_bytes_share_one_budget() {
        let profile = tempfile::tempdir().unwrap();
        let reservations = Mutex::new(0);
        let kib = 1 << 10;
        let budget = WORKSPACE_RESERVE_BYTES + 16 * kib;
        let mut batch = reserve(&reservations, profile.path(), 12 * kib, budget).unwrap();
        assert!(matches!(reserve(&reservations, profile.path(), 5 * kib, budget), Err(CapacityError::BudgetReached)));
        fs::write(profile.path().join("committed"), vec![0; 8 * kib as usize]).unwrap();
        batch.release(8 * kib);
        assert!(matches!(reserve(&reservations, profile.path(), 5 * kib, budget), Err(CapacityError::BudgetReached)));
        drop(batch);
        let capture = reserve(&reservations, profile.path(), 8 * kib, budget).unwrap();
        assert!(matches!(reserve(&reservations, profile.path(), 1, budget), Err(CapacityError::BudgetReached)));
        drop(capture);
        assert_eq!(*reservations.lock().unwrap(), 0);
    }
}
