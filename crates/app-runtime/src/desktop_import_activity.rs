//! A native import action is projected from ING's actual durable batch ledger.
//! It is separate from business outcomes and never changes source occurrence time.
use crate::{desktop_imports::DesktopImports, profile::LocalProfile, timeline::*};
use memoweave_desktop::{
    DetailAvailability, DetailSource, DetailUnit, EventDetail, UiError, error,
};
use memoweave_domain::*;
use memoweave_ingestion::{batch_jobs::*, *};
use memoweave_memory_graph::*;
use memoweave_policy::{Stage, UseScope};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

fn failed() -> UiError {
    error(
        "import_activity_changed",
        "这条导入记录或资料已变化，请刷新后核对。",
    )
}
fn enum_text(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".into())
}
fn availability(value: &Availability) -> DetailAvailability {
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
const HISTORICAL_BATCH_GAP_MS: i64 = 7 * 86_400_000;
const EARLIER_CALENDAR_DAY_MIN_GAP_MS: i64 = 3_600_000;

#[derive(Debug, Clone)]
pub(crate) struct BatchDisplayAnchor {
    pub display_ms: i64,
    pub anchor_note: Option<String>,
}

pub(crate) struct ImportActivities {
    profile: Arc<LocalProfile>,
    imports: Arc<DesktopImports>,
    sources: Arc<SourceStore>,
}
impl ImportActivities {
    pub fn overview(&self) -> Result<GraphSlice, UiError> {
        let state = self.current()?;
        let ids = self.imports.activity_ids(
            i64::MIN,
            state.now.utc.timestamp_millis().saturating_add(1),
            state.now.utc.timestamp_millis(),
        )?;
        let mut visible = vec![];
        for batch in ids {
            let id = EntityId::try_from(batch.as_uuid()).map_err(|_| failed())?;
            if self.batch(id, &state)?.is_some() {
                visible.push(id);
            }
        }
        let mut nodes = vec![];
        let mut edges = vec![];
        let mut partial = visible.len() > 8;
        for id in visible.into_iter().take(8) {
            let graph = self.graph(id)?.ok_or_else(failed)?;
            partial |= graph.truncated;
            nodes.extend(graph.nodes);
            edges.extend(graph.edges);
        }
        let mut graph = project(
            state.epochs,
            nodes,
            edges,
            None,
            100,
            |_| true,
            || self.current().ok().map(|s| s.epochs),
        )
        .map_err(|_| failed())?;
        graph.truncated |= partial;
        Ok(graph)
    }
    pub fn new(
        profile: Arc<LocalProfile>,
        imports: Arc<DesktopImports>,
        sources: Arc<SourceStore>,
    ) -> Arc<Self> {
        Arc::new(Self {
            profile,
            imports,
            sources,
        })
    }
    fn current(&self) -> Result<TimelineAuthority, UiError> {
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(failed());
        }
        Ok(TimelineAuthority {
            scope: UseScope::LongTerm,
            epochs: stamp.epochs,
            now: crate::desktop_root::now(),
            memory_seq: self.profile.storage().memory_seq().map_err(|_| failed())?,
            allowed: true,
        })
    }
    fn live(&self, state: &TimelineAuthority) -> bool {
        state.allowed
            && state.scope == UseScope::LongTerm
            && self.profile.memory_allowed(Stage::QueryDisplay)
            && self
                .profile
                .policy()
                .cache_stamp()
                .is_ok_and(|s| s.epochs == state.epochs)
    }
    fn batch(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Option<ImportBatch>, UiError> {
        if !self.live(state) {
            return Err(failed());
        }
        let batch_id = RunId::try_from(id.as_uuid()).map_err(|_| failed())?;
        if !self.imports.has_batch(batch_id)? {
            return Ok(None);
        }
        let batch = self.imports.display_batch(batch_id)?;
        if batch.created_ms > state.now.utc.timestamp_millis() {
            return Ok(None);
        }
        if !self.live(state) {
            return Err(failed());
        }
        // A withdrawn source's names, counts and text do not escape via history.
        Ok(batch
            .items
            .iter()
            .any(|i| i.metadata.is_some())
            .then_some(batch))
    }
    pub(crate) fn sources_for_timeline(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Vec<memoweave_domain::SourceRef>, UiError> {
        Ok(self.batch(id, state)?.into_iter()
            .flat_map(|batch| batch.items)
            .filter(|item| item.metadata.is_some())
            .map(|item| item.source)
            .collect())
    }
    /// Map requested sources to their visible native import timeline activity IDs.
    pub(crate) fn event_map_for_sources(
        &self,
        wanted: &std::collections::HashSet<memoweave_domain::SourceRef>,
    ) -> std::collections::HashMap<memoweave_domain::SourceRef, EntityId> {
        let mut map = std::collections::HashMap::new();
        if wanted.is_empty() {
            return map;
        }
        let Ok(state) = self.current() else {
            return map;
        };
        let Ok(ids) = self.imports.activity_ids(
            i64::MIN,
            state.now.utc.timestamp_millis().saturating_add(1),
            state.now.utc.timestamp_millis(),
        ) else {
            return map;
        };
        for batch_id in ids {
            let Ok(id) = EntityId::try_from(batch_id.as_uuid()) else {
                continue;
            };
            let Ok(Some(batch)) = self.batch(id, &state) else {
                continue;
            };
            for item in batch.items {
                if item.metadata.is_some() && wanted.contains(&item.source) {
                    map.entry(item.source).or_insert(id);
                    if map.len() == wanted.len() {
                        return map;
                    }
                }
            }
        }
        map
    }
    pub(crate) fn batch_display_title(batch: &ImportBatch) -> String {
        let visible: Vec<_> = batch
            .items
            .iter()
            .filter_map(|i| i.metadata.as_ref())
            .collect();
        let prefix = if batch.receipt_recovered {
            "恢复接收"
        } else {
            "导入"
        };
        if visible.is_empty() {
            return if batch.receipt_recovered {
                "恢复资料接收回执".into()
            } else {
                "发起资料导入".into()
            };
        }
        // Check if files share a common folder segment (e.g., "fixtures/01_foo.md")
        let mut folders = std::collections::BTreeSet::new();
        for meta in &visible {
            let parts: Vec<&str> = meta.name.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
            if parts.len() >= 2 {
                folders.insert(parts[parts.len() - 2].trim().to_owned());
            }
        }
        if folders.len() == 1 && visible.len() > 1 {
            let folder = folders.into_iter().next().unwrap();
            return format!("{prefix} · {folder}（{} 份）", visible.len());
        }
        let leaf = visible[0]
            .name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(visible[0].name.as_str())
            .trim();
        let stem = leaf.rsplit_once('.').map(|(s, _)| s).unwrap_or(leaf);
        let clean: String = stem.chars().take(28).collect();
        if visible.len() == 1 {
            format!("{prefix} · {clean}")
        } else {
            format!("{prefix} · {clean} 等 {} 份", visible.len())
        }
    }

    pub(crate) fn batch_status_summary(batch: &ImportBatch) -> String {
        let visible: Vec<_> = batch
            .items
            .iter()
            .filter(|i| i.metadata.is_some())
            .collect();
        let count = |s| visible.iter().filter(|i| i.state == s).count();
        let parsed_n = count(BatchItemState::Parsed);
        let partial_n = count(BatchItemState::Partial);
        let pending_n = visible
            .iter()
            .filter(|i| {
                matches!(
                    i.state,
                    BatchItemState::AwaitingBytes | BatchItemState::Queued | BatchItemState::Running
                )
            })
            .count();
        let failed_n = visible
            .iter()
            .filter(|i| matches!(i.state, BatchItemState::Failed | BatchItemState::MissingInput))
            .count();
        let mut parts = Vec::new();
        if parsed_n > 0 {
            parts.push(format!("完整读取 {parsed_n} 份"));
        }
        if partial_n > 0 {
            parts.push(format!("部分读取 {partial_n} 份"));
        }
        if pending_n > 0 {
            parts.push(format!("处理中 {pending_n} 份"));
        }
        if failed_n > 0 {
            parts.push(format!("待重试 {failed_n} 份"));
        }
        if batch.cancelled {
            parts.push("已取消".into());
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("（{}）", parts.join("，"))
        }
    }

    /// Computes the timeline display anchor for an import batch.
    ///
    /// When a strict majority of visible files carry valid filesystem `modified_at`
    /// timestamps and the batch is predominantly historical (90th percentile file
    /// modification time > 7 days earlier than `batch.created_ms`), anchors the
    /// timeline card to the real file modification date instead of polluting Today.
    /// Recently modified (<= 7 days) or undated batches stay anchored to `created_ms`.
    pub(crate) fn batch_display_anchor(batch: &ImportBatch) -> BatchDisplayAnchor {
        let visible: Vec<_> = batch
            .items
            .iter()
            .filter_map(|i| i.metadata.as_ref())
            .collect();
        if visible.is_empty() {
            return BatchDisplayAnchor {
                display_ms: batch.created_ms,
                anchor_note: None,
            };
        }
        let mut mtimes: Vec<i64> = visible
            .iter()
            .filter_map(|meta| meta.modified_at.as_ref())
            .filter_map(|m| {
                crate::folder_organizer::sanitize_file_mtime_ms(
                    m.utc.timestamp_millis(),
                    batch.created_ms,
                )
            })
            .collect();
        if mtimes.len() * 2 <= visible.len() {
            return BatchDisplayAnchor {
                display_ms: batch.created_ms,
                anchor_note: None,
            };
        }
        mtimes.sort_unstable();
        let n = mtimes.len();
        let latest = mtimes[n - 1];
        let p90_idx = ((n * 90).saturating_sub(1) / 100).min(n - 1);
        let p90 = mtimes[p90_idx];
        let shanghai_date = |ms: i64| {
            chrono::DateTime::from_timestamp_millis(ms)
                .map(|dt| dt.with_timezone(&chrono_tz::Asia::Shanghai).date_naive())
        };
        let import_day = shanghai_date(batch.created_ms);
        let latest_day = shanghai_date(latest);
        let all_dated_earlier_day =
            matches!((latest_day, import_day), (Some(ld), Some(id)) if ld < id)
                && batch.created_ms.saturating_sub(latest) >= EARLIER_CALENDAR_DAY_MIN_GAP_MS;
        let anchor_ms = if batch.created_ms.saturating_sub(p90) > HISTORICAL_BATCH_GAP_MS {
            if batch.created_ms.saturating_sub(latest) > HISTORICAL_BATCH_GAP_MS {
                latest
            } else {
                p90
            }
        } else if all_dated_earlier_day {
            latest
        } else {
            return BatchDisplayAnchor {
                display_ms: batch.created_ms,
                anchor_note: None,
            };
        };
        let anchor_date = chrono::DateTime::from_timestamp_millis(anchor_ms)
            .map(|dt| {
                dt.with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .unwrap_or_default();
        let import_date = chrono::DateTime::from_timestamp_millis(batch.created_ms)
            .map(|dt| {
                dt.with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d")
                    .to_string()
            })
            .unwrap_or_default();
        let anchor_note = if !anchor_date.is_empty() && !import_date.is_empty() {
            Some(format!(
                "按文件最后修改时间（{anchor_date}）归位；导入于 {import_date}"
            ))
        } else {
            None
        };
        BatchDisplayAnchor {
            display_ms: anchor_ms,
            anchor_note,
        }
    }

    fn projection(batch: &ImportBatch) -> Result<WorkTimelineItem, UiError> {
        let visible: Vec<_> = batch
            .items
            .iter()
            .filter(|i| i.metadata.is_some())
            .collect();
        let mut names = Vec::new();
        for item in &visible {
            if let Some(meta) = &item.metadata {
                let leaf = meta
                    .name
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(meta.name.as_str())
                    .trim();
                if !leaf.is_empty() && !names.iter().any(|existing: &String| existing == leaf) {
                    names.push(leaf.to_owned());
                    if names.len() >= 2 {
                        break;
                    }
                }
            }
        }
        let name_preview = if names.is_empty() {
            String::new()
        } else if visible.len() > names.len() {
            format!(" · {} 等", names.join("、"))
        } else {
            format!(" · {}", names.join("、"))
        };
        let anchor = Self::batch_display_anchor(batch);
        let status_summary = Self::batch_status_summary(batch);
        let mut text = if batch.receipt_recovered {
            format!("已恢复 {} 份资料接收记录{}", visible.len(), name_preview)
        } else {
            format!("导入 {} 份资料{}{}", visible.len(), name_preview, status_summary)
        };
        if let Some(ref note) = anchor.anchor_note {
            text.push_str(&format!("\n{note}"));
        }
        let display_at = TimeMark {
            utc: chrono::DateTime::from_timestamp_millis(anchor.display_ms).ok_or_else(failed)?,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        let known_at = TimeMark {
            utc: chrono::DateTime::from_timestamp_millis(batch.created_ms).ok_or_else(failed)?,
            original_timezone: "Asia/Shanghai".into(),
            uncertainty_ms: 0,
        };
        Ok(WorkTimelineItem {
            id: EntityId::try_from(batch.id.as_uuid()).map_err(|_| failed())?,
            occurred: OccurrenceTime::Known { at: display_at },
            known_at,
            logical_action: batch.id,
            stage: if batch.receipt_recovered { "import_receipt_recovered" } else { "import_started" }.into(),
            extent: text,
        })
    }
    pub(crate) fn context_binding(&self,id:EntityId)->Result<Option<crate::pi_query::BoundEvent>,UiError>{
        let state=self.current()?;
        let Some(batch)=self.batch(id,&state)? else{return Ok(None)};
        let version=format!("{:x}",Sha256::digest(serde_json::to_vec(&serde_json::json!({"id":batch.id,"created_ms":batch.created_ms,"purpose":batch.purpose,"cancelled":batch.cancelled,"items":batch.items.iter().map(|i|(&i.id,&i.source,&i.metadata)).collect::<Vec<_>>()})).map_err(|_|failed())?));
        Ok(Some(crate::pi_query::BoundEvent{id,version,label:format!("资料导入（{}份）",batch.expected),work_event:false,sources:batch.items.iter().filter_map(|i|i.metadata.as_ref().map(|m|(i.source.clone(),m.name.clone()))).collect()}))
    }
    pub fn detail(&self, id: EntityId) -> Result<Option<EventDetail>, UiError> {
        let state = self.current()?;
        let Some(batch) = self.batch(id, &state)? else {
            return Ok(None);
        };
        let item = Self::projection(&batch)?;
        let visible: Vec<_> = batch
            .items
            .iter()
            .filter(|i| i.metadata.is_some())
            .collect();
        let mut sources = vec![];
        let mut budget = 48usize << 10;
        let mut stamps = vec![];
        for entry in visible.iter().take(64) {
            let Some(metadata) = &entry.metadata else {
                continue;
            };
            let Ok(record) = self.sources.current(&entry.source, &UseScope::LongTerm) else {
                continue;
            };
            let view = self.sources.view(&entry.source, &UseScope::LongTerm).ok();
            let mut truncated = false;
            let mut units = vec![];
            let (raw_asr_text, hotword_replacements) =
                crate::hotword_corrector::extract_hotword_provenance(view.as_ref());
            if let Some(view) = view {
                if view.revision != record.revision {
                    return Err(failed());
                }
                for (index, unit) in view.units.iter().enumerate() {
                    if units.len() >= 8 || budget < 4 {
                        truncated = true;
                        break;
                    }
                    let text: String = unit.text.chars().take(1200.min(budget / 4)).collect();
                    truncated |= text.len() != unit.text.len();
                    budget = budget.saturating_sub(text.len());
                    units.push(DetailUnit {
                        id: RunId::new(),
                        label: format!("保留片段{}", index + 1),
                        text,
                        start_ms: None,
                        end_ms: None,
                        speaker: None,
                        identity_status: None,
                        speaker_review_key: None,
                        unit_index: Some(index as u32),
                        speaker_label: None,
                        speaker_cluster_id: None,
                        speaker_claimed: None,
                        track_role: None,
                    });
                }
            }
            let availability = BTreeMap::from([
                ("raw".into(), availability(&record.availability.raw)),
                ("excerpt".into(), availability(&record.availability.excerpt)),
                (
                    "transcript".into(),
                    availability(&record.availability.transcript),
                ),
                ("image".into(), availability(&record.availability.image)),
            ]);
            stamps.push((
                record.source.clone(),
                record.revision.clone(),
                record.availability.clone(),
            ));
            sources.push(DetailSource {
                id: RunId::new(),
                label: metadata.name.clone(),
                source_kind: enum_text(&record.kind),
                source_revision: record.revision.revision_id.to_string(),
                original_time: match &record.time.occurred {
                    OccurrenceTime::Known { at } => at.utc.to_rfc3339(),
                    OccurrenceTime::Interval { range } => format!(
                        "{} — {}",
                        range.start.utc.to_rfc3339(),
                        range.end.utc.to_rfc3339()
                    ),
                    OccurrenceTime::Unknown { .. } => {
                        let resolved_mtime = self
                            .sources
                            .imported_modified_at(&record.source)
                            .or_else(|| metadata.modified_at.clone())
                            .filter(|m| {
                                m.utc.timestamp_millis() >= crate::folder_organizer::MIN_VALID_WORK_MS
                            });
                        if let Some(m_at) = resolved_mtime {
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
                },
                availability,
                units,
                truncated,
                media_handle: None,
                media_kind: None,
                raw_asr_text,
                hotword_replacements,
                source_key: Some(record.source.idempotency_key()),
                track_role: None,
                meeting_app: None,
            });
        }
        let latest = self.batch(id, &state)?.ok_or_else(failed)?;
        if latest.revision != batch.revision
            || !self.live(&state)
            || stamps.iter().any(|(s, r, a)| {
                !self
                    .sources
                    .current(s, &UseScope::LongTerm)
                    .is_ok_and(|x| x.revision == *r && x.availability == *a)
            })
        {
            return Err(failed());
        }
        let version = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(&batch.id, batch.revision, &stamps)).map_err(|_| failed())?
            )
        );
        let anchor = Self::batch_display_anchor(&batch);
        let summary_prefix = if let Some(ref note) = anchor.anchor_note {
            format!("{note}，不代表最终采用。")
        } else if batch.receipt_recovered {
            "此为恢复的接收回执，原导入操作信息不完整，不代表资料业务发生时间或最终采用。".into()
        } else {
            "时间为本次主动导入的时间，不代表资料原始发生时间或最终采用。".into()
        };
        Ok(Some(EventDetail {
            id,
            version,
            stage: item.stage.clone(),
            level: "native_receipt".into(),
            extent: item.extent,
            project: None,
            actor: None,
            contribution: "unknown".into(),
            summary: Some(format!(
                "{}当前可核对{}份资料{}。",
                summary_prefix,
                visible.len(),
                if visible.len() > 64 {
                    "，此处显示前64份，请在导入详情继续查看"
                } else {
                    ""
                }
            )),
            sources,
            tasks: vec![],
            tasks_available: false,
            missing_sources: 0,
            review_available: false,
            keyframe_path: None,
            visual_summary: None,
            visual_status: None,
            visual_model: None,
        }))
    }
    pub fn graph(&self, id: EntityId) -> Result<Option<GraphSlice>, UiError> {
        let state = self.current()?;
        let Some(batch) = self.batch(id, &state)? else {
            return Ok(None);
        };
        let item = Self::projection(&batch)?;
        let center = format!("event:{id}");
        let display_utc = match &item.occurred {
            OccurrenceTime::Known { at } => at.utc,
            OccurrenceTime::Interval { range } => range.start.utc,
            OccurrenceTime::Unknown { .. } => item.known_at.utc,
        };
        let at = display_utc
            .with_timezone(&chrono_tz::Asia::Shanghai)
            .format("%Y-%m-%d %H:%M")
            .to_string();
        let mut nodes = vec![GraphNode {
            id: center.clone(),
            kind: NodeKind::Event,
            label: Self::batch_display_title(&batch),
            entity: Some(id),
            source: None,
            revision: None,
            time_label: Some(at),
            availability: "available".into(),
        }];
        let mut edges = vec![];
        let mut omitted = false;
        for entry in batch.items.iter().filter(|i| i.metadata.is_some()) {
            if nodes.len() >= 100 {
                omitted = true;
                break;
            }
            let Ok(record) = self.sources.current(&entry.source, &UseScope::LongTerm) else {
                continue;
            };
            let key = format!("source:{}", entry.source.idempotency_key());
            let kind = match record.kind {
                SourceKind::ImportedImage => NodeKind::Image,
                SourceKind::ImportedAudio => NodeKind::Audio,
                _ => NodeKind::Document,
            };
            let time_label = match &record.time.occurred {
                OccurrenceTime::Known { at } => at
                    .utc
                    .with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
                OccurrenceTime::Interval { range } => range
                    .start
                    .utc
                    .with_timezone(&chrono_tz::Asia::Shanghai)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
                OccurrenceTime::Unknown { .. } => self
                    .sources
                    .imported_modified_at(&record.source)
                    .or_else(|| entry.metadata.as_ref().and_then(|m| m.modified_at.clone()))
                    .filter(|m| {
                        m.utc.timestamp_millis() >= crate::folder_organizer::MIN_VALID_WORK_MS
                    })
                    .map(|m| {
                        format!(
                            "{}（文件修改时间）",
                            m.utc
                                .with_timezone(&chrono_tz::Asia::Shanghai)
                                .format("%Y-%m-%d %H:%M")
                        )
                    })
                    .unwrap_or_else(|| "原始发生时间见来源".into()),
            };
            nodes.push(GraphNode {
                id: key.clone(),
                kind,
                label: record.display_name.chars().take(256).collect(),
                entity: Some(record.revision.entity_id),
                source: Some(record.source),
                revision: Some(record.revision.clone()),
                time_label: Some(time_label),
                availability: if record.availability.raw == Availability::Available {
                    "original_available"
                } else {
                    "text_only"
                }
                .into(),
            });
            edges.push(EvidenceEdge {
                from: center.clone(),
                to: key,
                relation: Relation::Evidence,
                evidence_key: format!("import:{}:{}", batch.id, record.revision.revision_id),
                status: "native_import_receipt".into(),
            });
        }
        if self
            .batch(id, &state)?
            .is_none_or(|b| b.revision != batch.revision)
        {
            return Err(failed());
        }
        let mut graph = project(
            state.epochs.clone(),
            nodes,
            edges,
            Some(&center),
            100,
            |_| true,
            || self.current().ok().map(|s| s.epochs),
        )
        .map_err(|_| failed())?;
        graph.truncated |= omitted;
        Ok(Some(graph))
    }
}
impl NativeTimelineSource for ImportActivities {
    fn range(
        &self,
        range: &TimeRange,
        state: &TimelineAuthority,
    ) -> Result<Vec<WorkTimelineItem>, TimelineError> {
        if !self.live(state) {
            return Err(TimelineError::Unavailable);
        }
        let start_ms = range.start.utc.timestamp_millis();
        let end_ms = range.end.utc.timestamp_millis();
        let now_ms = state.now.utc.timestamp_millis();
        // Historically anchored batches satisfy `display_ms <= created_ms`, so any batch
        // whose displayed date falls in `[start_ms, end_ms)` was created at `created_ms >= start_ms`.
        let query_end_ms = end_ms.max(now_ms.saturating_add(1));
        let ids = self
            .imports
            .activity_ids(start_ms, query_end_ms, now_ms)
            .map_err(|_| TimelineError::Unavailable)?;
        let mut items = vec![];
        for id in ids {
            if let Some(item) = self.item(
                EntityId::try_from(id.as_uuid()).map_err(|_| TimelineError::Unavailable)?,
                state,
            )? {
                let item_ms = match &item.occurred {
                    OccurrenceTime::Known { at } => at.utc.timestamp_millis(),
                    OccurrenceTime::Interval { range } => range.start.utc.timestamp_millis(),
                    OccurrenceTime::Unknown { .. } => continue,
                };
                if item_ms >= start_ms && item_ms < end_ms {
                    items.push(item);
                }
            }
        }
        if !self.live(state) {
            return Err(TimelineError::Unavailable);
        }
        Ok(items)
    }
    fn item(
        &self,
        id: EntityId,
        state: &TimelineAuthority,
    ) -> Result<Option<WorkTimelineItem>, TimelineError> {
        self.batch(id, state)
            .and_then(|b| b.as_ref().map(Self::projection).transpose())
            .map_err(|_| TimelineError::Unavailable)
    }
}
