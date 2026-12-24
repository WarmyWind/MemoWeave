use crate::OutputFormat;
use memoweave_reporting::{ReportAst, readback_docx};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum ArtifactError {
    #[error("output path is not a supported local directory")]
    InvalidPath,
    #[error("output filesystem or Windows API is unsupported")]
    Unsupported,
    #[error("output root identity changed")]
    RootChanged,
    #[error("output already exists")]
    Collision,
    #[error("output permission or source changed")]
    Stale,
    #[error("output operation failed (system code {0})")]
    Native(u32),
    #[error("output content verification failed")]
    Verification,
    #[error("output ledger unavailable")]
    Persistence,
    #[error("output may be saved; inspect before retrying")]
    Unknown,
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
/// Compare bytes from a newly opened file, then independently parse the limited
/// DOCX package and check every expected paragraph/list/table cell and literal.
pub fn verify_rendered(
    format: OutputFormat,
    ast: &ReportAst,
    expected: &[u8],
    actual: &[u8],
) -> Result<String, ArtifactError> {
    ast.validate().map_err(|_| ArtifactError::Verification)?;
    if actual.is_empty() || actual.len() > 8 << 20 || expected != actual {
        return Err(ArtifactError::Verification);
    }
    match format {
        OutputFormat::Markdown => {
            std::str::from_utf8(actual).map_err(|_| ArtifactError::Verification)?;
        }
        OutputFormat::Docx => {
            let got = readback_docx(actual).map_err(|_| ArtifactError::Verification)?;
            let wanted = readback_docx(expected).map_err(|_| ArtifactError::Verification)?;
            if got != wanted || !got.paragraphs.iter().any(|p| p.text == ast.title) {
                return Err(ArtifactError::Verification);
            }
        }
    }
    Ok(hash(actual))
}
