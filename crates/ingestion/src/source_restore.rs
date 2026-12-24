//! Rebuild the ING-owned source catalog from checked portable revisions.
use super::*;
use memoweave_domain::ports::{PortableKind, PortableObject};
use memoweave_storage::{InitialRevision, TxContext};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivedSourceRevision {
    pub record: SourceRecord,
    pub representation: RepresentationView,
}

impl ArchivedSourceRevision {
    pub fn decode(object: PortableObject) -> Result<Self, IngestionError> {
        if object.module_id != "ING" || object.kind != PortableKind::Source {
            return Err(IngestionError::Invalid);
        }
        let entry: Self = serde_json::from_value(object.body).map_err(persist)?;
        if entry.record.revision != object.revision
            || !object.sources.contains(&entry.record.source)
            || entry
                .representation
                .extensions
                .iter()
                .flat_map(|ext| &ext.dependencies)
                .any(|dependency| !object.sources.contains(&dependency.source))
        {
            return Err(IngestionError::Invalid);
        }
        entry.validate()?;
        Ok(entry)
    }

    fn validate(&self) -> Result<(), IngestionError> {
        self.record.validate()?;
        if self.record.use_scope != UseScope::LongTerm
            || self.record.lifecycle != SourceLifecycle::Active
            || self.representation.source != self.record.source
            || self.representation.revision != self.record.revision
            || self
                .representation
                .extensions
                .iter()
                .flat_map(|ext| &ext.dependencies)
                .any(|dependency| {
                    dependency.validate().is_err() || dependency.source == self.record.source
                })
        {
            return Err(IngestionError::Invalid);
        }
        Ok(())
    }
}

pub struct SourceRestoreBatch<'a> {
    pub revisions: Vec<ArchivedSourceRevision>,
    pub original: Option<&'a [u8]>,
    pub canonical_group: Option<String>,
}

impl SourceRestoreBatch<'_> {
    /// Withdraw a whole text artifact when a current witness needed by its
    /// producer is outside the eligible restore set. Propagate withdrawals
    /// along the same artifact-level relationships used by the ING read gate.
    pub fn withdraw_unsupported_text(batches: &mut [Self]) {
        let mut current = HashMap::new();
        for batch in batches.iter() {
            if let Some(revision) = batch.revisions.last() {
                current.insert(revision.record.source.idempotency_key(), revision);
            }
        }
        type Artifact = (RevisionId, TextArtifact);
        let mut dependents = HashMap::<Artifact, Vec<Artifact>>::new();
        let mut withdrawn = HashSet::new();
        let mut pending = Vec::new();
        for entry in batches.iter().flat_map(|batch| &batch.revisions) {
            for extension in &entry.representation.extensions {
                let dependent = (
                    entry.record.revision.revision_id,
                    extension.artifact.clone(),
                );
                for witness in &extension.dependencies {
                    let artifact = SourceStore::artifact_for(&witness.locator);
                    let supported = current
                        .get(&witness.source.idempotency_key())
                        .is_some_and(|parent| parent.supports(witness, artifact.as_ref()));
                    if !supported {
                        if withdrawn.insert(dependent.clone()) {
                            pending.push(dependent.clone());
                        }
                    } else if let Some(artifact) = artifact {
                        dependents
                            .entry((witness.source_revision.revision_id, artifact))
                            .or_default()
                            .push(dependent.clone());
                    }
                }
            }
        }
        while let Some(witness) = pending.pop() {
            for dependent in dependents.remove(&witness).into_iter().flatten() {
                if withdrawn.insert(dependent.clone()) {
                    pending.push(dependent);
                }
            }
        }
        for entry in batches.iter_mut().flat_map(|batch| &mut batch.revisions) {
            let id = entry.record.revision.revision_id;
            let excerpt = withdrawn.contains(&(id, TextArtifact::Excerpt));
            let transcript = withdrawn.contains(&(id, TextArtifact::Transcript));
            entry.restrict_text(!excerpt, !transcript);
        }
    }

    pub fn commitment(batches: &[Self]) -> Result<String, IngestionError> {
        let mut digest = Sha256::new();
        for batch in batches {
            serde_json::to_writer(&mut digest, &batch.revisions).map_err(persist)?;
            digest.update([u8::from(batch.original.is_some())]);
            if let Some(group) = &batch.canonical_group {
                serde_json::to_writer(&mut digest, group).map_err(persist)?;
            }
        }
        Ok(format!("{:x}", digest.finalize()))
    }
}

impl ArchivedSourceRevision {
    pub fn restrict_text(&mut self, excerpt: bool, transcript: bool) {
        let unavailable = || Availability::Unavailable {
            reason: UnavailableReason::PermissionDenied,
        };
        if !excerpt {
            self.record.availability.excerpt = unavailable();
        }
        if !transcript {
            self.record.availability.transcript = unavailable();
        }
        self.representation.units.retain(|unit| {
            if matches!(unit.unit, DocumentUnit::TranscriptSegment { .. }) {
                transcript
            } else {
                excerpt
            }
        });
        self.representation
            .extensions
            .retain(|extension| match extension.artifact {
                TextArtifact::Excerpt => excerpt,
                TextArtifact::Transcript => transcript,
            });
    }

    fn supports(&self, witness: &EvidenceRef, artifact: Option<&TextArtifact>) -> bool {
        let availability = &self.record.availability;
        let available = match &witness.locator {
            EvidenceLocator::Audio { .. } => &availability.raw,
            EvidenceLocator::Screen { .. } => &availability.image,
            EvidenceLocator::Text { .. } if artifact == Some(&TextArtifact::Transcript) => {
                &availability.transcript
            }
            EvidenceLocator::Text { .. } => &availability.excerpt,
        };
        !matches!(available, Availability::Unavailable { .. })
            && resolve_position(witness, &self.representation).is_ok()
    }
}

impl SourceStore {
    /// Read ING identities and their current per-artifact availability. The
    /// caller applies the source policy and retention gates before using them.
    pub fn recovery_records(
        reader: &ReadView,
        sources: &[SourceRef],
    ) -> Result<Vec<(SourceRecord, String)>, IngestionError> {
        if sources.len() > 10_000 || sources.iter().any(|source| source.validate().is_err()) {
            return Err(IngestionError::Invalid);
        }
        let keys = sources
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let keys = serde_json::to_string(&keys).map_err(persist)?;
        reader.query(|db| db.query_map(
            "SELECT current_json,canonical_group FROM ing_sources WHERE source_key IN (SELECT value FROM json_each(?1))",
            [keys], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )).map_err(persist)?.into_iter().map(|(raw, group)| Ok((decode(&raw)?, group))).collect()
    }

    /// Populate a fresh candidate as one transaction. Commit exactly the
    /// archived revision numbers so the normal writer can continue from them.
    pub fn restore_sources(
        &self,
        operation: RunId,
        batches: &[SourceRestoreBatch],
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<u64, IngestionError> {
        let _write = self.writes.lock().map_err(persist)?;
        let mut keys = BTreeSet::new();
        let mut seeds = Vec::new();
        for batch in batches {
            let current = &batch
                .revisions
                .last()
                .ok_or(IngestionError::Invalid)?
                .record;
            if !keys.insert(current.source.idempotency_key())
                || batch.canonical_group.as_ref().is_some_and(|group| {
                    !group.starts_with("source:")
                        || group.len() > 256
                        || !group
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'-'))
                })
                || batch
                    .revisions
                    .windows(2)
                    .any(|pair| pair[0].record.revision.number >= pair[1].record.revision.number)
                || batch.original.is_some_and(|body| {
                    current.content_bytes != body.len() as u64
                        || current.content_sha256 != format!("{:x}", Sha256::digest(body))
                })
            {
                return Err(IngestionError::Invalid);
            }
            let identity = identity_hash(current)?;
            for revision in &batch.revisions {
                revision.validate()?;
                if revision.record.revision.entity_id != current.revision.entity_id
                    || identity_hash(&revision.record)? != identity
                    || raw_available(&revision.record.availability.raw) != batch.original.is_some()
                {
                    return Err(IngestionError::Invalid);
                }
            }
            seeds.push(InitialRevision {
                entity_key: format!("source:{}", current.revision.entity_id),
                revision: current.revision.number,
            });
        }
        let allowed = || {
            live()
                && batches.iter().all(|batch| {
                    let current = &batch.revisions.last().unwrap().record;
                    self.allowed(current, &UseScope::LongTerm, Stage::Persist)
                        .is_ok()
                        && (batch.original.is_none() || (self.binary_gate)(current))
                        && (batch.revisions.iter().all(|entry| {
                            entry.representation.units.is_empty()
                                && entry.representation.extensions.is_empty()
                        }) || (self.text_retention_gate)(current))
                })
        };
        if !allowed() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        if batches.is_empty() {
            return self.writer.memory_seq().map_err(persist);
        }
        let spec = CommandSpec {
            idempotency_key: format!("ing:restore-sources:{operation}"),
            input_hash: SourceRestoreBatch::commitment(batches)?,
            epochs,
            compare_and_swap: vec![],
        };
        let mut created = Vec::new();
        let outcome = self.writer.restore_command(
            &spec,
            &seeds,
            || {
                if allowed() {
                    Ok(())
                } else {
                    Err(StorageError::Rejected("restore_revoked".into()))
                }
            },
            |tx| {
                for batch in batches {
                    let current = &batch.revisions.last().unwrap().record;
                    let blob = batch
                        .original
                        .map(|body| {
                            self.blobs.put(
                                current.source.clone(),
                                current.epochs.clone(),
                                "source",
                                body,
                            )
                        })
                        .transpose()?;
                    if let Some(blob) = &blob {
                        created.push(blob.clone());
                    }
                    write_source(tx, batch, current, blob.as_ref(), self.lifecycle_enabled)?;
                }
                Ok(json!(batches.len()))
            },
        );
        if outcome.is_err() {
            for blob in created {
                let _ = self.blobs.remove(&blob);
            }
        }
        outcome.map(|receipt| receipt.memory_seq).map_err(persist)
    }
}

fn write_source(
    tx: &TxContext<'_>,
    batch: &SourceRestoreBatch,
    current: &SourceRecord,
    blob: Option<&BlobReceipt>,
    lifecycle: bool,
) -> memoweave_storage::Result<()> {
    let encode_error = |_| StorageError::Rejected("restored source encoding".into());
    let source = current.source.idempotency_key();
    let entity = current.revision.entity_id.to_string();
    let occurred = match &current.time.occurred {
        OccurrenceTime::Known { at } => Some(at.utc.timestamp_millis()),
        OccurrenceTime::Interval { range } => Some(range.start.utc.timestamp_millis()),
        OccurrenceTime::Unknown { .. } => None,
    };
    tx.execute(
        "INSERT INTO ing_sources VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        rusqlite::params![
            source,
            entity,
            identity_hash(current).map_err(|_| StorageError::Conflict)?,
            current.content_sha256,
            serde_json::to_string(current).map_err(encode_error)?,
            blob.map(serde_json::to_string)
                .transpose()
                .map_err(encode_error)?,
            batch
                .canonical_group
                .clone()
                .unwrap_or_else(|| format!("source:{source}")),
            current.time.recorded_at.utc.timestamp_millis(),
            occurred,
        ],
    )?;
    for archived in &batch.revisions {
        let revision = &archived.record.revision;
        tx.execute(
            "INSERT INTO ing_revisions VALUES(?1,?2,?3,?4,?5)",
            rusqlite::params![
                entity,
                revision.number as i64,
                revision.revision_id.to_string(),
                serde_json::to_string(&archived.record).map_err(encode_error)?,
                serde_json::to_string(&archived.representation).map_err(encode_error)?,
            ],
        )?;
        if lifecycle {
            for dependency in archived
                .representation
                .extensions
                .iter()
                .flat_map(|ext| &ext.dependencies)
            {
                tx.execute(
                    "INSERT OR IGNORE INTO ing_lifecycle_dependencies VALUES(?1,?2,?3,?4)",
                    [
                        revision.revision_id.to_string(),
                        source.clone(),
                        dependency.source.idempotency_key(),
                        dependency.source_revision.revision_id.to_string(),
                    ],
                )?;
            }
        }
    }
    Ok(())
}
