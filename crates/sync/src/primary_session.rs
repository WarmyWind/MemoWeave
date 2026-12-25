//! Production authenticated protocol consumer. No manufactured durable or processed acknowledgments.
use crate::{clock_watermark::ClockEstimate, transfers::*, transport::AuthenticatedChannel, *};
use crate::cache_receipts::{CacheReceipts, TASK_CACHE_RECEIPT, TIMELINE_CACHE_RECEIPT};
use crate::work_view::{PhoneTaskView, WORK_VIEW_FEATURE};
use crate::timeline_view::{PhoneTimelineEvent, TIMELINE_VIEW_FEATURE, TimelineDay};
use crate::mobile_chat::{
    MOBILE_CHAT_FEATURE, MobileChatSessionSummary, MobileDraftItem, MobileTaskItem,
};
use crate::mobile_kb::{
    KbDeltaCache, KbDeltaScopeKey, MOBILE_KB_DELTA_FEATURE, MOBILE_KB_FEATURE, MobileKbSnapshotData,
};
use crate::mobile_hotwords::{
    MOBILE_HOTWORDS_FEATURE, MobileHotwordsMutation, MobileHotwordsSnapshotData,
};
use crate::mobile_schedule::{MOBILE_SCHEDULE_FEATURE, MobileScheduleSnapshotData};
use crate::mobile_speaker_claim::{
    MOBILE_SPEAKER_CLAIM_FEATURE, MobileSpeakerClaimAckData, MobileSpeakerClaimRequest,
};
use memoweave_domain::*;
use memoweave_policy::{DesiredState, ObservedState};
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

fn kb_delta_cache() -> &'static Mutex<KbDeltaCache> {
    static CACHE: OnceLock<Mutex<KbDeltaCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(KbDeltaCache::default()))
}

#[derive(Debug, thiserror::Error)]
pub enum PrimarySessionError {
    #[error("sync channel closed or revoked")]
    Channel,
    #[error("sync protocol rejected")]
    Protocol,
    #[error(transparent)]
    Transfer(#[from] TransferError),
}
type Result<T> = std::result::Result<T, PrimarySessionError>;
#[derive(Clone)]
pub struct PrimaryControls {
    pub control: ControlVersion,
    pub retention_revision: u64,
    pub sources: Vec<SourceControl>,
    pub purges: Vec<DevicePurge>,
}
impl PrimaryControls {
    pub(crate) fn body(&self) -> SyncBody {
        SyncBody::ControlSnapshot {
            control: self.control.clone(),
            sources: self.sources.clone(),
            purges: self.purges.clone(),
        }
    }
    fn hash(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        Ok(format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(
                    &serde_json::to_value(self.body())
                        .map_err(|_| PrimarySessionError::Protocol)?
                )
                .map_err(|_| PrimarySessionError::Protocol)?
            )
        ))
    }
}
pub type ControlProvider =
    Arc<dyn Fn(DeviceId) -> std::result::Result<PrimaryControls, TransferError> + Send + Sync>;
pub type WorkViewProvider = Arc<
    dyn Fn(DeviceId, &[SourceRef]) -> std::result::Result<ReadProjection<PhoneTaskView>, TransferError>
        + Send
        + Sync,
>;
pub type TimelineProvider = Arc<
    dyn Fn(DeviceId, &TimelineDay) -> std::result::Result<ReadProjection<PhoneTimelineEvent>, TransferError>
        + Send
        + Sync,
>;

pub trait MobileCompanionProvider: Send + Sync {
    fn chat(
        &self,
        device: DeviceId,
        session_id: &str,
        message: &str,
        reference_date: Option<&str>,
    ) -> std::result::Result<(String, String, Option<String>), TransferError>;
    fn sync_drafts(
        &self,
        device: DeviceId,
        drafts: &[MobileDraftItem],
    ) -> std::result::Result<(Vec<String>, Vec<MobileChatSessionSummary>), TransferError>;
    fn work_tasks(
        &self,
        device: DeviceId,
    ) -> std::result::Result<(Vec<MobileTaskItem>, Option<String>, bool), TransferError>;
    fn profile_id(&self) -> Option<String> {
        None
    }
    fn kb_query(
        &self,
        _device: DeviceId,
        _month: Option<&str>,
        _date: Option<&str>,
        _query: Option<&str>,
        _archive_mode: Option<&str>,
    ) -> std::result::Result<MobileKbSnapshotData, TransferError> {
        Err(TransferError::Denied)
    }
    fn kb_mutate(
        &self,
        _device: DeviceId,
        _op: &str,
        _payload_json: &str,
    ) -> std::result::Result<(bool, Option<String>, String, Option<MobileKbSnapshotData>), TransferError>
    {
        Err(TransferError::Denied)
    }
    fn schedule_query(
        &self,
        _device: DeviceId,
    ) -> std::result::Result<MobileScheduleSnapshotData, TransferError> {
        Err(TransferError::Denied)
    }
    fn hotwords_query(
        &self,
        _device: DeviceId,
    ) -> std::result::Result<MobileHotwordsSnapshotData, TransferError> {
        Err(TransferError::Denied)
    }
    fn hotwords_mutate(
        &self,
        _device: DeviceId,
        _mutation: &MobileHotwordsMutation,
    ) -> std::result::Result<MobileHotwordsSnapshotData, TransferError> {
        Err(TransferError::Denied)
    }
    fn speaker_claim(
        &self,
        _device: DeviceId,
        _claim: &MobileSpeakerClaimRequest,
    ) -> std::result::Result<MobileSpeakerClaimAckData, TransferError> {
        Err(TransferError::Denied)
    }
}

pub struct ReadProjection<T> {
    pub memory_seq: u64,
    pub readable_until: Option<TimeMark>,
    pub items: Vec<T>,
    pub truncated: bool,
    pub still_current: Box<dyn Fn() -> bool>,
}
/// Verified phone response for a specific active trust generation and control
/// snapshot. An unavailable input still reports unavailable through this port.
pub struct AppliedPhoneControl {
    pub device: DeviceId,
    pub trust_generation: u64,
    pub phone_boot: BootId,
    pub control: ControlVersion,
    pub positions: Vec<StopPosition>,
    pub purge_receipts: Vec<RunId>,
    pub retention_revision: u64,
    pub cache_receipts: CacheReceipts,
}
pub struct PrimarySession {
    pub device_id: DeviceId,
    pub boot_id: BootId,
    pub certificate_sha256: String,
    pub controls: ControlProvider,
    pub transfers: Arc<TransferStore>,
    pub work_view: Option<WorkViewProvider>,
    pub timeline: Option<TimelineProvider>,
    pub mobile_companion: Option<Arc<dyn MobileCompanionProvider>>,
}
fn now() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "UTC".into(),
        uncertainty_ms: 1,
    }
}
impl PrimarySession {
    fn send(
        &self,
        channel: &mut AuthenticatedChannel,
        session_id: RunId,
        body: SyncBody,
    ) -> Result<()> {
        let mut required_features: Vec<String> = FEATURES.iter().map(|s| (*s).into()).collect();
        match &body {
            SyncBody::WorkSnapshot { .. } => required_features.push(WORK_VIEW_FEATURE.into()),
            SyncBody::TimelineSnapshot { .. } => required_features.push(TIMELINE_VIEW_FEATURE.into()),
            SyncBody::MobileChatReply { .. }
            | SyncBody::MobileDraftSyncAck { .. }
            | SyncBody::MobileWorkSnapshot { .. } => {
                required_features.push(MOBILE_CHAT_FEATURE.into())
            }
            SyncBody::MobileKbSnapshot { .. } | SyncBody::MobileKbMutateAck { .. } => {
                required_features.push(MOBILE_KB_FEATURE.into())
            }
            SyncBody::MobileKbDeltaSnapshot { .. } => {
                required_features.push(MOBILE_KB_DELTA_FEATURE.into())
            }
            SyncBody::MobileScheduleSnapshot { .. } => {
                required_features.push(MOBILE_SCHEDULE_FEATURE.into())
            }
            SyncBody::MobileHotwordsSnapshot { .. } => {
                required_features.push(MOBILE_HOTWORDS_FEATURE.into())
            }
            SyncBody::MobileSpeakerClaimAck { .. } => {
                required_features.push(MOBILE_SPEAKER_CLAIM_FEATURE.into())
            }
            _ => (),
        }
        let message = SyncMessage {
            schema_version: 1,
            message_id: RunId::new(),
            session_id,
            device_id: self.device_id,
            required_features,
            body,
        };
        channel
            .send(
                &message
                    .encode()
                    .map_err(|_| PrimarySessionError::Protocol)?,
            )
            .map_err(|_| PrimarySessionError::Channel)
    }
    fn receive(&self, channel: &mut AuthenticatedChannel, session: RunId) -> Result<SyncMessage> {
        let raw = channel
            .receive()
            .map_err(|_| PrimarySessionError::Channel)?;
        let message = SyncMessage::decode(&raw).map_err(|_| PrimarySessionError::Protocol)?;
        if message.device_id != channel.device_id() || message.session_id != session {
            return Err(PrimarySessionError::Protocol);
        }
        Ok(message)
    }
    /// One bounded connection. The host accepts subsequent connections independently of parsing workers.
    pub fn serve(&self, channel: AuthenticatedChannel, max_frames: u32) -> Result<()> {
        self.serve_observed(channel, max_frames, |_| {})
    }
    pub fn serve_observed(
        &self,
        mut channel: AuthenticatedChannel,
        max_frames: u32,
        observe: impl Fn(AppliedPhoneControl),
    ) -> Result<()> {
        let raw = channel
            .receive()
            .map_err(|_| PrimarySessionError::Channel)?;
        let hello = SyncMessage::decode(&raw).map_err(|_| PrimarySessionError::Protocol)?;
        let SyncBody::Hello {
            identity,
            boot_id: phone_boot,
            ..
        } = &hello.body
        else {
            return Err(PrimarySessionError::Protocol);
        };
        if hello.device_id != channel.device_id() || identity.role != DeviceRole::Phone {
            return Err(PrimarySessionError::Protocol);
        }
        let session = hello.session_id;
        let device = channel.device_id();
        let probe = self.receive(&mut channel, session)?;
        let SyncBody::ClockProbe {
            probe_id,
            sender_time,
            sender_boot,
        } = probe.body
        else {
            return Err(PrimarySessionError::Protocol);
        };
        if sender_boot != *phone_boot {
            return Err(PrimarySessionError::Protocol);
        }
        let received = now();
        self.send(
            &mut channel,
            session,
            SyncBody::ClockReply {
                probe_id,
                sender_time,
                receiver_received: received,
                receiver_sent: now(),
                receiver_boot: self.boot_id,
                receiver_monotonic: None,
            },
        )?;
        if hello
            .required_features
            .iter()
            .any(|f| f == "primary-clock-v1")
        {
            let probe_id = RunId::new();
            let sent = now();
            let elapsed = Instant::now();
            self.send(
                &mut channel,
                session,
                SyncBody::ClockProbe {
                    probe_id,
                    sender_time: sent.clone(),
                    sender_boot: self.boot_id,
                },
            )?;
            let response = self.receive(&mut channel, session)?;
            let received = now();
            let SyncBody::ClockReply {
                probe_id: echo,
                sender_time,
                receiver_received,
                receiver_sent,
                receiver_boot,
                receiver_monotonic: Some(position),
            } = response.body
            else {
                return Err(PrimarySessionError::Protocol);
            };
            if echo != probe_id || sender_time != sent || receiver_boot != *phone_boot {
                return Err(PrimarySessionError::Protocol);
            }
            let estimate = ClockEstimate::from_primary_exchange(
                &sent,
                &receiver_received,
                &receiver_sent,
                &received,
                &position,
                elapsed.elapsed().as_millis() as u64,
            )
            .ok_or(PrimarySessionError::Protocol)?;
            channel
                .check_current()
                .map_err(|_| PrimarySessionError::Channel)?;
            self.transfers.record_clock(device, &estimate)?;
        }
        let controls = (self.controls)(device)?;
        let hash = controls.hash()?;
        self.send(&mut channel, session, controls.body())?;
        let ack = self.receive(&mut channel, session)?;
        let cache_receipts = CacheReceipts {
            tasks: ack.required_features.iter().any(|f| f == TASK_CACHE_RECEIPT),
            timeline: ack.required_features.iter().any(|f| f == TIMELINE_CACHE_RECEIPT),
        };
        if cache_receipts.any() && !channel.supports_cache_receipts() {
            return Err(PrimarySessionError::Protocol);
        }
        let SyncBody::ControlApplied {
            control,
            boot_id,
            positions,
            purge_receipts,
        } = ack.body
        else {
            return Err(PrimarySessionError::Protocol);
        };
        if boot_id != *phone_boot
            || control != controls.control
            || positions.len() != controls.sources.len()
            || purge_receipts.len() != controls.purges.len()
            || controls.sources.iter().any(|source| {
                !positions.iter().any(|p| {
                    p.source_id == source.source_id
                        && (source.desired == DesiredState::Active
                            || p.observed != ObservedState::Active)
                })
            })
            || controls
                .purges
                .iter()
                .any(|p| !purge_receipts.contains(&p.operation_id))
            || purge_receipts.iter().any(|receipt| {
                !controls
                    .purges
                    .iter()
                    .any(|purge| purge.operation_id == *receipt)
            })
        {
            return Err(PrimarySessionError::Protocol);
        }
        let mut order = SessionOrder::authenticated(controls.control.clone())
            .map_err(|_| PrimarySessionError::Protocol)?;
        order
            .acknowledge(&control)
            .map_err(|_| PrimarySessionError::Protocol)?;
        let latest = (self.controls)(device)?;
        if latest.hash()? != hash {
            self.send(&mut channel, session, latest.body())?;
            return Ok(());
        }
        channel
            .check_current()
            .map_err(|_| PrimarySessionError::Channel)?;
        observe(AppliedPhoneControl {
            device,
            trust_generation: channel.trust_generation(),
            phone_boot: boot_id,
            control,
            positions,
            purge_receipts,
            retention_revision: controls.retention_revision,
            cache_receipts,
        });
        if !controls.purges.is_empty() {
            // Reconnect after this receipt so the next control snapshot can
            // confirm remaining cleanup before any content is offered.
            return Ok(());
        }
        let session_live = channel.transfer_permit();
        for _ in 0..max_frames.min(10000) {
            let request = self.receive(&mut channel, session)?;
            let latest = (self.controls)(device)?;
            if latest.hash()? != hash {
                self.send(&mut channel, session, latest.body())?;
                return Ok(());
            }
            order
                .permit_content()
                .map_err(|_| PrimarySessionError::Protocol)?;
            match request.body {
                SyncBody::WorkQuery {
                    request_id,
                    sources,
                } => {
                    let provider = self.work_view.as_ref().ok_or(PrimarySessionError::Protocol)?;
                    let allowed = self.transfers.processed_for_work(device, &sources)?;
                    let projection = provider(device, &allowed)?;
                    if projection.items.iter().any(|task| {
                        task.sources.iter().any(|source| !allowed.contains(source))
                    }) {
                        return Err(PrimarySessionError::Protocol);
                    }
                    let latest = (self.controls)(device)?;
                    if latest.hash()? != hash {
                        self.send(&mut channel, session, latest.body())?;
                        return Ok(());
                    }
                    if !(projection.still_current)() {
                        return Err(PrimarySessionError::Protocol);
                    }
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::WorkSnapshot {
                            request_id,
                            control: controls.control.clone(),
                            memory_seq: projection.memory_seq,
                            as_of: now(),
                            readable_until: projection.readable_until,
                            tasks: projection.items,
                            truncated: projection.truncated,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::TimelineQuery { request_id, day } => {
                    let provider = self.timeline.as_ref().ok_or(PrimarySessionError::Protocol)?;
                    let projection = provider(device, &day)?;
                    let latest = (self.controls)(device)?;
                    if latest.hash()? != hash {
                        self.send(&mut channel, session, latest.body())?;
                        return Ok(());
                    }
                    if !(projection.still_current)() {
                        return Err(PrimarySessionError::Protocol);
                    }
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::TimelineSnapshot {
                            request_id,
                            day,
                            control: controls.control.clone(),
                            memory_seq: projection.memory_seq,
                            as_of: now(),
                            readable_until: projection.readable_until,
                            events: projection.items,
                            truncated: projection.truncated,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::Manifest {
                    manifest,
                    known_storage_receipt,
                } => {
                    let is_prior_gen_trusted = |ch: &AuthenticatedChannel,
                                                m: &SourceManifest|
                     -> bool {
                        ch.trust_generation() > 1
                            && m.source.device_id == device
                            && m.use_scope == memoweave_policy::UseScope::LongTerm
                            && ch.check_current().is_ok()
                            && self.transfers.authorizes_prior_generation_capture(
                                device,
                                ch.trust_generation(),
                                &m.control,
                            )
                    };
                    if let Some(known) = known_storage_receipt {
                        match self.transfers.known_receipt_checked(
                            device,
                            &manifest,
                            known,
                            session_live.as_ref(),
                        ) {
                            Ok(receipt) => {
                                self.send(&mut channel, session, SyncBody::Receipt { receipt })?;
                                continue;
                            }
                            Err(TransferError::Denied)
                                if is_prior_gen_trusted(&channel, &manifest) =>
                            {
                                // Same trusted device re-paired (gen N-1 -> gen N): skip
                                // prior-generation receipt check cleanly without tearing down TLS.
                                self.send(
                                    &mut channel,
                                    session,
                                    SyncBody::MissingChunks {
                                        source: manifest.source.clone(),
                                        manifest_sha256: manifest
                                            .canonical_sha256()
                                            .map_err(|_| PrimarySessionError::Protocol)?,
                                        indices: vec![],
                                    },
                                )?;
                                continue;
                            }
                            Err(err) => return Err(err.into()),
                        }
                    }
                    let position = match self.transfers.begin_checked(
                        device,
                        &manifest,
                        now(),
                        session_live.as_ref(),
                    ) {
                        Err(TransferError::RemovedRecording) => {
                            self.send(
                                &mut channel,
                                session,
                                SyncBody::MissingChunks {
                                    source: manifest.source.clone(),
                                    manifest_sha256: manifest
                                        .canonical_sha256()
                                        .map_err(|_| PrimarySessionError::Protocol)?,
                                    indices: vec![],
                                },
                            )?;
                            continue;
                        }
                        Err(TransferError::Denied)
                            if is_prior_gen_trusted(&channel, &manifest) =>
                        {
                            // Same trusted device re-paired (gen N-1 -> gen N): return a
                            // schema-valid empty MissingChunks skip response so Android
                            // advances cleanly past stale gen-(N-1) manifests without EOF deadlock.
                            self.send(
                                &mut channel,
                                session,
                                SyncBody::MissingChunks {
                                    source: manifest.source.clone(),
                                    manifest_sha256: manifest
                                        .canonical_sha256()
                                        .map_err(|_| PrimarySessionError::Protocol)?,
                                    indices: vec![],
                                },
                            )?;
                            continue;
                        }
                        result => result?,
                    };
                    let receipt = if let Some(processed) = position.processed {
                        processed
                    } else if let Some(stored) = position.stored {
                        stored
                    } else if position.missing.is_empty() {
                        match self.transfers.finalize_checked(
                            device,
                            &manifest.source,
                            &manifest
                                .canonical_sha256()
                                .map_err(|_| PrimarySessionError::Protocol)?,
                            session_live.clone(),
                        ) {
                            Ok(receipt) => receipt,
                            Err(TransferError::RemovedRecording) => {
                                self.send(
                                    &mut channel,
                                    session,
                                    SyncBody::MissingChunks {
                                        source: manifest.source.clone(),
                                        manifest_sha256: manifest
                                            .canonical_sha256()
                                            .map_err(|_| PrimarySessionError::Protocol)?,
                                        indices: vec![],
                                    },
                                )?;
                                continue;
                            }
                            Err(TransferError::Denied)
                                if is_prior_gen_trusted(&channel, &manifest) =>
                            {
                                self.send(
                                    &mut channel,
                                    session,
                                    SyncBody::MissingChunks {
                                        source: manifest.source.clone(),
                                        manifest_sha256: manifest
                                            .canonical_sha256()
                                            .map_err(|_| PrimarySessionError::Protocol)?,
                                        indices: vec![],
                                    },
                                )?;
                                continue;
                            }
                            Err(err) => return Err(err.into()),
                        }
                    } else {
                        self.send(
                            &mut channel,
                            session,
                            SyncBody::MissingChunks {
                                source: manifest.source.clone(),
                                manifest_sha256: manifest
                                    .canonical_sha256()
                                    .map_err(|_| PrimarySessionError::Protocol)?,
                                indices: position.missing,
                            },
                        )?;
                        continue;
                    };
                    self.send(&mut channel, session, SyncBody::Receipt { receipt })?;
                }
                SyncBody::Chunk {
                    source,
                    manifest_sha256,
                    index,
                    bytes,
                    sha256,
                } => {
                    let raw = channel
                        .receive()
                        .map_err(|_| PrimarySessionError::Channel)?;
                    use sha2::{Digest, Sha256};
                    if raw.len() != bytes as usize
                        || format!("{:x}", Sha256::digest(&raw)) != sha256
                    {
                        return Err(PrimarySessionError::Protocol);
                    }
                    if (self.controls)(device)?.hash()? != hash {
                        return Err(PrimarySessionError::Protocol);
                    }
                    self.transfers.put_chunk_checked(
                        device,
                        &source,
                        &manifest_sha256,
                        index,
                        &raw,
                        session_live.as_ref(),
                    )?;
                    let position = self.transfers.position(device, &source, &manifest_sha256)?;
                    if position.missing.is_empty() {
                        let receipt = self.transfers.finalize_checked(
                            device,
                            &source,
                            &manifest_sha256,
                            session_live.clone(),
                        )?;
                        self.send(&mut channel, session, SyncBody::Receipt { receipt })?;
                    } else {
                        self.send(
                            &mut channel,
                            session,
                            SyncBody::MissingChunks {
                                source,
                                manifest_sha256,
                                indices: position.missing,
                            },
                        )?;
                    }
                }
                SyncBody::MobileChatSend {
                    request_id,
                    session_id,
                    message,
                    reference_date,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let (reply, provider_label, action_summary) =
                        provider.chat(device, &session_id, &message, reference_date.as_deref())?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileChatReply {
                            request_id,
                            session_id,
                            reply,
                            provider: provider_label,
                            action_summary,
                            replied_at: now(),
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileDraftSync { request_id, drafts } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let (synced_ids, recent_sessions) = provider.sync_drafts(device, &drafts)?;
                    let profile_id = provider.profile_id();
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileDraftSyncAck {
                            request_id,
                            synced_ids,
                            synced_at: now(),
                            recent_sessions,
                            profile_id,
                        },
                    )?;
                    continue;
                }
                SyncBody::MobileWorkQuery { request_id } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let (tasks, status_hint, owner_ready) = provider.work_tasks(device)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileWorkSnapshot {
                            request_id,
                            as_of: now(),
                            tasks,
                            status_hint,
                            owner_ready,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileKbQuery {
                    request_id,
                    month,
                    date,
                    query,
                    archive_mode,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let snap = provider.kb_query(
                        device,
                        month.as_deref(),
                        date.as_deref(),
                        query.as_deref(),
                        archive_mode.as_deref(),
                    )?;
                    if let Ok(mut cache) = kb_delta_cache().lock() {
                        let scope_key = KbDeltaScopeKey {
                            host_device_id: self.device_id,
                            phone_device_id: device,
                            month,
                            date,
                            query,
                            archive_mode,
                        };
                        cache.record_snapshot(scope_key, snap.clone());
                    }
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileKbSnapshot {
                            request_id,
                            profile_id: snap.profile_id,
                            as_of: now(),
                            active_dates: snap.active_dates,
                            nodes: snap.nodes,
                            edges: snap.edges,
                            timeline_entries: snap.timeline_entries,
                            archived_count: snap.archived_count,
                            duplicate_suggestions_count: snap.duplicate_suggestions_count,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileKbDeltaQuery {
                    request_id,
                    month,
                    date,
                    query,
                    archive_mode,
                    known_etag,
                    known_cursor: _,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let snap = provider.kb_query(
                        device,
                        month.as_deref(),
                        date.as_deref(),
                        query.as_deref(),
                        archive_mode.as_deref(),
                    )?;
                    let scope_key = KbDeltaScopeKey {
                        host_device_id: self.device_id,
                        phone_device_id: device,
                        month,
                        date,
                        query,
                        archive_mode,
                    };
                    let delta = match kb_delta_cache().lock() {
                        Ok(mut cache) => {
                            cache.negotiate_delta(scope_key, known_etag.as_deref(), snap)
                        }
                        Err(_) => {
                            let etag = snap.canonical_etag();
                            crate::mobile_kb::MobileKbDeltaPayload::full(snap, etag, 1)
                        }
                    };
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileKbDeltaSnapshot {
                            request_id,
                            profile_id: delta.profile_id,
                            as_of: now(),
                            mode: delta.mode,
                            etag: delta.etag,
                            base_etag: delta.base_etag,
                            cursor: delta.cursor,
                            active_dates: delta.active_dates,
                            upserted_nodes: delta.upserted_nodes,
                            removed_node_ids: delta.removed_node_ids,
                            upserted_edges: delta.upserted_edges,
                            removed_edge_ids: delta.removed_edge_ids,
                            upserted_timeline: delta.upserted_timeline,
                            removed_timeline_ids: delta.removed_timeline_ids,
                            archived_count: delta.archived_count,
                            duplicate_suggestions_count: delta.duplicate_suggestions_count,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileKbMutate {
                    request_id,
                    op,
                    payload_json,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let (ok, item_id, summary, snapshot) =
                        provider.kb_mutate(device, &op, &payload_json)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileKbMutateAck {
                            request_id,
                            ok,
                            item_id,
                            summary,
                            snapshot: snapshot.map(Box::new),
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileScheduleQuery { request_id } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let snap = provider.schedule_query(device)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileScheduleSnapshot {
                            request_id,
                            as_of: now(),
                            schedule_enabled: snap.schedule_enabled,
                            snooze_until_ms: snap.snooze_until_ms,
                            schedules: snap.schedules,
                            revision: snap.revision,
                            updated_at_ms: snap.updated_at_ms,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileHotwordsQuery { request_id } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let snap = provider.hotwords_query(device)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileHotwordsSnapshot {
                            request_id,
                            as_of: now(),
                            hotword_correction_enabled: snap.hotword_correction_enabled,
                            hotword_use_kb_names: snap.hotword_use_kb_names,
                            hotword_fuzzy_pinyin: snap.hotword_fuzzy_pinyin,
                            hotwords: snap.hotwords,
                            kb_term_count: snap.kb_term_count,
                            revision: snap.revision,
                            updated_at_ms: snap.updated_at_ms,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileHotwordsMutate {
                    request_id,
                    hotword_correction_enabled,
                    hotword_use_kb_names,
                    hotword_fuzzy_pinyin,
                    hotwords,
                    client_updated_at_ms,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let mutation = MobileHotwordsMutation {
                        hotword_correction_enabled,
                        hotword_use_kb_names,
                        hotword_fuzzy_pinyin,
                        hotwords,
                        client_updated_at_ms,
                    };
                    let snap = provider.hotwords_mutate(device, &mutation)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileHotwordsSnapshot {
                            request_id,
                            as_of: now(),
                            hotword_correction_enabled: snap.hotword_correction_enabled,
                            hotword_use_kb_names: snap.hotword_use_kb_names,
                            hotword_fuzzy_pinyin: snap.hotword_fuzzy_pinyin,
                            hotwords: snap.hotwords,
                            kb_term_count: snap.kb_term_count,
                            revision: snap.revision,
                            updated_at_ms: snap.updated_at_ms,
                        },
                    )?;
                    return Ok(());
                }
                SyncBody::MobileSpeakerClaim {
                    request_id,
                    source_id,
                    unit_index,
                    speaker_cluster_id,
                    person_name,
                    enroll_voiceprint,
                    claimed_at_ms,
                } => {
                    let provider = self
                        .mobile_companion
                        .as_ref()
                        .ok_or(PrimarySessionError::Protocol)?;
                    let req = MobileSpeakerClaimRequest {
                        source_id,
                        unit_index,
                        speaker_cluster_id,
                        person_name,
                        enroll_voiceprint,
                        claimed_at_ms,
                    };
                    let ack = provider.speaker_claim(device, &req)?;
                    self.send(
                        &mut channel,
                        session,
                        SyncBody::MobileSpeakerClaimAck {
                            request_id,
                            as_of: now(),
                            applied: ack.applied,
                            source_id: ack.source_id,
                            speaker_label: ack.speaker_label,
                            updated_units: ack.updated_units,
                            enrolled_voiceprint: ack.enrolled_voiceprint,
                            message: ack.message,
                        },
                    )?;
                    return Ok(());
                }
                _ => return Err(PrimarySessionError::Protocol),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        control_ledger::{ControlAuthority, ControlLedger},
        device_trust::DeviceTrust,
        pairing::PairingWindow,
        transport::{EnabledEndpoint, HostIdentity, PhoneChannel, PhoneIdentity, fingerprint},
    };
    use memoweave_ingestion::SourceStore;
    use memoweave_policy::UseScope;
    use memoweave_storage::{BlobStore, MigrationRegistry, ProfileKey, Storage};
    use std::thread;

    fn send_msg(client: &mut PhoneChannel, device: DeviceId, session: RunId, body: SyncBody) {
        client
            .send(
                &SyncMessage {
                    schema_version: 1,
                    message_id: RunId::new(),
                    session_id: session,
                    device_id: device,
                    required_features: FEATURES.iter().map(|s| (*s).into()).collect(),
                    body,
                }
                .encode()
                .unwrap(),
            )
            .unwrap();
    }

    fn recv_body(client: &mut PhoneChannel) -> SyncBody {
        SyncMessage::decode(&client.receive().unwrap())
            .unwrap()
            .body
    }

    fn make_manifest(
        device: DeviceId,
        stream: StreamId,
        seq: u64,
        control: ControlVersion,
        raw: &[u8],
    ) -> SourceManifest {
        let at = now();
        SourceManifest {
            source: SourceRef {
                device_id: device,
                stream_id: stream,
                sequence: seq,
            },
            kind: SourceKind::Microphone,
            time: TemporalContext {
                occurred: OccurrenceTime::Known { at: at.clone() },
                captured_at: at.clone(),
                received_at: at.clone(),
                recorded_at: at,
                valid: None,
                monotonic: None,
            },
            use_scope: UseScope::LongTerm,
            control,
            mime_type: "audio/ogg".into(),
            total_bytes: raw.len() as u64,
            content_sha256: fingerprint(raw),
            chunks: vec![ChunkDigest {
                index: 0,
                bytes: raw.len() as u32,
                sha256: fingerprint(raw),
            }],
            audio_layout: Some(AudioLayout {
                sample_rate: 16_000,
                input_start: 0,
                input_end: 16_000,
                core_start: 320,
                core_end: 15_680,
                quality: AudioQuality::Normal,
            }),
        }
    }

    #[test]
    fn p0_06_repair_gen1_to_gen2_pending_gen1_manifest_does_not_teardown_tls_session() {
        let dir = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [91; 32]);
        let mut reg = MigrationRegistry::default();
        for m in [
            crate::device_trust::migration(),
            crate::transfers::migration(),
            crate::control_ledger::migration(),
            crate::control_ledger::capture_authority_migration(),
            crate::purge_ledger::migration(),
            crate::transfers::recording_lookup_migration(),
            crate::cache_receipts::migration(),
            memoweave_ingestion::migration(),
        ] {
            reg.register(m).unwrap();
        }
        let db = Storage::open(
            dir.path().join("repair.db"),
            key.database_key().unwrap(),
            &reg,
        )
        .unwrap();
        let writer = db.module_writer("SYN").unwrap();
        let host = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
        let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
        let ledger = Arc::new(ControlLedger::open(writer.clone(), &db.read_view()).unwrap());
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
            Arc::new(|_, _| true),
        ));

        let gate_trust = trust.clone();
        let gate_ledger = ledger.clone();
        let transfers = Arc::new(TransferStore::new(
            writer,
            db.read_view(),
            sources,
            Arc::new(move |m| {
                gate_trust
                    .current(m.source.device_id)
                    .is_ok_and(|t| gate_ledger.authorizes_capture(t.device_id, t.generation, &m.control))
            }),
        ));

        let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
        let endpoint = Arc::new(
            EnabledEndpoint::bind(
                "127.0.0.1:0".parse().unwrap(),
                host.clone(),
                trust.clone(),
                window.clone(),
                Arc::new(|| true),
                Arc::new(|_, _| true),
            )
            .unwrap(),
        );

        let phone = PhoneIdentity::generate(DeviceId::new());
        let device = phone.device_id;
        let boot = BootId::new();
        let epochs = Epochs {
            policy: 2,
            deletion: 1,
        };
        let active_source = || {
            vec![SourceControl {
                source_id: format!("phone-microphone:{device}"),
                desired: DesiredState::Active,
                active_until: Some(TimeMark {
                    utc: chrono::Utc::now() + chrono::Duration::hours(1),
                    original_timezone: "UTC".into(),
                    uncertainty_ms: 0,
                }),
            }]
        };

        // 1. Pair device at generation 1 and issue + confirm gen-1 capture control.
        {
            let qr1 = window
                .issue(endpoint.local_addr().unwrap().to_string(), host.certificate())
                .unwrap();
            let ep = endpoint.clone();
            let srv = thread::spawn(move || ep.accept().unwrap());
            let cli = PhoneChannel::connect(
                endpoint.local_addr().unwrap(),
                host.certificate(),
                &host.fingerprint(),
                &phone,
                Some(&qr1.token),
            )
            .unwrap();
            assert_eq!(cli.generation, 1);
            drop((cli, srv.join().unwrap()));
        }
        let gen1_ctrl = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: None,
                    retention_revision: 1,
                },
                active_source(),
                vec![],
                Some(1),
                || true,
            )
            .unwrap()
            .control;
        ledger
            .confirm_capture(device, 1, &gen1_ctrl, || true)
            .unwrap();

        // 2. Cleanly re-pair the SAME device to the SAME host -> trust.generation becomes 2.
        {
            let qr2 = window
                .issue(endpoint.local_addr().unwrap().to_string(), host.certificate())
                .unwrap();
            let ep = endpoint.clone();
            let srv = thread::spawn(move || ep.accept().unwrap());
            let cli = PhoneChannel::connect(
                endpoint.local_addr().unwrap(),
                host.certificate(),
                &host.fingerprint(),
                &phone,
                Some(&qr2.token),
            )
            .unwrap();
            assert_eq!(cli.generation, 2);
            drop((cli, srv.join().unwrap()));
        }
        let gen2_controls = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: None,
                    retention_revision: 1,
                },
                active_source(),
                vec![],
                Some(2),
                || true,
            )
            .unwrap();
        let gen2_ctrl = gen2_controls.control.clone();
        assert!(gen2_ctrl.version > gen1_ctrl.version);
        ledger
            .confirm_capture(device, 2, &gen2_ctrl, || true)
            .unwrap();

        let controls_snapshot = gen2_controls.clone();
        let session_handler = PrimarySession {
            device_id: DeviceId::new(),
            boot_id: BootId::new(),
            certificate_sha256: host.fingerprint(),
            controls: Arc::new(move |_| Ok(controls_snapshot.clone())),
            transfers: transfers.clone(),
            work_view: None,
            timeline: None,
            mobile_companion: None,
        };

        // 3. Connect on gen 2, offer pending gen-1 manifest (both upload & known receipt),
        //    then IMMEDIATELY upload a gen-2 clip on the EXACT SAME TLS connection!
        let ep = endpoint.clone();
        let srv = thread::spawn(move || {
            let ch = ep.accept().unwrap();
            session_handler.serve(ch, 20)
        });
        let mut client = PhoneChannel::connect(
            endpoint.local_addr().unwrap(),
            host.certificate(),
            &host.fingerprint(),
            &phone,
            None,
        )
        .unwrap();
        assert_eq!(client.generation, 2);

        let sid = RunId::new();
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::Hello {
                identity: DeviceIdentity {
                    device_id: device,
                    role: DeviceRole::Phone,
                    certificate_sha256: "a".repeat(64),
                },
                boot_id: boot,
                control: gen2_ctrl.clone(),
            },
        );
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::ClockProbe {
                probe_id: RunId::new(),
                sender_time: now(),
                sender_boot: boot,
            },
        );
        assert!(matches!(recv_body(&mut client), SyncBody::ClockReply { .. }));
        let SyncBody::ClockProbe {
            probe_id,
            sender_time,
            ..
        } = recv_body(&mut client)
        else {
            panic!("expected primary clock probe");
        };
        let rcv = now();
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::ClockReply {
                probe_id,
                sender_time,
                receiver_received: rcv,
                receiver_sent: now(),
                receiver_boot: boot,
                receiver_monotonic: Some(MonotonicStamp {
                    device_id: device,
                    boot_id: boot,
                    elapsed_ms: 500,
                }),
            },
        );
        let SyncBody::ControlSnapshot {
            control, sources, ..
        } = recv_body(&mut client)
        else {
            panic!("expected ControlSnapshot");
        };
        assert_eq!(control, gen2_ctrl);
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::ControlApplied {
                control,
                boot_id: boot,
                positions: sources
                    .into_iter()
                    .map(|s| StopPosition {
                        source_id: s.source_id,
                        observed: ObservedState::Active,
                        stopped_at: None,
                        last_source: None,
                    })
                    .collect(),
                purge_receipts: vec![],
            },
        );

        let stream = StreamId::new();
        let gen1_raw = b"OggS-stale-gen1-clip-payload";
        let gen1_manifest = make_manifest(device, stream, 1, gen1_ctrl, gen1_raw);
        let gen1_hash = gen1_manifest.canonical_sha256().unwrap();

        // 3a. Stale gen-1 manifest (upload) -> clean empty MissingChunks, NO TLS teardown!
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::Manifest {
                manifest: Box::new(gen1_manifest.clone()),
                known_storage_receipt: None,
            },
        );
        match recv_body(&mut client) {
            SyncBody::MissingChunks {
                source,
                manifest_sha256,
                indices,
            } => {
                assert_eq!(source, gen1_manifest.source);
                assert_eq!(manifest_sha256, gen1_hash);
                assert!(indices.is_empty(), "stale gen-1 manifest must return empty skip indices");
            }
            other => panic!("expected empty MissingChunks skip, got {other:?}"),
        }

        // 3b. Stale gen-1 manifest (known receipt poll) -> clean empty MissingChunks, NO TLS teardown!
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::Manifest {
                manifest: Box::new(gen1_manifest.clone()),
                known_storage_receipt: Some(RunId::new()),
            },
        );
        match recv_body(&mut client) {
            SyncBody::MissingChunks {
                source,
                manifest_sha256,
                indices,
            } => {
                assert_eq!(source, gen1_manifest.source);
                assert_eq!(manifest_sha256, gen1_hash);
                assert!(indices.is_empty());
            }
            other => panic!("expected empty MissingChunks skip for known receipt, got {other:?}"),
        }

        // 3c. Immediately upload a valid gen-2 clip on the EXACT SAME live TLS connection!
        let gen2_raw = b"OggS-fresh-gen2-clip-payload";
        let gen2_manifest = make_manifest(device, stream, 2, gen2_ctrl, gen2_raw);
        let gen2_hash = gen2_manifest.canonical_sha256().unwrap();
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::Manifest {
                manifest: Box::new(gen2_manifest.clone()),
                known_storage_receipt: None,
            },
        );
        match recv_body(&mut client) {
            SyncBody::MissingChunks {
                source,
                manifest_sha256,
                indices,
            } => {
                assert_eq!(source, gen2_manifest.source);
                assert_eq!(manifest_sha256, gen2_hash);
                assert_eq!(indices, vec![0]);
            }
            other => panic!("expected MissingChunks [0] for gen-2 clip, got {other:?}"),
        }
        send_msg(
            &mut client,
            device,
            sid,
            SyncBody::Chunk {
                source: gen2_manifest.source.clone(),
                manifest_sha256: gen2_hash.clone(),
                index: 0,
                bytes: gen2_raw.len() as u32,
                sha256: fingerprint(gen2_raw),
            },
        );
        client.send(gen2_raw).unwrap();
        match recv_body(&mut client) {
            SyncBody::Receipt { receipt } => {
                assert_eq!(receipt.source, gen2_manifest.source);
                assert_eq!(receipt.manifest_sha256, gen2_hash);
                assert!(matches!(
                    receipt.receipt,
                    ReceiptKind::StoredOnPrimary { .. }
                ));
            }
            other => panic!("expected StoredOnPrimary receipt for gen-2 clip, got {other:?}"),
        }

        drop(client);
        let server_res = srv.join().unwrap();
        assert!(matches!(
            server_res,
            Ok(()) | Err(PrimarySessionError::Channel)
        ));
    }

    #[test]
    fn repaired_device_current_gen_denied_clip_returns_denied_never_silent_skip() {
        let dir = tempfile::tempdir().unwrap();
        let key = ProfileKey::from_bytes(uuid::Uuid::new_v4(), [92; 32]);
        let mut reg = MigrationRegistry::default();
        for m in [
            crate::device_trust::migration(),
            crate::transfers::migration(),
            crate::control_ledger::migration(),
            crate::control_ledger::capture_authority_migration(),
            crate::purge_ledger::migration(),
            crate::transfers::recording_lookup_migration(),
            crate::cache_receipts::migration(),
            memoweave_ingestion::migration(),
        ] {
            reg.register(m).unwrap();
        }
        let db = Storage::open(
            dir.path().join("repair-denied.db"),
            key.database_key().unwrap(),
            &reg,
        )
        .unwrap();
        let writer = db.module_writer("SYN").unwrap();
        let host = Arc::new(HostIdentity::load_or_create(&writer, &db.read_view()).unwrap());
        let trust = Arc::new(DeviceTrust::open(writer.clone(), db.read_view()).unwrap());
        let ledger = Arc::new(ControlLedger::open(writer.clone(), &db.read_view()).unwrap());
        let sources = Arc::new(SourceStore::new(
            db.module_writer("ING").unwrap(),
            db.read_view(),
            Arc::new(BlobStore::new(dir.path().join("blobs"), &key).unwrap()),
            Arc::new(|_, _| true),
        ));

        // Simulate a temporary transfer gate denial (e.g., Memory disabled or Emergency Stop)
        // on a re-paired phone (trust_generation == 2).
        let transfers = Arc::new(TransferStore::new(
            writer,
            db.read_view(),
            sources,
            Arc::new(|_| false),
        ));

        let window = Arc::new(PairingWindow::new(Arc::new(|| true)));
        let endpoint = Arc::new(
            EnabledEndpoint::bind(
                "127.0.0.1:0".parse().unwrap(),
                host.clone(),
                trust.clone(),
                window.clone(),
                Arc::new(|| true),
                Arc::new(|_, _| true),
            )
            .unwrap(),
        );

        let phone = PhoneIdentity::generate(DeviceId::new());
        let device = phone.device_id;
        let boot = BootId::new();
        let epochs = Epochs {
            policy: 2,
            deletion: 1,
        };
        let active_source = || {
            vec![SourceControl {
                source_id: format!("phone-microphone:{device}"),
                desired: DesiredState::Active,
                active_until: Some(TimeMark {
                    utc: chrono::Utc::now() + chrono::Duration::hours(1),
                    original_timezone: "UTC".into(),
                    uncertainty_ms: 0,
                }),
            }]
        };
        let stopped_source = || {
            vec![SourceControl {
                source_id: format!("phone-microphone:{device}"),
                desired: DesiredState::Stopped,
                active_until: None,
            }]
        };

        // Pair gen 1 -> issue unconfirmed gen-1 control (applied=0).
        {
            let qr1 = window
                .issue(endpoint.local_addr().unwrap().to_string(), host.certificate())
                .unwrap();
            let ep = endpoint.clone();
            let srv = thread::spawn(move || ep.accept().unwrap());
            let cli = PhoneChannel::connect(
                endpoint.local_addr().unwrap(),
                host.certificate(),
                &host.fingerprint(),
                &phone,
                Some(&qr1.token),
            )
            .unwrap();
            assert_eq!(cli.generation, 1);
            drop((cli, srv.join().unwrap()));
        }
        let unconfirmed_gen1_ctrl = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: None,
                    retention_revision: 1,
                },
                active_source(),
                vec![],
                Some(1),
                || true,
            )
            .unwrap()
            .control;

        // Re-pair gen 2 -> issue & confirm gen-2 capture control (version 2, generation 2).
        {
            let qr2 = window
                .issue(endpoint.local_addr().unwrap().to_string(), host.certificate())
                .unwrap();
            let ep = endpoint.clone();
            let srv = thread::spawn(move || ep.accept().unwrap());
            let cli = PhoneChannel::connect(
                endpoint.local_addr().unwrap(),
                host.certificate(),
                &host.fingerprint(),
                &phone,
                Some(&qr2.token),
            )
            .unwrap();
            assert_eq!(cli.generation, 2);
            drop((cli, srv.join().unwrap()));
        }
        let gen2_controls = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: None,
                    retention_revision: 1,
                },
                active_source(),
                vec![],
                Some(2),
                || true,
            )
            .unwrap();
        let gen2_ctrl = gen2_controls.control.clone();
        ledger
            .confirm_capture(device, 2, &gen2_ctrl, || true)
            .unwrap();

        // Also issue a later Stop snapshot (version 3, still trust_generation 2) so we prove
        // even `manifest.control.version < controls.control.version` is NOT misclassified
        // when `manifest.control` belongs to current generation 2!
        let gen2_stopped_controls = ledger
            .resolve(
                device,
                ControlAuthority {
                    epochs: epochs.clone(),
                    stop_operation: Some(RunId::new()),
                    retention_revision: 1,
                },
                stopped_source(),
                vec![],
                None,
                || true,
            )
            .unwrap();
        assert!(gen2_stopped_controls.control.version > gen2_ctrl.version);

        let run_denied_case = |controls_snapshot: PrimaryControls,
                               offered_control: ControlVersion,
                               seq: u64,
                               known_receipt: Option<RunId>| {
            let session_handler = PrimarySession {
                device_id: DeviceId::new(),
                boot_id: BootId::new(),
                certificate_sha256: host.fingerprint(),
                controls: Arc::new(move |_| Ok(controls_snapshot.clone())),
                transfers: transfers.clone(),
                work_view: None,
                timeline: None,
                mobile_companion: None,
            };
            let ep = endpoint.clone();
            let srv = thread::spawn(move || {
                let ch = ep.accept().unwrap();
                session_handler.serve(ch, 10)
            });
            let mut client = PhoneChannel::connect(
                endpoint.local_addr().unwrap(),
                host.certificate(),
                &host.fingerprint(),
                &phone,
                None,
            )
            .unwrap();
            assert_eq!(client.generation, 2);

            let sid = RunId::new();
            send_msg(
                &mut client,
                device,
                sid,
                SyncBody::Hello {
                    identity: DeviceIdentity {
                        device_id: device,
                        role: DeviceRole::Phone,
                        certificate_sha256: "a".repeat(64),
                    },
                    boot_id: boot,
                    control: gen2_ctrl.clone(),
                },
            );
            send_msg(
                &mut client,
                device,
                sid,
                SyncBody::ClockProbe {
                    probe_id: RunId::new(),
                    sender_time: now(),
                    sender_boot: boot,
                },
            );
            assert!(matches!(recv_body(&mut client), SyncBody::ClockReply { .. }));
            let SyncBody::ClockProbe {
                probe_id,
                sender_time,
                ..
            } = recv_body(&mut client)
            else {
                panic!("expected primary clock probe");
            };
            let rcv = now();
            send_msg(
                &mut client,
                device,
                sid,
                SyncBody::ClockReply {
                    probe_id,
                    sender_time,
                    receiver_received: rcv,
                    receiver_sent: now(),
                    receiver_boot: boot,
                    receiver_monotonic: Some(MonotonicStamp {
                        device_id: device,
                        boot_id: boot,
                        elapsed_ms: 500,
                    }),
                },
            );
            let SyncBody::ControlSnapshot {
                control, sources, ..
            } = recv_body(&mut client)
            else {
                panic!("expected ControlSnapshot");
            };
            send_msg(
                &mut client,
                device,
                sid,
                SyncBody::ControlApplied {
                    control,
                    boot_id: boot,
                    positions: sources
                        .into_iter()
                        .map(|s| StopPosition {
                            source_id: s.source_id,
                            observed: ObservedState::Stopped,
                            stopped_at: None,
                            last_source: None,
                        })
                        .collect(),
                    purge_receipts: vec![],
                },
            );

            let stream = StreamId::new();
            let raw = b"OggS-current-gen-temporarily-denied-clip";
            let manifest = make_manifest(device, stream, seq, offered_control, raw);
            send_msg(
                &mut client,
                device,
                sid,
                SyncBody::Manifest {
                    manifest: Box::new(manifest),
                    known_storage_receipt: known_receipt,
                },
            );
            // Server MUST return Denied (closing channel), NEVER an empty MissingChunks skip!
            assert!(
                client.receive().is_err(),
                "temporarily denied clip must not receive empty MissingChunks skip"
            );
            let res = srv.join().unwrap();
            assert!(
                matches!(res, Err(PrimarySessionError::Transfer(TransferError::Denied))),
                "expected TransferError::Denied, got {res:?}"
            );
        };

        // Case 1: Current-gen (gen=2, v=2) clip denied while current control is v=2 (upload).
        run_denied_case(gen2_controls.clone(), gen2_ctrl.clone(), 1, None);
        // Case 2: Current-gen (gen=2, v=2) clip denied while current control is v=2 (known receipt).
        run_denied_case(gen2_controls.clone(), gen2_ctrl.clone(), 2, Some(RunId::new()));
        // Case 3: Current-gen (gen=2, v=2) clip denied after Stop bumped control to v=3 (gen=2).
        run_denied_case(gen2_stopped_controls.clone(), gen2_ctrl.clone(), 3, None);
        // Case 4: Unconfirmed (applied=0) gen=1 control is also rejected with Denied.
        run_denied_case(gen2_controls, unconfirmed_gen1_ctrl, 4, None);
    }
}
