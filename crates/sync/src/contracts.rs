//! Wire validation confers no device trust. SYN-002 authenticates peers first.
use memoweave_domain::*;
use memoweave_policy::{DesiredState, ObservedState, UseScope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use crate::work_view::{PhoneTaskView, WORK_VIEW_FEATURE, valid_work_sources, valid_work_tasks};
use crate::timeline_view::{PhoneTimelineEvent, TIMELINE_VIEW_FEATURE, TimelineDay, valid_events};
use crate::cache_receipts::{TASK_CACHE_RECEIPT, TIMELINE_CACHE_RECEIPT};
use crate::mobile_chat::{
    MOBILE_CHAT_FEATURE, MobileChatSessionSummary, MobileDraftItem, MobileTaskItem,
    valid_mobile_drafts, valid_mobile_sessions, valid_mobile_tasks,
};
use crate::mobile_kb::{
    MAX_MOBILE_KB_EDGES, MAX_MOBILE_KB_NODES, MAX_MOBILE_KB_TIMELINE, MOBILE_KB_DELTA_FEATURE,
    MOBILE_KB_FEATURE, MobileKbDeltaMode, MobileKbEdge, MobileKbNode, MobileKbSnapshotData,
    MobileTimelineItem, valid_active_dates, valid_etag, valid_mobile_kb_edges,
    valid_mobile_kb_nodes, valid_mobile_kb_snapshot, valid_mobile_timeline_items, valid_profile_id,
    valid_removed_ids,
};
use crate::mobile_hotwords::{MOBILE_HOTWORDS_FEATURE, valid_mobile_hotwords};
use crate::mobile_schedule::{
    MOBILE_SCHEDULE_FEATURE, MobileScheduleRule, valid_mobile_schedule_rules,
};
use crate::mobile_speaker_claim::{
    MOBILE_SPEAKER_CLAIM_FEATURE, valid_speaker_claim_cluster_id, valid_speaker_claim_label,
    valid_speaker_claim_message, valid_speaker_claim_person_name, valid_speaker_claim_source_id,
};

pub const CHUNK_BYTES: u64 = 256 * 1024;
pub const MAX_SOURCE_BYTES: u64 = 128 * 1024 * 1024;
pub const FEATURES: &[&str] = &[
    "source-manifest-v1",
    "control-before-content-v1",
    "durable-receipts-v1",
    "audio-core-v1",
    "receipt-state-v1",
    "primary-clock-v1",
];
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("incompatible sync protocol")]
    Incompatible,
    #[error("invalid sync message")]
    Invalid,
    #[error("content is blocked until current controls are acknowledged")]
    ControlsPending,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceRole {
    Primary,
    Phone,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlVersion {
    pub version: u64,
    pub epochs: Epochs,
}
impl ControlVersion {
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.version == 0 || self.version > MAX_WIRE_INTEGER || self.epochs.validate().is_err() {
            return Err(SyncError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceIdentity {
    pub device_id: DeviceId,
    pub role: DeviceRole,
    pub certificate_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChunkDigest {
    pub index: u32,
    pub bytes: u32,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceManifest {
    pub source: SourceRef,
    pub kind: SourceKind,
    pub time: TemporalContext,
    pub use_scope: UseScope,
    pub control: ControlVersion,
    pub mime_type: String,
    pub total_bytes: u64,
    pub content_sha256: String,
    pub chunks: Vec<ChunkDigest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_layout: Option<AudioLayout>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioLayout {
    pub sample_rate: u32,
    pub input_start: u64,
    pub input_end: u64,
    pub core_start: u64,
    pub core_end: u64,
    pub quality: AudioQuality,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioQuality {
    Normal,
    TooShort,
    SourceUnavailable,
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl SourceManifest {
    pub fn canonical_sha256(&self) -> Result<String, SyncError> {
        use sha2::{Digest, Sha256};
        self.validate()?;
        let value = serde_json::to_value(self).map_err(|_| SyncError::Invalid)?;
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&value).map_err(|_| SyncError::Invalid)?)
        ))
    }
    pub fn validate(&self) -> Result<(), SyncError> {
        self.source.validate().map_err(|_| SyncError::Invalid)?;
        self.time.validate().map_err(|_| SyncError::Invalid)?;
        self.control.validate()?;
        if let Some(a) = &self.audio_layout
            && (a.sample_rate != 16000
                || a.input_start > a.core_start
                || a.core_start >= a.core_end
                || a.core_end > a.input_end
                || a.input_end > MAX_WIRE_INTEGER
                || a.input_end - a.input_start > 480000)
        {
            return Err(SyncError::Invalid);
        }
        if self.kind != SourceKind::Microphone
            || self.mime_type.is_empty()
            || self.mime_type.len() > 128
            || !digest(&self.content_sha256)
            || self.total_bytes == 0
            || self.total_bytes > MAX_SOURCE_BYTES
            || self.chunks.len() as u64 != self.total_bytes.div_ceil(CHUNK_BYTES)
        {
            return Err(SyncError::Invalid);
        }
        for (i, c) in self.chunks.iter().enumerate() {
            let expected = (self.total_bytes - i as u64 * CHUNK_BYTES).min(CHUNK_BYTES);
            if c.index as usize != i || c.bytes as u64 != expected || !digest(&c.sha256) {
                return Err(SyncError::Invalid);
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceControl {
    pub source_id: String,
    pub desired: DesiredState,
    /// A reconnect/reboot cannot extend a previously granted capture session.
    pub active_until: Option<TimeMark>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PurgeScope {
    BinaryOnly,
    AllArtifacts,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DevicePurge {
    pub operation_id: RunId,
    pub scope: PurgeScope,
    pub sources: Vec<SourceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StopPosition {
    pub source_id: String,
    pub observed: ObservedState,
    pub stopped_at: Option<MonotonicStamp>,
    pub last_source: Option<SourceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReceiptKind {
    SavedOnPhone {},
    StoredOnPrimary {
        storage_receipt: RunId,
    },
    ProcessedAtMemorySeq {
        storage_receipt: RunId,
        memory_seq: u64,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceReceipt {
    pub source: SourceRef,
    pub manifest_sha256: String,
    pub receipt: ReceiptKind,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SyncBody {
    Hello {
        identity: DeviceIdentity,
        boot_id: BootId,
        control: ControlVersion,
    },
    ControlSnapshot {
        control: ControlVersion,
        sources: Vec<SourceControl>,
        purges: Vec<DevicePurge>,
    },
    ControlApplied {
        control: ControlVersion,
        boot_id: BootId,
        positions: Vec<StopPosition>,
        purge_receipts: Vec<RunId>,
    },
    Manifest {
        manifest: Box<SourceManifest>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_storage_receipt: Option<RunId>,
    },
    MissingChunks {
        source: SourceRef,
        manifest_sha256: String,
        indices: Vec<u32>,
    },
    Chunk {
        source: SourceRef,
        manifest_sha256: String,
        index: u32,
        bytes: u32,
        sha256: String,
    },
    Receipt {
        receipt: SourceReceipt,
    },
    WorkQuery {
        request_id: RunId,
        #[schemars(length(min = 1, max = 64))]
        sources: Vec<SourceRef>,
    },
    WorkSnapshot {
        request_id: RunId,
        control: ControlVersion,
        memory_seq: u64,
        as_of: TimeMark,
        readable_until: Option<TimeMark>,
        #[schemars(length(max = 32))]
        tasks: Vec<PhoneTaskView>,
        truncated: bool,
    },
    TimelineQuery {
        request_id: RunId,
        day: TimelineDay,
    },
    TimelineSnapshot {
        request_id: RunId,
        day: TimelineDay,
        control: ControlVersion,
        memory_seq: u64,
        as_of: TimeMark,
        readable_until: Option<TimeMark>,
        #[schemars(length(max = 64))]
        events: Vec<PhoneTimelineEvent>,
        truncated: bool,
    },
    ClockProbe {
        probe_id: RunId,
        sender_time: TimeMark,
        sender_boot: BootId,
    },
    ClockReply {
        probe_id: RunId,
        sender_time: TimeMark,
        receiver_received: TimeMark,
        receiver_sent: TimeMark,
        receiver_boot: BootId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        receiver_monotonic: Option<MonotonicStamp>,
    },
    MobileChatSend {
        request_id: RunId,
        session_id: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reference_date: Option<String>,
    },
    MobileChatReply {
        request_id: RunId,
        session_id: String,
        reply: String,
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_summary: Option<String>,
        replied_at: TimeMark,
    },
    MobileDraftSync {
        request_id: RunId,
        drafts: Vec<MobileDraftItem>,
    },
    MobileDraftSyncAck {
        request_id: RunId,
        synced_ids: Vec<String>,
        synced_at: TimeMark,
        recent_sessions: Vec<MobileChatSessionSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile_id: Option<String>,
    },
    MobileWorkQuery {
        request_id: RunId,
    },
    MobileWorkSnapshot {
        request_id: RunId,
        as_of: TimeMark,
        tasks: Vec<MobileTaskItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status_hint: Option<String>,
        owner_ready: bool,
    },
    MobileKbQuery {
        request_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        month: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive_mode: Option<String>,
    },
    MobileKbSnapshot {
        request_id: RunId,
        profile_id: String,
        as_of: TimeMark,
        active_dates: Vec<String>,
        nodes: Vec<MobileKbNode>,
        edges: Vec<MobileKbEdge>,
        timeline_entries: Vec<MobileTimelineItem>,
        archived_count: u32,
        duplicate_suggestions_count: u32,
    },
    MobileKbMutate {
        request_id: RunId,
        op: String,
        payload_json: String,
    },
    MobileKbMutateAck {
        request_id: RunId,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<String>,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot: Option<Box<MobileKbSnapshotData>>,
    },
    MobileKbDeltaQuery {
        request_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        month: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        query: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archive_mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_etag: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        known_cursor: Option<u64>,
    },
    MobileKbDeltaSnapshot {
        request_id: RunId,
        profile_id: String,
        as_of: TimeMark,
        mode: MobileKbDeltaMode,
        etag: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_etag: Option<String>,
        cursor: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        active_dates: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        upserted_nodes: Vec<MobileKbNode>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removed_node_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        upserted_edges: Vec<MobileKbEdge>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removed_edge_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        upserted_timeline: Vec<MobileTimelineItem>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        removed_timeline_ids: Vec<String>,
        archived_count: u32,
        duplicate_suggestions_count: u32,
    },
    MobileScheduleQuery {
        request_id: RunId,
    },
    MobileScheduleSnapshot {
        request_id: RunId,
        as_of: TimeMark,
        schedule_enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snooze_until_ms: Option<i64>,
        schedules: Vec<MobileScheduleRule>,
        revision: u64,
        updated_at_ms: i64,
    },
    MobileHotwordsQuery {
        request_id: RunId,
    },
    MobileHotwordsSnapshot {
        request_id: RunId,
        as_of: TimeMark,
        hotword_correction_enabled: bool,
        hotword_use_kb_names: bool,
        hotword_fuzzy_pinyin: bool,
        hotwords: Vec<String>,
        kb_term_count: u32,
        revision: u64,
        updated_at_ms: i64,
    },
    MobileHotwordsMutate {
        request_id: RunId,
        hotword_correction_enabled: bool,
        hotword_use_kb_names: bool,
        hotword_fuzzy_pinyin: bool,
        hotwords: Vec<String>,
        client_updated_at_ms: i64,
    },
    MobileSpeakerClaim {
        request_id: RunId,
        source_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit_index: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker_cluster_id: Option<String>,
        person_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enroll_voiceprint: Option<bool>,
        claimed_at_ms: i64,
    },
    MobileSpeakerClaimAck {
        request_id: RunId,
        as_of: TimeMark,
        applied: bool,
        source_id: String,
        speaker_label: String,
        updated_units: u32,
        enrolled_voiceprint: bool,
        message: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SyncMessage {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub message_id: RunId,
    pub session_id: RunId,
    pub device_id: DeviceId,
    pub required_features: Vec<String>,
    pub body: SyncBody,
}
impl SyncMessage {
    pub fn decode(bytes: &[u8]) -> Result<Self, SyncError> {
        if bytes.len() > 1024 * 1024 {
            return Err(SyncError::Invalid);
        }
        let m: Self = serde_json::from_slice(bytes).map_err(|_| SyncError::Invalid)?;
        m.validate()?;
        Ok(m)
    }
    pub fn encode(&self) -> Result<Vec<u8>, SyncError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| SyncError::Invalid)?;
        if bytes.len() > 1024 * 1024 {
            return Err(SyncError::Invalid);
        }
        Ok(bytes)
    }
    pub fn validate(&self) -> Result<(), SyncError> {
        if self.schema_version != 1
            || self.required_features.len() > 16
            || self
                .required_features
                .iter()
                .any(|x| !FEATURES.contains(&x.as_str())
                    && x != WORK_VIEW_FEATURE
                    && x != TIMELINE_VIEW_FEATURE
                    && x != MOBILE_CHAT_FEATURE
                    && x != MOBILE_KB_FEATURE
                    && x != MOBILE_KB_DELTA_FEATURE
                    && x != MOBILE_SCHEDULE_FEATURE
                    && x != MOBILE_HOTWORDS_FEATURE
                    && x != MOBILE_SPEAKER_CLAIM_FEATURE
                    && !(matches!(x.as_str(), TASK_CACHE_RECEIPT | TIMELINE_CACHE_RECEIPT)
                        && matches!(&self.body, SyncBody::ControlApplied { .. })))
        {
            return Err(SyncError::Incompatible);
        }
        let src = |s: &SourceRef| s.validate().map_err(|_| SyncError::Invalid);
        match &self.body {
            SyncBody::Hello {
                identity, control, ..
            } => {
                control.validate()?;
                if identity.device_id != self.device_id || !digest(&identity.certificate_sha256) {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::ControlSnapshot {
                control,
                sources,
                purges,
            } => {
                control.validate()?;
                if sources.len() > 16 || purges.len() > 1000 {
                    return Err(SyncError::Invalid);
                }
                let mut seen = BTreeSet::new();
                for s in sources {
                    if s.source_id.is_empty()
                        || s.source_id.len() > 128
                        || !seen.insert(&s.source_id)
                        || (s.desired == DesiredState::Active && s.active_until.is_none())
                        || s.active_until
                            .as_ref()
                            .is_some_and(|t| t.validate().is_err())
                    {
                        return Err(SyncError::Invalid);
                    }
                }
                for p in purges {
                    if p.sources.is_empty() || p.sources.len() > 4096 {
                        return Err(SyncError::Invalid);
                    }
                    for s in &p.sources {
                        src(s)?;
                    }
                }
            }
            SyncBody::ControlApplied {
                control,
                boot_id,
                positions,
                purge_receipts,
            } => {
                control.validate()?;
                if positions.len() > 16 || purge_receipts.len() > 1000 {
                    return Err(SyncError::Invalid);
                }
                let mut seen = BTreeSet::new();
                for p in positions {
                    if p.source_id.is_empty()
                        || p.source_id.len() > 128
                        || !seen.insert(&p.source_id)
                        || p.stopped_at.as_ref().is_some_and(|m| {
                            m.elapsed_ms > MAX_WIRE_INTEGER
                                || m.device_id != self.device_id
                                || m.boot_id != *boot_id
                        })
                        || (matches!(p.observed, ObservedState::Paused | ObservedState::Stopped)
                            && p.last_source.is_some()
                            && p.stopped_at.is_none())
                    {
                        return Err(SyncError::Invalid);
                    }
                    if let Some(s) = &p.last_source {
                        src(s)?;
                        if s.device_id != self.device_id {
                            return Err(SyncError::Invalid);
                        }
                    }
                }
            }
            SyncBody::Manifest { manifest, .. } => {
                manifest.validate()?;
                if manifest.source.device_id != self.device_id {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MissingChunks {
                source,
                manifest_sha256,
                indices,
            } => {
                src(source)?;
                if !digest(manifest_sha256)
                    || indices.len() > 512
                    || indices.iter().any(|i| *i >= 512)
                    || indices.iter().collect::<BTreeSet<_>>().len() != indices.len()
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::Chunk {
                source,
                manifest_sha256,
                index,
                bytes,
                sha256,
            } => {
                src(source)?;
                if !digest(manifest_sha256)
                    || !digest(sha256)
                    || *index >= 512
                    || *bytes == 0
                    || *bytes as u64 > CHUNK_BYTES
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::Receipt { receipt } => {
                src(&receipt.source)?;
                if !digest(&receipt.manifest_sha256)
                    || matches!(receipt.receipt,ReceiptKind::ProcessedAtMemorySeq {memory_seq,..} if memory_seq==0||memory_seq>MAX_WIRE_INTEGER)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::WorkQuery { sources, .. } => {
                if sources.is_empty()
                    || !valid_work_sources(sources)
                    || sources.iter().any(|source| source.device_id != self.device_id)
                    || !self.required_features.iter().any(|f| f == WORK_VIEW_FEATURE)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::WorkSnapshot {
                control,
                memory_seq,
                as_of,
                readable_until,
                tasks,
                ..
            } => {
                control.validate()?;
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if *memory_seq > MAX_WIRE_INTEGER
                    || (!tasks.is_empty() && *memory_seq == 0)
                    || (tasks.is_empty() != readable_until.is_none())
                    || readable_until.as_ref().is_some_and(|until| {
                        until.validate().is_err() || until.utc <= as_of.utc
                    })
                    || !valid_work_tasks(tasks)
                    || !self.required_features.iter().any(|f| f == WORK_VIEW_FEATURE)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::TimelineQuery { day, .. } => {
                if !day.valid() || !self.required_features.iter().any(|f| f == TIMELINE_VIEW_FEATURE) {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::TimelineSnapshot {
                day, control, memory_seq, as_of, readable_until, events, ..
            } => {
                control.validate()?;
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !day.valid()
                    || !valid_events(events)
                    || *memory_seq > MAX_WIRE_INTEGER
                    || (!events.is_empty() && *memory_seq == 0)
                    || (events.is_empty() != readable_until.is_none())
                    || readable_until.as_ref().is_some_and(|until| {
                        until.validate().is_err() || until.utc <= as_of.utc
                    })
                    || !self.required_features.iter().any(|f| f == TIMELINE_VIEW_FEATURE)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::ClockProbe { sender_time, .. } => {
                sender_time.validate().map_err(|_| SyncError::Invalid)?;
            }
            SyncBody::ClockReply {
                sender_time,
                receiver_received,
                receiver_sent,
                receiver_boot,
                receiver_monotonic,
                ..
            } => {
                for t in [sender_time, receiver_received, receiver_sent] {
                    t.validate().map_err(|_| SyncError::Invalid)?;
                }
                if receiver_sent.utc < receiver_received.utc
                    || receiver_monotonic.as_ref().is_some_and(|m| {
                        m.device_id != self.device_id
                            || m.boot_id != *receiver_boot
                            || m.elapsed_ms > MAX_WIRE_INTEGER
                    })
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileChatSend {
                session_id,
                message,
                reference_date,
                ..
            } => {
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE)
                    || session_id.trim().is_empty()
                    || session_id.len() > 128
                    || message.trim().is_empty()
                    || message.len() > 16_384
                    || reference_date.as_ref().is_some_and(|s| s.len() > 32)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileChatReply {
                session_id,
                reply,
                provider,
                action_summary,
                replied_at,
                ..
            } => {
                replied_at.validate().map_err(|_| SyncError::Invalid)?;
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE)
                    || session_id.trim().is_empty()
                    || session_id.len() > 128
                    || reply.len() > 65_536
                    || provider.len() > 128
                    || action_summary.as_ref().is_some_and(|s| s.len() > 512)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileDraftSync { drafts, .. } => {
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE)
                    || !valid_mobile_drafts(drafts)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileDraftSyncAck {
                synced_ids,
                synced_at,
                recent_sessions,
                profile_id,
                ..
            } => {
                synced_at.validate().map_err(|_| SyncError::Invalid)?;
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE)
                    || synced_ids.len() > 64
                    || synced_ids.iter().any(|id| id.is_empty() || id.len() > 128)
                    || !valid_mobile_sessions(recent_sessions)
                    || profile_id.as_ref().is_some_and(|p| !valid_profile_id(p))
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileWorkQuery { .. } => {
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE) {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileWorkSnapshot {
                as_of,
                tasks,
                status_hint,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self.required_features.iter().any(|f| f == MOBILE_CHAT_FEATURE)
                    || !valid_mobile_tasks(tasks)
                    || status_hint.as_ref().is_some_and(|s| s.len() > 512)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbQuery {
                month,
                date,
                query,
                archive_mode,
                ..
            } => {
                if !self.required_features.iter().any(|f| f == MOBILE_KB_FEATURE)
                    || month.as_ref().is_some_and(|m| m.len() != 7)
                    || date.as_ref().is_some_and(|d| d.len() != 10)
                    || query.as_ref().is_some_and(|q| q.len() > 512)
                    || archive_mode
                        .as_ref()
                        .is_some_and(|a| !matches!(a.as_str(), "active" | "archived" | "all"))
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbSnapshot {
                profile_id,
                as_of,
                active_dates,
                nodes,
                edges,
                timeline_entries,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self.required_features.iter().any(|f| f == MOBILE_KB_FEATURE)
                    || !valid_profile_id(profile_id)
                    || !valid_active_dates(active_dates)
                    || !valid_mobile_kb_nodes(nodes)
                    || !valid_mobile_kb_edges(edges)
                    || !valid_mobile_timeline_items(timeline_entries)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbMutate {
                op, payload_json, ..
            } => {
                if !self.required_features.iter().any(|f| f == MOBILE_KB_FEATURE)
                    || op.trim().is_empty()
                    || op.len() > 64
                    || payload_json.len() > 65_536
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbMutateAck {
                item_id,
                summary,
                snapshot,
                ..
            } => {
                if !self.required_features.iter().any(|f| f == MOBILE_KB_FEATURE)
                    || item_id.as_ref().is_some_and(|id| id.is_empty() || id.len() > 65_536)
                    || summary.len() > 1024
                    || snapshot.as_ref().is_some_and(|s| !valid_mobile_kb_snapshot(s))
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbDeltaQuery {
                month,
                date,
                query,
                archive_mode,
                known_etag,
                known_cursor,
                ..
            } => {
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_KB_DELTA_FEATURE)
                    || month.as_ref().is_some_and(|m| m.len() != 7)
                    || date.as_ref().is_some_and(|d| d.len() != 10)
                    || query.as_ref().is_some_and(|q| q.len() > 512)
                    || archive_mode
                        .as_ref()
                        .is_some_and(|a| !matches!(a.as_str(), "active" | "archived" | "all"))
                    || known_etag.as_ref().is_some_and(|e| !valid_etag(e))
                    || known_cursor.is_some_and(|c| c > MAX_WIRE_INTEGER)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileKbDeltaSnapshot {
                profile_id,
                as_of,
                mode,
                etag,
                base_etag,
                cursor,
                active_dates,
                upserted_nodes,
                removed_node_ids,
                upserted_edges,
                removed_edge_ids,
                upserted_timeline,
                removed_timeline_ids,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_KB_DELTA_FEATURE)
                    || !valid_profile_id(profile_id)
                    || !valid_etag(etag)
                    || *cursor > MAX_WIRE_INTEGER
                    || base_etag.as_ref().is_some_and(|e| !valid_etag(e))
                    || !valid_active_dates(active_dates)
                    || !valid_mobile_kb_nodes(upserted_nodes)
                    || !valid_removed_ids(removed_node_ids, MAX_MOBILE_KB_NODES, 256)
                    || !valid_mobile_kb_edges(upserted_edges)
                    || !valid_removed_ids(removed_edge_ids, MAX_MOBILE_KB_EDGES, 256)
                    || !valid_mobile_timeline_items(upserted_timeline)
                    || !valid_removed_ids(removed_timeline_ids, MAX_MOBILE_KB_TIMELINE, 128)
                {
                    return Err(SyncError::Invalid);
                }
                match mode {
                    MobileKbDeltaMode::NotModified => {
                        if base_etag.is_some()
                            || !active_dates.is_empty()
                            || !upserted_nodes.is_empty()
                            || !removed_node_ids.is_empty()
                            || !upserted_edges.is_empty()
                            || !removed_edge_ids.is_empty()
                            || !upserted_timeline.is_empty()
                            || !removed_timeline_ids.is_empty()
                        {
                            return Err(SyncError::Invalid);
                        }
                    }
                    MobileKbDeltaMode::Delta => {
                        if base_etag.is_none() {
                            return Err(SyncError::Invalid);
                        }
                    }
                    MobileKbDeltaMode::Full => {
                        if base_etag.is_some()
                            || !removed_node_ids.is_empty()
                            || !removed_edge_ids.is_empty()
                            || !removed_timeline_ids.is_empty()
                        {
                            return Err(SyncError::Invalid);
                        }
                    }
                }
            }
            SyncBody::MobileScheduleQuery { .. } => {
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_SCHEDULE_FEATURE)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileScheduleSnapshot {
                as_of,
                snooze_until_ms,
                schedules,
                updated_at_ms,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_SCHEDULE_FEATURE)
                    || snooze_until_ms.is_some_and(|ts| ts < 0)
                    || *updated_at_ms < 0
                    || !valid_mobile_schedule_rules(schedules)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileHotwordsQuery { .. } => {
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_HOTWORDS_FEATURE)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileHotwordsSnapshot {
                as_of,
                hotwords,
                updated_at_ms,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_HOTWORDS_FEATURE)
                    || *updated_at_ms < 0
                    || !valid_mobile_hotwords(hotwords)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileHotwordsMutate {
                hotwords,
                client_updated_at_ms,
                ..
            } => {
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_HOTWORDS_FEATURE)
                    || *client_updated_at_ms < 0
                    || !valid_mobile_hotwords(hotwords)
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileSpeakerClaim {
                source_id,
                speaker_cluster_id,
                person_name,
                claimed_at_ms,
                ..
            } => {
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_SPEAKER_CLAIM_FEATURE)
                    || *claimed_at_ms < 0
                    || !valid_speaker_claim_source_id(source_id)
                    || !valid_speaker_claim_person_name(person_name)
                    || speaker_cluster_id
                        .as_deref()
                        .is_some_and(|c| !valid_speaker_claim_cluster_id(c))
                {
                    return Err(SyncError::Invalid);
                }
            }
            SyncBody::MobileSpeakerClaimAck {
                as_of,
                applied,
                source_id,
                speaker_label,
                message,
                ..
            } => {
                as_of.validate().map_err(|_| SyncError::Invalid)?;
                if !self
                    .required_features
                    .iter()
                    .any(|f| f == MOBILE_SPEAKER_CLAIM_FEATURE)
                    || !valid_speaker_claim_source_id(source_id)
                    || !valid_speaker_claim_label(speaker_label, *applied)
                    || !valid_speaker_claim_message(message)
                {
                    return Err(SyncError::Invalid);
                }
            }
        }
        Ok(())
    }
}
/// Local display projection. An authenticated transport must first bind issuer,
/// source and manifest; this helper is not an authorization or persistence proof.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceiptProgress {
    pub saved_on_phone: bool,
    pub stored_on_primary: bool,
    pub processed_at_memory_seq: Option<u64>,
    pub storage_receipt: Option<RunId>,
}
impl ReceiptProgress {
    pub fn transport_sent(&mut self) {} // bytes on the wire confer no durability
    pub fn apply(&mut self, receipt: &ReceiptKind) -> Result<(), SyncError> {
        match receipt {
            ReceiptKind::SavedOnPhone {} => self.saved_on_phone = true,
            ReceiptKind::StoredOnPrimary { storage_receipt } => {
                if self.storage_receipt.is_some_and(|r| r != *storage_receipt) {
                    return Err(SyncError::Invalid);
                }
                self.storage_receipt = Some(*storage_receipt);
                self.stored_on_primary = true;
            }
            ReceiptKind::ProcessedAtMemorySeq {
                storage_receipt,
                memory_seq,
            } => {
                if !self.stored_on_primary
                    || self.storage_receipt != Some(*storage_receipt)
                    || *memory_seq == 0
                    || *memory_seq > MAX_WIRE_INTEGER
                {
                    return Err(SyncError::Invalid);
                }
                self.processed_at_memory_seq =
                    Some(self.processed_at_memory_seq.unwrap_or(0).max(*memory_seq));
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPhase {
    ControlsPending,
    ReadyForContent,
    Revoked,
}
pub struct SessionOrder {
    required: ControlVersion,
    phase: SessionPhase,
}
impl SessionOrder {
    pub fn authenticated(required: ControlVersion) -> Result<Self, SyncError> {
        required.validate()?;
        Ok(Self {
            required,
            phase: SessionPhase::ControlsPending,
        })
    }
    pub fn acknowledge(&mut self, control: &ControlVersion) -> Result<(), SyncError> {
        if self.phase == SessionPhase::Revoked || self.required != *control {
            return Err(SyncError::ControlsPending);
        }
        self.phase = SessionPhase::ReadyForContent;
        Ok(())
    }
    pub fn replace_controls(&mut self, control: ControlVersion) -> Result<(), SyncError> {
        control.validate()?;
        if self.phase == SessionPhase::Revoked
            || control.version <= self.required.version
            || control.epochs.policy < self.required.epochs.policy
            || control.epochs.deletion < self.required.epochs.deletion
        {
            return Err(SyncError::Invalid);
        }
        self.required = control;
        self.phase = SessionPhase::ControlsPending;
        Ok(())
    }
    pub fn revoke(&mut self) {
        self.phase = SessionPhase::Revoked;
    }
    pub fn permit_content(&self) -> Result<(), SyncError> {
        if self.phase == SessionPhase::ReadyForContent {
            Ok(())
        } else {
            Err(SyncError::ControlsPending)
        }
    }
}
