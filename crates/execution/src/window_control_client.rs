use super::*;
use memoweave_capture_screen_windows::{ScreenGate, Visibility, native::visibility};
use sha2::{Digest, Sha256};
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
const MAX_REPLY: u64 = 256 << 10;
const MAX_HELPER: u64 = 64 << 20;
struct OwnedHelper(Child);
impl Drop for OwnedHelper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[derive(Clone)]
pub struct WindowControlClient {
    executable: PathBuf,
    sha256: String,
    timeout: Duration,
}
fn executable_hash(path: &std::path::Path) -> Result<String, ControlError> {
    let file = std::fs::File::open(path).map_err(|_| ControlError::Unavailable)?;
    if file
        .metadata()
        .map_err(|_| ControlError::Unavailable)?
        .len()
        > MAX_HELPER
    {
        return Err(ControlError::Invalid);
    }
    let mut bytes = vec![];
    file.take(MAX_HELPER + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ControlError::Unavailable)?;
    if bytes.len() as u64 > MAX_HELPER || bytes.get(..2) != Some(b"MZ") {
        return Err(ControlError::Invalid);
    }
    Ok(format!("{:x}", Sha256::digest(bytes)))
}
impl WindowControlClient {
    pub fn new(executable: PathBuf, timeout: Duration) -> Result<Self, ControlError> {
        if !executable.is_absolute() || timeout.is_zero() || timeout > Duration::from_secs(10) {
            return Err(ControlError::Invalid);
        }
        Ok(Self {
            sha256: executable_hash(&executable)?,
            executable,
            timeout,
        })
    }
    fn live(
        request: &ControlRequest,
        gate: &ScreenGate,
        cancel: &AtomicBool,
        expected: Option<PixelRect>,
    ) -> Result<PixelRect, ControlError> {
        if cancel.load(Ordering::Acquire) {
            return Err(ControlError::Cancelled);
        }
        if !(gate)(&request.window, &request.epochs) {
            return Err(ControlError::Denied);
        }
        let (state, viewport) = visibility(&request.window).map_err(|_| ControlError::Denied)?;
        if state != Visibility::Foreground {
            return Err(ControlError::Denied);
        }
        let viewport = viewport.ok_or(ControlError::Denied)?;
        if expected.is_some_and(|old| old != viewport) {
            return Err(ControlError::Denied);
        }
        Ok(viewport)
    }
    pub fn execute(
        &self,
        request: &ControlRequest,
        gate: ScreenGate,
        cancel: &AtomicBool,
    ) -> Result<ControlReply, ControlError> {
        use memoweave_domain::Validate;
        if request.schema_version != 1
            || request.window.validate().is_err()
            || request.epochs.validate().is_err()
        {
            return Err(ControlError::Invalid);
        }
        let viewport = Self::live(request, &gate, cancel, None)?;
        let acting = matches!(request.operation, ControlOperation::Act { .. });
        if let ControlOperation::Act { target, action } = &request.operation {
            action.validate()?;
            if !target.validate(viewport) || !target.actions.iter().any(|a| a == action.name()) {
                return Err(ControlError::Invalid);
            }
        }
        let mut bytes =
            Zeroizing::new(serde_json::to_vec(request).map_err(|_| ControlError::Invalid)?);
        if bytes.len() > 65535 {
            return Err(ControlError::Invalid);
        }
        bytes.push(b'\n');
        if executable_hash(&self.executable)? != self.sha256 {
            return Err(ControlError::Unavailable);
        }
        Self::live(request, &gate, cancel, Some(viewport))?;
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
        let mut child = OwnedHelper(command.spawn().map_err(|_| ControlError::Unavailable)?);
        let mut input = child.0.stdin.take().ok_or(ControlError::Unavailable)?;
        let output = child.0.stdout.take().ok_or(ControlError::Unavailable)?;
        enum Message {
            Written(Result<(), ControlError>),
            Read(Result<ControlReply, ControlError>),
        }
        let (sender, receiver) = mpsc::sync_channel(2);
        let sent = sender.clone();
        let writer = std::thread::spawn(move || {
            let result = input
                .write_all(&bytes)
                .map_err(|_| ControlError::Unavailable);
            drop(input);
            let _ = sent.send(Message::Written(result));
        });
        let reader = std::thread::spawn(move || {
            let mut bytes = Zeroizing::new(vec![]);
            let result = output
                .take(MAX_REPLY + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| ControlError::Unavailable)
                .and_then(|_| {
                    if bytes.len() as u64 > MAX_REPLY {
                        return Err(ControlError::Invalid);
                    }
                    serde_json::from_slice(&bytes).map_err(|_| ControlError::Unavailable)
                });
            let _ = sender.send(Message::Read(result));
        });
        let started = Instant::now();
        let mut written = false;
        let mut reply = None;
        let result = loop {
            if let Err(error) = Self::live(request, &gate, cancel, Some(viewport)) {
                break Err(error);
            }
            if started.elapsed() >= self.timeout {
                break Err(ControlError::Timeout);
            }
            if written && let Some(result) = reply.take() {
                break result;
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Message::Written(Ok(()))) => written = true,
                Ok(Message::Written(Err(error))) => break Err(error),
                Ok(Message::Read(result)) => reply = Some(result),
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(ControlError::Unavailable),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        };
        drop(child);
        let _ = writer.join();
        let _ = reader.join();
        let result = result.and_then(|reply| {
            if reply.schema_version != 1
                || reply.window != request.window
                || reply.epochs != request.epochs
                || reply.viewport != viewport
            {
                return Err(ControlError::Invalid);
            }
            match (&request.operation, &reply.result) {
                (
                    ControlOperation::Inspect,
                    ControlResult::Controls {
                        controls,
                        gaps,
                        elements_visited,
                    },
                ) if controls.len() <= 128
                    && gaps.len() <= 512
                    && *elements_visited <= 513
                    && gaps.iter().all(|gap| gap.len() <= 128)
                    && controls.iter().all(|c| c.validate(viewport)) =>
                {}
                (
                    ControlOperation::Act { action, .. },
                    ControlResult::Dispatched {
                        action: actual,
                        independently_verified: false,
                        next_observation_required: true,
                    },
                ) if actual == action.name() => (),
                _ => return Err(ControlError::Invalid),
            }
            Self::live(request, &gate, cancel, Some(viewport))?;
            Ok(reply)
        });
        if acting {
            result.map_err(|_| ControlError::OutcomeUnknown)
        } else {
            result
        }
    }
}
