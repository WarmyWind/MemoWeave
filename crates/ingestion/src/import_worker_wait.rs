//! A trusted broker duplicates its owned process handle into this Core.
//! This wait-only, non-inheritable handle is never reconstructed from a PID.
use super::*;
#[cfg(windows)]
pub(super) struct WorkerWait(isize);
#[cfg(not(windows))]
pub(super) struct WorkerWait;
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn GetHandleInformation(handle: isize, flags: *mut u32) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}
impl WorkerWait {
    pub(super) fn from_trusted_host(message: &Value) -> Result<Self, ImportError> {
        #[cfg(windows)]
        {
            let handle = message["wait_handle"]
                .as_str()
                .and_then(|s| s.parse::<isize>().ok())
                .filter(|h| *h > 0)
                .ok_or(ImportError::NotReady)?;
            let owned = Self(handle);
            let mut flags = 0;
            if unsafe { GetHandleInformation(handle, &mut flags) } == 0 || flags & 1 != 0 {
                return Err(ImportError::NotReady);
            }
            Ok(owned)
        }
        #[cfg(not(windows))]
        {
            let _ = message;
            Err(ImportError::NotReady)
        }
    }
    pub(super) fn join(&self) -> Result<(), ImportError> {
        #[cfg(windows)]
        {
            if unsafe { WaitForSingleObject(self.0, u32::MAX) } != 0 {
                return Err(ImportError::NotReady);
            }
        }
        Ok(())
    }
}
#[cfg(windows)]
impl Drop for WorkerWait {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
