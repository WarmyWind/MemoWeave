//! Actual capture representations enter UND through a short exact write proof.
use crate::{desktop_capture_links::NativeCaptureLinks, work_registry::WorkGate};
use memoweave_desktop::{UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::{canonical_links::CanonicalLinks, *};
use memoweave_policy::UseScope;
use memoweave_understanding::{
    contracts::ObservationOrigin, episodes::ObservationInput, work_threads::EpisodeStore,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
fn failed() -> UiError {
    error(
        "observation_processing_pending",
        "可见文字或原话仍待整理，请核对来源。",
    )
}
fn digest(input: &ObservationInput) -> Option<String> {
    Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(input).ok()?)
    ))
}
pub(crate) struct ObservationAdmission {
    active: Mutex<BTreeMap<JobId, (String, WorkGate)>>,
}
impl ObservationAdmission {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            active: Mutex::new(BTreeMap::new()),
        })
    }
    pub fn allows(&self, input: &ObservationInput) -> bool {
        input.use_scope == UseScope::LongTerm
            && self.active.lock().is_ok_and(|m| {
                m.get(&input.operation_id)
                    .is_some_and(|(hash, live)| digest(input).as_ref() == Some(hash) && live())
            })
    }
    pub(crate) fn ingest_observation(
        &self,
        episodes: &EpisodeStore,
        input: ObservationInput,
        live: WorkGate,
    ) -> Result<EntityId, UiError> {
        self.ingest(episodes, input, live)
    }
    fn ingest(
        &self,
        episodes: &EpisodeStore,
        input: ObservationInput,
        live: WorkGate,
    ) -> Result<EntityId, UiError> {
        let hash = digest(&input).ok_or_else(failed)?;
        if !live() {
            return Err(failed());
        }
        let id = input.operation_id;
        {
            let mut active = self.active.lock().map_err(|_| failed())?;
            if active.len() >= 64 || active.contains_key(&id) {
                return Err(failed());
            }
            active.insert(id, (hash, live));
        }
        struct Clear<'a>(&'a ObservationAdmission, JobId);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                if let Ok(mut m) = self.0.active.lock() {
                    m.remove(&self.1);
                }
            }
        }
        let _clear = Clear(self, id);
        episodes
            .ingest(input)
            .map(|c| c.episode_id)
            .map_err(|_| failed())
    }
}
#[derive(Serialize)]
pub(crate) struct ObservationReceipt {
    pub observed_units: u32,
    pub skipped_units: u32,
    pub episodes: Vec<EntityId>,
    pub associated_recordings: Option<u32>,
}
pub(crate) struct NativeObservations {
    sources: Arc<SourceStore>,
    episodes: Arc<EpisodeStore>,
    admission: Arc<ObservationAdmission>,
    capture_links: NativeCaptureLinks,
}
impl NativeObservations {
    pub fn new(
        sources: Arc<SourceStore>,
        episodes: Arc<EpisodeStore>,
        admission: Arc<ObservationAdmission>,
        canonical: Arc<CanonicalLinks>,
        task_associations: std::sync::mpsc::SyncSender<()>,
    ) -> Arc<Self> {
        Arc::new(Self {
            capture_links: NativeCaptureLinks::new(sources.clone(), canonical, task_associations),
            sources,
            episodes,
            admission,
        })
    }
    pub fn observe(
        &self,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: Epochs,
        parent: WorkGate,
    ) -> Result<ObservationReceipt, UiError> {
        let origin = match record.kind {
            SourceKind::Screen => ObservationOrigin::VisibleState,
            SourceKind::Microphone | SourceKind::SystemAudio => ObservationOrigin::Utterance,
            _ => return Err(failed()),
        };
        if record.use_scope != UseScope::LongTerm
            || view.source != record.source
            || view.revision != record.revision
            || !parent()
        {
            return Err(failed());
        }
        let expected = record.clone();
        let sources = self.sources.clone();
        let live: WorkGate = Arc::new(move || {
            parent()
                && sources
                    .current(&expected.source, &expected.use_scope)
                    .is_ok_and(|s| {
                        s.revision == expected.revision
                            && s.content_sha256 == expected.content_sha256
                            && s.epochs == expected.epochs
                    })
        });
        // A failed association never hides an otherwise readable observation.
        // Keep the pending outcome in the worker receipt.
        let associated_recordings = self.capture_links.associate(record, view, &epochs, &live).ok();
        // This is a bounded collection window, not an inferred conversation or
        // business goal. Different origins/resources/streams remain separate.
        let bucket = record
            .time
            .monotonic
            .as_ref()
            .map(|m| m.elapsed_ms / 900000)
            .unwrap_or(0);
        let lane = format!("native-observation:{bucket}");
        let mut observed = 0;
        let mut skipped = 0;
        let mut episode_ids = BTreeSet::new();
        let units = if record.kind == SourceKind::Screen {
            match memoweave_ingestion::import_media::image_text_projection(view)
                .map_err(|_| failed())?
            {
                Some(full) => vec![full],
                None => {
                    return Ok(ObservationReceipt {
                        observed_units: 0,
                        skipped_units: view
                            .units
                            .iter()
                            .filter(|u| !u.text.trim().is_empty())
                            .count() as u32,
                        episodes: vec![],
                        associated_recordings,
                    });
                }
            }
        } else {
            view.units
                .iter()
                .filter(|u| !u.text.trim().is_empty())
                .collect()
        };
        for unit in units {
            if observed >= 64 {
                skipped += 1;
                continue;
            }
            if !live() {
                return Err(failed());
            }
            let item = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&unit.unit).map_err(|_| failed())?)
            );
            let input = ObservationInput {
                operation_id: JobId::new(),
                producer_item: item,
                evidence: EvidenceRef {
                    source: record.source.clone(),
                    source_revision: record.revision.clone(),
                    locator: EvidenceLocator::Text {
                        unit: unit.unit.clone(),
                        start_char: 0,
                        end_char: unit.text.chars().count().try_into().map_err(|_| failed())?,
                    },
                },
                origin: origin.clone(),
                lane: lane.clone(),
                topic: None,
                possible_thread_ids: vec![],
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs.clone(),
            };
            episode_ids.insert(self.admission.ingest(&self.episodes, input, live.clone())?);
            observed += 1;
        }
        Ok(ObservationReceipt {
            observed_units: observed,
            skipped_units: skipped,
            episodes: episode_ids.into_iter().collect(),
            associated_recordings,
        })
    }

    /// Observe a parsed long-term imported document/image/audio into UND episodes so it
    /// appears immediately in `原话观察` (using the exact same deterministic `producer_item`
    /// and `lane` as report/memory organization to guarantee zero duplicate episodes).
    pub fn observe_imported(
        &self,
        record: &SourceRecord,
        view: &RepresentationView,
        epochs: Epochs,
        parent: WorkGate,
    ) -> Result<ObservationReceipt, UiError> {
        let origin = match record.kind {
            SourceKind::ImportedDocument | SourceKind::ImportedImage => {
                ObservationOrigin::ImportedMaterial
            }
            SourceKind::ImportedAudio => ObservationOrigin::Utterance,
            _ => return Err(failed()),
        };
        if record.use_scope != UseScope::LongTerm
            || view.source != record.source
            || view.revision != record.revision
            || !parent()
        {
            return Err(failed());
        }
        let first_unit = if record.kind == SourceKind::ImportedAudio {
            if view.audio_layout.is_none() {
                return Ok(ObservationReceipt {
                    observed_units: 0,
                    skipped_units: 0,
                    episodes: vec![],
                    associated_recordings: None,
                });
            }
            view.units
                .iter()
                .find(|u| !u.text.trim().is_empty() && u.audio_range.is_some())
        } else {
            view.units.iter().find(|u| !u.text.trim().is_empty())
        };
        let Some(unit) = first_unit else {
            return Ok(ObservationReceipt {
                observed_units: 0,
                skipped_units: 0,
                episodes: vec![],
                associated_recordings: None,
            });
        };
        let expected = record.clone();
        let sources = self.sources.clone();
        let live: WorkGate = Arc::new(move || {
            parent()
                && sources
                    .current(&expected.source, &expected.use_scope)
                    .is_ok_and(|s| {
                        s.revision == expected.revision
                            && s.content_sha256 == expected.content_sha256
                            && s.epochs == expected.epochs
                    })
        });
        if !live() {
            return Err(failed());
        }
        let trimmed_start = unit.text.len() - unit.text.trim_start().len();
        let start_char = unit.text[..trimmed_start].chars().count() as u32;
        let snippet: String = unit.text.trim().chars().take(160).collect();
        let end_char = start_char.saturating_add(snippet.chars().count() as u32);
        let input = ObservationInput {
            operation_id: JobId::new(),
            producer_item: format!("reported-source:{}", record.source.idempotency_key()),
            evidence: EvidenceRef {
                source: record.source.clone(),
                source_revision: record.revision.clone(),
                locator: EvidenceLocator::Text {
                    unit: unit.unit.clone(),
                    start_char,
                    end_char,
                },
            },
            origin,
            lane: "imported-memory".into(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: epochs,
        };
        let episode_id = self.admission.ingest(&self.episodes, input, live)?;
        Ok(ObservationReceipt {
            observed_units: 1,
            skipped_units: 0,
            episodes: vec![episode_id],
            associated_recordings: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serialized_observation_cannot_change_evidence_scope_or_epochs_and_never_survives_parent_close()
     {
        use std::sync::atomic::{AtomicBool, Ordering};
        let authority = ObservationAdmission::new();
        let mut input = ObservationInput {
            operation_id: JobId::new(),
            producer_item: "actual-unit".into(),
            evidence: EvidenceRef {
                source: SourceRef {
                    device_id: DeviceId::new(),
                    stream_id: StreamId::new(),
                    sequence: 1,
                },
                source_revision: RevisionRef {
                    entity_id: EntityId::new(),
                    revision_id: RevisionId::new(),
                    number: 2,
                },
                locator: EvidenceLocator::Text {
                    unit: DocumentUnit::Text,
                    start_char: 0,
                    end_char: 4,
                },
            },
            origin: ObservationOrigin::Utterance,
            lane: "real-route".into(),
            topic: None,
            possible_thread_ids: vec![],
            use_scope: UseScope::LongTerm,
            processing_epochs: Epochs {
                policy: 3,
                deletion: 1,
            },
        };
        assert!(!authority.allows(&input));
        let flag = Arc::new(AtomicBool::new(true));
        let live = flag.clone();
        authority.active.lock().unwrap().insert(
            input.operation_id,
            (
                digest(&input).unwrap(),
                Arc::new(move || live.load(Ordering::Acquire)),
            ),
        );
        assert!(authority.allows(&input));
        let original = input.clone();
        input.evidence.source.sequence += 1;
        assert!(!authority.allows(&input));
        input = original.clone();
        input.lane = "another-route".into();
        assert!(!authority.allows(&input));
        input = original.clone();
        input.processing_epochs.policy += 1;
        assert!(!authority.allows(&input));
        input = original.clone();
        input.use_scope = UseScope::RunOnly {
            run_id: RunId::new(),
        };
        assert!(!authority.allows(&input));
        flag.store(false, Ordering::Release);
        assert!(!authority.allows(&original));
    }
}
