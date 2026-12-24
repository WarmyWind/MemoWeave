//! Bounded, disposable UIA reader. Core retains the window lease and authority.
use crate::{ScreenError, ScreenGate, Visibility, WindowSession, uia::VisibleTextSnapshot};
use memoweave_domain::{Epochs, Validate};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_REPLY: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowTextRequest {
    pub schema_version: u32,
    pub window: WindowSession,
    pub epochs: Epochs,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowTextReply {
    pub schema_version: u32,
    pub snapshot: VisibleTextSnapshot,
    pub epochs: Epochs,
}

struct OwnedHelper(Child);
impl Drop for OwnedHelper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct WindowTextClient {
    executable: PathBuf,
    timeout: Duration,
}
impl WindowTextClient {
    /// OPS must pin the packaged executable and its hash before supplying it.
    pub fn new(executable: PathBuf, timeout: Duration) -> Result<Self, ScreenError> {
        if !executable.is_absolute()
            || !executable.is_file()
            || timeout.is_zero()
            || timeout > Duration::from_secs(15)
        {
            return Err(ScreenError::Invalid);
        }
        Ok(Self {
            executable,
            timeout,
        })
    }

    fn live(
        window: &WindowSession,
        epochs: &Epochs,
        gate: &ScreenGate,
        cancel: &AtomicBool,
    ) -> Result<crate::PixelRect, ScreenError> {
        if cancel.load(Ordering::Acquire) || !gate(window, epochs) {
            return Err(ScreenError::Revoked);
        }
        let (state, viewport) = crate::native::visibility(window)?;
        if state != Visibility::Foreground {
            return Err(ScreenError::Unavailable(state));
        }
        viewport.ok_or(ScreenError::Invalid)
    }

    pub fn read(
        &self,
        window: &WindowSession,
        epochs: &Epochs,
        gate: ScreenGate,
        cancel: &AtomicBool,
    ) -> Result<VisibleTextSnapshot, ScreenError> {
        window.validate()?;
        epochs.validate().map_err(|_| ScreenError::Invalid)?;
        let before = Self::live(window, epochs, &gate, cancel)?;
        let mut command = Command::new(&self.executable);
        command
            .creation_flags(0x08000000)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ["SystemRoot", "WINDIR", "LOCALAPPDATA", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = OwnedHelper(command.spawn().map_err(|_| ScreenError::Platform)?);
        let request = WindowTextRequest {
            schema_version: 1,
            window: window.clone(),
            epochs: epochs.clone(),
        };
        let mut encoded = serde_json::to_vec(&request).map_err(|_| ScreenError::Invalid)?;
        encoded.push(b'\n');
        let mut input = child.0.stdin.take().ok_or(ScreenError::Platform)?;
        input
            .write_all(&encoded)
            .map_err(|_| ScreenError::Platform)?;
        drop(input);
        let output = child.0.stdout.take().ok_or(ScreenError::Platform)?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut bytes = Zeroizing::new(vec![]);
            let result = output
                .take(MAX_REPLY + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| ScreenError::Platform)
                .and_then(|_| {
                    if bytes.len() as u64 > MAX_REPLY {
                        return Err(ScreenError::Invalid);
                    }
                    serde_json::from_slice::<WindowTextReply>(&bytes)
                        .map_err(|_| ScreenError::Platform)
                });
            let _ = sender.send(result);
        });
        let started = Instant::now();
        let result = loop {
            match Self::live(window, epochs, &gate, cancel) {
                Ok(viewport) if viewport == before => (),
                Ok(_) => break Err(ScreenError::Revoked),
                Err(error) => break Err(error),
            }
            if started.elapsed() >= self.timeout {
                break Err(ScreenError::Timeout);
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(reply)) => {
                    let snapshot = reply.snapshot;
                    if reply.schema_version != 1
                        || reply.epochs != *epochs
                        || snapshot.window != *window
                        || snapshot.viewport != before
                        || snapshot.text.len() > 5000
                        || snapshot.elements_visited > 513
                        || snapshot.characters_examined > 5000
                        || snapshot.gaps.len() > 512
                        || snapshot.gaps.iter().any(|gap| gap.len() > 256)
                        || snapshot.text.iter().any(|text| {
                            !before.contains(&text.bounds)
                                || text.text.len() > 65536
                                || text.origin != crate::VisibleTextOrigin::UiaVisibleRange
                        })
                        || snapshot
                            .text
                            .iter()
                            .map(|text| text.text.len())
                            .sum::<usize>()
                            > 65536
                    {
                        break Err(ScreenError::Invalid);
                    }
                    break Self::live(window, epochs, &gate, cancel).and_then(|viewport| {
                        if viewport != before {
                            Err(ScreenError::Revoked)
                        } else {
                            Ok(snapshot)
                        }
                    });
                }
                Ok(Err(error)) => break Err(error),
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(ScreenError::Platform),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        };
        // Release the pipe and join its reader only after our helper has exited.
        // A timeout/cancel must not leave a detached COM call running locally.
        drop(child);
        let _ = reader.join();
        result
    }
}
