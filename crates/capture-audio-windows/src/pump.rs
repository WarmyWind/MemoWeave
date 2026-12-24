//! The caller owns a bounded sink worker separately: stopping WASAPI never waits for SQL/model work.
use crate::ingest::ClockAnchor;
use crate::{buffer::*, native::*, *};
use memoweave_domain::{BootId, DeviceId, TimeMark};
use serde::Serialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

/// Optional live audio level meter callback invoked at ~12 Hz (`rms`, `clipping`) while capture is active.
pub type LevelCallback = Arc<dyn Fn(f32, bool) + Send + Sync>;

pub fn clock_anchor(
    device_id: DeviceId,
    boot_id: BootId,
    timezone: String,
) -> Result<ClockAnchor, AudioError> {
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let mut before = 0i64;
    let mut after = 0i64;
    let mut frequency = 0i64;
    unsafe {
        QueryPerformanceFrequency(&mut frequency).map_err(|_| AudioError::Invalid)?;
        QueryPerformanceCounter(&mut before).map_err(|_| AudioError::Invalid)?;
    }
    let utc = chrono::Utc::now();
    unsafe {
        QueryPerformanceCounter(&mut after).map_err(|_| AudioError::Invalid)?;
    }
    if frequency <= 0 || before < 0 || after < before {
        return Err(AudioError::Invalid);
    }
    let midpoint = (i128::from(before) + i128::from(after)) / 2;
    let qpc = u64::try_from(midpoint * 10_000_000 / i128::from(frequency))
        .map_err(|_| AudioError::Invalid)?;
    let at = TimeMark {
        utc,
        original_timezone: timezone,
        uncertainty_ms: 1 + ((after - before) as u64 * 1000 / frequency as u64),
    };
    memoweave_domain::Validate::validate(&at).map_err(|_| AudioError::Invalid)?;
    Ok(ClockAnchor {
        qpc_100ns: qpc,
        at,
        elapsed_ms: qpc / 10_000,
        device_id,
        boot_id,
    })
}

#[derive(Debug, Serialize)]
pub struct PumpReport {
    pub wall_ms: u64,
    pub packets: u64,
    pub frames: u64,
    pub submitted_blocks: u64,
    pub last_captured_sequence: u64,
    pub last_submitted_sequence: u64,
    pub captured_end_frame: Option<u64>,
    pub capture_stopped_at: chrono::DateTime<chrono::Utc>,
    pub capture_started_at: chrono::DateTime<chrono::Utc>,
    pub gaps: Vec<CaptureGap>,
    pub gap_metadata_overflow: bool,
    pub budget: BufferUsage,
    pub stop_reason: PumpStop,
    pub native_stop_succeeded: bool,
    pub native_stop: NativeStop,
}
#[derive(Debug, Serialize)]
pub enum PumpStop {
    Requested,
    Duration,
    SinkClosed,
    SourceDenied,
    DeviceFailed,
    StreamInvalidated,
    SourceEnded,
}

pub(crate) fn should_flush_tail_on_stop(reason: &PumpStop) -> bool {
    matches!(reason, PumpStop::Duration | PumpStop::Requested)
}

#[derive(Default)]
pub struct PumpMonitor {
    opened_at: std::sync::Mutex<Option<Instant>>,
    pub opened: AtomicBool,
    pub native_active: AtomicBool,
    pub frames: std::sync::atomic::AtomicU64,
    pub silent_frames: std::sync::atomic::AtomicU64,
    pub last_packet_silent: AtomicBool,
    last_packet_ms: std::sync::atomic::AtomicU64,
}
impl PumpMonitor {
    /// None before native open. Silence advances the same heartbeat as speech.
    pub fn packet_age(&self) -> Option<Duration> {
        let opened = *self.opened_at.lock().unwrap_or_else(|e| e.into_inner());
        opened.map(|at| {
            at.elapsed().saturating_sub(Duration::from_millis(
                self.last_packet_ms.load(Ordering::Acquire),
            ))
        })
    }
}

pub fn run_capture(
    route: AudioRoute,
    gate: CaptureGate,
    stop: &AtomicBool,
    duration: Duration,
    output: SyncSender<RawAudioBlock>,
) -> Result<PumpReport, AudioError> {
    run_monitored_capture(route, gate, stop, duration, output, &PumpMonitor::default())
}
pub fn run_monitored_capture(
    route: AudioRoute,
    gate: CaptureGate,
    stop: &AtomicBool,
    duration: Duration,
    output: SyncSender<RawAudioBlock>,
    monitor: &PumpMonitor,
) -> Result<PumpReport, AudioError> {
    run_monitored_capture_with_mode(route, gate, stop, duration, output, monitor, false)
}
pub fn run_monitored_capture_with_mode(
    route: AudioRoute,
    gate: CaptureGate,
    stop: &AtomicBool,
    duration: Duration,
    output: SyncSender<RawAudioBlock>,
    monitor: &PumpMonitor,
    proactive_vad: bool,
) -> Result<PumpReport, AudioError> {
    run_monitored_capture_with_level(
        route,
        gate,
        stop,
        duration,
        output,
        monitor,
        proactive_vad,
        None,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn run_monitored_capture_with_level(
    route: AudioRoute,
    gate: CaptureGate,
    stop: &AtomicBool,
    duration: Duration,
    output: SyncSender<RawAudioBlock>,
    monitor: &PumpMonitor,
    proactive_vad: bool,
    level_callback: Option<LevelCallback>,
) -> Result<PumpReport, AudioError> {
    if duration.is_zero() || duration > Duration::from_secs(24 * 3600) {
        return Err(AudioError::Invalid);
    }
    let _com = ComApartment::enter()?;
    let mut stream = NativeAudioStream::initialize(route.clone(), gate)?;
    let mut buffer = if proactive_vad {
        PacketBuffer::for_proactive_vad(stream.format().clone(), &route)?
    } else {
        PacketBuffer::for_route(stream.format().clone(), &route)?
    };
    let budget = buffer.budget();
    if stop.load(Ordering::Acquire) {
        return Err(AudioError::Denied);
    }
    stream.start()?;
    let started = Instant::now();
    let started_at = chrono::Utc::now();
    *monitor.opened_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(started);
    monitor.opened.store(true, Ordering::Release);
    monitor.native_active.store(true, Ordering::Release);
    let mut packets = 0;
    let mut frames = 0;
    let mut submitted = 0;
    let mut last_submitted = 0;
    let mut last_level_emit = Instant::now();
    let mut level_sum_sq: f64 = 0.0;
    let mut level_samples: usize = 0;
    let mut level_clipping = false;
    let reason = 'capture: loop {
        if stop.load(Ordering::Acquire) {
            break PumpStop::Requested;
        }
        if started.elapsed() >= duration {
            break PumpStop::Duration;
        }
        match stream.read_packet() {
            Ok(Some(mut packet)) => {
                packets += 1;
                // WASAPI commonly sets AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY on the first
                // warmup packet(s) immediately after IAudioClient::Start(); ignore that expected
                // initial flag so healthy mic startups do not report false gap intervals.
                if packets <= 2 && started.elapsed() < Duration::from_millis(250) {
                    packet.discontinuity = false;
                }
                frames += u64::from(packet.frames);
                monitor.frames.store(frames, Ordering::Release);
                let quiet =
                    packet.silent || packet.samples.iter().all(|sample| sample.abs() <= 0.0001);
                if quiet {
                    monitor
                        .silent_frames
                        .fetch_add(u64::from(packet.frames), Ordering::Relaxed);
                }
                monitor.last_packet_silent.store(quiet, Ordering::Release);
                monitor
                    .last_packet_ms
                    .store(started.elapsed().as_millis() as u64, Ordering::Release);
                if let Some(ref cb) = level_callback {
                    if !packet.silent {
                        for &s in packet.samples.iter() {
                            level_sum_sq += f64::from(s) * f64::from(s);
                            if s.abs() >= 0.98 {
                                level_clipping = true;
                            }
                        }
                        if packet.clipped_samples > 0 {
                            level_clipping = true;
                        }
                    }
                    level_samples = level_samples.saturating_add(packet.samples.len());
                    if last_level_emit.elapsed() >= Duration::from_millis(80) {
                        let rms = if level_samples > 0 {
                            (level_sum_sq / level_samples as f64).sqrt() as f32
                        } else {
                            0.0
                        };
                        cb(rms, level_clipping);
                        level_sum_sq = 0.0;
                        level_samples = 0;
                        level_clipping = false;
                        last_level_emit = Instant::now();
                    }
                }
                let Ok(blocks) = buffer.push(packet) else {
                    break PumpStop::DeviceFailed;
                };
                for block in blocks {
                    let sequence = block.sequence;
                    match output.try_send(block) {
                        Ok(()) => {
                            submitted += 1;
                            last_submitted = sequence;
                        }
                        Err(TrySendError::Full(block)) => buffer.discard_block(block),
                        Err(TrySendError::Disconnected(block)) => {
                            buffer.discard_block(block);
                            break 'capture PumpStop::SinkClosed;
                        }
                    }
                }
            }
            Ok(None) => stream.wait(10),
            Err(AudioError::Denied) => break PumpStop::SourceDenied,
            Err(AudioError::ProcessEnded) => break PumpStop::SourceEnded,
            Err(AudioError::DeviceInvalidated) => break PumpStop::StreamInvalidated,
            Err(_) => break PumpStop::DeviceFailed,
        }
    };
    let native_stop = stream.close();
    let stopped_at = chrono::Utc::now();
    monitor.native_active.store(false, Ordering::Release);
    if let Some(block) = buffer.finish() {
        let sequence = block.sequence;
        // Graceful stop (`Requested`) and normal `Duration` boundaries flush the
        // buffered partial audio tail so short manual recordings are persisted and
        // transcribed rather than discarded. Revocation/fault stops still fail closed.
        if should_flush_tail_on_stop(&reason) {
            match output.try_send(block) {
                Ok(()) => {
                    submitted += 1;
                    last_submitted = sequence;
                }
                Err(TrySendError::Full(block) | TrySendError::Disconnected(block)) => {
                    buffer.discard_block(block);
                }
            }
        } else {
            buffer.discard_stopped_tail(block);
        }
    }
    if native_stop == NativeStop::StreamInvalidated
        || matches!(
            reason,
            PumpStop::DeviceFailed | PumpStop::StreamInvalidated | PumpStop::SourceEnded
        )
    {
        buffer.input_lost();
    }
    Ok(PumpReport {
        wall_ms: started.elapsed().as_millis() as u64,
        packets,
        frames,
        submitted_blocks: submitted,
        last_captured_sequence: buffer.last_sequence(),
        last_submitted_sequence: last_submitted,
        captured_end_frame: buffer.next_frame(),
        capture_stopped_at: stopped_at,
        capture_started_at: started_at,
        gaps: buffer.drain_gaps(),
        gap_metadata_overflow: buffer.gap_metadata_overflow,
        budget: budget.usage(),
        stop_reason: reason,
        native_stop_succeeded: native_stop == NativeStop::Stopped,
        native_stop,
    })
}

#[cfg(test)]
mod pump_flush_tests {
    use super::*;

    #[test]
    fn graceful_stop_flushes_tail_while_fault_and_revocation_fail_closed() {
        assert!(should_flush_tail_on_stop(&PumpStop::Requested));
        assert!(should_flush_tail_on_stop(&PumpStop::Duration));
        assert!(!should_flush_tail_on_stop(&PumpStop::SourceDenied));
        assert!(!should_flush_tail_on_stop(&PumpStop::DeviceFailed));
        assert!(!should_flush_tail_on_stop(&PumpStop::StreamInvalidated));
        assert!(!should_flush_tail_on_stop(&PumpStop::SourceEnded));
        assert!(!should_flush_tail_on_stop(&PumpStop::SinkClosed));
    }

    #[test]
    fn manual_route_buffer_emits_periodic_blocks_and_preserves_short_tail_on_finish() {
        let format = OriginalAudioFormat {
            sample_rate: 16_000,
            channels: 1,
            bits_per_sample: 32,
            floating_point: true,
        };
        let route = AudioRoute::Microphone {
            endpoint_id: "test-mic".into(),
        };
        let mut buf = PacketBuffer::for_route(format.clone(), &route).unwrap();
        let mut pos = 0u64;
        let mut emitted = Vec::new();
        // Feed 18 seconds of continuous speech (1s per packet) -> should auto-emit a 15s block
        // while still recording, leaving a 3s partial tail flushed by finish().
        for _ in 0..18 {
            let pkt = AudioPacket {
                format: format.clone(),
                samples: zeroize::Zeroizing::new(vec![0.15; 16_000]),
                frames: 16_000,
                device_position: pos,
                qpc_100ns: Some(pos * 10_000_000 / 16_000),
                silent: false,
                discontinuity: false,
                clipped_samples: 0,
            };
            pos += 16_000;
            emitted.extend(buf.push(pkt).unwrap());
        }
        assert_eq!(emitted.len(), 1, "continuous recording must auto-emit at 15s boundary");
        assert_eq!(emitted[0].frames(), 16_000 * 15);
        let tail = buf.finish().expect("remaining 3s partial audio must flush on stop");
        assert_eq!(tail.frames(), 16_000 * 3);
    }
}
