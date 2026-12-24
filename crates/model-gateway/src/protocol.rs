use crate::Capability;
use memoweave_domain::{Epochs, JobId, RevisionRef, SourceRef};
use memoweave_policy::UseScope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InferenceInput {
    Audio {
        pcm_f32_base64: String,
        sample_rate: u32,
        channels: u16,
        offset_ms: u64,
    },
    Image {
        encoded_base64: String,
        mime_type: String,
    },
    TextBatch {
        texts: Vec<String>,
        is_query: bool,
    },
    StructuredText {
        text: String,
        output_schema: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InferenceRequest {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub request_id: JobId,
    pub capability: Capability,
    pub model_identity: String,
    pub input_revision: RevisionRef,
    pub source: SourceRef,
    pub epochs: Epochs,
    pub use_scope: UseScope,
    pub input: InferenceInput,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SpeechSpan {
    pub start_sample: u64,
    pub end_sample: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub language: Option<String>,
    /// None means the backend does not provide calibrated confidence.
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct OcrLine {
    pub text: String,
    pub quadrilateral: [[f32; 2]; 4],
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InferenceOutput {
    Vad {
        segments: Vec<SpeechSpan>,
        covered_samples: u64,
    },
    Asr {
        segments: Vec<TranscriptSegment>,
    },
    Speaker {
        vector: Vec<f32>,
        dimension: u32,
        audio_ms: u64,
    },
    Ocr {
        lines: Vec<OcrLine>,
        image_width: u32,
        image_height: u32,
    },
    Embedding {
        vectors: Vec<Vec<f32>>,
        dimension: u32,
        token_counts: Vec<u32>,
    },
    StructuredGeneration {
        data: serde_json::Value,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InferenceResult {
    pub request_id: JobId,
    pub model_identity: String,
    pub input_revision: RevisionRef,
    pub epochs: Epochs,
    pub use_scope: UseScope,
    pub output: InferenceOutput,
    pub processing_ms: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InferenceContract {
    pub request: InferenceRequest,
    pub result: InferenceResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderFailure {
    AuthenticationRequired,
    RateLimited,
    ConnectionUnavailable,
    TimedOut,
    ContextLimit,
    InvalidOutput,
}

#[derive(Debug, thiserror::Error)]
pub enum InferenceError {
    #[error("model not ready: {0}")]
    NotReady(String),
    #[error("request rejected: {0}")]
    Rejected(String),
    #[error("request cancelled")]
    Cancelled,
    #[error("provider failed: {0:?}")]
    Provider(ProviderFailure),
    #[error("worker failed: {0}")]
    Worker(String),
}

pub trait ModelProvider: Send + Sync {
    fn capability(&self) -> Capability;
    fn model_identity(&self) -> &str;
    /// Capturing a source and authorizing a new processing job are different
    /// moments. A job-bound adapter supplies its immutable processing stamp.
    fn request_epochs(&self, _job: JobId, captured: &Epochs) -> Epochs {
        captured.clone()
    }
    fn infer(&self, request: &InferenceRequest) -> Result<InferenceResult, InferenceError>;
}
