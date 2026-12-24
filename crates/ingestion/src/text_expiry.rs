//! Expire the owning source's parsed representations while keeping its
//! independently retained original and positional audio/image metadata.
use super::*;
use memoweave_storage::{Result as StorageResult, TxContext};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TextExpiryReceipt {
    pub source: SourceRef,
    pub deadline_ms: i64,
    pub revisions_cleaned: u64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DependentTextExpiryReceipt {
    pub source: SourceRef,
    pub deadline_ms: i64,
    pub affected: Vec<DependentTextImpact>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DependentTextImpact {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub transcript: bool,
    pub excerpt: bool,
}

/// Direct text expiry and the exact parsed artifacts withdrawn from descendants.
pub struct WorkTextExpiryScope<'a> {
    direct: HashSet<&'a SourceRef>,
    derived: HashMap<&'a SourceRef, Vec<&'a DependentTextImpact>>,
}

impl<'a> WorkTextExpiryScope<'a> {
    pub fn new(
        targets: &'a [(SourceRef, i64, &[DependentTextImpact])],
    ) -> Result<Self, IngestionError> {
        if targets.is_empty() || targets.len() > 128 {
            return Err(IngestionError::Invalid);
        }
        let mut direct = HashSet::new();
        let mut derived = HashMap::<_, Vec<_>>::new();
        let mut impact_count = 0;
        for (source, deadline, items) in targets {
            if source.validate().is_err() || *deadline <= 0 || !direct.insert(source) {
                return Err(IngestionError::Invalid);
            }
            impact_count += items.len();
            if impact_count > 10_000 {
                return Err(IngestionError::Invalid);
            }
            for item in *items {
                if item.source.validate().is_err()
                    || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                    || !(item.excerpt || item.transcript)
                {
                    return Err(IngestionError::Invalid);
                }
                derived.entry(&item.source).or_default().push(item);
            }
        }
        Ok(Self { direct, derived })
    }

    /// Candidate source keys for locating a consumer's stored evidence. The
    /// caller still checks the actual reference with `affects` before cleanup.
    pub fn sources(&self) -> impl Iterator<Item = &SourceRef> {
        self.direct
            .iter()
            .copied()
            .chain(self.derived.keys().copied())
    }

    pub fn affects(&self, evidence: &EvidenceRef) -> bool {
        self.affects_locator(
            &evidence.source,
            &evidence.source_revision,
            &evidence.locator,
        )
    }

    pub fn affects_locator(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
        locator: &EvidenceLocator,
    ) -> bool {
        (self.direct.contains(source) && matches!(locator, EvidenceLocator::Text { .. }))
            || self.derived.get(source).is_some_and(|items| {
                items.iter().any(|item| {
                    item.revision == *revision
                        && SourceStore::artifact_for(locator)
                            .is_some_and(|artifact| item.includes(&artifact))
                })
            })
    }

    /// Older consumer records may have a source or revision but no locator.
    pub fn may_affect(&self, source: &SourceRef, revision: Option<&RevisionRef>) -> bool {
        self.direct.contains(source)
            || self.derived.get(source).is_some_and(|items| {
                revision.is_none_or(|revision| items.iter().any(|item| item.revision == *revision))
            })
    }
}

impl SourceStore {
    /// Root supplies a live check for the exact recorded retention deadline.
    /// This operation has no IPC or model entry point and reads no original bytes.
    pub fn expire_text_if_due(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: impl Fn(&SourceRef, i64) -> bool,
    ) -> Result<TextExpiryReceipt, IngestionError> {
        source.validate().map_err(|_| IngestionError::Invalid)?;
        if deadline_ms <= 0 || !due(source, deadline_ms) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let _write = self.writes.lock().map_err(persist)?;
        let (current, _) = self
            .db_current(source)?
            .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
        if current.use_scope != UseScope::LongTerm || (self.text_retention_gate)(&current) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let source_key = source.idempotency_key();
        let availability = Availability::Unavailable {
            reason: UnavailableReason::Expired,
        };
        let expired = serde_json::to_string(&availability).map_err(persist)?;
        let gaps = serde_json::to_string(&[ParseGap {
            unit: None,
            audio_range: None,
            reason: UnavailableReason::Expired,
        }])
        .map_err(persist)?;
        let spec = CommandSpec {
            idempotency_key: format!("ing:expire-text:{source_key}:{deadline_ms}"),
            input_hash: hash(&json!({"source":source,"deadline_ms":deadline_ms})),
            epochs,
            compare_and_swap: vec![],
        };
        let receipt = self.writer.command(&spec, || {
            if due(source, deadline_ms) && !(self.text_retention_gate)(&current) {
                Ok(())
            } else {
                Err(StorageError::Rejected("source-text-expiry-not-due".into()))
            }
        }, |tx| {
            // Operate on the latest stored metadata to preserve an independent
            // raw expiry or availability change made by another writer.
            tx.execute("UPDATE ing_sources SET current_json=json_set(current_json,'$.availability.transcript',json(?1),'$.availability.excerpt',json(?1)) WHERE source_key=?2 AND COALESCE(json_extract(current_json,'$.lifecycle'),'active')='active'",rusqlite::params![expired, source_key])?;
            let revisions=tx.execute("UPDATE ing_revisions SET record_json=json_set(record_json,'$.availability.transcript',json(?1),'$.availability.excerpt',json(?1)),view_json=json_remove(json_set(view_json,'$.units',json('[]'),'$.gaps',json(?2)),'$.extensions') WHERE source_id=?3",rusqlite::params![expired,gaps,current.revision.entity_id.to_string()])?;
            tx.emit("source.text.expired",json!({"source":source,"deadline_ms":deadline_ms,"revisions":revisions}))?;
            Ok(json!(TextExpiryReceipt {source:source.clone(),deadline_ms,revisions_cleaned:revisions as u64}))
        }).map_err(persist)?;
        serde_json::from_value(receipt.result).map_err(persist)
    }

    /// Pin native dependency inventory across confirmation and admission of a
    /// shortening. The callback may commit the policy, but must not write ING.
    pub fn with_dependent_text_scope<T>(
        &self,
        sources: &[SourceRef],
        consume: impl FnOnce(Vec<DependentTextImpact>) -> T,
    ) -> Result<T, IngestionError> {
        if sources.len() > 10_000 || sources.iter().any(|source| source.validate().is_err()) {
            return Err(IngestionError::Invalid);
        }
        if !self.lifecycle_enabled {
            return Err(IngestionError::Unavailable(UnavailableReason::NotCollected));
        }
        let _write = self.writes.lock().map_err(persist)?;
        let discovered = discover_dependent_artifacts(
            sources,
            |query, key, limit| {
                self.reader.query(|read| {
                    read.query_map(query, rusqlite::params![key, limit], |row| row.get(0))
                })
            },
            |revision| {
                self.reader
                    .query(|read| read.query_row(STORED_VIEW_SQL, [revision], |row| row.get(0)))
            },
        )
        .map_err(persist)?;
        Ok(consume(discovered.into_values().collect()))
    }

    /// Remove parsed artifacts whose exact ancestry contains expired work text.
    /// A raw audio/image edge cannot propagate a text-only deadline.
    pub fn expire_dependent_text_if_due(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: impl Fn(&SourceRef, i64) -> bool,
    ) -> Result<DependentTextExpiryReceipt, IngestionError> {
        source.validate().map_err(|_| IngestionError::Invalid)?;
        if !self.lifecycle_enabled || deadline_ms <= 0 || !due(source, deadline_ms) {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let _write = self.writes.lock().map_err(persist)?;
        let (current, _) = self
            .db_current(source)?
            .ok_or(IngestionError::Unavailable(UnavailableReason::NotCollected))?;
        let live = || {
            current.use_scope == UseScope::LongTerm
                && !(self.text_retention_gate)(&current)
                && due(source, deadline_ms)
        };
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let key = source.idempotency_key();
        let spec = CommandSpec {
            idempotency_key: format!("ing:expire-text-dependencies:{key}:{deadline_ms}"),
            input_hash: hash(&json!({"source":source,"deadline_ms":deadline_ms})),
            epochs,
            compare_and_swap: vec![],
        };
        let receipt = self
            .writer
            .command(
                &spec,
                || {
                    if live() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("source-text-expiry-not-due".into()))
                    }
                },
                |tx| {
                    let affected = purge_dependent_artifacts(tx, source)?;
                    tx.emit(
                        "source.text.dependencies-expired",
                        json!({"source":source,"deadline_ms":deadline_ms,"revisions":affected.len()}),
                    )?;
                    Ok(json!(DependentTextExpiryReceipt {
                        source: source.clone(),
                        deadline_ms,
                        affected,
                    }))
                },
            )
            .map_err(persist)?;
        serde_json::from_value(receipt.result).map_err(persist)
    }
}

enum ExpiredText<'a> {
    Source(&'a SourceRef),
    Representation(RevisionId, TextArtifact),
}

impl ExpiredText<'_> {
    fn includes(&self, reference: &EvidenceRef) -> bool {
        let Some(artifact) = SourceStore::artifact_for(&reference.locator) else {
            return false;
        };
        match self {
            Self::Source(source) => &reference.source == *source,
            Self::Representation(revision, expected) => {
                reference.source_revision.revision_id == *revision && artifact == *expected
            }
        }
    }

    fn dependents_query(&self) -> (&'static str, String) {
        match self {
            Self::Source(source) => (
                "SELECT DISTINCT d.owner_revision FROM ing_lifecycle_dependencies d
                 JOIN ing_revisions r ON r.revision_id=d.owner_revision
                 WHERE d.parent_source_key=?1 LIMIT ?2",
                source.idempotency_key(),
            ),
            Self::Representation(revision, _) => (
                "SELECT DISTINCT d.owner_revision FROM ing_lifecycle_dependencies d
                 JOIN ing_revisions r ON r.revision_id=d.owner_revision
                 WHERE d.parent_revision=?1 LIMIT ?2",
                revision.to_string(),
            ),
        }
    }
}

impl DependentTextImpact {
    pub fn matches_reference(&self, reference: &EvidenceRef) -> bool {
        self.source == reference.source
            && self.revision == reference.source_revision
            && SourceStore::artifact_for(&reference.locator)
                .is_some_and(|artifact| self.includes(&artifact))
    }

    fn includes(&self, artifact: &TextArtifact) -> bool {
        match artifact {
            TextArtifact::Transcript => self.transcript,
            TextArtifact::Excerpt => self.excerpt,
        }
    }

    fn add(&mut self, artifact: &TextArtifact) -> bool {
        let expired = match artifact {
            TextArtifact::Transcript => &mut self.transcript,
            TextArtifact::Excerpt => &mut self.excerpt,
        };
        !std::mem::replace(expired, true)
    }
}

const STORED_VIEW_SQL: &str = "SELECT view_json FROM ing_revisions WHERE revision_id=?1";

fn discover_dependent_artifacts(
    sources: &[SourceRef],
    query_dependents: impl Fn(&str, &str, u32) -> StorageResult<Vec<String>>,
    read_view: impl Fn(&str) -> StorageResult<String>,
) -> StorageResult<BTreeMap<String, DependentTextImpact>> {
    // The existing reverse index bounds the search. The exact locator and
    // artifact come from each stored view, including views written before this change.
    let mut affected = BTreeMap::<String, DependentTextImpact>::new();
    let mut pending = sources
        .iter()
        .map(ExpiredText::Source)
        .collect::<VecDeque<_>>();
    let mut remaining = 10_000;
    while let Some(parent) = pending.pop_front() {
        let (query, key) = parent.dependents_query();
        let candidates = query_dependents(query, &key, remaining + 1)?;
        remaining = remaining
            .checked_sub(candidates.len() as u32)
            .ok_or_else(|| {
                StorageError::Rejected("source-text-dependency-scope-too-large".into())
            })?;
        for candidate in candidates {
            let view: RepresentationView = serde_json::from_str(&read_view(&candidate)?)
                .map_err(|_| StorageError::Conflict)?;
            for extension in &view.extensions {
                if extension
                    .dependencies
                    .iter()
                    .any(|reference| parent.includes(reference))
                {
                    let impact =
                        affected
                            .entry(candidate.clone())
                            .or_insert_with(|| DependentTextImpact {
                                source: view.source.clone(),
                                revision: view.revision.clone(),
                                transcript: false,
                                excerpt: false,
                            });
                    if impact.add(&extension.artifact) {
                        pending.push_back(ExpiredText::Representation(
                            view.revision.revision_id,
                            extension.artifact.clone(),
                        ));
                    }
                }
            }
        }
    }
    Ok(affected)
}

fn purge_dependent_artifacts(
    tx: &TxContext<'_>,
    source: &SourceRef,
) -> StorageResult<Vec<DependentTextImpact>> {
    let affected = discover_dependent_artifacts(
        std::slice::from_ref(source),
        |query, key, limit| tx.query_map(query, rusqlite::params![key, limit], |row| row.get(0)),
        |revision| tx.query_row(STORED_VIEW_SQL, [revision], |row| row.get(0)),
    )?;
    let expired = Availability::Unavailable {
        reason: UnavailableReason::Expired,
    };
    let availability = serde_json::to_string(&expired).map_err(|_| StorageError::Conflict)?;
    for (revision, artifacts) in &affected {
        let raw: String = tx.query_row(STORED_VIEW_SQL, [revision], |row| row.get(0))?;
        let mut view: RepresentationView =
            serde_json::from_str(&raw).map_err(|_| StorageError::Conflict)?;
        view.units.retain(|unit| {
            let artifact = if matches!(unit.unit, DocumentUnit::TranscriptSegment { .. }) {
                TextArtifact::Transcript
            } else {
                TextArtifact::Excerpt
            };
            !artifacts.includes(&artifact)
        });
        view.extensions
            .retain(|extension| !artifacts.includes(&extension.artifact));
        if !view
            .gaps
            .iter()
            .any(|gap| gap.unit.is_none() && gap.reason == UnavailableReason::Expired)
        {
            view.gaps.push(ParseGap {
                unit: None,
                audio_range: None,
                reason: UnavailableReason::Expired,
            });
        }
        let body = serde_json::to_string(&view).map_err(|_| StorageError::Conflict)?;
        let parameters = rusqlite::params![
            availability,
            artifacts.transcript,
            artifacts.excerpt,
            revision,
            body
        ];
        tx.execute(
            "UPDATE ing_revisions SET view_json=?5,record_json=json_patch(record_json,json_object('availability',json_object(
               'transcript',CASE WHEN ?2 THEN json(?1) ELSE json_extract(record_json,'$.availability.transcript') END,
               'excerpt',CASE WHEN ?3 THEN json(?1) ELSE json_extract(record_json,'$.availability.excerpt') END)))
             WHERE revision_id=?4",
            parameters,
        )?;
        tx.execute(
            "UPDATE ing_sources SET current_json=json_patch(current_json,json_object('availability',json_object(
               'transcript',CASE WHEN ?2 THEN json(?1) ELSE json_extract(current_json,'$.availability.transcript') END,
               'excerpt',CASE WHEN ?3 THEN json(?1) ELSE json_extract(current_json,'$.availability.excerpt') END)))
             WHERE source_id=(SELECT source_id FROM ing_revisions WHERE revision_id=?4)
               AND json_extract(current_json,'$.revision.revision_id')=?4
               AND COALESCE(json_extract(current_json,'$.lifecycle'),'active')='active'",
            rusqlite::params![availability, artifacts.transcript, artifacts.excerpt, revision],
        )?;
    }
    Ok(affected.into_values().collect())
}
