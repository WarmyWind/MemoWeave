//! Rebuild replaceable RET projections from the checked ING candidate.
use super::{MigrationReplayError, source_restore::RecipientScope};
use crate::{
    desktop_import_index::ImportIndexAuthority, profile::ProfileError, work_registry::WorkGate,
};
use memoweave_domain::{RunId, SourceRef};
use memoweave_ingestion::SourceStore;
use memoweave_memory::MemoryRepository;
use memoweave_policy::{Stage, UseScope};
use memoweave_retrieval::{FulltextIndex, RetrievalError};
use memoweave_storage::Storage;
use std::sync::Arc;

pub(super) fn rebuild_fulltext(
    storage: &Storage,
    receiver: Arc<RecipientScope>,
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    selection: &[SourceRef],
    handoff: RunId,
    live: WorkGate,
) -> Result<(FulltextIndex, usize), MigrationReplayError> {
    let epochs = receiver
        .current(Stage::Persist)
        .ok_or(RetrievalError::Unavailable)?
        .epochs;
    let authority = ImportIndexAuthority::new();
    let permit = authority.clone();
    let lexical = FulltextIndex::new(
        storage
            .module_writer("RET")
            .map_err(|_| ProfileError::Storage)?,
        storage.read_view(),
        sources.clone(),
        memory,
        Arc::new(move |request| permit.allows(request)),
        Arc::new(move |request| {
            request.query.use_scope == UseScope::LongTerm
                && receiver
                    .current(Stage::QueryDisplay)
                    .is_some_and(|stamp| stamp.epochs == request.processing_epochs)
        }),
    );
    let mut documents = 0;
    for source in selection {
        if !live() {
            return Err(RetrievalError::Unavailable.into());
        }
        let record = sources.current(source, &UseScope::LongTerm)?;
        let view = sources.view(source, &UseScope::LongTerm)?;
        if view.units.is_empty() {
            continue;
        }
        documents += authority
            .rebuild(
                &lexical,
                &record,
                &view,
                epochs.clone(),
                live.clone(),
                handoff,
            )
            .map_err(|_| RetrievalError::Unavailable)?;
    }
    if !live() {
        return Err(RetrievalError::Unavailable.into());
    }
    Ok((lexical, documents))
}
