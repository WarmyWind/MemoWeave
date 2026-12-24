//! Run only in the disposable native capture helper, not the Core process.
use crate::native::{check_identity, visibility};
use crate::*;
use memoweave_domain::Epochs;
use std::sync::{atomic::Ordering, mpsc};
use std::time::Duration;
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
    window::Window,
};
use zeroize::Zeroizing;
pub type BeforeCopyHook = std::sync::Arc<dyn Fn() -> bool + Send + Sync>;

pub struct CapturedFrame {
    pub window: WindowSession,
    pub viewport: PixelRect,
    pub width: u32,
    pub height: u32,
    pub png: Zeroizing<Vec<u8>>,
    pub frame_time_100ns: i64,
}
struct Flags {
    window: WindowSession,
    epochs: Epochs,
    gate: ScreenGate,
    output: mpsc::SyncSender<Result<CapturedFrame, ScreenError>>,
    before_copy: Option<BeforeCopyHook>,
}
struct Capture {
    flags: Flags,
    sent: bool,
}
impl GraphicsCaptureApiHandler for Capture {
    type Flags = Flags;
    type Error = ScreenError;
    fn new(context: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self {
            flags: context.flags,
            sent: false,
        })
    }
    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        if self.sent {
            control.stop();
            return Ok(());
        }
        let result = (|| {
            if !(self.flags.gate)(&self.flags.window, &self.flags.epochs) {
                return Err(ScreenError::Revoked);
            }
            let (state, viewport) = visibility(&self.flags.window)?;
            if state != Visibility::Foreground {
                return Err(ScreenError::Unavailable(state));
            }
            let viewport = viewport.ok_or(ScreenError::Invalid)?;
            let width = frame.width();
            let height = frame.height();
            if width == 0
                || height == 0
                || u64::from(width) * u64::from(height) > 16_000_000
                || width != viewport.width
                || height != viewport.height
            {
                return Err(ScreenError::Unavailable(Visibility::Unknown));
            }
            let frame_time_100ns = frame
                .timestamp()
                .map_err(|_| ScreenError::Platform)?
                .Duration;
            if self.flags.before_copy.as_ref().is_some_and(|hook| !hook()) {
                return Err(ScreenError::Revoked);
            }
            if !(self.flags.gate)(&self.flags.window, &self.flags.epochs)
                || visibility(&self.flags.window)? != (Visibility::Foreground, Some(viewport))
            {
                return Err(ScreenError::Revoked);
            }
            let buffer = frame.buffer().map_err(|_| ScreenError::Platform)?;
            let mut scratch = vec![];
            let raw = buffer.as_nopadding_buffer(&mut scratch);
            if raw.len() != width as usize * height as usize * 4 || raw.iter().all(|x| *x == 0) {
                return Err(ScreenError::Unavailable(Visibility::Unknown));
            }
            let mut rgba = Zeroizing::new(raw.to_vec());
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2)
            }
            let mut bytes = Zeroizing::new(vec![]);
            {
                let mut encoder = png::Encoder::new(&mut *bytes, width, height);
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                encoder.set_compression(png::Compression::Fast);
                let mut writer = encoder.write_header().map_err(|_| ScreenError::Platform)?;
                writer
                    .write_image_data(&rgba)
                    .map_err(|_| ScreenError::Platform)?;
            }
            if bytes.len() > 6 << 20 {
                return Err(ScreenError::Unavailable(Visibility::Unknown));
            }
            check_identity(&self.flags.window)?;
            let after = visibility(&self.flags.window)?;
            if after.0 != Visibility::Foreground
                || after.1 != Some(viewport)
                || !(self.flags.gate)(&self.flags.window, &self.flags.epochs)
            {
                return Err(ScreenError::Revoked);
            }
            Ok(CapturedFrame {
                window: self.flags.window.clone(),
                viewport,
                width,
                height,
                png: bytes,
                frame_time_100ns,
            })
        })();
        self.sent = true;
        let _ = self.flags.output.try_send(result);
        control.stop();
        Ok(())
    }
    fn on_closed(&mut self) -> Result<(), Self::Error> {
        if !self.sent {
            self.sent = true;
            let _ = self
                .flags
                .output
                .try_send(Err(ScreenError::Unavailable(Visibility::Closed)));
        }
        Ok(())
    }
}
/// The parent owns a watchdog and kills the helper on cancellation/timeout. The
/// capture thread cleanup is detached here because a stalled D3D driver must not
/// hold up the parent's C0 path or its event loop.
pub fn capture_in_helper(
    window: WindowSession,
    epochs: Epochs,
    gate: ScreenGate,
    timeout: Duration,
) -> Result<CapturedFrame, ScreenError> {
    capture_in_helper_checked(window, epochs, gate, timeout, None)
}
pub fn capture_in_helper_checked(
    window: WindowSession,
    epochs: Epochs,
    gate: ScreenGate,
    timeout: Duration,
    before_copy: Option<BeforeCopyHook>,
) -> Result<CapturedFrame, ScreenError> {
    window.validate()?;
    if !(gate)(&window, &epochs) {
        return Err(ScreenError::Revoked);
    }
    let state = visibility(&window)?.0;
    if state != Visibility::Foreground {
        return Err(ScreenError::Unavailable(state));
    }
    let target = Window::from_raw_hwnd(window.hwnd as usize as *mut std::ffi::c_void);
    let (sender, receiver) = mpsc::sync_channel(1);
    let flags = Flags {
        window,
        epochs,
        gate,
        output: sender,
        before_copy,
    };
    let settings = Settings::new(
        target,
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Exclude,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        flags,
    );
    let control = Capture::start_free_threaded(settings).map_err(|_| ScreenError::Platform)?;
    let output = receiver
        .recv_timeout(timeout)
        .map_err(|_| ScreenError::Timeout);
    control.halt_handle().store(true, Ordering::Release);
    std::thread::spawn(move || {
        let _ = control.stop();
    });
    output?
}
