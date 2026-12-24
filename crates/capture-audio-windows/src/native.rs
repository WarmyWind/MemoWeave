//! WASAPI shared capture. Opens only explicit routes with a live permit, before and after every copy.
use crate::*;
use serde::Serialize;
use std::{
    mem::ManuallyDrop,
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, E_ACCESSDENIED, FILETIME, HANDLE},
        Media::{
            Audio::Endpoints::IAudioEndpointVolume, Audio::*,
            KernelStreaming::KSDATAFORMAT_SUBTYPE_PCM, Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        },
        System::{
            Com::{StructuredStorage::*, *},
            Threading::*,
            Variant::VT_BLOB,
        },
    },
    core::{HRESULT, Interface, PCWSTR, implement},
};
use zeroize::Zeroizing;
fn error(e: windows::core::Error) -> AudioError {
    match e.code() {
        E_ACCESSDENIED => AudioError::PermissionDenied,
        AUDCLNT_E_DEVICE_IN_USE => AudioError::DeviceBusy,
        AUDCLNT_E_DEVICE_INVALIDATED | AUDCLNT_E_RESOURCES_INVALIDATED => {
            AudioError::DeviceInvalidated
        }
        AUDCLNT_E_UNSUPPORTED_FORMAT => AudioError::UnsupportedFormat,
        _ => AudioError::Platform(e.code().0),
    }
}
pub struct ComApartment(std::marker::PhantomData<std::rc::Rc<()>>);
impl ComApartment {
    pub fn enter() -> Result<Self, AudioError> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(error)?;
        Ok(Self(std::marker::PhantomData))
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}
fn enumerator() -> Result<IMMDeviceEnumerator, AudioError> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map_err(error)
}
fn device(id: &str) -> Result<IMMDevice, AudioError> {
    let name = wide(id);
    unsafe { enumerator()?.GetDevice(PCWSTR(name.as_ptr())) }.map_err(|_| AudioError::MissingDevice)
}
fn created(process: HANDLE) -> Result<String, AudioError> {
    let mut a = FILETIME::default();
    let mut b = FILETIME::default();
    let mut c = FILETIME::default();
    let mut d = FILETIME::default();
    unsafe { GetProcessTimes(process, &mut a, &mut b, &mut c, &mut d) }.map_err(error)?;
    Ok(((u64::from(a.dwHighDateTime) << 32) | u64::from(a.dwLowDateTime)).to_string())
}
pub fn select_process(pid: u32) -> Result<AudioRoute, AudioError> {
    let _com = ComApartment::enter()?;
    let handle = Handle(
        unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
        }
        .map_err(error)?,
    );
    Ok(AudioRoute::ProcessTree {
        process_id: pid,
        process_created_100ns: created(handle.0)?,
    })
}
#[derive(serde::Serialize)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub capture: bool,
    pub default: bool,
}
#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioProcess {
    pub route: AudioRoute,
    pub label: String,
}
/// A refreshable snapshot of current render sessions, not a complete or live
/// subscription. The returned route still opens only its exact PID lifetime.
pub fn audio_processes() -> Result<Vec<AudioProcess>, AudioError> {
    let _com = ComApartment::enter()?;
    let devices =
        unsafe { enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.map_err(error)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut output = vec![];
    for i in 0..unsafe { devices.GetCount() }.map_err(error)? {
        let endpoint = unsafe { devices.Item(i) }.map_err(error)?;
        let Ok(manager) = (unsafe { endpoint.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
        else {
            continue;
        };
        let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
            continue;
        };
        let count = unsafe { sessions.GetCount() }.map_err(error)?;
        if !(0..=4096).contains(&count) {
            return Err(AudioError::Invalid);
        }
        for ordinal in 0..count {
            let Ok(session) = (unsafe { sessions.GetSession(ordinal) }) else {
                continue;
            };
            let Ok(session) = session.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = (unsafe { session.GetProcessId() }) else {
                continue;
            };
            if pid == 0 || !seen.insert(pid) || output.len() >= 128 {
                continue;
            }
            let Ok(route) = select_process(pid) else {
                continue;
            };
            let label = (|| {
                let process = Handle(
                    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
                        .map_err(error)?,
                );
                let mut path = [0u16; 32768];
                let mut length = path.len() as u32;
                unsafe {
                    QueryFullProcessImageNameW(
                        process.0,
                        PROCESS_NAME_WIN32,
                        windows::core::PWSTR(path.as_mut_ptr()),
                        &mut length,
                    )
                }
                .map_err(error)?;
                let path = String::from_utf16_lossy(&path[..length as usize]);
                Ok::<_, AudioError>(
                    path.rsplit(['\\', '/'])
                        .next()
                        .unwrap_or("应用音频")
                        .to_owned(),
                )
            })()
            .unwrap_or_else(|_| format!("应用音频 · 进程 {pid}"));
            output.push(AudioProcess { route, label });
        }
    }
    Ok(output)
}
pub fn endpoints() -> Result<Vec<AudioEndpoint>, AudioError> {
    let _com = ComApartment::enter()?;
    let enumerator = enumerator()?;
    let mut output = Vec::new();
    for (flow, capture) in [(eCapture, true), (eRender, false)] {
        let default = unsafe { enumerator.GetDefaultAudioEndpoint(flow, eMultimedia) }
            .ok()
            .and_then(|d| id(&d).ok());
        let items =
            unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }.map_err(error)?;
        for i in 0..unsafe { items.GetCount() }.map_err(error)? {
            let endpoint = unsafe { items.Item(i) }.map_err(error)?;
            let id = id(&endpoint)?;
            let name = (|| {
                let properties = unsafe { endpoint.OpenPropertyStore(STGM_READ) }.map_err(error)?;
                let mut value = unsafe {
                    properties.GetValue(
                        &windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
                    )
                }
                .map_err(error)?;
                let mut text = [0u16; 512];
                let result = unsafe { PropVariantToString(&value, &mut text) }.map_err(error);
                let _ = unsafe { PropVariantClear(&mut value) };
                result?;
                Ok::<_, AudioError>(String::from_utf16_lossy(
                    &text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())],
                ))
            })()
            .unwrap_or_else(|_| "音频设备".into());
            output.push(AudioEndpoint {
                default: Some(&id) == default.as_ref(),
                id,
                name,
                capture,
            })
        }
    }
    Ok(output)
}
/// Returns true iff Windows currently reports at least one active audio render (playback) endpoint.
/// Speaker-less machines return false so meeting dual-track can degrade gracefully without stalling.
pub fn has_active_render_endpoint() -> bool {
    let Ok(_com) = ComApartment::enter() else {
        return false;
    };
    let Ok(enumr) = enumerator() else {
        return false;
    };
    let Ok(devices) = (unsafe { enumr.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }) else {
        return false;
    };
    unsafe { devices.GetCount() }.map_or(false, |count| count > 0)
}
fn id(endpoint: &IMMDevice) -> Result<String, AudioError> {
    let raw = unsafe { endpoint.GetId() }.map_err(error)?;
    let text = unsafe { raw.to_string() }.map_err(|_| AudioError::Invalid);
    unsafe { CoTaskMemFree(Some(raw.as_ptr().cast())) };
    text
}
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Completion {
    ready: Arc<(Mutex<bool>, Condvar)>,
    _activation: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
}
impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
    fn ActivateCompleted(
        &self,
        _operation: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        if let Ok(mut ready) = self.ready.0.lock() {
            *ready = true;
            self.ready.1.notify_all();
        }
        Ok(())
    }
}
fn process_client(pid: u32) -> Result<IAudioClient, AudioError> {
    let activation = Arc::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    });
    // Borrowed blob: PROPVARIANT's Rust Drop must not CoTaskMemFree the Arc allocation.
    // The callback owns another Arc until activation completes, including the timeout path.
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: Arc::as_ptr(&activation).cast_mut().cast(),
                    },
                },
                ..Default::default()
            }),
        },
    });
    let ready = Arc::new((Mutex::new(false), Condvar::new()));
    let handler: IActivateAudioInterfaceCompletionHandler = Completion {
        ready: ready.clone(),
        _activation: activation,
    }
    .into();
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &handler,
        )
    }
    .map_err(error)?;
    let (guard, timed) = ready
        .1
        .wait_timeout_while(
            ready.0.lock().map_err(|_| AudioError::Invalid)?,
            Duration::from_secs(5),
            |ready| !*ready,
        )
        .map_err(|_| AudioError::Invalid)?;
    if timed.timed_out() || !*guard {
        return Err(AudioError::ActivationTimeout);
    }
    let mut result = HRESULT(0);
    let mut unknown = None;
    unsafe { operation.GetActivateResult(&mut result, &mut unknown) }.map_err(error)?;
    result.ok().map_err(error)?;
    unknown.ok_or(AudioError::Invalid)?.cast().map_err(error)
}
pub struct NativeAudioStream {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    route: AudioRoute,
    gate: CaptureGate,
    format: OriginalAudioFormat,
    block_align: usize,
    process: Option<Handle>,
    event: Handle,
    started: bool,
    _com: ComApartment,
}

/// Acknowledgement from the native owner after closing its WASAPI interfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeStop {
    Stopped,
    StreamInvalidated,
    Unconfirmed,
}

impl NativeStop {
    pub fn confirmed(self) -> bool {
        self != Self::Unconfirmed
    }

    fn from_failure(code: HRESULT) -> Self {
        match code {
            AUDCLNT_E_DEVICE_INVALIDATED
            | AUDCLNT_E_RESOURCES_INVALIDATED
            | AUDCLNT_E_SERVICE_NOT_RUNNING => Self::StreamInvalidated,
            _ => Self::Unconfirmed,
        }
    }
}

impl NativeAudioStream {
    pub fn open(route: AudioRoute, gate: CaptureGate) -> Result<Self, AudioError> {
        let mut stream = Self::initialize(route, gate)?;
        stream.start()?;
        stream.check()?;
        Ok(stream)
    }

    pub(crate) fn initialize(route: AudioRoute, gate: CaptureGate) -> Result<Self, AudioError> {
        route.validate()?;
        if !gate(&route) {
            return Err(AudioError::Denied);
        }
        let com = ComApartment::enter()?;
        let mut process = None;
        let client: IAudioClient = match &route {
            AudioRoute::Microphone { endpoint_id } | AudioRoute::SystemMix { endpoint_id } => {
                unsafe { device(endpoint_id)?.Activate(CLSCTX_ALL, None) }.map_err(error)?
            }
            AudioRoute::ProcessTree {
                process_id,
                process_created_100ns,
            } => {
                let handle = Handle(
                    unsafe {
                        OpenProcess(
                            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                            false,
                            *process_id,
                        )
                    }
                    .map_err(|_| AudioError::ProcessEnded)?,
                );
                if created(handle.0)? != *process_created_100ns {
                    return Err(AudioError::ProcessEnded);
                }
                process = Some(handle);
                process_client(*process_id)?
            }
        };
        // Fixed process-loopback format is the official sample's PCM contract; endpoint streams retain their native mix format.
        let process_format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: 44100,
            nAvgBytesPerSec: 176400,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let allocated = if process.is_some() {
            None
        } else {
            Some(unsafe { client.GetMixFormat() }.map_err(error)?)
        };
        let format_ptr = allocated.unwrap_or(&process_format as *const _ as *mut WAVEFORMATEX);
        let format_result = (|| {
            let f = unsafe { std::ptr::read_unaligned(format_ptr) };
            let floating = if f.wFormatTag == 3 {
                true
            } else if f.wFormatTag == 1 {
                false
            } else if f.wFormatTag == 65534 && f.cbSize >= 22 {
                let ext =
                    unsafe { std::ptr::read_unaligned(format_ptr.cast::<WAVEFORMATEXTENSIBLE>()) };
                let subformat = ext.SubFormat;
                if subformat == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                    true
                } else if subformat == KSDATAFORMAT_SUBTYPE_PCM {
                    false
                } else {
                    return Err(AudioError::UnsupportedFormat);
                }
            } else {
                return Err(AudioError::UnsupportedFormat);
            };
            if !(8000..=192000).contains(&{ f.nSamplesPerSec })
                || !(1..=32).contains(&{ f.nChannels })
                || !matches!(f.wBitsPerSample, 16 | 24 | 32)
                || floating && f.wBitsPerSample != 32
                || f.nBlockAlign as usize != f.nChannels as usize * (f.wBitsPerSample as usize / 8)
            {
                return Err(AudioError::UnsupportedFormat);
            }
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | if matches!(route, AudioRoute::Microphone { .. }) {
                    0
                } else {
                    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                };
            unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, format_ptr, None) }
                .map_err(error)?;
            Ok((
                OriginalAudioFormat {
                    sample_rate: f.nSamplesPerSec,
                    channels: f.nChannels,
                    bits_per_sample: f.wBitsPerSample,
                    floating_point: floating,
                },
                f.nBlockAlign as usize,
            ))
        })();
        if let Some(ptr) = allocated {
            unsafe { CoTaskMemFree(Some(ptr.cast())) }
        }
        let (format, block_align) = format_result?;
        let event = Handle(unsafe { CreateEventW(None, false, false, None) }.map_err(error)?);
        unsafe { client.SetEventHandle(event.0) }.map_err(error)?;
        let capture = unsafe { client.GetService::<IAudioCaptureClient>() }.map_err(error)?;
        Ok(Self {
            capture,
            client,
            route,
            gate,
            format,
            block_align,
            process,
            event,
            started: false,
            _com: com,
        })
    }

    pub(crate) fn start(&mut self) -> Result<(), AudioError> {
        self.check()?;
        unsafe { self.client.Start() }.map_err(error)?;
        self.started = true;
        Ok(())
    }
    fn check(&self) -> Result<(), AudioError> {
        if !(self.gate)(&self.route) {
            return Err(AudioError::Denied);
        }
        if let Some(process) = &self.process
            && unsafe { WaitForSingleObject(process.0, 0) }
                == windows::Win32::Foundation::WAIT_OBJECT_0
        {
            return Err(AudioError::ProcessEnded);
        }
        Ok(())
    }
    pub fn format(&self) -> &OriginalAudioFormat {
        &self.format
    }
    pub fn wait(&self, milliseconds: u32) {
        unsafe { WaitForSingleObject(self.event.0, milliseconds.min(100)) };
    }
    pub fn read_packet(&self) -> Result<Option<AudioPacket>, AudioError> {
        self.check()?;
        let available = unsafe { self.capture.GetNextPacketSize() }.map_err(error)?;
        if available == 0 {
            return Ok(None);
        }
        let mut raw = std::ptr::null_mut();
        let mut frames = 0;
        let mut flags = 0;
        let mut position = 0;
        let mut qpc = 0;
        unsafe {
            self.capture.GetBuffer(
                &mut raw,
                &mut frames,
                &mut flags,
                Some(&mut position),
                Some(&mut qpc),
            )
        }
        .map_err(error)?;
        let copied = (|| {
            self.check()?;
            if frames > self.format.sample_rate {
                return Err(AudioError::Invalid);
            }
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let count = frames as usize * self.format.channels as usize;
            let mut samples = Zeroizing::new(Vec::with_capacity(count));
            let mut clipped = 0;
            if silent {
                samples.resize(count, 0.0)
            } else {
                if raw.is_null() {
                    return Err(AudioError::Invalid);
                }
                let bytes =
                    unsafe { std::slice::from_raw_parts(raw, frames as usize * self.block_align) };
                for chunk in bytes.chunks_exact(self.format.bits_per_sample as usize / 8) {
                    let sample = if self.format.floating_point {
                        f32::from_le_bytes(chunk.try_into().unwrap())
                    } else {
                        match self.format.bits_per_sample {
                            16 => i16::from_le_bytes(chunk.try_into().unwrap()) as f32 / 32768.0,
                            24 => {
                                (i32::from_le_bytes([0, chunk[0], chunk[1], chunk[2]]) >> 8) as f32
                                    / 8388608.0
                            }
                            32 => {
                                i32::from_le_bytes(chunk.try_into().unwrap()) as f32 / 2147483648.0
                            }
                            _ => return Err(AudioError::UnsupportedFormat),
                        }
                    };
                    if !sample.is_finite() {
                        return Err(AudioError::Invalid);
                    }
                    if sample.abs() >= 0.9999 {
                        clipped += 1
                    }
                    samples.push(sample);
                }
            }
            Ok(AudioPacket {
                format: self.format.clone(),
                samples,
                frames,
                device_position: position,
                qpc_100ns: (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0)
                    .then_some(qpc),
                discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
                silent,
                clipped_samples: clipped,
            })
        })();
        unsafe { self.capture.ReleaseBuffer(frames) }.map_err(error)?;
        self.check()?;
        copied.map(Some)
    }
    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.stop_native().map_err(error)
    }

    fn stop_native(&mut self) -> windows::core::Result<()> {
        if self.started {
            unsafe { self.client.Stop() }?;
            self.started = false;
        }
        Ok(())
    }

    pub(crate) fn close(mut self) -> NativeStop {
        let result = match self.stop_native() {
            Ok(()) => NativeStop::Stopped,
            Err(error) => NativeStop::from_failure(error.code()),
        };
        if result == NativeStop::StreamInvalidated {
            self.started = false;
        }
        // Invalidation is a terminal receipt only after the owner has released
        // both IAudioClient and IAudioCaptureClient.
        drop(self);
        result
    }
}
impl Drop for NativeAudioStream {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
/// Test/control utility scoped to one explicitly selected endpoint; no default-device or volume change.
pub struct EndpointMuteGuard {
    volume: IAudioEndpointVolume,
    previous: bool,
    _com: ComApartment,
}
impl EndpointMuteGuard {
    pub fn muted(endpoint: &str) -> Result<Self, AudioError> {
        let com = ComApartment::enter()?;
        let volume: IAudioEndpointVolume =
            unsafe { device(endpoint)?.Activate(CLSCTX_ALL, None) }.map_err(error)?;
        let previous = unsafe { volume.GetMute() }.map_err(error)?.as_bool();
        unsafe { volume.SetMute(true, std::ptr::null()) }.map_err(error)?;
        Ok(Self {
            volume,
            previous,
            _com: com,
        })
    }
}
impl Drop for EndpointMuteGuard {
    fn drop(&mut self) {
        let _ = unsafe { self.volume.SetMute(self.previous, std::ptr::null()) };
    }
}

#[cfg(test)]
mod hresult_tests {
    use super::*;
    #[test]
    fn platform_error_classification_preserves_busy_permission_and_invalidated() {
        // SDK HRESULT mapping, not a claim that the global OS privacy switch was changed.
        assert!(matches!(
            error(windows::core::Error::from_hresult(E_ACCESSDENIED)),
            AudioError::PermissionDenied
        ));
        assert!(matches!(
            error(windows::core::Error::from_hresult(AUDCLNT_E_DEVICE_IN_USE)),
            AudioError::DeviceBusy
        ));
        assert!(matches!(
            error(windows::core::Error::from_hresult(
                AUDCLNT_E_DEVICE_INVALIDATED
            )),
            AudioError::DeviceInvalidated
        ));
    }

    #[test]
    fn only_terminal_stop_failures_confirm_invalidation() {
        for code in [
            AUDCLNT_E_DEVICE_INVALIDATED,
            AUDCLNT_E_RESOURCES_INVALIDATED,
            AUDCLNT_E_SERVICE_NOT_RUNNING,
        ] {
            assert_eq!(
                NativeStop::from_failure(code),
                NativeStop::StreamInvalidated
            );
        }
        for code in [E_ACCESSDENIED, AUDCLNT_E_DEVICE_IN_USE] {
            assert!(!NativeStop::from_failure(code).confirmed());
        }
    }
}
