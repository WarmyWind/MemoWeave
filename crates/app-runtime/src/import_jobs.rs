//! Trusted binding for long-term import jobs. R1 uses its RAM-only controller.
use memoweave_domain::*;
use memoweave_ingestion::{SourceStore, importers::*};
use memoweave_job_runtime::{JobRuntime, Lease};
use memoweave_policy::UseScope;
use sha2::{Digest, Sha256};
use std::sync::Arc;
pub fn import_scope_fingerprint(scope: &UseScope, epochs: &Epochs) -> String {
    import_attempt_fingerprint(scope, epochs, None)
}
pub fn import_attempt_fingerprint(
    scope: &UseScope,
    epochs: &Epochs,
    attempt: Option<RunId>,
) -> String {
    format!(
        "{:x}",
        Sha256::digest(if let Some(attempt) = attempt {
            serde_json::json!({"scope":scope,"epochs":epochs,"purpose":"ing.import","attempt":attempt}).to_string()
        } else {
            serde_json::json!({"scope":scope,"epochs":epochs,"purpose":"ing.import"}).to_string()
        })
    )
}
pub fn bind_import_job(
    sources: Arc<SourceStore>,
    jobs: Arc<JobRuntime>,
    lease: Lease,
    scope: UseScope,
    authority: ImportJobGate,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    parser_identity: &str,
) -> Result<BoundImportJob, ImportError> {
    bind_import_attempt(
        sources,
        jobs,
        lease,
        scope,
        authority,
        clock,
        parser_identity,
        None,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn bind_import_attempt(
    sources: Arc<SourceStore>,
    jobs: Arc<JobRuntime>,
    lease: Lease,
    scope: UseScope,
    authority: ImportJobGate,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    parser_identity: &str,
    attempt: Option<RunId>,
) -> Result<BoundImportJob, ImportError> {
    if scope != UseScope::LongTerm
        || lease.spec.kind != "ing.import"
        || lease.spec.model_identity != parser_identity
        || lease.spec.scope_fingerprint
            != import_attempt_fingerprint(&scope, &lease.spec.epochs, attempt)
    {
        return Err(ImportError::Revoked);
    }
    let source = sources
        .current(&lease.spec.source, &scope)
        .map_err(|_| ImportError::Revoked)?;
    if source.revision != lease.spec.input_revision
        || source.content_sha256 != lease.spec.input_hash
    {
        return Err(ImportError::Revoked);
    }
    let input = ImportJobInput {
        job: lease.job_id,
        source,
        processing_epochs: lease.spec.epochs.clone(),
        parser_identity: parser_identity.into(),
    };
    BoundImportJob::new(
        input,
        Arc::new(move |i| {
            authority(i)
                && i.job == lease.job_id
                && i.processing_epochs == lease.spec.epochs
                && jobs
                    .permits(&lease, clock(), |s| s.epochs == i.processing_epochs)
                    .unwrap_or(false)
                && sources
                    .current(&i.source.source, &i.source.use_scope)
                    .is_ok_and(|s| {
                        s.revision == i.source.revision
                            && s.content_sha256 == i.source.content_sha256
                            && s.epochs == i.source.epochs
                    })
        }),
    )
}
