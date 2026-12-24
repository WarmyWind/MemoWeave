//! Automatic matching for an explicitly selected single-speaker capture stream.
use super::{
    SpeakerVoice, stale,
    suggestion::{VoiceQuery, VoiceQueryAudio},
    unavailable,
};
use crate::{event_details::speaker_cluster, work_registry::WorkGate};
use memoweave_capture_audio_windows::{AudioRoute, ingest::StoredCaptureMetadata};
use memoweave_desktop::UiError;
use memoweave_domain::*;
use memoweave_identity::{
    MatchStatus, SpeakerSegment, VoiceQuality, revisions::IdentityObservation,
};
use memoweave_ingestion::{
    Availability, EvidenceLocator, EvidenceRef, RepresentationView, SourceRecord,
};
use memoweave_policy::UseScope;
use std::sync::Arc;

impl SpeakerVoice {
    pub(crate) fn verify_capture_models(&self) -> Result<(), UiError> {
        self.models().map(|_| ())
    }

    pub(crate) fn match_captured_speaker(
        &self,
        source: &SourceRecord,
        view: &RepresentationView,
        capture_pcm: &[f32],
        epochs: &Epochs,
        capture_live: WorkGate,
    ) -> Result<usize, UiError> {
        if !matches!(source.kind, SourceKind::SystemAudio | SourceKind::Microphone)
            || source.use_scope != UseScope::LongTerm
            || source.availability.raw != Availability::Available
            || source.source != view.source
            || source.revision != view.revision
            || !capture_live()
        {
            return Err(stale());
        }
        let valid_capture = if source.kind == SourceKind::SystemAudio {
            let metadata = view
                .extensions
                .iter()
                .find(|extension| extension.namespace == "WAC.capture")
                .and_then(|extension| {
                    serde_json::from_value::<StoredCaptureMetadata>(
                        extension.payload.get("capture")?.clone(),
                    )
                    .ok()
                })
                .ok_or_else(stale)?;
            matches!(metadata.chunk.route, AudioRoute::ProcessTree { .. })
                && metadata.chunk.source == source.source
        } else {
            let has_syn = view.extensions.iter().any(|e| e.namespace == "SYN.capture");
            let has_wac_mic = view
                .extensions
                .iter()
                .find(|e| e.namespace == "WAC.capture")
                .and_then(|e| serde_json::from_value::<StoredCaptureMetadata>(e.payload.get("capture")?.clone()).ok())
                .is_some_and(|m| matches!(m.chunk.route, AudioRoute::Microphone { .. }) && m.chunk.source == source.source);
            has_syn || has_wac_mic
        };
        if !valid_capture
            || !view.audio_layout.as_ref().is_some_and(|layout| {
                layout.sample_rate == 16000
                    && layout.channels == 1
                    && layout.samples_per_channel == capture_pcm.len() as u64
            })
        {
            return Err(stale());
        }
        #[cfg(windows)]
        self.cluster_captured_segments(source, view, capture_pcm);
        let profiles = self.query_profiles()?;
        if profiles.is_empty() {
            return Ok(0);
        }
        let identities = self.details.identities.as_ref().ok_or_else(unavailable)?;
        let sources = self.details.sources.clone();
        let record = source.clone();
        let write = self.write.clone();
        let match_epochs = epochs.clone();
        let gate: WorkGate = Arc::new(move || {
            capture_live()
                && write(&UseScope::LongTerm, &match_epochs)
                && sources
                    .current(&record.source, &UseScope::LongTerm)
                    .is_ok_and(|current| {
                        current.revision == record.revision
                            && current.availability.raw == Availability::Available
                    })
        });

        self.works
            .execute(UseScope::LongTerm, gate, |work| {
                let mut matched = 0;
                let ranges = view
                    .units
                    .iter()
                    .filter(|unit| !unit.text.trim().is_empty())
                    .filter_map(|unit| unit.audio_range.as_ref());
                for locator in ranges {
                    let EvidenceLocator::Audio {
                        start_sample,
                        end_sample,
                        sample_rate: 16000,
                        channel: 0,
                    } = locator
                    else {
                        continue;
                    };
                    if !(40000..=480000).contains(&end_sample.saturating_sub(*start_sample)) {
                        continue;
                    }
                    let Some(pcm) = capture_pcm.get(*start_sample as usize..*end_sample as usize)
                    else {
                        continue;
                    };
                    let segment = SpeakerSegment {
                        cluster: speaker_cluster(&source.source, locator).ok_or_else(stale)?,
                        evidence: EvidenceRef {
                            source: source.source.clone(),
                            source_revision: source.revision.clone(),
                            locator: locator.clone(),
                        },
                        recording_device: source.source.device_id,
                        quality: VoiceQuality {
                            voiced_ms: 0,
                            snr_db: None,
                            overlap: None,
                            clipped_fraction: 0.0,
                        },
                    };
                    if identities
                        .current(segment.cluster, &segment.evidence, &UseScope::LongTerm)
                        .is_ok()
                    {
                        continue;
                    }
                    let Some(comparison) = self.compare_selected(
                        VoiceQuery {
                            source,
                            segment,
                            profile_ids: &profiles,
                            epochs,
                            audio: VoiceQueryAudio::IsolatedCapture(pcm),
                        },
                        &work,
                    )?
                    else {
                        continue;
                    };
                    if comparison.decision.status != MatchStatus::AutoMatched
                        || comparison
                            .segment
                            .quality
                            .snr_db
                            .is_none_or(|snr| snr < 10.0)
                    {
                        continue;
                    }
                    let observation = IdentityObservation {
                        operation: RunId::new(),
                        segment: comparison.segment,
                        decision: comparison.decision,
                        expected_revision: None,
                        use_scope: UseScope::LongTerm,
                        epochs: epochs.clone(),
                    };
                    let proved = work.clone();
                    let live: WorkGate = Arc::new(move || proved.is_live());
                    let receipt = self
                        .admission
                        .execute("capture-match", &observation, None, live, || {
                            identities.observe(observation.clone())
                        })?
                        .map_err(|_| stale())?;
                    matched += usize::from(!receipt.automatic_update_ignored);
                }
                Ok(matched)
            })
            .map_err(|_| stale())?
    }
}
