//! Immutable native-rate WAV receipts. This module never asserts that ASR or understanding finished.
use crate::{buffer::RawAudioBlock, resample::*, *};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_policy::{Channel, Resource, UseScope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClockAnchor {
    pub qpc_100ns: u64,
    pub at: TimeMark,
    pub elapsed_ms: u64,
    pub device_id: DeviceId,
    pub boot_id: BootId,
}
impl ClockAnchor {
    pub fn time_at(&self, qpc: u64) -> Result<(TimeMark, u64), AudioError> {
        let delta = i128::from(qpc) - i128::from(self.qpc_100ns);
        // An anchor is session-local, never silently reused across suspend/restart/day boundaries.
        if delta.abs() > 24 * 3600 * 10_000_000i128 {
            return Err(AudioError::Invalid);
        }
        let millis = i64::try_from(delta / 10_000).map_err(|_| AudioError::Invalid)?;
        let mut at = self.at.clone();
        at.utc = at
            .utc
            .checked_add_signed(chrono::Duration::milliseconds(millis))
            .ok_or(AudioError::Invalid)?;
        at.uncertainty_ms = at
            .uncertainty_ms
            .saturating_add(1 + millis.unsigned_abs() / 10_000);
        let elapsed = self
            .elapsed_ms
            .checked_add_signed(millis)
            .ok_or(AudioError::Invalid)?;
        Ok((at, elapsed))
    }
}
#[derive(Clone)]
pub struct CaptureIdentity {
    /// New StreamId for every native open, including route changes/restarts. Sequences start at one.
    pub stream_id: StreamId,
    pub route: AudioRoute,
    pub resource_id: String,
    pub scope: UseScope,
    pub epochs: Epochs,
    pub clock: ClockAnchor,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct StoredCaptureMetadata {
    pub chunk: AudioChunkMetadata,
    pub original_end_frame: u64,
    pub first_qpc_100ns: Option<u64>,
    pub last_qpc_100ns: Option<u64>,
    pub discontinuity_flags: u64,
    pub timestamp_errors: u64,
    pub frame_position_basis: FramePositionBasis,
    pub first_raw_device_position: u64,
    pub last_raw_device_position: u64,
    pub resampler: String,
    pub model_sample_rate: u32,
    /// Local coordinates of the model view; global_start is for stream ordering only.
    pub model_global_start_sample: u64,
}
pub struct PreparedCapture {
    pub record: SourceRecord,
    pub metadata: StoredCaptureMetadata,
    pub wav: Zeroizing<Vec<u8>>,
}
pub type PersistGate = Arc<dyn Fn(&CaptureIdentity) -> bool + Send + Sync>;

pub fn prepare(
    identity: &CaptureIdentity,
    block: &RawAudioBlock,
) -> Result<PreparedCapture, AudioError> {
    identity.route.validate()?;
    if identity.resource_id.is_empty() || block.sequence == 0 || block.frames() == 0 {
        return Err(AudioError::Invalid);
    }
    identity
        .epochs
        .validate()
        .map_err(|_| AudioError::Invalid)?;
    identity
        .clock
        .at
        .validate()
        .map_err(|_| AudioError::Invalid)?;
    let source = SourceRef {
        device_id: identity.clock.device_id,
        stream_id: identity.stream_id,
        sequence: block.sequence,
    };
    let start = block
        .first_frame
        .checked_mul(16000)
        .ok_or(AudioError::Invalid)?
        / u64::from(block.format.sample_rate);
    let end = block
        .end_frame
        .checked_mul(16000)
        .ok_or(AudioError::Invalid)?
        / u64::from(block.format.sample_rate);
    let reliable = block.timestamp_errors == 0
        && block.first_qpc_100ns.is_some()
        && block.last_qpc_100ns.is_some();
    let (captured, elapsed) = if let Some(qpc) = block.first_qpc_100ns {
        identity.clock.time_at(qpc)?
    } else {
        (identity.clock.at.clone(), identity.clock.elapsed_ms)
    };
    let occurred = if reliable {
        let (last, _) = identity.clock.time_at(block.last_qpc_100ns.unwrap())?;
        if last.utc < captured.utc {
            return Err(AudioError::Invalid);
        }
        OccurrenceTime::Interval {
            range: TimeRange {
                start: captured.clone(),
                end: last,
            },
        }
    } else {
        OccurrenceTime::Unknown {
            reason: UnknownTimeReason::UnreliableClock,
        }
    };
    let metadata = StoredCaptureMetadata {
        chunk: AudioChunkMetadata {
            schema_version: 1,
            source: source.clone(),
            route: identity.route.clone(),
            format: block.format.clone(),
            original_start_frame: block.first_frame,
            original_frames: u32::try_from(block.frames()).map_err(|_| AudioError::Invalid)?,
            model_start_sample: start,
            model_samples: u32::try_from(end - start).map_err(|_| AudioError::Invalid)?,
            captured_at: captured.clone(),
            device_id: identity.clock.device_id,
            boot_id: identity.clock.boot_id,
            elapsed_ms: elapsed,
            use_scope: identity.scope.clone(),
            run_id: match identity.scope {
                UseScope::RunOnly { run_id } => Some(run_id),
                UseScope::LongTerm => None,
            },
            epochs: identity.epochs.clone(),
            gap_before_frames: 0,
            silent: block.samples.iter().all(|x| *x == 0.0),
            timestamp_reliable: reliable,
            clipped_samples: block.clipped_samples,
        },
        original_end_frame: block.end_frame,
        first_qpc_100ns: block.first_qpc_100ns,
        last_qpc_100ns: block.last_qpc_100ns,
        discontinuity_flags: block.discontinuity_flags,
        timestamp_errors: block.timestamp_errors,
        frame_position_basis: block.position_basis,
        first_raw_device_position: block.first_raw_device_position,
        last_raw_device_position: block.last_raw_device_position,
        resampler: RESAMPLER_ID.into(),
        model_sample_rate: MODEL_SAMPLE_RATE,
        model_global_start_sample: start,
    };
    let mut wav = native_wav(block)?;
    let encoded = serde_json::to_vec(&metadata).map_err(|_| AudioError::Invalid)?;
    if encoded.len() > 16_384 {
        return Err(AudioError::Invalid);
    }
    // Unknown RIFF chunks are legal. The metadata shares the raw blob's authorization and deletion lifetime.
    wav.extend_from_slice(b"mwav");
    wav.extend_from_slice(&(encoded.len() as u32).to_le_bytes());
    wav.extend_from_slice(&encoded);
    if encoded.len() % 2 == 1 {
        wav.push(0);
    }
    let riff = u32::try_from(wav.len() - 8).map_err(|_| AudioError::Invalid)?;
    wav[4..8].copy_from_slice(&riff.to_le_bytes());
    let audio_channel = match identity.route {
        AudioRoute::Microphone { .. } => (SourceKind::Microphone, Channel::Microphone),
        _ => (SourceKind::SystemAudio, Channel::SystemAudio),
    };
    let pending = Availability::Unavailable {
        reason: UnavailableReason::Pending,
    };
    let received = TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: identity.clock.at.original_timezone.clone(),
        uncertainty_ms: identity.clock.at.uncertainty_ms,
    };
    let record = SourceRecord {
        schema_version: 1,
        source,
        revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 1,
        },
        kind: audio_channel.0,
        resource: Resource {
            channel: audio_channel.1,
            id: identity.resource_id.clone(),
        },
        display_name: "Windows 音频片段".into(),
        mime_type: "audio/wav".into(),
        content_sha256: format!("{:x}", Sha256::digest(&wav)),
        content_bytes: wav.len() as u64,
        time: TemporalContext {
            occurred,
            captured_at: captured.clone(),
            received_at: received.clone(),
            recorded_at: received,
            valid: None,
            monotonic: Some(MonotonicStamp {
                device_id: identity.clock.device_id,
                boot_id: identity.clock.boot_id,
                elapsed_ms: elapsed,
            }),
        },
        provenance: None,
        purpose: if matches!(identity.scope, UseScope::LongTerm) {
            ImportPurpose::Background
        } else {
            ImportPurpose::ThisRun
        },
        use_scope: identity.scope.clone(),
        availability: SourceAvailability {
            raw: pending.clone(),
            transcript: pending.clone(),
            excerpt: pending.clone(),
            image: pending,
        },
        processing: ProcessingState::Received,
        lifecycle: SourceLifecycle::Active,
        epochs: identity.epochs.clone(),
    };
    record.validate().map_err(|_| AudioError::Invalid)?;
    Ok(PreparedCapture {
        record,
        metadata,
        wav,
    })
}

pub fn read_capture_metadata(wav: &[u8]) -> Result<StoredCaptureMetadata, AudioError> {
    if wav.len() < 12
        || &wav[..4] != b"RIFF"
        || &wav[8..12] != b"WAVE"
        || u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize + 8 != wav.len()
    {
        return Err(AudioError::Invalid);
    }
    let mut cursor = 12usize;
    let mut found = None;
    while cursor + 8 <= wav.len() {
        let length = u32::from_le_bytes(wav[cursor + 4..cursor + 8].try_into().unwrap()) as usize;
        let end = cursor
            .checked_add(8)
            .and_then(|n| n.checked_add(length))
            .ok_or(AudioError::Invalid)?;
        if end > wav.len() {
            return Err(AudioError::Invalid);
        }
        if &wav[cursor..cursor + 4] == b"mwav" {
            if found.is_some() || length > 16_384 {
                return Err(AudioError::Invalid);
            }
            found = Some(
                serde_json::from_slice(&wav[cursor + 8..end]).map_err(|_| AudioError::Invalid)?,
            );
        }
        cursor = end + (length % 2);
    }
    if cursor != wav.len() {
        return Err(AudioError::Invalid);
    }
    found.ok_or(AudioError::Invalid)
}

/// Checks permission again at persistence time. A pause can retain earlier authorized data;
/// deletion/epoch changes must reject stale data through this gate AND SourceStore's live gate.
pub struct IngestionSink {
    pub sources: Arc<SourceStore>,
    pub gate: PersistGate,
}
impl IngestionSink {
    pub fn accept(
        &self,
        identity: &CaptureIdentity,
        block: &RawAudioBlock,
    ) -> Result<SourceRecord, IngestionError> {
        if !(self.gate)(identity) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let prepared = prepare(identity, block).map_err(|_| IngestionError::Invalid)?;
        self.sources.accept(prepared.record, &prepared.wav)
    }
}
