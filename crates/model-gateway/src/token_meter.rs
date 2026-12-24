//! Exact local vocabulary metering, never a claim about an unknown remote codec.
use crate::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::{Arc, atomic::AtomicBool};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenCount {
    pub tokens: u32,
    pub utf8_bytes: u32,
    pub tokenizer_identity: String,
    pub text_sha256: String,
}
pub trait TextTokenCounter: Send + Sync {
    fn count(&self, text: &str, permit: ModelJobPermit) -> Result<TokenCount, InferenceError>;
}
pub struct LocalTokenCounter {
    local: Arc<LocalProvider>,
    cancel: Arc<AtomicBool>,
    gate: ModelJobGate,
}
pub fn token_meter_config(
    root: &std::path::Path,
    python: std::path::PathBuf,
) -> LocalProviderConfig {
    let mut config = config_for_install(root, python, "token_meter");
    config.broker = root.join("workers/inference/host/tokenizer_broker.py");
    config.memory_mb = 768;
    config.timeout = std::time::Duration::from_secs(30);
    config
}
impl LocalTokenCounter {
    pub fn new(
        local: Arc<LocalProvider>,
        cancel: Arc<AtomicBool>,
        gate: ModelJobGate,
    ) -> Result<Self, InferenceError> {
        if local.manifest().name != "token_meter"
            || local.capability() != Capability::StructuredGeneration
            || !local.manifest().runtime.starts_with("llama-tokenize-")
        {
            return Err(InferenceError::Rejected(
                "not a local vocabulary meter".into(),
            ));
        }
        Ok(Self {
            local,
            cancel,
            gate,
        })
    }
}
impl TextTokenCounter for LocalTokenCounter {
    fn count(&self, text: &str, permit: ModelJobPermit) -> Result<TokenCount, InferenceError> {
        if text.len() > 24 * 1024 {
            return Err(InferenceError::Rejected("meter input limit".into()));
        }
        let primary = permit
            .inputs
            .first()
            .ok_or_else(|| InferenceError::Rejected("meter needs bound inputs".into()))?
            .clone();
        let request = InferenceRequest {
            schema_version: 1,
            request_id: permit.job,
            capability: Capability::StructuredGeneration,
            model_identity: self.local.model_identity().into(),
            input_revision: primary.revision,
            source: primary.source,
            epochs: permit.epochs.clone(),
            use_scope: permit.use_scope.clone(),
            input: InferenceInput::StructuredText {
                text: text.into(),
                output_schema: json!({"type":"object","additionalProperties":false,"required":["tokens","utf8_bytes","tokenizer_identity","text_sha256"],"properties":{"tokens":{"type":"integer","minimum":0},"utf8_bytes":{"type":"integer","minimum":0},"tokenizer_identity":{"type":"string"},"text_sha256":{"type":"string"}}}),
            },
        };
        let bound = JobBoundLocalProvider::new(
            self.local.clone(),
            permit,
            self.cancel.clone(),
            self.gate.clone(),
        )?;
        let result = bound.infer(&request)?;
        let InferenceOutput::StructuredGeneration { data } = result.output else {
            return Err(InferenceError::Rejected("meter output".into()));
        };
        let count: TokenCount = serde_json::from_value(data)
            .map_err(|_| InferenceError::Rejected("meter count JSON".into()))?;
        if count.utf8_bytes as usize != text.len()
            || count.text_sha256 != format!("{:x}", Sha256::digest(text.as_bytes()))
            || count.tokenizer_identity != self.local.model_identity()
            || count.tokens as usize > text.len().saturating_add(8)
        {
            return Err(InferenceError::Rejected("meter result binding".into()));
        }
        Ok(count)
    }
}
