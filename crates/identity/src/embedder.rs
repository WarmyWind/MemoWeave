use crate::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use memoweave_domain::{JobId, SourceKind};
use memoweave_ingestion::{Availability, EvidenceLocator, SourceRecord};
use memoweave_model_gateway::*;
use std::sync::Arc;

pub enum EmbeddingOutcome {
    Rejected(VoiceRejection),
    Ready(VoiceFeature),
}
pub type IdentityJobGate = Arc<dyn Fn(JobId, &SourceRecord, &SpeakerSegment) -> bool + Send + Sync>;
pub struct MatchingJob<'a> {
    pub live: &'a IdentityJobGate,
    pub policy: &'a MatchingPolicy,
}
struct ExtractionAdmission<'a> {
    live: &'a IdentityJobGate,
    policy: Option<&'a MatchingPolicy>,
}
pub struct SpeakerEmbedder {
    provider: Arc<dyn ModelProvider>,
    space: FeatureSpace,
}
impl SpeakerEmbedder {
    pub fn new(provider: Arc<dyn ModelProvider>, dimension: u32) -> Result<Self, IdentityError> {
        if provider.capability() != Capability::Speaker {
            return Err(IdentityError::Invalid);
        }
        let space = FeatureSpace {
            model_identity: provider.model_identity().into(),
            dimension,
            sample_rate: 16000,
            normalization: "unit_l2".into(),
        };
        space.validate()?;
        Ok(Self { provider, space })
    }
    pub fn space(&self) -> &FeatureSpace {
        &self.space
    }
    pub fn extract(
        &self,
        source: &SourceRecord,
        segment: &SpeakerSegment,
        pcm: &[f32],
        job: JobId,
        live: &IdentityJobGate,
    ) -> Result<EmbeddingOutcome, IdentityError> {
        self.extract_admitted(
            source,
            segment,
            pcm,
            job,
            ExtractionAdmission { live, policy: None },
        )
    }
    /// Query-only calibrated admission; enrollment keeps its original strict quality gate.
    pub fn extract_for_matching(
        &self,
        source: &SourceRecord,
        segment: &SpeakerSegment,
        pcm: &[f32],
        job: JobId,
        context: MatchingJob<'_>,
    ) -> Result<EmbeddingOutcome, IdentityError> {
        context.policy.validate()?;
        if context.policy.space != self.space {
            return Err(IdentityError::IncompatibleSpace);
        }
        self.extract_admitted(
            source,
            segment,
            pcm,
            job,
            ExtractionAdmission {
                live: context.live,
                policy: Some(context.policy),
            },
        )
    }
    fn extract_admitted(
        &self,
        source: &SourceRecord,
        segment: &SpeakerSegment,
        pcm: &[f32],
        job: JobId,
        admission: ExtractionAdmission<'_>,
    ) -> Result<EmbeddingOutcome, IdentityError> {
        let live = admission.live;
        let count = segment.sample_count()?;
        if !matches!(
            source.kind,
            SourceKind::Microphone | SourceKind::SystemAudio | SourceKind::ImportedAudio
        ) || segment.evidence.source != source.source
            || segment.evidence.source_revision != source.revision
            || pcm.len() as u64 != count
            || pcm.len() > 480000
            || pcm.iter().any(|x| !x.is_finite() || x.abs() > 2.0)
            || segment.quality.voiced_ms > count * 1000 / 16000
        {
            return Err(IdentityError::Invalid);
        }
        let rejection = admission.policy.map_or_else(
            || segment.quality.rejection(),
            |policy| policy.query_rejection(&segment.quality),
        );
        if let Some(reason) = rejection {
            return Ok(EmbeddingOutcome::Rejected(reason));
        }
        if source.availability.raw != Availability::Available || !live(job, source, segment) {
            return Err(IdentityError::Revoked);
        }
        let offset = match segment.evidence.locator {
            EvidenceLocator::Audio { start_sample, .. } => start_sample * 1000 / 16000,
            _ => unreachable!(),
        };
        let request = InferenceRequest {
            schema_version: 1,
            request_id: job,
            capability: Capability::Speaker,
            model_identity: self.space.model_identity.clone(),
            input_revision: source.revision.clone(),
            source: source.source.clone(),
            epochs: self.provider.request_epochs(job, &source.epochs),
            use_scope: source.use_scope.clone(),
            input: InferenceInput::Audio {
                pcm_f32_base64: STANDARD
                    .encode(pcm.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()),
                sample_rate: 16000,
                channels: 1,
                offset_ms: offset,
            },
        };
        let result = self
            .provider
            .infer(&request)
            .map_err(|_| IdentityError::Pending)?;
        if !live(job, source, segment)
            || result.request_id != job
            || result.model_identity != request.model_identity
            || result.input_revision != source.revision
            || result.epochs != request.epochs
            || result.use_scope != source.use_scope
        {
            return Err(IdentityError::Revoked);
        }
        let InferenceOutput::Speaker {
            mut vector,
            dimension,
            audio_ms,
        } = result.output
        else {
            return Err(IdentityError::Invalid);
        };
        if dimension != self.space.dimension
            || vector.len() != dimension as usize
            || audio_ms.abs_diff(count * 1000 / 16000) > 1
            || vector.iter().any(|x| !x.is_finite())
        {
            return Err(IdentityError::Invalid);
        }
        let norm = vector
            .iter()
            .map(|x| f64::from(*x).powi(2))
            .sum::<f64>()
            .sqrt();
        if norm < 1e-8 {
            return Err(IdentityError::Invalid);
        }
        for x in &mut vector {
            *x = (f64::from(*x) / norm) as f32;
        }
        let feature = VoiceFeature {
            space: self.space.clone(),
            values: vector,
        };
        feature.validate()?;
        Ok(EmbeddingOutcome::Ready(feature))
    }
}
