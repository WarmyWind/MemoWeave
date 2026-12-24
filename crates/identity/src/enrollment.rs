//! Explicit consent, encrypted features and optional independent sample audio.
use crate::quality::assess_quality;
use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_model_gateway::*;
use memoweave_policy::UseScope;
use memoweave_storage::{
    BlobReceipt, BlobStore, CommandSpec, CompareAndSwap, Migration, ModuleWriter, ReadView,
    StorageError,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentConsent {
    pub action: String,
    pub person: PersonRef,
    pub segment: EvidenceRef,
    pub retain_original: bool,
    pub allow_feature_long_term: bool,
    /// Explicit review of this exact excerpt; not an automatic overlap detector.
    pub single_speaker_confirmed: bool,
}
pub fn consent_text(consent: &EnrollmentConsent) -> String {
    serde_json::to_string(consent).expect("data-only consent")
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnrollmentCommand {
    pub operation_id: JobId,
    pub profile_id: EntityId,
    pub expected_profile: Option<RevisionRef>,
    pub consent: EnrollmentConsent,
    pub consent_witness: EvidenceRef,
    pub segment: SpeakerSegment,
    pub input_scope: UseScope,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EnrollmentSample {
    pub sample_id: EntityId,
    pub profile_id: EntityId,
    pub person: PersonRef,
    pub evidence: EvidenceRef,
    pub consent_witness: EvidenceRef,
    pub consent_sha256: String,
    pub recording_sha256: String,
    pub quality: VoiceQuality,
    pub quality_version: String,
    pub vad_model_identity: String,
    /// None after an explicit feature erasure. Independent authorized sample
    /// playback metadata may remain; this row can no longer enter matching.
    pub feature: Option<VoiceFeature>,
    pub original_retained: bool,
    pub input_was_run_only: bool,
}
#[derive(Debug, Clone, Copy)]
pub enum VoiceAccess {
    Feature,
    SampleAudio,
}
/// Separate current permissions for biometric feature vs enrollment playback.
/// Raw source expiry alone must not masquerade as feature revocation.
pub type VoiceAccessGate = Arc<dyn Fn(&EnrollmentSample, VoiceAccess) -> bool + Send + Sync>;
/// Captured job lease / POL generation; never refresh an old job after regrant.
pub type EnrollmentJobGate = Arc<dyn Fn(&EnrollmentCommand) -> bool + Send + Sync>;
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct EnrollmentReceipt {
    pub sample_id: EntityId,
    pub profile_revision: RevisionRef,
    pub sample_count: usize,
    pub voiced_ms: u64,
    pub independent_recordings: usize,
    pub suggested_sample_target_met: bool,
    pub original_retained: bool,
}
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct EnrollmentContract {
    pub command: EnrollmentCommand,
    pub sample: EnrollmentSample,
    pub receipt: EnrollmentReceipt,
}
pub fn migration() -> Migration {
    Migration {
        owner: "IDN",
        version: 1,
        tables: &[
            "idn_profiles",
            "idn_profile_history",
            "idn_samples",
            "idn_receipts",
        ],
        sql: include_str!("../migrations/001_enrollment.sql"),
    }
}
pub struct EnrollmentStore {
    pub(crate) writer: ModuleWriter,
    pub(crate) reader: ReadView,
    pub(crate) sources: Arc<SourceStore>,
    pub(crate) people: Arc<MemoryRepository>,
    pub(crate) blobs: Arc<BlobStore>,
    models: Option<EnrollmentModels>,
    access: VoiceAccessGate,
    jobs: EnrollmentJobGate,
    pub(crate) writes: Mutex<()>,
    pub(crate) control_gate: crate::lifecycle::VoiceControlGate,
    pub(crate) lifecycle_gate: crate::lifecycle::VoiceLifecycleGate,
    audio_decoder: Option<Arc<memoweave_ingestion::importers::ImportWorkerClient>>,
}
pub struct EnrollmentServices {
    pub sources: Arc<SourceStore>,
    pub people: Arc<MemoryRepository>,
    pub blobs: Arc<BlobStore>,
    pub embedder: Arc<SpeakerEmbedder>,
    pub vad: Arc<dyn ModelProvider>,
    pub access: VoiceAccessGate,
    pub jobs: EnrollmentJobGate,
}
struct EnrollmentModels {
    embedder: Arc<SpeakerEmbedder>,
    vad: Arc<dyn ModelProvider>,
}
/// Native callers can bind both models and the decoder to one cancellable job.
pub struct EnrollmentRuntime<'a> {
    pub embedder: &'a SpeakerEmbedder,
    pub vad: &'a dyn ModelProvider,
    pub decoder: Option<&'a memoweave_ingestion::importers::ImportWorkerClient>,
    pub cancellation: &'a std::sync::atomic::AtomicBool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentHead {
    pub person: PersonRef,
    pub revision: RevisionRef,
    pub enabled: bool,
}
pub struct EnrollmentMetadataServices {
    pub sources: Arc<SourceStore>,
    pub people: Arc<MemoryRepository>,
    pub blobs: Arc<BlobStore>,
    pub access: VoiceAccessGate,
    pub jobs: EnrollmentJobGate,
}
fn failed(_: impl std::fmt::Display) -> IdentityError {
    IdentityError::Pending
}
impl EnrollmentStore {
    pub fn new(
        writer: ModuleWriter,
        reader: ReadView,
        services: EnrollmentServices,
    ) -> Result<Self, IdentityError> {
        let EnrollmentServices {
            sources,
            people,
            blobs,
            embedder,
            vad,
            access,
            jobs,
        } = services;
        if vad.capability() != Capability::Vad {
            return Err(IdentityError::Invalid);
        }
        Self::open_metadata(
            writer,
            reader,
            EnrollmentMetadataServices {
                sources,
                people,
                blobs,
                access,
                jobs,
            },
        )?
        .with_models(embedder, vad)
    }
    /// Existing encrypted samples/profiles remain readable and removable when
    /// local inference packages are missing. Enrollment stays unavailable.
    pub fn open_metadata(
        writer: ModuleWriter,
        reader: ReadView,
        services: EnrollmentMetadataServices,
    ) -> Result<Self, IdentityError> {
        let EnrollmentMetadataServices {
            sources,
            people,
            blobs,
            access,
            jobs,
        } = services;
        reader
            .query(|c| {
                c.query_row("SELECT count(*) FROM idn_voice_operations", [], |r| {
                    r.get::<_, i64>(0)
                })
            })
            .map_err(failed)?;
        Ok(Self {
            writer,
            reader,
            sources,
            people,
            blobs,
            models: None,
            access,
            jobs,
            writes: Mutex::new(()),
            control_gate: Arc::new(|_| false),
            lifecycle_gate: Arc::new(|_| false),
            audio_decoder: None,
        })
    }
    pub fn with_models(
        mut self,
        embedder: Arc<SpeakerEmbedder>,
        vad: Arc<dyn ModelProvider>,
    ) -> Result<Self, IdentityError> {
        if vad.capability() != Capability::Vad {
            return Err(IdentityError::Invalid);
        }
        self.models = Some(EnrollmentModels { embedder, vad });
        Ok(self)
    }
    /// Container decoding stays in ING's byte-only sandbox. PCM remains supported
    /// without installing a native decoder in this identity module.
    pub fn with_audio_decoder(
        mut self,
        decoder: Arc<memoweave_ingestion::importers::ImportWorkerClient>,
    ) -> Self {
        self.audio_decoder = Some(decoder);
        self
    }
    pub(crate) fn person_current(&self, person: PersonRef) -> bool {
        self.people
            .entity(person.entity_id)
            .is_ok_and(|p| p.entity.kind == EntityKind::Person && p.entity.redirected_to.is_none())
    }
    pub(crate) fn consent_current(&self, witness: &EvidenceRef, expected_hash: &str) -> bool {
        let Ok(current) = self.sources.current(&witness.source, &UseScope::LongTerm) else {
            return false;
        };
        if current.kind != SourceKind::UserCorrection {
            return false;
        }
        let reference = EvidenceRef {
            source: witness.source.clone(),
            source_revision: current.revision,
            locator: witness.locator.clone(),
        };
        self.sources
            .resolve(&reference, &UseScope::LongTerm)
            .is_ok_and(|e| {
                e.exact_text
                    .is_some_and(|text| format!("{:x}", Sha256::digest(text)) == expected_hash)
            })
    }
    pub(crate) fn current_unchecked(
        &self,
        id: EntityId,
    ) -> Result<Option<VoiceProfileVersion>, IdentityError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT current_json FROM idn_profiles WHERE profile_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        rows.first()
            .map(|raw| serde_json::from_str(raw).map_err(failed))
            .transpose()
    }
    pub fn enrollment_head(&self, id: EntityId) -> Result<Option<EnrollmentHead>, IdentityError> {
        Ok(self.current_unchecked(id)?.map(|profile| EnrollmentHead {
            person: profile.person,
            revision: profile.revision,
            enabled: profile.enabled,
        }))
    }
    /// Management metadata remains available when a sample can no longer be matched.
    pub fn enrolled_heads(
        &self, after: Option<EntityId>,
    ) -> Result<(Vec<EnrollmentHead>, Option<EntityId>), IdentityError> {
        let mut rows: Vec<(String, String)> = self.reader.query(|db| {
            db.query_map(
                "SELECT person_id,json_extract(current_json,'$.revision') FROM idn_profiles WHERE profile_id>?1 AND json_extract(current_json,'$.enabled')=1 ORDER BY profile_id LIMIT 33",
                [after.map(|id| id.to_string()).unwrap_or_default()], |r| Ok((r.get(0)?, r.get(1)?)),
            )
        }).map_err(failed)?;
        let more = rows.len() > 32;
        rows.truncate(32);
        let items: Vec<_> = rows.into_iter().map(|(person, revision)| {
            Ok(EnrollmentHead {
                person: PersonRef { entity_id: serde_json::from_value(json!(person)).map_err(failed)? },
                revision: serde_json::from_str(&revision).map_err(failed)?,
                enabled: true,
            })
        }).collect::<Result<_, IdentityError>>()?;
        let next = items.last().filter(|_| more).map(|item| item.revision.entity_id);
        Ok((items, next))
    }
    pub fn samples(&self, id: EntityId) -> Result<Vec<EnrollmentSample>, IdentityError> {
        let profile = self.current_unchecked(id)?;
        if profile.as_ref().is_some_and(|p| !p.enabled) {
            return Err(IdentityError::Revoked);
        }
        let values = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT record_json FROM idn_samples WHERE profile_id=?1 AND json_extract(record_json,'$.feature') IS NOT NULL ORDER BY sample_id",
                    [id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(failed)?;
        let mut samples = vec![];
        for raw in values {
            let sample: EnrollmentSample = serde_json::from_str(&raw).map_err(failed)?;
            if !self.voice_lifecycle_allows(&sample, VoiceAccess::Feature)? {
                return Err(IdentityError::Revoked);
            }
            if profile.as_ref().is_none_or(|p| {
                p.person != sample.person
                    || sample.feature.as_ref().is_none_or(|f| p.space != f.space)
            }) || sample.profile_id != id
                || sample
                    .feature
                    .as_ref()
                    .is_none_or(|f| f.validate().is_err())
            {
                return Err(IdentityError::Invalid);
            }
            if !(self.access)(&sample, VoiceAccess::Feature)
                || !self.person_current(sample.person)
                || !self.consent_current(&sample.consent_witness, &sample.consent_sha256)
            {
                return Err(IdentityError::Revoked);
            }
            samples.push(sample);
        }
        if self.current_unchecked(id)?.as_ref().map(|p| &p.revision)
            != profile.as_ref().map(|p| &p.revision)
            || samples
                .iter()
                .any(|s| !(self.access)(s, VoiceAccess::Feature))
        {
            return Err(IdentityError::Revoked);
        }
        Ok(samples)
    }
    pub fn profile(&self, id: EntityId) -> Result<VoiceProfileVersion, IdentityError> {
        let mut profile = self.current_unchecked(id)?.ok_or(IdentityError::Invalid)?;
        let samples = self.samples(id)?;
        if !profile.enabled
            || samples.len() != profile.features.len()
            || !self.person_current(profile.person)
        {
            return Err(IdentityError::Revoked);
        }
        profile.features = samples
            .iter()
            .map(|s| s.feature.clone().ok_or(IdentityError::Revoked))
            .collect::<Result<Vec<_>, _>>()?;
        profile.enrollment_sample_ids = samples.iter().map(|s| s.sample_id).collect();
        profile.validate()?;
        if !self
            .current_unchecked(id)?
            .is_some_and(|p| p.enabled && p.revision == profile.revision)
        {
            return Err(IdentityError::Revoked);
        }
        Ok(profile)
    }
    fn pcm(
        &self,
        record: &SourceRecord,
        command: &EnrollmentCommand,
        runtime: &EnrollmentRuntime<'_>,
    ) -> Result<Zeroizing<Vec<f32>>, IdentityError> {
        let segment = &command.segment;
        if record.mime_type != "audio/x-pcm-f32le" {
            let client = runtime.decoder.ok_or(IdentityError::Pending)?;
            let bytes = Zeroizing::new(
                self.sources
                    .raw_bytes(&record.source, &record.use_scope)
                    .map_err(failed)?,
            );
            let sources = self.sources.clone();
            let jobs = self.jobs.clone();
            let bound_command = command.clone();
            let gate: memoweave_ingestion::importers::ImportCommitGate =
                Arc::new(move |job, source| {
                    job == bound_command.operation_id
                        && jobs(&bound_command)
                        && sources
                            .current(&source.source, &source.use_scope)
                            .is_ok_and(|r| {
                                r.revision == source.revision
                                    && r.availability.raw == Availability::Available
                            })
                });
            return memoweave_ingestion::import_media::decode_import_audio_segment(
                client,
                record,
                &bytes,
                &segment.evidence,
                command.operation_id,
                runtime.cancellation,
                &gate,
            )
            .map_err(failed);
        }
        let bytes = Zeroizing::new(
            self.sources
                .raw_bytes(&record.source, &record.use_scope)
                .map_err(failed)?,
        );
        let EvidenceLocator::Audio {
            start_sample,
            end_sample,
            sample_rate: 16000,
            channel: 0,
        } = segment.evidence.locator
        else {
            return Err(IdentityError::Invalid);
        };
        if end_sample <= start_sample
            || end_sample > bytes.len() as u64 / 4
            || bytes.len() % 4 != 0
            || end_sample - start_sample > 480000
        {
            return Err(IdentityError::Invalid);
        }
        Ok(Zeroizing::new(
            bytes[start_sample as usize * 4..end_sample as usize * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|x| f32::from_le_bytes(*x))
                .collect(),
        ))
    }
    pub fn enroll(&self, command: &EnrollmentCommand) -> Result<EnrollmentReceipt, IdentityError> {
        let cancellation = std::sync::atomic::AtomicBool::new(false);
        self.enroll_on(command, self.models.as_ref().map(|models| EnrollmentRuntime {
            embedder: &models.embedder,
            vad: models.vad.as_ref(),
            decoder: self.audio_decoder.as_deref(),
            cancellation: &cancellation,
        }))
    }

    pub fn enroll_with_runtime(
        &self,
        command: &EnrollmentCommand,
        runtime: EnrollmentRuntime<'_>,
    ) -> Result<EnrollmentReceipt, IdentityError> {
        self.enroll_on(command, Some(runtime))
    }

    fn enroll_on(
        &self,
        command: &EnrollmentCommand,
        runtime: Option<EnrollmentRuntime<'_>>,
    ) -> Result<EnrollmentReceipt, IdentityError> {
        let _lock = self.writes.lock().map_err(failed)?;
        if !matches!(
            command.consent.action.as_str(),
            "enroll_voice" | "reenroll_voice"
        ) || !command.consent.allow_feature_long_term
            || command.consent.person.entity_id == command.profile_id
            || command.segment.evidence != command.consent.segment
            || !self.person_current(command.consent.person)
            || !(self.jobs)(command)
        {
            return Err(IdentityError::Revoked);
        }
        let expected_text = consent_text(&command.consent);
        let consent_hash = format!("{:x}", Sha256::digest(&expected_text));
        if !self.consent_current(&command.consent_witness, &consent_hash) {
            return Err(IdentityError::Revoked);
        }
        let runtime = runtime.ok_or(IdentityError::Pending)?;
        let (embedder, vad) = (runtime.embedder, runtime.vad);
        if vad.capability() != Capability::Vad {
            return Err(IdentityError::Invalid);
        }
        let input_hash = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(command, embedder.space(), vad.model_identity()))
                    .map_err(failed)?
            )
        );
        let previous: Vec<(String, String)> = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT input_hash,receipt_json FROM idn_receipts WHERE operation_id=?1",
                    [command.operation_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .map_err(failed)?;
        if let Some((hash, receipt)) = previous.first() {
            if hash != &input_hash {
                return Err(IdentityError::Invalid);
            }
            let receipt: EnrollmentReceipt = serde_json::from_str(receipt).map_err(failed)?;
            let profile = self.profile(command.profile_id)?;
            if !profile.enrollment_sample_ids.contains(&receipt.sample_id) {
                return Err(IdentityError::Revoked);
            }
            return Ok(receipt);
        }
        if !self.voice_enrollment_allowed(command) {
            return Err(IdentityError::Revoked);
        }
        let record = self
            .sources
            .current(&command.segment.evidence.source, &command.input_scope)
            .map_err(failed)?;
        if record.revision != command.segment.evidence.source_revision {
            return Err(IdentityError::Invalid);
        }
        let old = self.current_unchecked(command.profile_id)?;
        let reenroll = command.consent.action == "reenroll_voice";
        if reenroll != old.as_ref().is_some_and(|p| !p.enabled) {
            return Err(IdentityError::Revoked);
        }
        if old.as_ref().map(|p| &p.revision) != command.expected_profile.as_ref()
            || old.as_ref().is_some_and(|p| {
                p.person != command.consent.person || (!reenroll && p.space != *embedder.space())
            })
        {
            return Err(IdentityError::Invalid);
        }
        let mut samples = if old.is_some() && !reenroll {
            self.samples(command.profile_id)?
        } else {
            vec![]
        };
        if samples.len() >= 32 {
            return Err(IdentityError::Invalid);
        }
        let sample_key = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(command.consent.person, &command.segment.evidence))
                    .map_err(failed)?
            )
        );
        let exists: bool = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM idn_samples WHERE sample_key=?1)",
                    [&sample_key],
                    |r| r.get(0),
                )
            })
            .map_err(failed)?;
        if exists {
            return Err(IdentityError::Invalid);
        } // no double enrollment by changing a job ID
        let pcm = self.pcm(&record, command, &runtime)?;
        let vad_request = InferenceRequest {
            schema_version: 1,
            request_id: command.operation_id,
            capability: Capability::Vad,
            model_identity: vad.model_identity().into(),
            input_revision: record.revision.clone(),
            source: record.source.clone(),
            epochs: vad.request_epochs(command.operation_id, &record.epochs),
            use_scope: record.use_scope.clone(),
            input: InferenceInput::Audio {
                pcm_f32_base64: STANDARD
                    .encode(pcm.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()),
                sample_rate: 16000,
                channels: 1,
                offset_ms: 0,
            },
        };
        if !(self.jobs)(command) {
            return Err(IdentityError::Revoked);
        }
        let result = vad.infer(&vad_request).map_err(failed)?;
        if result.request_id != vad_request.request_id
            || result.model_identity != vad_request.model_identity
            || result.input_revision != vad_request.input_revision
            || result.epochs != vad_request.epochs
            || result.use_scope != vad_request.use_scope
            || !(self.jobs)(command)
        {
            return Err(IdentityError::Revoked);
        }
        let InferenceOutput::Vad {
            segments: speech_spans,
            covered_samples,
        } = result.output
        else {
            return Err(IdentityError::Invalid);
        };
        if covered_samples != pcm.len() as u64 {
            return Err(IdentityError::Invalid);
        }
        let mut segment = command.segment.clone();
        segment.quality = assess_quality(
            &pcm,
            &speech_spans,
            command.consent.single_speaker_confirmed,
        )?;
        if segment.quality.voiced_ms < 8000 {
            return Err(IdentityError::Rejected(VoiceRejection::TooShort));
        }
        let jobs = self.jobs.clone();
        let captured = command.clone();
        let gate: IdentityJobGate = Arc::new(move |_, _, _| jobs(&captured));
        let feature =
            match embedder.extract(&record, &segment, &pcm, command.operation_id, &gate)? {
                EmbeddingOutcome::Ready(feature) => feature,
                EmbeddingOutcome::Rejected(reason) => return Err(IdentityError::Rejected(reason)),
            };
        let sample = EnrollmentSample {
            sample_id: EntityId::new(),
            profile_id: command.profile_id,
            person: command.consent.person,
            evidence: command.segment.evidence.clone(),
            consent_witness: command.consent_witness.clone(),
            consent_sha256: consent_hash,
            recording_sha256: record.content_sha256.clone(),
            quality: segment.quality,
            quality_version: "IDN.vad_snr.v1".into(),
            vad_model_identity: vad.model_identity().into(),
            feature: Some(feature),
            original_retained: command.consent.retain_original,
            input_was_run_only: matches!(record.use_scope, UseScope::RunOnly { .. }),
        };
        if !(self.access)(&sample, VoiceAccess::Feature)
            || (!reenroll && !self.voice_lifecycle_allows(&sample, VoiceAccess::Feature)?)
            || (sample.original_retained && !(self.access)(&sample, VoiceAccess::SampleAudio))
        {
            return Err(IdentityError::Revoked);
        }
        samples.push(sample.clone());
        let revision = RevisionRef {
            entity_id: command.profile_id,
            revision_id: RevisionId::new(),
            number: old.as_ref().map_or(1, |p| p.revision.number + 1),
        };
        let profile = VoiceProfileVersion {
            profile_id: command.profile_id,
            person: sample.person,
            revision: revision.clone(),
            space: embedder.space().clone(),
            enrollment_sample_ids: samples.iter().map(|s| s.sample_id).collect(),
            features: samples
                .iter()
                .map(|s| s.feature.clone().ok_or(IdentityError::Revoked))
                .collect::<Result<Vec<_>, _>>()?,
            enabled: true,
        };
        profile.validate()?;
        let (independent, voiced_ms) = crate::enrollment_review::diversity(&samples);
        let receipt = EnrollmentReceipt {
            sample_id: sample.sample_id,
            profile_revision: revision.clone(),
            sample_count: samples.len(),
            voiced_ms,
            independent_recordings: independent,
            suggested_sample_target_met: samples.len() >= 2
                && independent >= 2
                && voiced_ms >= 20000,
            original_retained: sample.original_retained,
        };
        // No new raw bytes exist at all when the user chose feature-only.
        let raw = if sample.original_retained {
            let pcm_bytes =
                Zeroizing::new(pcm.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>());
            Some(
                self.blobs
                    .put(
                        record.source.clone(),
                        vad_request.epochs.clone(),
                        "voice-enrollment",
                        &pcm_bytes,
                    )
                    .map_err(failed)?,
            )
        } else {
            None
        };
        let spec = CommandSpec {
            idempotency_key: format!("idn:enroll:{}", command.operation_id),
            input_hash: input_hash.clone(),
            epochs: vad_request.epochs,
            compare_and_swap: vec![CompareAndSwap {
                entity_key: format!("profile:{}", command.profile_id),
                expected_revision: revision.number - 1,
            }],
        };
        let result=self.writer.command(&spec,|| {
            if !(self.jobs)(command) || !(self.access)(&sample,VoiceAccess::Feature) || !self.person_current(sample.person)
                || !self.voice_enrollment_allowed(command)
                || (!reenroll && !self.voice_lifecycle_allows(&sample,VoiceAccess::Feature).unwrap_or(false))
                || (sample.original_retained && !(self.access)(&sample,VoiceAccess::SampleAudio))
                || !self.consent_current(&sample.consent_witness,&sample.consent_sha256)
                || !self.sources.current(&record.source,&record.use_scope).is_ok_and(|r|r.revision==record.revision && r.availability.raw==Availability::Available) {return Err(StorageError::Rejected("voice_enrollment_revoked".into()))}
            Ok(())
        },|tx| {
            if reenroll {tx.execute("DELETE FROM idn_voice_profile_denials WHERE profile_id=?1",[command.profile_id.to_string()])?;}
            tx.execute("INSERT INTO idn_samples VALUES(?1,?2,?3,?4,?5,?6)",(sample.sample_id.to_string(),command.profile_id.to_string(),record.source.idempotency_key(),sample_key,serde_json::to_string(&sample).unwrap(),raw.as_ref().map(|b|serde_json::to_string(b).unwrap())))?;
            tx.execute("INSERT INTO idn_profiles VALUES(?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET current_json=excluded.current_json",(command.profile_id.to_string(),sample.person.entity_id.to_string(),serde_json::to_string(&profile).unwrap()))?;
            tx.execute("INSERT INTO idn_profile_history VALUES(?1,?2,?3)",(command.profile_id.to_string(),revision.number as i64,serde_json::to_string(&profile).unwrap()))?;
            tx.execute("INSERT INTO idn_receipts VALUES(?1,?2,?3)",(command.operation_id.to_string(),&input_hash,serde_json::to_string(&receipt).unwrap()))?;
            tx.emit("voice_profile.revised",json!({"profile_revision":revision,"sample_id":sample.sample_id}))?;
            // No PCM or feature vector is copied into infrastructure receipts.
            Ok(serde_json::to_value(&receipt).unwrap())
        });
        if let Err(error) = result {
            let present: Result<bool, _> = self.reader.query(|c| {
                c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM idn_samples WHERE sample_id=?1)",
                    [sample.sample_id.to_string()],
                    |r| r.get(0),
                )
            });
            if matches!(present, Ok(false))
                && let Some(raw) = &raw
            {
                let _ = self.blobs.remove(raw);
            }
            return Err(failed(error));
        }
        Ok(receipt)
    }
    pub fn sample_audio(&self, sample_id: EntityId) -> Result<Zeroizing<Vec<u8>>, IdentityError> {
        let (record, blob): (String, Option<String>) = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT record_json,blob_json FROM idn_samples WHERE sample_id=?1",
                    [sample_id.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
            })
            .map_err(failed)?;
        let sample: EnrollmentSample = serde_json::from_str(&record).map_err(failed)?;
        if !sample.original_retained
            || !self.voice_lifecycle_allows(&sample, VoiceAccess::SampleAudio)?
            || !(self.access)(&sample, VoiceAccess::SampleAudio)
            || !self.person_current(sample.person)
            || !self.consent_current(&sample.consent_witness, &sample.consent_sha256)
        {
            return Err(IdentityError::Revoked);
        }
        let receipt: BlobReceipt =
            serde_json::from_str(blob.as_deref().ok_or(IdentityError::Invalid)?).map_err(failed)?;
        let bytes = Zeroizing::new(self.blobs.get(&receipt).map_err(failed)?);
        if !(self.access)(&sample, VoiceAccess::SampleAudio)
            || !self.voice_lifecycle_allows(&sample, VoiceAccess::SampleAudio)?
            || !self.person_current(sample.person)
            || !self.consent_current(&sample.consent_witness, &sample.consent_sha256)
        {
            return Err(IdentityError::Revoked);
        }
        Ok(bytes)
    }
}
