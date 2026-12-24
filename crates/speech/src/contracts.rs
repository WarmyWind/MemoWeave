use memoweave_domain::{Epochs, JobId, RevisionRef, SourceRef};
use memoweave_ingestion::{EvidenceLocator, EvidenceRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentCapability {
    ChunkBounds,
    Word,
    Token,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AsrCapabilities {
    pub model_identity: String,
    pub languages: Vec<String>,
    pub hotwords: bool,
    pub alignment: AlignmentCapability,
    pub calibrated_confidence: bool,
    pub local_only: bool,
}
impl AsrCapabilities {
    pub fn sense_voice(identity: String) -> Self {
        Self {
            model_identity: identity,
            languages: vec![
                "zh".into(),
                "en".into(),
                "ja".into(),
                "ko".into(),
                "yue".into(),
            ],
            hotwords: false,
            alignment: AlignmentCapability::ChunkBounds,
            calibrated_confidence: false,
            local_only: true,
        }
    }
    pub fn validate_options(&self, options: &RecognitionOptions) -> Result<(), SpeechError> {
        if (!options.hotwords.is_empty() && !self.hotwords)
            || (options.require_word_alignment && self.alignment != AlignmentCapability::Word)
        {
            return Err(SpeechError::Unsupported);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecognitionOptions {
    pub hotwords: Vec<String>,
    pub require_word_alignment: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptStage {
    Provisional,
    Final,
    UserCorrected,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextOrigin {
    RawRecognition,
    ContextRevision,
    UserCorrection,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptRevision {
    pub revision: u64,
    pub operation_id: JobId,
    pub input_hash: String,
    pub stage: TranscriptStage,
    pub origin: TextOrigin,
    pub proposed_text: String,
    pub effective_text: String,
    pub applied: bool,
    pub conflict: bool,
    pub model_identity: Option<String>,
    pub confirmed_by_user: bool,
    pub effective_stage: TranscriptStage,
    pub proposed_audio_range: EvidenceLocator,
    pub audio_range: EvidenceLocator,
    pub context_range: EvidenceLocator,
    pub user_evidence: Option<EvidenceRef>,
    pub input_fingerprint: Option<String>,
    #[serde(default)]
    pub context_evidence: Vec<EvidenceRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Utterance {
    /// SHA-256 over source identity + frozen owned sample range, independent of text.
    pub utterance_id: String,
    pub source: SourceRef,
    pub segment_zero_based: u32,
    pub audio_range: EvidenceLocator,
    pub context_range: EvidenceLocator,
    pub revisions: Vec<TranscriptRevision>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TranscriptDocument {
    pub schema_version: u32,
    pub utterances: Vec<Utterance>,
}
impl Default for TranscriptDocument {
    fn default() -> Self {
        Self {
            schema_version: 1,
            utterances: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct UtteranceChange {
    pub utterance_id: String,
    pub previous_text_revision: Option<u64>,
    pub text_revision: u64,
    pub source_revision: RevisionRef,
    pub text_changed: bool,
    pub time_changed: bool,
    pub creates_utterance: bool,
    pub epochs: Epochs,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SpeechContract {
    pub capabilities: AsrCapabilities,
    pub options: RecognitionOptions,
    pub transcript: TranscriptDocument,
    pub change: UtteranceChange,
}
#[derive(Debug, thiserror::Error)]
pub enum SpeechError {
    #[error("speech contract rejected")]
    Invalid,
    #[error("speech capability not supported")]
    Unsupported,
    #[error("speech revision conflict")]
    Conflict,
    #[error("local recognition unavailable; source remains pending")]
    Pending,
    #[error(transparent)]
    Source(#[from] memoweave_ingestion::IngestionError),
}
