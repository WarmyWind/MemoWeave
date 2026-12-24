use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Vad,
    Asr,
    Speaker,
    Ocr,
    Embedding,
    StructuredGeneration,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelLicense {
    pub identifier: String,
    pub source_url: String,
    pub attribution: String,
    pub notice_files: Vec<ModelFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelManifest {
    #[schemars(range(min = 1, max = 1))]
    pub schema_version: u32,
    pub name: String,
    pub capability: Capability,
    pub source_url: String,
    pub revision: String,
    pub files: Vec<ModelFile>,
    pub license: ModelLicense,
    pub runtime: String,
    pub conversion_revision: String,
    pub preprocessing_revision: String,
    pub tokenizer_revision: Option<String>,
    pub sample_rate: Option<u32>,
    pub output_dimension: Option<u32>,
    pub max_input_tokens: Option<u32>,
    pub local_only: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("invalid model manifest: {0}")]
    Invalid(&'static str),
    #[error("model file unavailable or corrupt: {0}")]
    File(String),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
}

impl ModelManifest {
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != 1 {
            return Err(ManifestError::Invalid("schema_version"));
        }
        if self.name.is_empty()
            || self.source_url.is_empty()
            || self.revision.is_empty()
            || self.files.is_empty()
        {
            return Err(ManifestError::Invalid("provenance"));
        }
        if self.license.identifier.is_empty()
            || self.license.source_url.is_empty()
            || self.license.attribution.is_empty()
            || self.license.notice_files.is_empty()
        {
            return Err(ManifestError::Invalid("license"));
        }
        if !self.local_only {
            return Err(ManifestError::Invalid("MVP requires local inference"));
        }
        if self.runtime.is_empty()
            || self.conversion_revision.is_empty()
            || self.preprocessing_revision.is_empty()
        {
            return Err(ManifestError::Invalid("runtime/conversion/preprocessing"));
        }
        for file in self.files.iter().chain(&self.license.notice_files) {
            if file.sha256.len() != 64
                || !file.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                || file.bytes == 0
            {
                return Err(ManifestError::Invalid("file hash/bytes"));
            }
            let path = Path::new(&file.path);
            if path.is_absolute()
                || path
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return Err(ManifestError::Invalid("relative file path"));
            }
        }
        match self.capability {
            Capability::Embedding | Capability::Speaker
                if self.output_dimension.unwrap_or(0) == 0 =>
            {
                return Err(ManifestError::Invalid("output_dimension"));
            }
            Capability::Vad | Capability::Asr | Capability::Speaker
                if self.sample_rate.unwrap_or(0) == 0 =>
            {
                return Err(ManifestError::Invalid("sample_rate"));
            }
            _ => (),
        }
        if self.capability == Capability::Embedding
            && (self
                .tokenizer_revision
                .as_ref()
                .is_none_or(String::is_empty)
                || self.max_input_tokens.unwrap_or(0) == 0)
        {
            return Err(ManifestError::Invalid("tokenizer/token_limit"));
        }
        Ok(())
    }
    /// Identity includes weights, conversion, preprocessing, tokenizer, and dimensions.
    pub fn identity(&self) -> Result<String, ManifestError> {
        self.validate()?;
        let data = serde_json::to_vec(self).expect("manifest is serializable");
        Ok(format!("{:x}", Sha256::digest(data)))
    }
    pub fn verify_files(&self, root: &Path) -> Result<Vec<PathBuf>, ManifestError> {
        self.validate()?;
        let root = root.canonicalize()?;
        let mut paths = vec![];
        for file in self.files.iter().chain(&self.license.notice_files) {
            let path = root
                .join(&file.path)
                .canonicalize()
                .map_err(|_| ManifestError::File(file.path.clone()))?;
            if !path.starts_with(&root) || path.metadata()?.len() != file.bytes {
                return Err(ManifestError::File(file.path.clone()));
            }
            let mut input = std::fs::File::open(&path)?;
            let mut sha = Sha256::new();
            let mut buffer = vec![0; 1 << 20];
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                sha.update(&buffer[..n]);
            }
            if format!("{sha:x}", sha = sha.finalize()) != file.sha256.to_lowercase() {
                return Err(ManifestError::File(file.path.clone()));
            }
            paths.push(path);
        }
        Ok(paths)
    }
}
