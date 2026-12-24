//! RunOnly projections live with the SourceStore's volatile source bytes.
use super::*;

// A child module of source_store deliberately uses its private volatile state.
impl SourceStore {
    /// Metadata-only equivalence; it never authorizes reading a different source
    /// or merging occurrences. AEAD source-bound blobs remain separately owned.
    pub fn byte_references(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<crate::duplicates::ByteReferencePage, IngestionError> {
        let current = self.current(source, scope)?;
        let candidates = if matches!(scope, UseScope::RunOnly { .. }) {
            self.ephemeral
                .lock()
                .map_err(persist)?
                .values()
                .filter(|e| {
                    e.record.use_scope == *scope
                        && e.record.content_sha256 == current.content_sha256
                })
                .take(1025)
                .map(|e| e.record.source.clone())
                .collect::<Vec<_>>()
        } else {
            self.reader.query(|c|c.query_map("SELECT current_json FROM ing_sources WHERE content_sha256=?1 ORDER BY source_key LIMIT 1025",[&current.content_sha256],|r|r.get::<_,String>(0))).map_err(persist)?.into_iter().map(|s|decode::<SourceRecord>(&s).map(|r|r.source)).collect::<Result<Vec<_>,_>>()?
        };
        let truncated = candidates.len() > 1024;
        let mut references = vec![];
        for candidate in candidates.into_iter().take(1024) {
            if candidate == *source {
                continue;
            }
            if let Ok(record) = self.current(&candidate, scope) {
                references.push(crate::duplicates::ByteReference {
                    source: record.source,
                    revision: record.revision,
                    availability: record.availability,
                });
            }
        }
        self.current(source, scope)?;
        Ok(crate::duplicates::ByteReferencePage {
            references,
            truncated,
        })
    }
    pub(crate) fn ephemeral_group(
        &self,
        source: &SourceRef,
        scope: &UseScope,
    ) -> Result<String, IngestionError> {
        self.current(source, scope)?;
        let entries = self.ephemeral.lock().map_err(persist)?;
        let entry = entries
            .get(&source.idempotency_key())
            .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
        Ok(entry.canonical_group.clone())
    }
    pub(crate) fn set_ephemeral_groups(
        &self,
        scope: &UseScope,
        witnesses: &[(SourceRef, RevisionRef)],
        assignments: &BTreeMap<String, String>,
        live: impl Fn() -> bool,
    ) -> Result<(), IngestionError> {
        if !matches!(scope, UseScope::RunOnly { .. }) || assignments.len() != witnesses.len() {
            return Err(IngestionError::Invalid);
        }
        let _write = self.writes.lock().map_err(persist)?;
        for (source, revision) in witnesses {
            if self.current(source, scope)?.revision != *revision {
                return Err(IngestionError::Conflict);
            }
        }
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let mut entries = self.ephemeral.lock().map_err(persist)?;
        for (source, revision) in witnesses {
            let key = source.idempotency_key();
            let e = entries
                .get(&key)
                .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
            if e.record.revision != *revision
                || e.record.use_scope != *scope
                || !assignments.contains_key(&key)
            {
                return Err(IngestionError::Conflict);
            }
        }
        for (source, _) in witnesses {
            let key = source.idempotency_key();
            entries.get_mut(&key).unwrap().canonical_group = assignments[&key].clone();
        }
        Ok(())
    }
    pub(crate) fn reset_ephemeral_groups(&self, run: RunId) -> Result<(), IngestionError> {
        let mut entries = self.ephemeral.lock().map_err(persist)?;
        for e in entries
            .values_mut()
            .filter(|e| e.record.use_scope == (UseScope::RunOnly { run_id: run }))
        {
            e.canonical_group = format!("source:{}", e.record.source.idempotency_key());
        }
        Ok(())
    }
}
