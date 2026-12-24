//! Search index rows cannot authorize access to their source or entity labels.
use crate::*;
use memoweave_ingestion::*;
use memoweave_memory::{EntityKind, MemoryRepository};
use memoweave_policy::UseScope;
use std::sync::Arc;
pub type SearchGate = Arc<dyn Fn(&FulltextQuery) -> bool + Send + Sync>;
pub type IndexGate = Arc<dyn Fn(&IndexRequest) -> bool + Send + Sync>;
pub(crate) fn resolve_eligible(
    document: &SearchDocument,
    query: &FulltextQuery,
    sources: &SourceStore,
    memory: &MemoryRepository,
) -> Option<ResolvedEvidence> {
    if document.use_scope != query.query.use_scope {
        return None;
    }
    let project = document.project.and_then(|id| {
        memory
            .resolve_entity(id)
            .ok()
            .filter(|e| e.entity.kind == EntityKind::Project)
            .map(|e| e.entity.id)
    });
    let hint = query
        .query
        .project_hint
        .and_then(|id| memory.resolve_entity(id).ok().map(|e| e.entity.id));
    if document.project.is_some() && project.is_none()
        || query.query.project_hint.is_some() && hint != project
    {
        return None;
    }
    sources
        .resolve(&document.reference, &query.query.use_scope)
        .ok()
        .filter(|resolved| resolved.current_revision == document.reference.source_revision)
}
pub(crate) fn scope_live(reference: &EvidenceRef, scope: &UseScope, sources: &SourceStore) -> bool {
    sources
        .resolve(reference, scope)
        .is_ok_and(|r| r.current_revision == reference.source_revision)
}
