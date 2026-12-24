//! Associate concurrent native microphone captures using ING's current evidence proof.
use crate::work_registry::WorkGate;
use memoweave_capture_audio_windows::{AudioRoute, ingest::StoredCaptureMetadata};
use memoweave_domain::{Epochs, JobId, OccurrenceTime, RunId, SourceKind};
use memoweave_ingestion::{
    DocumentUnit, EvidenceLocator, EvidenceRef, IngestionError, RepresentationView, SourceRecord,
    SourceStore,
    canonical_links::{CanonicalAction, CanonicalLinks, CanonicalOperation},
    duplicates::{CaptureOrigin, DuplicateProbe},
};
use memoweave_policy::{Channel, UseScope};
use memoweave_sync::{AudioLayout, AudioQuality, transfers::phone_microphone};
use serde::Deserialize;
use std::sync::{Arc, Mutex, mpsc::SyncSender};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recorder {
    Windows,
    Phone,
}

fn native_microphone(record: &SourceRecord, view: &RepresentationView) -> Option<Recorder> {
    if record.kind != SourceKind::Microphone
        || record.resource.channel != Channel::Microphone
        || record.use_scope != UseScope::LongTerm
        || record.provenance.is_some()
        || view.source != record.source
        || view.revision != record.revision
    {
        return None;
    }
    let stamp = record.time.monotonic.as_ref()?;
    if stamp.device_id != record.source.device_id {
        return None;
    }
    if record.resource == phone_microphone(record.source.device_id) {
        let extension = view
            .extensions
            .iter()
            .find(|ext| ext.namespace == "SYN.capture")?;
        let layout = AudioLayout::deserialize(extension.payload.get("layout")?).ok()?;
        return (matches!(record.time.occurred, OccurrenceTime::Interval { .. })
            && matches!(layout.quality, AudioQuality::Normal))
        .then_some(Recorder::Phone);
    }
    let extension = view
        .extensions
        .iter()
        .find(|ext| ext.namespace == "WAC.capture")?;
    let meta = StoredCaptureMetadata::deserialize(extension.payload.get("capture")?).ok()?;
    let chunk = meta.chunk;
    (matches!(&record.time.occurred, OccurrenceTime::Interval { range }
        if range.start.utc == chunk.captured_at.utc)
        && matches!(chunk.route, AudioRoute::Microphone { .. })
        && chunk.source == record.source
        && chunk.device_id == stamp.device_id
        && chunk.boot_id == stamp.boot_id
        && chunk.elapsed_ms == stamp.elapsed_ms
        && chunk.captured_at.utc == record.time.captured_at.utc
        && chunk.use_scope == record.use_scope
        && chunk.timestamp_reliable)
        .then_some(Recorder::Windows)
}

pub(crate) fn verifies_original_pair(sources: &SourceStore, probe: &DuplicateProbe) -> bool {
    if probe.use_scope != UseScope::LongTerm
        || probe.left_origin != CaptureOrigin::Original
        || probe.right_origin != CaptureOrigin::Original
        || probe.left.source.device_id == probe.right.source.device_id
    {
        return false;
    }
    let recorder = |e: &EvidenceRef| {
        let record = sources.current(&e.source, &probe.use_scope).ok()?;
        let view = sources.view(&e.source, &probe.use_scope).ok()?;
        (record.revision == e.source_revision)
            .then(|| native_microphone(&record, &view))
            .flatten()
    };
    matches!((recorder(&probe.left), recorder(&probe.right)), (Some(left), Some(right)) if left != right)
}

fn transcript_evidence(view: &RepresentationView) -> Vec<EvidenceRef> {
    view.units
        .iter()
        .filter_map(|unit| {
            if !matches!(unit.unit, DocumentUnit::TranscriptSegment { .. })
                || unit.audio_range.is_none()
            {
                return None;
            }
            let characters = unit.text.chars().take(4097).count();
            (40..=4096).contains(&characters).then(|| EvidenceRef {
                source: view.source.clone(),
                source_revision: view.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: unit.unit.clone(),
                    start_char: 0,
                    end_char: characters as u32,
                },
            })
        })
        .collect()
}

pub(crate) struct NativeCaptureLinks {
    sources: Arc<SourceStore>,
    canonical: Arc<CanonicalLinks>,
    reconcile: Mutex<()>,
    task_associations: SyncSender<()>,
}

impl NativeCaptureLinks {
    pub(crate) fn new(
        sources: Arc<SourceStore>,
        canonical: Arc<CanonicalLinks>,
        task_associations: SyncSender<()>,
    ) -> Self {
        Self {
            sources,
            canonical,
            reconcile: Mutex::new(()),
            task_associations,
        }
    }

    pub(crate) fn associate(
        &self,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: &Epochs,
        live: &WorkGate,
    ) -> Result<u32, IngestionError> {
        let Some(anchor) = native_microphone(record, view) else {
            return Ok(0);
        };
        let at = match &record.time.occurred {
            OccurrenceTime::Known { at } => at.utc,
            OccurrenceTime::Interval { range } => range.start.utc,
            OccurrenceTime::Unknown { .. } => return Ok(0),
        };
        let left = transcript_evidence(view);
        if left.is_empty() || !live() {
            return Ok(0);
        }
        let _serial = self
            .reconcile
            .lock()
            .map_err(|_| IngestionError::Conflict)?;
        let at = at.timestamp_millis();
        // Native Windows blocks are at most 15s and phone frames at most 30s.
        // Candidate selection is deliberately wider than the exact ING proof.
        let neighbors = self.sources.neighboring_microphone_captures(
            &record.source,
            at.saturating_sub(60_000),
            at.saturating_add(60_000),
        )?;
        let scope = UseScope::LongTerm;
        let mut linked = 0;
        for other in neighbors {
            if !live() {
                break;
            }
            let Ok(other_view) = self.sources.view(&other.source, &scope) else {
                continue;
            };
            if !matches!(native_microphone(&other, &other_view), Some(role) if role != anchor) {
                continue;
            }
            let current = self.canonical.group_status(&record.source, &scope)?;
            let candidate = self.canonical.group_status(&other.source, &scope)?;
            if current.group == candidate.group
                && current.current_verified
                && candidate.current_verified
            {
                continue;
            }
            let right = transcript_evidence(&other_view);
            'pair: for l in &left {
                for r in &right {
                    if !live() {
                        return Ok(linked);
                    }
                    match self.canonical.apply(CanonicalOperation {
                        operation: RunId::new(),
                        processing_epochs: epochs.clone(),
                        use_scope: scope.clone(),
                        action: CanonicalAction::AutoLink {
                            probe: DuplicateProbe {
                                operation: JobId::new(),
                                left: l.clone(),
                                right: r.clone(),
                                left_origin: CaptureOrigin::Original,
                                right_origin: CaptureOrigin::Original,
                                use_scope: scope.clone(),
                            },
                        },
                    }) {
                        Ok(_) => {
                            linked += 1;
                            let _ = self.task_associations.try_send(());
                            break 'pair;
                        }
                        Err(IngestionError::Invalid | IngestionError::Unavailable(_)) => {}
                        Err(error) => return Err(error),
                    }
                }
            }
        }
        Ok(linked)
    }
}
