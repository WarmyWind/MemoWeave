//! ING owns encrypted representation revisions. SPC owns and validates this sidecar.
use crate::*;
use memoweave_domain::{JobId, MAX_WIRE_INTEGER, RevisionRef, SourceKind};
use memoweave_ingestion::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};

pub const TRANSCRIPT_NAMESPACE: &str = "SPC.transcript";
/// OPS binds operation IDs to a live job lease and the captured policy stamp.
/// A fresh grant must not revive a worker from before the intervening revoke.
pub type SpeechCommitGate = Arc<dyn Fn(JobId, &SourceRecord) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptEdit {
    pub operation_id: JobId,
    pub expected_source_revision: RevisionRef,
    /// Supplied for every correction, including changes to time boundaries.
    pub utterance_id: Option<String>,
    pub segment: AudioSegment,
    pub audio_layout: AudioLayout,
    pub channel: u16,
    pub text: String,
    #[serde(default)]
    pub input_fingerprint: Option<String>,
}
pub struct TranscriptCommit {
    pub source: SourceRecord,
    /// None on idempotent replay; consumers must not emit a second change.
    pub change: Option<UtteranceChange>,
    pub document: TranscriptDocument,
}
pub struct TranscriptStore {
    sources: Arc<SourceStore>,
    writes: Mutex<()>,
    commit_gate: SpeechCommitGate,
}
impl TranscriptStore {
    pub fn new(sources: Arc<SourceStore>, commit_gate: SpeechCommitGate) -> Self {
        Self {
            sources,
            writes: Mutex::new(()),
            commit_gate,
        }
    }
    pub fn sources(&self) -> &SourceStore {
        &self.sources
    }
    pub fn operation_is_current(&self, operation: JobId, source: &SourceRecord) -> bool {
        (self.commit_gate)(operation, source)
    }
    pub fn read(&self, source: &SourceRecord) -> Result<TranscriptDocument, SpeechError> {
        let current = self.sources.current(&source.source, &source.use_scope)?;
        let view = self.sources.view(&current.source, &current.use_scope)?;
        load(&view)
    }
    pub fn replay_by_fingerprint(
        &self,
        source: &SourceRecord,
        operation: JobId,
        fingerprint: &str,
    ) -> Result<Option<TranscriptCommit>, SpeechError> {
        let current = self.sources.current(&source.source, &source.use_scope)?;
        let document = self.read(&current)?;
        if let Some(revision) = document
            .utterances
            .iter()
            .flat_map(|x| &x.revisions)
            .find(|x| x.operation_id == operation)
        {
            if revision.input_fingerprint.as_deref() != Some(fingerprint) {
                return Err(SpeechError::Conflict);
            }
            return Ok(Some(TranscriptCommit {
                source: current,
                change: None,
                document,
            }));
        }
        Ok(None)
    }
    pub fn record_recognition(
        &self,
        source: &SourceRecord,
        edit: TranscriptEdit,
        identity: &str,
    ) -> Result<TranscriptCommit, SpeechError> {
        self.apply(
            source,
            edit,
            TextOrigin::RawRecognition,
            TranscriptStage::Provisional,
            Some(identity.into()),
            None,
            vec![],
        )
    }
    pub fn record_context_revision(
        &self,
        source: &SourceRecord,
        edit: TranscriptEdit,
        identity: &str,
    ) -> Result<TranscriptCommit, SpeechError> {
        self.record_context_revision_with_dependencies(source, edit, identity, vec![])
    }
    pub fn record_context_revision_with_dependencies(
        &self,
        source: &SourceRecord,
        edit: TranscriptEdit,
        identity: &str,
        context_evidence: Vec<EvidenceRef>,
    ) -> Result<TranscriptCommit, SpeechError> {
        if edit.utterance_id.is_none() {
            return Err(SpeechError::Invalid);
        }
        self.apply(
            source,
            edit,
            TextOrigin::ContextRevision,
            TranscriptStage::Final,
            Some(identity.into()),
            None,
            context_evidence,
        )
    }
    /// Only an explicit user-correction source may take this path. A model text
    /// or tool echo cannot obtain user-confirmed authority.
    pub fn record_user_correction(
        &self,
        source: &SourceRecord,
        edit: TranscriptEdit,
        witness: EvidenceRef,
    ) -> Result<TranscriptCommit, SpeechError> {
        if edit.utterance_id.is_none() {
            return Err(SpeechError::Invalid);
        }
        let resolved = self.sources.resolve(&witness, &source.use_scope)?;
        if resolved.source_kind != SourceKind::UserCorrection
            || resolved.current_revision != witness.source_revision
            || resolved.exact_text.as_deref() != Some(edit.text.as_str())
        {
            return Err(SpeechError::Invalid);
        }
        self.apply(
            source,
            edit,
            TextOrigin::UserCorrection,
            TranscriptStage::UserCorrected,
            None,
            Some(witness),
            vec![],
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn apply(
        &self,
        source: &SourceRecord,
        edit: TranscriptEdit,
        origin: TextOrigin,
        stage: TranscriptStage,
        model: Option<String>,
        user_evidence: Option<EvidenceRef>,
        context_evidence: Vec<EvidenceRef>,
    ) -> Result<TranscriptCommit, SpeechError> {
        if context_evidence.len() > 32
            || !matches!(
                source.kind,
                SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
            )
            || edit.text.len() > 65536
            || edit.text.trim().is_empty()
            || edit.audio_layout.sample_rate != SAMPLE_RATE
            || edit.audio_layout.channels == 0
            || edit.audio_layout.channels > 32
            || edit.channel >= edit.audio_layout.channels
            || edit.audio_layout.samples_per_channel > MAX_WIRE_INTEGER
            || edit.segment.core_start >= edit.segment.core_end
            || edit.segment.input_start > edit.segment.core_start
            || edit.segment.input_end < edit.segment.core_end
            || edit.segment.input_end > edit.audio_layout.samples_per_channel
            || edit.segment.input_end - edit.segment.input_start > u64::from(SAMPLE_RATE) * 30
            || model
                .as_ref()
                .is_some_and(|x| x.is_empty() || x.len() > 256)
        {
            return Err(SpeechError::Invalid);
        }
        let _lock = self.writes.lock().map_err(|_| SpeechError::Conflict)?;
        let current = self.sources.current(&source.source, &source.use_scope)?;
        for reference in &context_evidence {
            let resolved = self.sources.resolve(reference, &current.use_scope)?;
            if resolved.current_revision != reference.source_revision
                || resolved.exact_text.is_none()
            {
                return Err(SpeechError::Conflict);
            }
        }
        let mut view = self.sources.view(&current.source, &current.use_scope)?;
        if view.audio_layout.as_ref().is_some_and(|x| {
            x.sample_rate != edit.audio_layout.sample_rate
                || x.channels != edit.audio_layout.channels
                || x.samples_per_channel != edit.audio_layout.samples_per_channel
        }) {
            return Err(SpeechError::Conflict);
        }
        let mut document = load(&view)?;
        let range = |start, end| EvidenceLocator::Audio {
            start_sample: start,
            end_sample: end,
            sample_rate: SAMPLE_RATE,
            channel: edit.channel,
        };
        let proposed_range = range(edit.segment.core_start, edit.segment.core_end);
        let context_range = range(edit.segment.input_start, edit.segment.input_end);
        let utterance_id = edit.utterance_id.clone().unwrap_or_else(|| {
            format!(
                "{:x}",
                Sha256::digest(
                    json!([source.source, proposed_range])
                        .to_string()
                        .as_bytes()
                )
            )
        });
        if utterance_id.len() != 64 || !utterance_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SpeechError::Invalid);
        }
        let input_hash=format!("{:x}",Sha256::digest(json!({"edit":edit,"origin":origin,"stage":stage,"model":model,"witness":user_evidence,"context_evidence":context_evidence}).to_string().as_bytes()));
        if let Some(old) = document
            .utterances
            .iter()
            .flat_map(|x| &x.revisions)
            .find(|x| x.operation_id == edit.operation_id)
        {
            if old.input_hash != input_hash {
                return Err(SpeechError::Conflict);
            }
            return Ok(TranscriptCommit {
                source: current,
                change: None,
                document,
            });
        }
        if current.revision != edit.expected_source_revision {
            return Err(SpeechError::Conflict);
        }
        if !self.operation_is_current(edit.operation_id, &current) {
            return Err(SpeechError::Conflict);
        }
        let index = match document
            .utterances
            .iter()
            .position(|x| x.utterance_id == utterance_id)
        {
            Some(index) => index,
            None => {
                if origin != TextOrigin::RawRecognition
                    || edit.utterance_id.is_some()
                    || document.utterances.len() >= 10000
                {
                    return Err(SpeechError::Invalid);
                }
                let index = document.utterances.len();
                document.utterances.push(Utterance {
                    utterance_id: utterance_id.clone(),
                    source: source.source.clone(),
                    segment_zero_based: index as u32,
                    audio_range: proposed_range.clone(),
                    context_range: context_range.clone(),
                    revisions: vec![],
                });
                index
            }
        };
        let utterance = &mut document.utterances[index];
        if utterance.revisions.len() >= 256 {
            return Err(SpeechError::Invalid);
        }
        let previous = utterance.revisions.last();
        let confirmed =
            origin == TextOrigin::UserCorrection || previous.is_some_and(|x| x.confirmed_by_user);
        let protected =
            origin != TextOrigin::UserCorrection && previous.is_some_and(|x| x.confirmed_by_user);
        let text = if protected {
            previous.unwrap().effective_text.clone()
        } else {
            edit.text.clone()
        };
        let audio_range = if protected {
            utterance.audio_range.clone()
        } else {
            proposed_range.clone()
        };
        let context_range = if protected {
            utterance.context_range.clone()
        } else {
            context_range
        };
        let text_changed = previous.is_none_or(|x| x.effective_text != text);
        let time_changed = previous.is_some() && utterance.audio_range != audio_range;
        let revision = previous.map_or(1, |x| x.revision + 1);
        let previous_text_revision = previous.map(|x| x.revision);
        let effective_stage = if confirmed {
            TranscriptStage::UserCorrected
        } else {
            stage.clone()
        };
        let conflict = protected && (edit.text != text || proposed_range != audio_range);
        let requires_raw = origin == TextOrigin::RawRecognition;
        let operation_id = edit.operation_id;
        utterance.revisions.push(TranscriptRevision {
            revision,
            operation_id: edit.operation_id,
            input_hash,
            stage,
            origin,
            proposed_text: edit.text,
            effective_text: text.clone(),
            applied: !protected,
            conflict,
            model_identity: model,
            confirmed_by_user: confirmed,
            effective_stage,
            proposed_audio_range: proposed_range,
            audio_range: audio_range.clone(),
            context_range: context_range.clone(),
            user_evidence,
            input_fingerprint: edit.input_fingerprint,
            context_evidence: context_evidence.clone(),
        });
        utterance.audio_range = audio_range.clone();
        utterance.context_range = context_range;
        let unit = ParsedUnit {
            unit: DocumentUnit::TranscriptSegment {
                segment_zero_based: utterance.segment_zero_based,
            },
            text,
            audio_range: Some(audio_range),
        };
        if let Some(existing) = view.units.iter_mut().find(|x| x.unit == unit.unit) {
            *existing = unit
        } else {
            view.units.push(unit)
        }
        view.audio_layout = Some(edit.audio_layout);
        view.extensions
            .retain(|x| x.namespace != TRANSCRIPT_NAMESPACE);
        view.extensions.push(RepresentationExtension {
            namespace: TRANSCRIPT_NAMESPACE.into(),
            schema_version: 1,
            artifact: TextArtifact::Transcript,
            payload: serde_json::to_value(&document).map_err(|_| SpeechError::Invalid)?,
            dependencies: document
                .utterances
                .iter()
                .flat_map(|u| {
                    u.revisions
                        .iter()
                        .flat_map(|r| r.user_evidence.iter().chain(r.context_evidence.iter()))
                })
                .filter(|r| r.source != current.source)
                .cloned()
                .collect(),
        });
        let partial = !view.gaps.is_empty();
        let committed = self.sources.publish_representation_checked(
            &current.source,
            &current.revision,
            view,
            partial,
            |source| {
                self.operation_is_current(operation_id, source)
                    && context_evidence.iter().all(|r| {
                        self.sources.resolve(r, &source.use_scope).is_ok_and(|v| {
                            v.current_revision == r.source_revision && v.exact_text.is_some()
                        })
                    })
                    && if requires_raw {
                        source.availability.raw == Availability::Available
                    } else {
                        !matches!(
                            source.availability.transcript,
                            Availability::Unavailable { .. }
                        )
                    }
            },
        )?;
        let change = UtteranceChange {
            utterance_id,
            previous_text_revision,
            text_revision: revision,
            source_revision: committed.revision.clone(),
            text_changed,
            time_changed,
            creates_utterance: previous_text_revision.is_none(),
            epochs: committed.epochs.clone(),
        };
        Ok(TranscriptCommit {
            source: committed,
            change: Some(change),
            document,
        })
    }
}
fn load(view: &RepresentationView) -> Result<TranscriptDocument, SpeechError> {
    let Some(extension) = view
        .extensions
        .iter()
        .find(|x| x.namespace == TRANSCRIPT_NAMESPACE)
    else {
        return Ok(TranscriptDocument {
            schema_version: 1,
            utterances: vec![],
        });
    };
    if extension.schema_version != 1 || extension.artifact != TextArtifact::Transcript {
        return Err(SpeechError::Invalid);
    }
    let document: TranscriptDocument =
        serde_json::from_value(extension.payload.clone()).map_err(|_| SpeechError::Invalid)?;
    if document.schema_version != 1 || document.utterances.len() > 10000 {
        return Err(SpeechError::Invalid);
    }
    let mut ids = std::collections::BTreeSet::new();
    for (index, utterance) in document.utterances.iter().enumerate() {
        if utterance.source != view.source
            || utterance.segment_zero_based != index as u32
            || !ids.insert(&utterance.utterance_id)
            || utterance.revisions.is_empty()
            || utterance.revisions.len() > 256
            || utterance
                .revisions
                .iter()
                .enumerate()
                .any(|(i, x)| x.revision != i as u64 + 1)
        {
            return Err(SpeechError::Invalid);
        }
    }
    Ok(document)
}
