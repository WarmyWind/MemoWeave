//! Production authenticated protocol consumer. No manufactured durable or processed acknowledgments.
use crate::{clock_watermark::ClockEstimate, transfers::*, transport::AuthenticatedChannel, *};
use crate::cache_receipts::{CacheReceipts, TASK_CACHE_RECEIPT, TIMELINE_CACHE_RECEIPT};
use crate::work_view::{PhoneTaskView, WORK_VIEW_FEATURE};
use crate::timeline_view::{PhoneTimelineEvent, TIMELINE_VIEW_FEATURE, TimelineDay};
use crate::mobile_chat::{
    MOBILE_CHAT_FEATURE, MobileChatSessionSummary, MobileDraftItem, MobileTaskItem,
};
use crate::mobile_kb::{MOBILE_KB_FEATURE, MobileKbSnapshotData};
use crate::mobile_hotwords::{
    MOBILE_HOTWORDS_FEATURE, MobileHotwordsMutation, MobileHotwordsSnapshotData,
};
use crate::mobile_schedule::{MOBILE_SCHEDULE_FEATURE, MobileScheduleSnapshotData};
use crate::mobile_speaker_claim::{
    MOBILE_SPEAKER_CLAIM_FEATURE, MobileSpeakerClaimAckData, MobileSpeakerClaimRequest,
};
use memoweave_domain::*;
use memoweave_policy::{DesiredState, ObservedState};
use std::{sync::Arc, time::Instant};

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
                    if let Some(known) = known_storage_receipt {
                        let receipt = self.transfers.known_receipt_checked(
                            device,
                            &manifest,
                            known,
                            session_live.as_ref(),
                        )?;
                        self.send(&mut channel, session, SyncBody::Receipt { receipt })?;
                        continue;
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
                        result => result?,
                    };
                    let receipt = if let Some(processed) = position.processed {
                        processed
                    } else if let Some(stored) = position.stored {
                        stored
                    } else if position.missing.is_empty() {
                        self.transfers.finalize_checked(
                            device,
                            &manifest.source,
                            &manifest
                                .canonical_sha256()
                                .map_err(|_| PrimarySessionError::Protocol)?,
                            session_live.clone(),
                        )?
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
