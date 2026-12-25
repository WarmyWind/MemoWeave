//! Shared reservations include current, queued AND in-flight raw blocks. A blocked sink cannot exceed 30s.
use crate::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    DevicePositionJump,
    QpcTimestampJump,
    DeviceDiscontinuity,
    Backpressure,
    OutOfOrder,
    StopBoundary,
    InputLost,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureGap {
    pub first_frame: u64,
    /// None means the discontinuity or input loss has no measured end frame.
    pub end_frame: Option<u64>,
    pub reason: GapReason,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct BufferUsage {
    pub frames: u64,
    pub bytes: u64,
    pub peak_frames: u64,
    pub peak_bytes: u64,
}
pub struct BufferBudget {
    state: Mutex<BufferUsage>,
    max_frames: u64,
    max_bytes: u64,
    channels: u16,
}
impl BufferBudget {
    pub fn new(format: &OriginalAudioFormat) -> Result<Arc<Self>, AudioError> {
        if !(8000..=192000).contains(&format.sample_rate) || !(1..=32).contains(&format.channels) {
            return Err(AudioError::UnsupportedFormat);
        }
        Ok(Arc::new(Self {
            state: Mutex::new(BufferUsage::default()),
            max_frames: u64::from(format.sample_rate) * 30,
            max_bytes: 64 * 1024 * 1024,
            channels: format.channels,
        }))
    }
    fn reserve(self: &Arc<Self>, frames: u64) -> Option<Reservation> {
        let bytes = frames
            .checked_mul(u64::from(self.channels))?
            .checked_mul(4)?;
        let mut state = self.state.lock().ok()?;
        if state.frames.checked_add(frames)? > self.max_frames
            || state.bytes.checked_add(bytes)? > self.max_bytes
        {
            return None;
        }
        state.frames += frames;
        state.bytes += bytes;
        state.peak_frames = state.peak_frames.max(state.frames);
        state.peak_bytes = state.peak_bytes.max(state.bytes);
        Some(Reservation {
            budget: self.clone(),
            frames,
            bytes,
        })
    }
    pub fn usage(&self) -> BufferUsage {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}
struct Reservation {
    budget: Arc<BufferBudget>,
    frames: u64,
    bytes: u64,
}
impl Reservation {
    fn absorb(&mut self, mut other: Reservation) {
        debug_assert!(Arc::ptr_eq(&self.budget, &other.budget));
        self.frames += other.frames;
        self.bytes += other.bytes;
        other.frames = 0;
        other.bytes = 0;
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.budget.state.lock().unwrap_or_else(|e| e.into_inner());
        state.frames = state.frames.saturating_sub(self.frames);
        state.bytes = state.bytes.saturating_sub(self.bytes)
    }
}
pub struct RawAudioBlock {
    pub sequence: u64,
    pub format: OriginalAudioFormat,
    pub samples: Zeroizing<Vec<f32>>,
    pub first_frame: u64,
    pub end_frame: u64,
    pub first_qpc_100ns: Option<u64>,
    pub last_qpc_100ns: Option<u64>,
    pub clipped_samples: u64,
    pub discontinuity_flags: u64,
    pub timestamp_errors: u64,
    pub position_basis: FramePositionBasis,
    pub first_raw_device_position: u64,
    pub last_raw_device_position: u64,
    _reservation: Option<Reservation>,
}
impl RawAudioBlock {
    pub fn frames(&self) -> u64 {
        self.samples.len() as u64 / u64::from(self.format.channels)
    }
    /// Merge consecutive blocks into one continuous block, releasing WASAPI ring
    /// reservations immediately while keeping samples inside Zeroizing memory.
    pub fn merge_detached(blocks: Vec<RawAudioBlock>, sequence: u64) -> Option<Self> {
        let mut iter = blocks.into_iter();
        let first = iter.next()?;
        let format = first.format.clone();
        let channels = u64::from(format.channels);
        let first_frame = first.first_frame;
        let first_qpc_100ns = first.first_qpc_100ns;
        let position_basis = first.position_basis;
        let first_raw_device_position = first.first_raw_device_position;
        let mut last_qpc_100ns = first.last_qpc_100ns;
        let mut last_raw_device_position = first.last_raw_device_position;
        let mut clipped_samples = first.clipped_samples;
        let mut discontinuity_flags = first.discontinuity_flags;
        let mut timestamp_errors = first.timestamp_errors;
        let mut samples = Vec::from(first.samples.as_slice());
        for block in iter {
            if block.format != format {
                continue;
            }
            samples.extend_from_slice(&block.samples);
            last_qpc_100ns = block.last_qpc_100ns.or(last_qpc_100ns);
            last_raw_device_position = block.last_raw_device_position;
            clipped_samples = clipped_samples.saturating_add(block.clipped_samples);
            discontinuity_flags = discontinuity_flags.saturating_add(block.discontinuity_flags);
            timestamp_errors = timestamp_errors.saturating_add(block.timestamp_errors);
        }
        let total_frames = samples.len() as u64 / channels;
        if total_frames == 0 {
            return None;
        }
        Some(Self {
            sequence: sequence.max(1),
            format,
            samples: Zeroizing::new(samples),
            first_frame,
            end_frame: first_frame.saturating_add(total_frames),
            first_qpc_100ns,
            last_qpc_100ns,
            clipped_samples,
            discontinuity_flags,
            timestamp_errors,
            position_basis,
            first_raw_device_position,
            last_raw_device_position,
            _reservation: None,
        })
    }

    /// Splits a continuous utterance at the lowest-RMS acoustic energy trough within
    /// the final `search_tail_ms` so long monologues break at a natural inter-word
    /// micro-pause instead of mid-syllable, preserving exact frame & QPC continuity.
    pub fn split_at_quiet_trough(
        self,
        search_tail_ms: u32,
        window_ms: u32,
    ) -> (Self, Option<Self>) {
        let rate = u64::from(self.format.sample_rate.max(1));
        let channels = usize::from(self.format.channels.max(1));
        let total_frames = self.frames();
        let tail_frames = (rate * u64::from(search_tail_ms.clamp(200, 3_000))) / 1_000;
        let win_frames = ((rate * u64::from(window_ms.clamp(15, 200))) / 1_000).max(1);
        let min_head_frames = (rate * 1_500) / 1_000;
        if total_frames < min_head_frames + tail_frames || tail_frames <= win_frames * 2 {
            return (self, None);
        }

        let search_start = (total_frames - tail_frames) as usize;
        let search_end = (total_frames - win_frames) as usize;
        let win = win_frames as usize;
        let hop = (win / 2).max(1);

        let mut best_frame = None;
        let mut best_energy = f64::INFINITY;
        let mut pos = search_start;
        while pos + win <= search_end + win && pos + win <= total_frames as usize {
            let s0 = pos * channels;
            let s1 = (pos + win) * channels;
            let mut sum_sq = 0.0f64;
            for &sample in &self.samples[s0..s1] {
                sum_sq += f64::from(sample) * f64::from(sample);
            }
            let mean_sq = sum_sq / ((s1 - s0).max(1) as f64);
            if mean_sq < best_energy {
                best_energy = mean_sq;
                best_frame = Some(pos + win / 2);
            }
            pos += hop;
        }

        let Some(split_frame_usize) = best_frame else {
            return (self, None);
        };
        let split_frame = split_frame_usize as u64;
        if split_frame == 0 || split_frame >= total_frames {
            return (self, None);
        }

        let split_sample_idx = split_frame_usize * channels;
        let head_samples = self.samples[..split_sample_idx].to_vec();
        let tail_samples = self.samples[split_sample_idx..].to_vec();
        let split_qpc = self
            .first_qpc_100ns
            .and_then(|q| q.checked_add(split_frame * 10_000_000 / rate));
        let head_end_frame = self.first_frame.saturating_add(split_frame);

        let head = Self {
            sequence: self.sequence,
            format: self.format.clone(),
            samples: Zeroizing::new(head_samples),
            first_frame: self.first_frame,
            end_frame: head_end_frame,
            first_qpc_100ns: self.first_qpc_100ns,
            last_qpc_100ns: split_qpc.or(self.last_qpc_100ns),
            clipped_samples: self.clipped_samples,
            discontinuity_flags: self.discontinuity_flags,
            timestamp_errors: self.timestamp_errors,
            position_basis: self.position_basis,
            first_raw_device_position: self.first_raw_device_position,
            last_raw_device_position: self.last_raw_device_position,
            _reservation: None,
        };
        let tail = Self {
            sequence: self.sequence.saturating_add(1),
            format: self.format,
            samples: Zeroizing::new(tail_samples),
            first_frame: head_end_frame,
            end_frame: self.end_frame,
            first_qpc_100ns: split_qpc,
            last_qpc_100ns: self.last_qpc_100ns,
            clipped_samples: 0,
            discontinuity_flags: 0,
            timestamp_errors: 0,
            position_basis: self.position_basis,
            first_raw_device_position: self.last_raw_device_position,
            last_raw_device_position: self.last_raw_device_position,
            _reservation: None,
        };
        (head, Some(tail))
    }
}

struct QuietBoundary {
    minimum: u64,
    maximum: u64,
    quiet_required: u64,
    quiet_frames: u64,
    activity_seen: bool,
}

impl QuietBoundary {
    fn limit(&self, accumulated: u64, nominal: u64, quiet: bool) -> u64 {
        if !quiet {
            return self.maximum;
        }
        if !self.activity_seen {
            return nominal;
        }
        let until_quiet = self.quiet_required.saturating_sub(self.quiet_frames);
        (accumulated + until_quiet).clamp(self.minimum, self.maximum)
    }

    fn append(&mut self, frames: u64, quiet: bool) {
        if quiet {
            self.quiet_frames += frames;
        } else {
            self.quiet_frames = 0;
            self.activity_seen = true;
        }
    }
}

pub struct PacketBuffer {
    format: OriginalAudioFormat,
    budget: Arc<BufferBudget>,
    target_frames: u64,
    quiet_boundary: Option<QuietBoundary>,
    current: Zeroizing<Vec<f32>>,
    reservation: Option<Reservation>,
    first: Option<u64>,
    next: Option<u64>,
    first_qpc: Option<u64>,
    last_qpc: Option<u64>,
    sequence: u64,
    clipped: u64,
    flags: u64,
    timestamp_errors: u64,
    position_basis: FramePositionBasis,
    qpc_origin: Option<u64>,
    first_raw_device_position: u64,
    last_raw_device_position: u64,
    gaps: VecDeque<CaptureGap>,
    pub gap_metadata_overflow: bool,
}
impl PacketBuffer {
    pub fn new(format: OriginalAudioFormat) -> Result<Self, AudioError> {
        let budget = BufferBudget::new(&format)?;
        let target_frames = (u64::from(format.sample_rate) * 10)
            .min(16 * 1024 * 1024 / (u64::from(format.channels) * 4));
        Ok(Self {
            format,
            budget,
            target_frames,
            quiet_boundary: None,
            current: Zeroizing::new(Vec::new()),
            reservation: None,
            first: None,
            next: None,
            first_qpc: None,
            last_qpc: None,
            sequence: 0,
            clipped: 0,
            flags: 0,
            timestamp_errors: 0,
            position_basis: FramePositionBasis::DeviceFramePosition,
            qpc_origin: None,
            first_raw_device_position: 0,
            last_raw_device_position: 0,
            gaps: VecDeque::new(),
            gap_metadata_overflow: false,
        })
    }
    pub fn budget(&self) -> Arc<BufferBudget> {
        self.budget.clone()
    }
    pub fn last_sequence(&self) -> u64 {
        self.sequence
    }
    pub fn next_frame(&self) -> Option<u64> {
        self.next
    }
    pub fn for_route(format: OriginalAudioFormat, route: &AudioRoute) -> Result<Self, AudioError> {
        let mut result = Self::new(format)?;
        let rate = u64::from(result.format.sample_rate);
        let byte_limit = 16 * 1024 * 1024 / (u64::from(result.format.channels) * 4);
        result.quiet_boundary = Some(QuietBoundary {
            minimum: (rate * 5).min(result.target_frames),
            maximum: (rate * 15).min(byte_limit),
            quiet_required: rate,
            quiet_frames: 0,
            activity_seen: false,
        });
        if matches!(route, AudioRoute::ProcessTree { .. }) {
            result.position_basis = FramePositionBasis::QpcRelativeRoundedFrames;
        }
        Ok(result)
    }
    /// Short 500ms blocks without quiet-boundary delay for low-latency proactive Silero VAD
    /// (supports >=500ms pre-roll and ~1000ms silence hangover without chopping sentences).
    pub fn for_proactive_vad(
        format: OriginalAudioFormat,
        route: &AudioRoute,
    ) -> Result<Self, AudioError> {
        let mut result = Self::new(format)?;
        let rate = u64::from(result.format.sample_rate);
        let byte_limit = 16 * 1024 * 1024 / (u64::from(result.format.channels) * 4);
        result.target_frames = (rate / 2).max(1).min(byte_limit);
        result.quiet_boundary = None;
        if matches!(route, AudioRoute::ProcessTree { .. }) {
            result.position_basis = FramePositionBasis::QpcRelativeRoundedFrames;
        }
        Ok(result)
    }
    fn gap(&mut self, first: u64, end: Option<u64>, reason: GapReason) {
        if let Some(last) = self.gaps.back_mut()
            && last.reason == reason
            && last.end_frame == Some(first)
            && end.is_some()
        {
            last.end_frame = end;
            return;
        }
        if self.gaps.len() >= 4096 {
            self.gap_metadata_overflow = true;
            return;
        }
        self.gaps.push_back(CaptureGap {
            first_frame: first,
            end_frame: end,
            reason,
        })
    }
    pub fn drain_gaps(&mut self) -> Vec<CaptureGap> {
        self.gaps.drain(..).collect()
    }
    fn finish_current(&mut self) -> Option<RawAudioBlock> {
        if self.current.is_empty() {
            return None;
        }
        self.sequence += 1;
        let first = self.first.take().unwrap();
        let frames = self.current.len() as u64 / u64::from(self.format.channels);
        let block = RawAudioBlock {
            sequence: self.sequence,
            format: self.format.clone(),
            samples: std::mem::replace(&mut self.current, Zeroizing::new(Vec::new())),
            first_frame: first,
            end_frame: first + frames,
            first_qpc_100ns: self.first_qpc.take(),
            last_qpc_100ns: self.last_qpc.take(),
            clipped_samples: self.clipped,
            discontinuity_flags: self.flags,
            timestamp_errors: self.timestamp_errors,
            position_basis: self.position_basis,
            first_raw_device_position: self.first_raw_device_position,
            last_raw_device_position: self.last_raw_device_position,
            _reservation: self.reservation.take(),
        };
        self.clipped = 0;
        self.flags = 0;
        self.timestamp_errors = 0;
        if let Some(boundary) = &mut self.quiet_boundary {
            boundary.quiet_frames = 0;
            boundary.activity_seen = false;
        }
        Some(block)
    }
    pub fn finish(&mut self) -> Option<RawAudioBlock> {
        self.finish_current()
    }
    pub fn discard_block(&mut self, block: RawAudioBlock) {
        self.discard(block, GapReason::Backpressure);
    }
    pub(crate) fn discard_stopped_tail(&mut self, block: RawAudioBlock) {
        self.discard(block, GapReason::StopBoundary);
    }
    fn discard(&mut self, block: RawAudioBlock, reason: GapReason) {
        self.gap(block.first_frame, Some(block.end_frame), reason);
    }
    pub(crate) fn input_lost(&mut self) {
        if let Some(first_missing) = self.next {
            self.gap(first_missing, None, GapReason::InputLost);
        }
    }
    pub fn push(&mut self, mut packet: AudioPacket) -> Result<Vec<RawAudioBlock>, AudioError> {
        if packet.format != self.format
            || packet.frames == 0
            || packet.frames > self.format.sample_rate
            || packet.samples.len() != packet.frames as usize * self.format.channels as usize
            || packet.samples.iter().any(|s| !s.is_finite())
        {
            return Err(AudioError::Invalid);
        }
        let raw_position = packet.device_position;
        if self.position_basis == FramePositionBasis::QpcRelativeRoundedFrames {
            packet.device_position = if let Some(qpc) = packet.qpc_100ns {
                let origin = *self.qpc_origin.get_or_insert(qpc);
                let delta = qpc.checked_sub(origin).ok_or(AudioError::Invalid)?;
                let derived = u64::try_from(
                    (u128::from(delta) * u128::from(self.format.sample_rate) + 5_000_000)
                        / 10_000_000,
                )
                .map_err(|_| AudioError::Invalid)?;
                // At most one frame of quantization jitter is absorbed, never a larger missing interval.
                if self.next.is_some_and(|next| next.abs_diff(derived) <= 1) {
                    self.next.unwrap()
                } else {
                    derived
                }
            } else {
                self.next.unwrap_or(0)
            };
        }
        let mut output = Vec::new();
        let end = packet
            .device_position
            .checked_add(u64::from(packet.frames))
            .ok_or(AudioError::Invalid)?;
        if let Some(expected) = self.next {
            if packet.device_position < expected {
                self.gap(packet.device_position, Some(end), GapReason::OutOfOrder);
                return Ok(output);
            }
            if packet.device_position > expected {
                if let Some(block) = self.finish_current() {
                    output.push(block)
                }
                self.gap(
                    expected,
                    Some(packet.device_position),
                    if self.position_basis == FramePositionBasis::QpcRelativeRoundedFrames {
                        GapReason::QpcTimestampJump
                    } else {
                        GapReason::DevicePositionJump
                    },
                )
            }
        }
        self.next = Some(end);
        let channels = self.format.channels as usize;
        // This peak hint only chooses a storage boundary. The ASR stage
        // still evaluates every captured sample with its usual VAD.
        let quiet = self.quiet_boundary.is_some()
            && (packet.silent || packet.samples.iter().all(|sample| sample.abs() <= 0.001));
        // Close a quiet prefix before the first audible packet so it cannot
        // consume the speech block's maximum duration. Keep the prefix frames.
        let leading_quiet = self.quiet_boundary.as_ref().is_some_and(|boundary| {
            !quiet && !boundary.activity_seen && boundary.quiet_frames >= boundary.quiet_required
        });
        if leading_quiet && let Some(prefix) = self.finish_current() {
            output.push(prefix);
        }
        if packet.discontinuity {
            self.gap(packet.device_position, None, GapReason::DeviceDiscontinuity);
            self.flags += 1;
        }
        let mut offset = 0u64;
        while offset < u64::from(packet.frames) {
            let current_frames = self.current.len() as u64 / channels as u64;
            let limit = self
                .quiet_boundary
                .as_ref()
                .map_or(self.target_frames, |boundary| {
                    boundary.limit(current_frames, self.target_frames, quiet)
                });
            let frames = (limit - current_frames).min(u64::from(packet.frames) - offset);
            let first = packet.device_position + offset;
            let Some(reservation) = self.budget.reserve(frames) else {
                if let Some(block) = self.finish_current() {
                    output.push(block)
                }
                self.gap(first, Some(end), GapReason::Backpressure);
                break;
            };
            let qpc = packet.qpc_100ns.and_then(|q| {
                q.checked_add(offset * 10_000_000 / u64::from(self.format.sample_rate))
            });
            if self.first.is_none() {
                self.first = Some(first);
                self.first_qpc = qpc;
                self.first_raw_device_position = raw_position;
            }
            self.last_raw_device_position = raw_position;
            if qpc.is_none() {
                self.timestamp_errors += 1
            }
            self.last_qpc = qpc.and_then(|q| {
                q.checked_add(frames * 10_000_000 / u64::from(self.format.sample_rate))
            });
            let slice =
                &packet.samples[offset as usize * channels..(offset + frames) as usize * channels];
            self.clipped += slice.iter().filter(|s| s.abs() >= 0.9999).count() as u64;
            self.current.extend_from_slice(slice);
            if let Some(current) = &mut self.reservation {
                current.absorb(reservation)
            } else {
                self.reservation = Some(reservation)
            }
            if let Some(boundary) = &mut self.quiet_boundary {
                boundary.append(frames, quiet);
            }
            offset += frames;
            if current_frames + frames == limit {
                output.push(self.finish_current().unwrap())
            }
        }
        Ok(output)
    }
}
