//! Actual provider projections and short-lived media handles. The WebView
//! never receives app-private paths, SQL or executable feedback authority.
use crate::timeline::TimelineAuthority;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_desktop::*;
use memoweave_domain::*;
use memoweave_identity::{SpeakerClusterId, revisions::IdentityStore};
use memoweave_ingestion::*;
use memoweave_memory::MemoryRepository;
use memoweave_policy::UseScope;
use memoweave_tasks::TaskRepository;
use memoweave_understanding::{outcomes::OutcomeStore, work_threads::EpisodeStore};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

pub type DetailAuthority = Arc<dyn Fn() -> TimelineAuthority + Send + Sync>;
#[derive(Clone, serde::Serialize)]
struct DetailVersion {
    event: Option<(EntityId, String)>,
    episode: EntityId,
    episode_revision: u64,
}
#[derive(Clone)]
struct MediaHandle {
    owner: Option<DetailVersion>,
    source: SourceRef,
    revision: RevisionRef,
    scope: UseScope,
    epochs: Epochs,
    expires_ms: i64,
    mime: String,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpeakerPoint {
    pub cluster: SpeakerClusterId,
    pub segment: EvidenceRef,
    pub transcript: EvidenceRef,
    pub expected_revision: Option<RevisionRef>,
}
pub struct EventDetailService {
    pub sources: Arc<SourceStore>,
    pub memory: Arc<MemoryRepository>,
    pub outcomes: Arc<OutcomeStore>,
    pub episodes: Arc<EpisodeStore>,
    pub identities: Option<Arc<IdentityStore>>,
    pub tasks: Option<Arc<TaskRepository>>,
    #[cfg(windows)]
    pub(crate) kb: Option<Arc<crate::kb_store::KbStore>>,
    pub(crate) speaker_review: bool,
    authority: DetailAuthority,
    handles: Mutex<BTreeMap<RunId, MediaHandle>>,
}
fn unavailable() -> UiError {
    error(
        "detail_unavailable",
        "这条记录或来源已不可用，请刷新后核对。",
    )
}
fn enum_text(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}
pub(crate) fn stable_id(value: &impl serde::Serialize) -> RunId {
    let digest = Sha256::digest(serde_json::to_vec(value).expect("native metadata serializes"));
    let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 prefix");
    bytes[6] = (bytes[6] & 15) | 0x50;
    bytes[8] = (bytes[8] & 63) | 0x80;
    RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("versioned UUID")
}
pub(crate) fn speaker_cluster(source: &SourceRef, locator: &EvidenceLocator) -> Option<SpeakerClusterId> {
    Some(SpeakerClusterId {
        recording_id: stable_id(source),
        cluster_id: EntityId::try_from(stable_id(&(source, locator)).as_uuid()).ok()?,
    })
}
pub(crate) fn availability(value: &Availability) -> DetailAvailability {
    match value {
        Availability::Available => DetailAvailability {
            state: "available".into(),
            reason: None,
        },
        Availability::Partial { reason } => DetailAvailability {
            state: "partial".into(),
            reason: Some(enum_text(reason)),
        },
        Availability::Unavailable { reason } => DetailAvailability {
            state: "unavailable".into(),
            reason: Some(enum_text(reason)),
        },
    }
}
pub(crate) fn unit_label(unit: &DocumentUnit) -> String {
    match unit {
        DocumentUnit::PdfPage { page_one_based } => format!("第{page_one_based}页"),
        DocumentUnit::DocxParagraph {
            paragraph_zero_based,
        } => format!("第{}段", paragraph_zero_based + 1),
        DocumentUnit::DocxCell {
            table_zero_based,
            row_zero_based,
            column_zero_based,
        } => format!(
            "表{} · 行{} · 列{}",
            table_zero_based + 1,
            row_zero_based + 1,
            column_zero_based + 1
        ),
        DocumentUnit::TranscriptSegment { segment_zero_based } => {
            format!("语音片段{}", segment_zero_based + 1)
        }
        DocumentUnit::OcrLine { line_zero_based } => format!("可见文字{}", line_zero_based + 1),
        DocumentUnit::Text => "保留摘录".into(),
        DocumentUnit::UserStatement => "用户说明".into(),
    }
}
impl EventDetailService {
    pub fn new(
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        outcomes: Arc<OutcomeStore>,
        episodes: Arc<EpisodeStore>,
        authority: DetailAuthority,
    ) -> Self {
        Self {
            sources,
            memory,
            outcomes,
            episodes,
            identities: None,
            tasks: None,
            #[cfg(windows)]
            kb: None,
            speaker_review: false,
            authority,
            handles: Mutex::new(BTreeMap::new()),
        }
    }
    pub(crate) fn current(&self) -> Result<TimelineAuthority, UiError> {
        let state = (self.authority)();
        if !state.allowed || state.epochs.validate().is_err() || state.now.validate().is_err() {
            return Err(unavailable());
        }
        Ok(state)
    }
    fn person(&self, id: EntityId, status: &str) -> Option<DetailPerson> {
        self.memory.resolve_entity(id).ok().map(|r| DetailPerson {
            id: r.entity.id,
            name: r.entity.name.clone(),
            status: status.into(),
        })
    }
    pub(crate) fn media_mime(record: &SourceRecord) -> Option<&str> {
        match (record.kind.clone(), record.mime_type.as_str()) {
            (
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio,
                "audio/wav" | "audio/x-wav",
            ) => Some("audio/wav"),
            (
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio,
                "audio/ogg" | "audio/opus",
            ) => Some("audio/ogg"),
            (SourceKind::ImportedAudio, "audio/mpeg") => Some("audio/mpeg"),
            (SourceKind::ImportedAudio, "audio/flac") => Some("audio/flac"),
            (SourceKind::Screen | SourceKind::ImportedImage, "image/png") => Some("image/png"),
            (SourceKind::Screen | SourceKind::ImportedImage, "image/jpeg") => Some("image/jpeg"),
            (SourceKind::Screen | SourceKind::ImportedImage, "image/webp") => Some("image/webp"),
            _ => None,
        }
    }
    pub fn detail(&self, id: EntityId) -> Result<EventDetail, UiError> {
        self.context_detail(DetailContext::Event, id)
    }
    pub(crate) fn context_detail(
        &self,
        context: DetailContext,
        id: EntityId,
    ) -> Result<EventDetail, UiError> {
        self.detail_at(context, id, None).map(|(detail, _)| detail)
    }
    fn owner_is_current(&self, owner: &DetailVersion, state: &TimelineAuthority) -> bool {
        owner.event.as_ref().is_none_or(|(id, version)| {
            self.outcomes
                .event(*id, &state.scope, &state.epochs)
                .is_ok_and(|event| event.current_token() == *version)
        }) && self
            .episodes
            .episode(owner.episode, &state.scope)
            .is_ok_and(|episode| episode.record.revision == owner.episode_revision)
    }
    pub(crate) fn speaker_point(
        &self,
        context: DetailContext,
        record: EntityId,
        version: &str,
        key: &str,
    ) -> Result<(EventDetail, SpeakerPoint), UiError> {
        let (detail, point) = self.detail_at(context, record, Some(key))?;
        if detail.version != version {
            return Err(unavailable());
        }
        Ok((detail, point.ok_or_else(unavailable)?))
    }
    fn detail_at(
        &self,
        context: DetailContext,
        id: EntityId,
        selected_point: Option<&str>,
    ) -> Result<(EventDetail, Option<SpeakerPoint>), UiError> {
        let state = self.current()?;
        let event = (context == DetailContext::Event)
            .then(|| self.outcomes.event(id, &state.scope, &state.epochs))
            .transpose()
            .map_err(|_| unavailable())?;
        let episode_id = event.as_ref().map_or(id, |event| event.event.episode_id);
        let episode = self
            .episodes
            .episode(episode_id, &state.scope)
            .map_err(|_| unavailable())?;
        let owner = DetailVersion {
            event: event.as_ref().map(|event| (id, event.current_token())),
            episode: episode_id,
            episode_revision: episode.record.revision,
        };
        let mut references = episode.record.episode.observations.clone();
        if let Some(event) = &event {
            references.extend(event.supporting_evidence());
        }
        references.sort_by_key(|r| serde_json::to_string(r).unwrap_or_default());
        references.dedup();
        if references.len() > 128 {
            return Err(error("detail_too_large", "来源过多，请按片段继续查看。"));
        }
        let selected_sources = references
            .iter()
            .map(|r| (r.source.idempotency_key(), r.source.clone()))
            .collect::<BTreeMap<_, _>>();
        let mut sources = vec![];
        let mut missing = 0;
        let mut stamps = vec![];
        let mut identity_stamps = Vec::new();
        let mut matched_point = None;
        let mut pending = vec![];
        for source in selected_sources.values() {
            let Ok(record) = self.sources.current(source, &state.scope) else {
                missing += 1;
                continue;
            };
            let source_id = stable_id(&(
                id,
                &record.source,
                &record.revision,
                &record.availability,
                &state.epochs,
            ));
            stamps.push((
                source.clone(),
                record.revision.clone(),
                record.availability.clone(),
            ));
            let identities = self
                .identities
                .as_ref()
                .and_then(|s| s.for_source(source, &state.scope).ok());
            let view = self.sources.view(source, &state.scope).ok();
            let (raw_asr_text, hotword_replacements) =
                crate::hotword_corrector::extract_hotword_provenance(view.as_ref());
            #[cfg(windows)]
            let track_ctx = crate::meeting_dual_track::extract_track_metadata(view.as_ref());
            let source_key = source.idempotency_key();
            let is_audio = matches!(
                record.kind,
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
            );
            let units_available = view.as_ref().map(|v| v.units.len()).unwrap_or(0);
            let mut truncated = false;
            let mut units = vec![];
            if let Some(view) = view {
                let whole_document = matches!(
                    record.kind,
                    SourceKind::AgentArtifact | SourceKind::ImportedDocument
                );
                let applies = |u: &&ParsedUnit| {
                    whole_document
                        || references.iter().any(|r| {
                            r.source == *source
                                && match &r.locator {
                                    EvidenceLocator::Text { unit, .. } => unit == &u.unit,
                                    locator @ EvidenceLocator::Audio { .. } => {
                                        Some(locator) == u.audio_range.as_ref()
                                    }
                                    _ => false,
                                }
                        })
                };
                for (orig_idx, u) in view.units.iter().enumerate().filter(|(_, u)| applies(u)).take(65) {
                    if units.len() == 64 {
                        truncated = true;
                        break;
                    }
                    let (start_ms, end_ms) = match &u.audio_range {
                        Some(EvidenceLocator::Audio {
                            start_sample,
                            end_sample,
                            sample_rate,
                            ..
                        }) if *sample_rate > 0 => (
                            Some(start_sample.saturating_mul(1000) / u64::from(*sample_rate)),
                            Some(end_sample.saturating_mul(1000) / u64::from(*sample_rate)),
                        ),
                        _ => (None, None),
                    };
                    let mut matches = identities
                        .iter()
                        .flatten()
                        .filter(|i| Some(&i.segment.locator) == u.audio_range.as_ref());
                    let first = matches.next();
                    let ambiguous = matches.next().is_some();
                    let identity = first.filter(|_| !ambiguous);
                    let status = if ambiguous {
                        Some("needs_review".into())
                    } else {
                        identity.map(|i| enum_text(&i.decision.status))
                    };
                    let speaker = identity.and_then(|i| i.decision.person).and_then(|p| {
                        self.person(p.entity_id, status.as_deref().unwrap_or("unknown"))
                    });
                    let structured_review = event
                        .as_ref()
                        .and_then(|event| event.project_review_confirmation.as_ref())
                        .is_some_and(|e| e.source == *source);
                    let speaker_review_key = if self.speaker_review
                        && state.scope == UseScope::LongTerm
                        && identities.is_some()
                        && !ambiguous
                        && view.revision == record.revision
                        && !u.text.is_empty()
                        && matches!(
                            record.kind,
                            SourceKind::Microphone
                                | SourceKind::SystemAudio
                                | SourceKind::ImportedAudio
                        )
                        && let Some(locator @ EvidenceLocator::Audio { .. }) = &u.audio_range
                    {
                        let segment = EvidenceRef {
                            source: source.clone(),
                            source_revision: view.revision.clone(),
                            locator: locator.clone(),
                        };
                        let key = format!(
                            "{:x}",
                            Sha256::digest(
                                serde_json::to_vec(&(source, &u.unit, locator))
                                    .map_err(|_| unavailable())?
                            )
                        );
                        let revision = identity.map(|i| i.revision.clone());
                        if selected_point == Some(key.as_str()) {
                            matched_point = Some(SpeakerPoint {
                                cluster: match identity {
                                    Some(i) => i.decision.cluster,
                                    None => speaker_cluster(source, locator).ok_or_else(unavailable)?,
                                },
                                segment,
                                transcript: EvidenceRef {
                                    source: source.clone(),
                                    source_revision: view.revision.clone(),
                                    locator: EvidenceLocator::Text {
                                        unit: u.unit.clone(),
                                        start_char: 0,
                                        end_char: u.text.chars().take(8192).count() as u32,
                                    },
                                },
                                expected_revision: revision.clone(),
                            });
                        }
                        identity_stamps.push((key.clone(), revision));
                        Some(key)
                    } else {
                        None
                    };
                    let text = if structured_review {
                        format!(
                            "用户确认这条工作记录的项目归属为：{}。仅适用于此记录，原始观察未改写。",
                            event
                                .as_ref()
                                .and_then(|event| event.event.project)
                                .and_then(|p| self.person(p, "project"))
                                .map_or_else(|| "解除关联".into(), |p| p.name)
                        )
                    } else {
                        u.text.chars().take(8192).collect::<String>()
                    };
                    truncated |=
                        !structured_review && text.chars().count() != u.text.chars().count();
                    #[cfg(windows)]
                    let resolved_spk = crate::speaker_voice::cluster::resolve_unit_speaker(
                        self.kb.as_deref(),
                        &source_key,
                        orig_idx as u32,
                        is_audio,
                        speaker.as_ref().map(|p| p.name.as_str()),
                        status.as_deref() == Some("user_confirmed"),
                        &track_ctx,
                    );
                    #[cfg(windows)]
                    let speaker = if let Some((ref pid, ref pname)) = resolved_spk.claimed_person {
                        let eid = crate::desktop_root::people::parse_entity_node_id(pid)
                            .unwrap_or_else(|| EntityId::try_from(stable_id(&("spk-claim", pid)).as_uuid()).unwrap_or_else(|_| EntityId::new()));
                        Some(DetailPerson {
                            id: eid,
                            name: pname.clone(),
                            status: "user_claimed".into(),
                        })
                    } else {
                        speaker
                    };
                    #[cfg(windows)]
                    let (speaker_label, speaker_cluster_id, speaker_claimed, unit_track_role) = (
                        resolved_spk.speaker_label,
                        resolved_spk.speaker_cluster_id,
                        resolved_spk.speaker_claimed,
                        resolved_spk.track_role,
                    );
                    #[cfg(not(windows))]
                    let (speaker_label, speaker_cluster_id, speaker_claimed, unit_track_role) = (None, None, None, None);
                    units.push(DetailUnit {
                        id: stable_id(&(source_id, &u.unit, &u.audio_range)),
                        label: if structured_review {
                            "结构化归属确认".into()
                        } else {
                            unit_label(&u.unit)
                        },
                        text,
                        start_ms,
                        end_ms,
                        speaker,
                        identity_status: status,
                        speaker_review_key,
                        unit_index: Some(orig_idx as u32),
                        speaker_label,
                        speaker_cluster_id,
                        speaker_claimed,
                        track_role: unit_track_role,
                    });
                }
            }
            let mut av = BTreeMap::new();
            for (key, value) in [
                ("raw", &record.availability.raw),
                ("transcript", &record.availability.transcript),
                ("excerpt", &record.availability.excerpt),
                ("image", &record.availability.image),
            ] {
                av.insert(key.into(), availability(value));
            }
            let mime = Self::media_mime(&record);
            let playable = mime.is_some_and(|m| record.content_bytes <= media_handle_max_bytes(m))
                && matches!(record.availability.raw, Availability::Available)
                && (!matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
                    || matches!(record.availability.image, Availability::Available));
            let media_handle = if playable && let Some(mime) = mime {
                let token = RunId::new();
                pending.push((
                    token,
                    MediaHandle {
                        owner: Some(owner.clone()),
                        source: source.clone(),
                        revision: record.revision.clone(),
                        scope: state.scope.clone(),
                        epochs: state.epochs.clone(),
                        expires_ms: state.now.utc.timestamp_millis() + 120_000,
                        mime: mime.into(),
                    },
                ));
                Some(token)
            } else {
                None
            };
            let original_time = match &record.time.occurred {
                OccurrenceTime::Known { at } => at.utc.to_rfc3339(),
                OccurrenceTime::Interval { range } => format!(
                    "{} — {}",
                    range.start.utc.to_rfc3339(),
                    range.end.utc.to_rfc3339()
                ),
                OccurrenceTime::Unknown { .. } => {
                    // 2000-01-01T00:00:00Z floor for real-world filesystem mtime.
                    const MIN_VALID_MTIME_MS: i64 = 946_684_800_000;
                    if let Some(m_at) = self.sources.imported_modified_at(&record.source)
                        && m_at.utc.timestamp_millis() >= MIN_VALID_MTIME_MS
                    {
                        format!(
                            "{}（文件修改时间）",
                            m_at.utc
                                .with_timezone(&chrono_tz::Asia::Shanghai)
                                .format("%Y-%m-%d %H:%M")
                        )
                    } else {
                        "原始发生时间未知".into()
                    }
                }
            };
            sources.push(DetailSource {
                id: source_id,
                label: record.display_name.clone(),
                source_kind: enum_text(&record.kind),
                source_revision: record.revision.revision_id.to_string(),
                original_time,
                availability: av,
                units,
                truncated: truncated || units_available > 64,
                media_kind: media_handle.map(|_| {
                    if mime.is_some_and(|m| m.starts_with("image/")) {
                        "image"
                    } else {
                        "audio"
                    }
                    .into()
                }),
                media_handle,
                raw_asr_text,
                hotword_replacements,
                source_key: Some(source_key),
                #[cfg(windows)]
                track_role: track_ctx.track_role,
                #[cfg(not(windows))]
                track_role: None,
                #[cfg(windows)]
                meeting_app: track_ctx.meeting_app,
                #[cfg(not(windows))]
                meeting_app: None,
            });
        }
        let tasks = self
            .tasks
            .as_ref()
            .map(|store| {
                store
                    .for_evidence(&references, &state.scope)
                    .map_err(|_| unavailable())
            })
            .transpose()?
            .unwrap_or_default()
            .iter()
            .map(|r| DetailTask {
                id: r.task.task_id,
                title: r.task.title.clone(),
                state: enum_text(&r.task.state),
                requester: r
                    .task
                    .requester
                    .and_then(|p| self.person(p, "task_requester")),
                assignee: r
                    .task
                    .assignee
                    .and_then(|p| self.person(p, "task_assignee")),
                due_original: r.task.due_original.clone(),
                protected_fields: r.protected_fields.iter().cloned().collect(),
            })
            .collect();
        let after = self.current()?;
        if after.scope != state.scope
            || after.epochs != state.epochs
            || !self.owner_is_current(&owner, &after)
            || stamps.iter().any(|(s, r, a)| {
                !self
                    .sources
                    .current(s, &state.scope)
                    .is_ok_and(|current| current.revision == *r && current.availability == *a)
            })
        {
            return Err(unavailable());
        }
        let mut handles = self.handles.lock().map_err(|_| unavailable())?;
        handles.retain(|_, h| {
            h.expires_ms > after.now.utc.timestamp_millis()
                && h.scope == after.scope
                && h.epochs == after.epochs
        });
        if handles.len() + pending.len() > 2048 {
            handles.clear()
        }
        handles.extend(pending);
        let mut actor = event
            .as_ref()
            .and_then(|e| e.event.actor)
            .and_then(|p| self.person(p, "event_actor"));
        #[cfg(windows)]
        if actor
            .as_ref()
            .is_none_or(|a| a.name.trim().is_empty() || a.name.trim() == "尚未确认")
        {
            let source_keys: Vec<String> = selected_sources.keys().cloned().collect();
            if let Some(claimed) = crate::speaker_voice::cluster::resolve_claimed_actor(
                self.kb.as_deref(),
                &source_keys,
                &sources,
            ) {
                actor = Some(claimed);
            }
        }
        let mut result = EventDetail {
            id,
            version: String::new(),
            stage: event
                .as_ref()
                .map_or_else(|| "observation".into(), |e| enum_text(&e.event.stage)),
            level: event
                .as_ref()
                .map_or_else(|| "observed".into(), |e| enum_text(&e.event.level)),
            extent: event
                .as_ref()
                .map_or_else(|| "采集片段来源".into(), |e| e.contribution.extent.clone()),
            project: event
                .as_ref()
                .and_then(|e| e.event.project)
                .and_then(|p| self.person(p, "project")),
            actor,
            contribution: event
                .as_ref()
                .map_or_else(|| "unknown".into(), |e| enum_text(&e.event.contribution)),
            summary: episode.summary.map(|s| s.text),
            sources,
            tasks,
            tasks_available: self.tasks.is_some(),
            missing_sources: missing,
            review_available: false,
            keyframe_path: None,
            visual_summary: None,
            visual_status: None,
            visual_model: None,
        };
        // Ignore freshly generated handles/line IDs. Source availability,
        // current people/task values and the summary all invalidate the view.
        let semantic_sources=result.sources.iter().map(|s|serde_json::json!({"revision":s.source_revision,"availability":s.availability,"units":s.units.iter().map(|u|(&u.label,&u.text,&u.speaker,&u.identity_status)).collect::<Vec<_>>()})).collect::<Vec<_>>();
        result.version=format!("{:x}",Sha256::digest(serde_json::to_vec(&serde_json::json!({"owner":owner,"stamps":stamps,"identity":identity_stamps,"sources":semantic_sources,"project":result.project,"actor":result.actor,"tasks":result.tasks,"summary":result.summary})).map_err(|_|unavailable())?));
        Ok((result, matched_point))
    }
    pub(crate) fn issue_source_media_handle(
        &self,
        source: &SourceRef,
        record: &SourceRecord,
    ) -> Option<(RunId, String)> {
        let state = self.current().ok()?;
        let mime = Self::media_mime(record)?;
        let playable = record.content_bytes <= media_handle_max_bytes(mime)
            && matches!(record.availability.raw, Availability::Available)
            && (!matches!(record.kind, SourceKind::Screen | SourceKind::ImportedImage)
                || matches!(record.availability.image, Availability::Available));
        if !playable {
            return None;
        }
        let token = RunId::new();
        let mut handles = self.handles.lock().ok()?;
        handles.retain(|_, h| {
            h.expires_ms > state.now.utc.timestamp_millis()
                && h.scope == state.scope
                && h.epochs == state.epochs
        });
        if handles.len() >= 2048 {
            handles.clear();
        }
        handles.insert(
            token,
            MediaHandle {
                owner: None,
                source: source.clone(),
                revision: record.revision.clone(),
                scope: state.scope,
                epochs: state.epochs,
                expires_ms: state.now.utc.timestamp_millis() + 120_000,
                mime: mime.into(),
            },
        );
        let kind = if mime.starts_with("image/") { "image" } else { "audio" };
        Some((token, kind.into()))
    }
    pub fn media(&self, handle: RunId) -> Result<DesktopView, UiError> {
        let state = self.current()?;
        let handles = self.handles.lock().map_err(|_| unavailable())?;
        let h = handles.get(&handle).ok_or_else(unavailable)?;
        let live = || -> Result<(), UiError> {
            let current = self.current()?;
            if current.scope != h.scope
                || current.epochs != h.epochs
                || current.now.utc.timestamp_millis() >= h.expires_ms
                || h.owner
                    .as_ref()
                    .is_some_and(|owner| !self.owner_is_current(owner, &current))
            {
                return Err(unavailable());
            }
            let source = self
                .sources
                .current(&h.source, &h.scope)
                .map_err(|_| unavailable())?;
            if source.revision != h.revision
                || source.content_bytes > 4 << 20
                || source.availability.raw != Availability::Available
                || (h.mime.starts_with("image/")
                    && source.availability.image != Availability::Available)
                || Self::media_mime(&source) != Some(h.mime.as_str())
            {
                return Err(unavailable());
            }
            Ok(())
        };
        if state.scope != h.scope || state.epochs != h.epochs {
            return Err(unavailable());
        }
        live()?;
        let bytes = Zeroizing::new(
            if h.mime.starts_with("image/") {
                self.sources.display_image_bytes(&h.source, &h.scope)
            } else {
                self.sources.display_raw_bytes(&h.source, &h.scope)
            }
            .map_err(|_| unavailable())?,
        );
        if bytes.len() > 4 << 20 {
            return Err(unavailable());
        }
        live()?;
        Ok(DesktopView::SourceMedia {
            handle,
            mime_type: h.mime.clone(),
            base64: STANDARD.encode(bytes.as_slice()),
            source_revision: h.revision.revision_id.to_string(),
        })
    }
    pub fn media_chunk(
        &self,
        handle_str: &str,
        offset_bytes: u64,
        max_bytes: Option<u32>,
    ) -> Result<DesktopView, UiError> {
        let handle = uuid::Uuid::parse_str(handle_str.trim())
            .ok()
            .and_then(|u| RunId::try_from(u).ok())
            .ok_or_else(unavailable)?;
        let state = self.current()?;
        let h = {
            let handles = self.handles.lock().map_err(|_| unavailable())?;
            handles.get(&handle).cloned().ok_or_else(unavailable)?
        };
        let max_size = media_handle_max_bytes(&h.mime);
        let live = || -> Result<(), UiError> {
            let current = self.current()?;
            if current.scope != h.scope
                || current.epochs != h.epochs
                || current.now.utc.timestamp_millis() >= h.expires_ms
                || h.owner
                    .as_ref()
                    .is_some_and(|owner| !self.owner_is_current(owner, &current))
            {
                return Err(unavailable());
            }
            let source = self
                .sources
                .current(&h.source, &h.scope)
                .map_err(|_| unavailable())?;
            if source.revision != h.revision
                || source.content_bytes > max_size
                || source.availability.raw != Availability::Available
                || (h.mime.starts_with("image/")
                    && source.availability.image != Availability::Available)
                || Self::media_mime(&source) != Some(h.mime.as_str())
            {
                return Err(unavailable());
            }
            Ok(())
        };
        if state.scope != h.scope || state.epochs != h.epochs {
            return Err(unavailable());
        }
        live()?;
        let bytes = Zeroizing::new(
            if h.mime.starts_with("image/") {
                self.sources.display_image_bytes(&h.source, &h.scope)
            } else {
                self.sources.display_raw_bytes(&h.source, &h.scope)
            }
            .map_err(|_| unavailable())?,
        );
        if bytes.len() as u64 > max_size {
            return Err(unavailable());
        }
        live()?;
        build_media_chunk_view(
            handle,
            &h.revision.revision_id.to_string(),
            h.mime,
            bytes.as_slice(),
            offset_bytes,
            max_bytes,
        )
    }
}

pub(crate) const LEGACY_MEDIA_MAX_BYTES: u64 = 4 << 20;
pub(crate) const AUDIO_MEDIA_HANDLE_MAX_BYTES: u64 = 64 << 20;
pub(crate) const MEDIA_CHUNK_MIN_BYTES: usize = 64 << 10;
pub(crate) const MEDIA_CHUNK_MAX_BYTES: usize = 1 << 20;
pub(crate) const MEDIA_CHUNK_DEFAULT_BYTES: usize = 512 << 10;

pub(crate) fn media_handle_max_bytes(mime: &str) -> u64 {
    if mime.starts_with("audio/") {
        AUDIO_MEDIA_HANDLE_MAX_BYTES
    } else {
        LEGACY_MEDIA_MAX_BYTES
    }
}

pub(crate) fn build_media_chunk_view(
    handle: RunId,
    source_revision: &str,
    mime_type: String,
    bytes: &[u8],
    offset_bytes: u64,
    max_bytes: Option<u32>,
) -> Result<DesktopView, UiError> {
    let total_bytes = bytes.len() as u64;
    if offset_bytes > total_bytes {
        return Err(error("invalid_media_offset", "媒体分段读取偏移超出文件长度。"));
    }
    let chunk_len = max_bytes.map_or(MEDIA_CHUNK_DEFAULT_BYTES, |v| {
        (v as usize).clamp(MEDIA_CHUNK_MIN_BYTES, MEDIA_CHUNK_MAX_BYTES)
    });
    let start = offset_bytes as usize;
    let end = start.saturating_add(chunk_len).min(bytes.len());
    let next_offset = end as u64;
    Ok(DesktopView::SourceMediaChunk {
        handle: handle.to_string(),
        source_revision: source_revision.to_owned(),
        mime_type,
        total_bytes,
        offset_bytes,
        next_offset,
        done: next_offset >= total_bytes,
        base64: STANDARD.encode(&bytes[start..end]),
    })
}

pub struct EventDesktopAdapter {
    pub timeline: Arc<dyn DesktopCore>,
    pub details: Arc<EventDetailService>,
    pub project_feedback: Option<Arc<crate::project_feedback::RootProjectFeedbackService>>,
}
impl DesktopCore for EventDesktopAdapter {
    fn handle(&self, request: &IpcRequest) -> Result<DesktopView, UiError> {
        match request.action {
            DesktopAction::EventDetail { event_id } => {
                let mut detail = self.details.detail(event_id)?;
                detail.review_available = self.project_feedback.is_some();
                Ok(DesktopView::EventDetail {
                    detail: Box::new(detail),
                })
            }
            DesktopAction::ReadSourceMedia { handle } => self.details.media(handle),
            DesktopAction::ReadSourceMediaChunk {
                ref handle,
                offset_bytes,
                max_bytes,
            } => self.details.media_chunk(handle, offset_bytes, max_bytes),
            DesktopAction::SearchProjects { ref name } => self
                .project_feedback
                .as_ref()
                .ok_or_else(|| error("feedback_not_ready", "项目纠正服务尚未连接。"))?
                .search(name),
            DesktopAction::PreviewProjectReview {
                event_id,
                ref version,
                project,
            } => self
                .project_feedback
                .as_ref()
                .ok_or_else(|| error("feedback_not_ready", "项目纠正服务尚未连接。"))?
                .preview(event_id, version, project),
            DesktopAction::ApplyProjectReview { token } => self
                .project_feedback
                .as_ref()
                .ok_or_else(|| error("feedback_not_ready", "项目纠正服务尚未连接。"))?
                .apply(token),
            _ => self.timeline.handle(request),
        }
    }
}
