//! A complete, source-versioned generation is activated as one vector space.
use crate::*;
use memoweave_domain::*;
use memoweave_ingestion::*;
use memoweave_model_gateway::{Capability, ModelManifest};
use memoweave_policy::UseScope;
use memoweave_storage::Migration;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const EMBEDDING_DIMENSION: usize = 512;
pub const CHUNKER_ID: &str = "unicode-scalar-overlap-480-40-adaptive-v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VectorSpace {
    pub model_identity: String,
    pub tokenizer_identity: String,
    pub dimension: u32,
    pub max_tokens: u32,
    pub chunker: String,
}
impl VectorSpace {
    pub fn from_manifest(manifest: &ModelManifest) -> Result<Self, RetrievalError> {
        if manifest.capability != Capability::Embedding
            || !manifest.local_only
            || manifest.output_dimension != Some(512)
            || manifest.max_input_tokens != Some(512)
        {
            return Err(RetrievalError::Invalid);
        }
        Ok(Self {
            model_identity: manifest.identity().map_err(|_| RetrievalError::Invalid)?,
            tokenizer_identity: manifest
                .tokenizer_revision
                .clone()
                .ok_or(RetrievalError::Invalid)?,
            dimension: 512,
            max_tokens: 512,
            chunker: CHUNKER_ID.into(),
        })
    }
    pub fn validate(&self) -> Result<(), RetrievalError> {
        if self.model_identity.len() != 64
            || !self.model_identity.bytes().all(|b| b.is_ascii_hexdigit())
            || self.tokenizer_identity.is_empty()
            || self.tokenizer_identity.len() > 256
            || self.dimension != 512
            || self.max_tokens != 512
            || self.chunker != CHUNKER_ID
        {
            return Err(RetrievalError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GenerationDocument {
    pub key: String,
    pub reference: EvidenceRef,
    pub project: Option<EntityId>,
}
/// The Root enumerates the intended source-version set, signs its count/hash
/// through GenerationGate and rejects a stale catalog before activation.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GenerationPlan {
    pub generation: RunId,
    pub space: VectorSpace,
    pub expected_documents: u64,
    pub expected_manifest_sha256: String,
    pub use_scope: UseScope,
    pub processing_epochs: Epochs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GenerationState {
    Building,
    Active,
    Retired,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GenerationRecord {
    pub plan: GenerationPlan,
    pub state: GenerationState,
}
pub type GenerationGate = Arc<dyn Fn(&GenerationPlan) -> bool + Send + Sync>;
pub fn generation_manifest(documents: &[GenerationDocument]) -> Result<String, RetrievalError> {
    let mut items = documents.to_vec();
    items.sort_by(|a, b| a.key.cmp(&b.key));
    if items.windows(2).any(|p| p[0].key == p[1].key) {
        return Err(RetrievalError::Invalid);
    }
    let mut digest = Sha256::new();
    for document in items {
        let bytes = serde_json::to_vec(&document).map_err(|_| RetrievalError::Invalid)?;
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}
pub fn semantic_migration() -> Migration {
    Migration {
        owner: "RET",
        version: 2,
        tables: &[
            "ret_generations",
            "ret_generation_heads",
            "ret_semantic_documents",
            "ret_embeddings",
        ],
        sql: include_str!("../migrations/002_semantic.sql"),
    }
}
pub(crate) fn scope_key(scope: &UseScope) -> String {
    format!("{:x}", Sha256::digest(serde_json::to_vec(scope).unwrap()))
}
