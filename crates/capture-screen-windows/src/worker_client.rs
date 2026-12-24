//! Disposable capture helper: parent policy checks, bounded bytes, C0 process kill.
use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::Epochs;
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
pub struct CaptureRequest {
    pub schema_version: u32,
    pub window: WindowSession,
    pub epochs: Epochs,
}
#[derive(Serialize, Deserialize)]
pub struct CaptureReply {
    pub window: WindowSession,
    pub viewport: PixelRect,
    pub width: u32,
    pub height: u32,
    pub frame_time_100ns: String,
    pub png_base64: String,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CaptureMessage {
    FrameReady {
        window: WindowSession,
        epochs: Epochs,
    },
    Frame {
        reply: CaptureReply,
        epochs: Epochs,
    },
}
pub struct WindowImage {
    pub window: WindowSession,
    pub viewport: PixelRect,
    pub width: u32,
    pub height: u32,
    pub frame_time_100ns: i64,
    pub png: Zeroizing<Vec<u8>>,
}
struct KillChild(Child);
impl Drop for KillChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct CaptureWorkerClient {
    executable: PathBuf,
    timeout: Duration,
}
impl CaptureWorkerClient {
    pub fn new(executable: PathBuf, timeout: Duration) -> Result<Self, ScreenError> {
        if !executable.is_file() || timeout.is_zero() || timeout > Duration::from_secs(15) {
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
    ) -> Result<(), ScreenError> {
        if cancel.load(Ordering::Acquire) || !(gate)(window, epochs) {
            return Err(ScreenError::Revoked);
        }
        let state = crate::native::visibility(window)?.0;
        if state != Visibility::Foreground {
            return Err(ScreenError::Unavailable(state));
        }
        Ok(())
    }
    pub fn capture(
        &self,
        window: &WindowSession,
        epochs: &Epochs,
        gate: ScreenGate,
        cancel: &AtomicBool,
    ) -> Result<WindowImage, ScreenError> {
        self.capture_with_ready(window, epochs, gate, cancel, None)
    }
    pub fn capture_with_ready(
        &self,
        window: &WindowSession,
        epochs: &Epochs,
        gate: ScreenGate,
        cancel: &AtomicBool,
        mut on_ready: Option<Box<dyn FnOnce()>>,
    ) -> Result<WindowImage, ScreenError> {
        Self::live(window, epochs, &gate, cancel)?;
        use std::os::windows::process::CommandExt;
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
        let mut child = KillChild(command.spawn().map_err(|_| ScreenError::Platform)?);
        let request = CaptureRequest {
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
        let stdout = child.0.stdout.take().ok_or(ScreenError::Platform)?;
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            for _ in 0..2 {
                let mut bytes = Zeroizing::new(vec![]);
                let result = reader
                    .by_ref()
                    .take(10 * 1024 * 1024 + 1)
                    .read_until(b'\n', &mut bytes);
                let value = match result {
                    Ok(n) if n > 0 && n <= 10 * 1024 * 1024 => {
                        serde_json::from_slice::<CaptureMessage>(&bytes)
                            .map_err(|_| ScreenError::Platform)
                    }
                    _ => Err(ScreenError::Platform),
                };
                let failed = value.is_err();
                if sender.send(value).is_err() || failed {
                    break;
                }
            }
        });
        let started = Instant::now();
        let mut copy_permitted = false;
        loop {
            Self::live(window, epochs, &gate, cancel)?;
            if started.elapsed() > self.timeout {
                return Err(ScreenError::Timeout);
            }
            match receiver.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(CaptureMessage::FrameReady {
                    window: target,
                    epochs: scope,
                })) => {
                    if target != *window || scope != *epochs || copy_permitted {
                        return Err(ScreenError::Invalid);
                    }
                    if let Some(hook) = on_ready.take() {
                        hook();
                    }
                    Self::live(window, epochs, &gate, cancel)?;
                    input
                        .write_all(b"copy\n")
                        .and_then(|()| input.flush())
                        .map_err(|_| ScreenError::Platform)?;
                    copy_permitted = true;
                }
                Ok(Ok(CaptureMessage::Frame {
                    reply: mut value,
                    epochs: scope,
                })) => {
                    Self::live(window, epochs, &gate, cancel)?;
                    if !copy_permitted
                        || scope != *epochs
                        || value.window != *window
                        || value.width != value.viewport.width
                        || value.height != value.viewport.height
                        || !value.viewport.valid()
                        || u64::from(value.width) * u64::from(value.height) > 16_000_000
                    {
                        return Err(ScreenError::Invalid);
                    }
                    let png = Zeroizing::new(
                        STANDARD
                            .decode(&value.png_base64)
                            .map_err(|_| ScreenError::Invalid)?,
                    );
                    use zeroize::Zeroize;
                    value.png_base64.zeroize();
                    if png.len() > 6 << 20 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Err(ScreenError::Invalid);
                    }
                    Self::live(window, epochs, &gate, cancel)?;
                    return Ok(WindowImage {
                        window: value.window,
                        viewport: value.viewport,
                        width: value.width,
                        height: value.height,
                        frame_time_100ns: value
                            .frame_time_100ns
                            .parse()
                            .map_err(|_| ScreenError::Invalid)?,
                        png,
                    });
                }
                Ok(Err(error)) => return Err(error),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ScreenError::Platform),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }
}
