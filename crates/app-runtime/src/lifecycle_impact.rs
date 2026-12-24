//! Root binds EXE dependency stamps to ING's actual transitive metadata index.
use memoweave_domain::{DomainError, ErrorCode};
use memoweave_execution::ExecutionImpact;
use memoweave_ingestion::{EvidenceResolver, SourceStore};
use std::sync::Arc;

pub fn execution_impact(sources: Arc<SourceStore>) -> ExecutionImpact {
    Arc::new(move |command, dependencies| {
        let affected = sources
            .lifecycle_affected(&command.targets)
            .map_err(|_| DomainError {
                code: ErrorCode::SourceUnavailable,
                message_key: "root.execution.dependency_index_unavailable".into(),
                retryable: false,
                trace_id: command.operation_id,
                field: None,
            })?;
        Ok(dependencies.iter().any(|d| {
            command.targets.contains(&d.source)
                || affected
                    .revision_ids()
                    .any(|id| *id == d.revision.revision_id)
        }))
    })
}
