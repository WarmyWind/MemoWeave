//! Populate MEM's own candidate tables from authenticated archived facts.
pub use crate::recovery_control::MemoryRecoveryControl;
use crate::{
    recovery_control::evidence_chain,
    repository::{command, encoded, map_storage, persistence},
    *,
};
use memoweave_domain::{
    ports::{PortableKind, PortableObject},
    *,
};
use memoweave_ingestion::{EvidenceRef, EvidenceResolver};
use memoweave_policy::UseScope;
use memoweave_storage::{InitialRevision, StorageError, TxContext};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Serialize)]
struct RecoveredClaim {
    claim: ClaimRevision,
    witnesses: Vec<FieldWitness>,
}

#[derive(Serialize)]
pub struct PreparedMemory {
    claims: BTreeMap<EntityId, Vec<RecoveredClaim>>,
    entities: BTreeMap<EntityId, Vec<EntityRevision>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecoveredEntityEvidence(BTreeMap<EntityId, Vec<Vec<EvidenceRef>>>);

impl RecoveredEntityEvidence {
    pub fn permits(&self, id: EntityId, sources: &dyn EvidenceResolver) -> bool {
        self.0.get(&id).is_none_or(|alternatives| {
            alternatives.iter().any(|references| {
                references.iter().all(|reference| {
                    sources.resolve(reference, &UseScope::LongTerm).is_ok()
                })
            })
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MemoryRecoveryReceipt {
    pub claim_revisions: usize,
    pub entities: usize,
    pub sequence: u64,
}

fn related_claim(claim: &ClaimRevision) -> impl Iterator<Item = EntityId> {
    claim.body.subject.into_iter().chain(claim.body.project)
}

fn related_entity(entity: &Entity) -> impl Iterator<Item = EntityId> {
    entity.scope_project.into_iter().chain(entity.redirected_to)
}

impl PreparedMemory {
    pub fn prepare(
        archive: impl IntoIterator<Item = PortableObject>,
        control: &MemoryRecoveryControl,
        sources: &dyn EvidenceResolver,
    ) -> Result<Self, MemoryError> {
        let mut prepared = Self {
            claims: BTreeMap::new(),
            entities: BTreeMap::new(),
        };
        for object in archive {
            if object.module_id != "MEM"
                || !(1..=MAX_WIRE_INTEGER).contains(&object.revision.number)
            {
                return Err(MemoryError::Invalid);
            }
            let id = object.revision.entity_id;
            match object.kind {
                PortableKind::Claim => {
                    let Some(window) = control.window(&object.revision) else {
                        continue;
                    };
                    let mut claim: ClaimRevision =
                        serde_json::from_value(object.body).map_err(persistence)?;
                    if claim.schema_version != 1
                        || claim.revision != object.revision
                        || claim.body.use_scope != UseScope::LongTerm
                        || claim.body.validate().is_err()
                        || claim.epochs.validate().is_err()
                        || claim.known_from.validate().is_err()
                        || claim.known_until.as_ref().is_some_and(|end| {
                            end.validate().is_err() || end.utc < claim.known_from.utc
                        })
                    {
                        return Err(MemoryError::Invalid);
                    }
                    let Some(witnesses) = window.restore_witnesses(&claim, sources)? else {
                        continue;
                    };
                    if let Some(end) = &window.known_until
                        && claim
                            .known_until
                            .as_ref()
                            .is_none_or(|saved| end.utc < saved.utc)
                    {
                        claim.known_until = Some(end.clone());
                    }
                    prepared
                        .claims
                        .entry(id)
                        .or_default()
                        .push(RecoveredClaim { claim, witnesses });
                }
                PortableKind::Entity => {
                    let Some(head) = control.entities.get(&id) else {
                        continue;
                    };
                    if object.revision.number > head.number {
                        return Err(MemoryError::Conflict);
                    }
                    let entry: EntityRevision =
                        serde_json::from_value(object.body).map_err(persistence)?;
                    if entry.revision != object.revision
                        || entry.entity.id != id
                        || entry.entity.name.trim().is_empty()
                        || entry.entity.name.len() > 1024
                        || entry.entity.aliases.len() > 64
                        || entry.entity.aliases.iter().any(|alias| alias.len() > 1024)
                        || related_entity(&entry.entity).any(|relation| relation == id)
                    {
                        return Err(MemoryError::Invalid);
                    }
                    prepared.entities.entry(id).or_default().push(entry);
                }
                _ => return Err(MemoryError::Invalid),
            }
        }
        for revisions in prepared.claims.values_mut() {
            revisions.sort_by_key(|row| row.claim.revision.number);
            if revisions
                .windows(2)
                .any(|pair| pair[0].claim.revision.number == pair[1].claim.revision.number)
            {
                return Err(MemoryError::Conflict);
            }
        }
        for revisions in prepared.entities.values_mut() {
            revisions.sort_by_key(|row| row.revision.number);
            if revisions
                .windows(2)
                .any(|pair| pair[0].revision.number == pair[1].revision.number)
            {
                return Err(MemoryError::Conflict);
            }
        }
        prepared.entities.retain(|id, entries| {
            entries
                .last()
                .is_some_and(|entry| control.entities.get(id) == Some(&entry.revision))
        });
        prepared.retain_catalog_links();
        Ok(prepared)
    }

    fn retain_catalog_links(&mut self) {
        loop {
            let ids = self.entities.keys().copied().collect::<BTreeSet<_>>();
            let confirmed = self
                .claims
                .values()
                .flatten()
                .filter(|row| {
                    row.claim.change != ProposalKind::Conflict
                        && related_claim(&row.claim).all(|id| ids.contains(&id))
                })
                .map(|row| row.claim.revision.revision_id)
                .collect::<BTreeSet<_>>();
            self.claims.retain(|_, revisions| {
                revisions.retain(|row| {
                    related_claim(&row.claim).all(|id| ids.contains(&id))
                        && (row.claim.change != ProposalKind::Conflict
                            || row
                                .claim
                                .supersedes
                                .as_ref()
                                .is_some_and(|target| confirmed.contains(&target.revision_id)))
                });
                !revisions.is_empty()
            });
            let supported = self
                .claims
                .values()
                .flatten()
                .flat_map(|row| related_claim(&row.claim))
                .collect::<BTreeSet<_>>();
            self.entities.retain(|id, revisions| {
                supported.contains(id)
                    && related_entity(&revisions.last().unwrap().entity)
                        .all(|related| ids.contains(&related))
            });
            if self.entities.len() == ids.len() {
                break;
            }
        }
    }

    pub fn entity_evidence(&self) -> RecoveredEntityEvidence {
        let mut support = BTreeMap::<EntityId, Vec<Vec<EvidenceRef>>>::new();
        for row in self.claims.values().flatten() {
            let references = evidence_chain(&row.claim)
                .chain(row.witnesses.iter().map(|w| &w.evidence))
                .cloned()
                .collect::<Vec<_>>();
            for id in related_claim(&row.claim) {
                support.entry(id).or_default().push(references.clone());
            }
        }
        RecoveredEntityEvidence(support)
    }

    pub fn catalog_gate(
        &self,
        sources: Arc<dyn EvidenceResolver>,
        live: impl Fn() -> bool + Send + Sync + 'static,
    ) -> CatalogGate {
        let support = self.entity_evidence();
        Arc::new(move |entity| {
            live()
                && support.0.contains_key(&entity.id)
                && support.permits(entity.id, sources.as_ref())
        })
    }
}

impl MemoryRepository {
    pub fn with_recovery_control(mut self, control: Arc<MemoryRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = false;
        self
    }

    pub fn with_published_recovery(mut self, control: Arc<MemoryRecoveryControl>) -> Self {
        self.recovery = Some(control);
        self.published_recovery = true;
        self
    }

    pub(crate) fn recovery_for(&self, revision: &RevisionRef) -> Option<&MemoryRecoveryControl> {
        self.recovery.as_deref().filter(|control| {
            !self.published_recovery || control.window(revision).is_some()
        })
    }

    pub(crate) fn recovery_visible(&self, claim: &ClaimRevision, historical: bool) -> bool {
        self.recovery_for(&claim.revision).is_none_or(|control| {
            control.allows_read(claim, historical, self.evidence.as_ref())
                && related_claim(claim).all(|id| self.resolve_entity(id).is_ok())
                && evidence_chain(claim).all(|reference| {
                    self.evidence
                        .resolve(reference, &UseScope::LongTerm)
                        .is_ok()
                })
        })
    }

    pub fn restore_candidate(
        &self,
        operation: RunId,
        prepared: &PreparedMemory,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<MemoryRecoveryReceipt, MemoryError> {
        let allowed = || {
            live()
                && self.recovery.as_ref().is_some_and(|control| {
                    prepared.claims.values().flatten().all(|row| {
                        control.allows_archived_revision(&row.claim.revision)
                            && self.source_support(&row.claim.body, &row.witnesses, false)
                            && evidence_chain(&row.claim).all(|reference| {
                                self.evidence
                                    .resolve(reference, &UseScope::LongTerm)
                                    .is_ok()
                            })
                    }) && prepared
                        .entities
                        .values()
                        .all(|revisions| (self.catalog_gate)(&revisions.last().unwrap().entity))
                })
        };
        if !allowed() {
            return Err(MemoryError::Unavailable);
        }
        let claim_revisions = prepared.claims.values().map(Vec::len).sum::<usize>();
        let entities = prepared.entities.len();
        if claim_revisions == 0 {
            return Ok(MemoryRecoveryReceipt {
                claim_revisions,
                entities,
                sequence: self.writer.memory_seq().map_err(persistence)?,
            });
        }
        let initial = prepared
            .claims
            .iter()
            .map(|(id, rows)| InitialRevision {
                entity_key: format!("claim:{id}"),
                revision: rows.last().unwrap().claim.revision.number,
            })
            .chain(prepared.entities.iter().map(|(id, rows)| InitialRevision {
                entity_key: format!("entity:{id}"),
                revision: rows.last().unwrap().revision.number,
            }))
            .collect::<Vec<_>>();
        let spec = command(
            format!("mem:restore:{operation}"),
            &encoded(prepared)?,
            epochs,
            vec![],
        );
        let receipt = self
            .writer
            .restore_command(
                &spec,
                &initial,
                || {
                    if allowed() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("memory_source_unavailable".into()))
                    }
                },
                |tx| {
                    for rows in prepared.claims.values() {
                        for row in rows {
                            insert_claim(tx, row)?;
                        }
                        let revision = &rows.last().unwrap().claim.revision;
                        tx.execute(
                            "INSERT INTO mem_claim_heads VALUES(?1,?2,?3)",
                            rusqlite::params![
                                revision.entity_id.to_string(),
                                revision.number as i64,
                                revision.revision_id.to_string()
                            ],
                        )?;
                    }
                    for (id, rows) in &prepared.entities {
                        let head = rows.last().unwrap();
                        tx.execute(
                            "INSERT INTO mem_entities VALUES(?1,?2,?3,?4)",
                            rusqlite::params![
                                id.to_string(),
                                serialize(head)?,
                                head.entity.name.to_lowercase(),
                                head.entity
                                    .scope_project
                                    .map(|p| p.to_string())
                                    .unwrap_or_default()
                            ],
                        )?;
                        for row in rows {
                            tx.execute(
                                "INSERT INTO mem_entity_history VALUES(?1,?2,?3)",
                                rusqlite::params![
                                    id.to_string(),
                                    row.revision.number as i64,
                                    serialize(row)?
                                ],
                            )?;
                        }
                    }
                    Ok(json!({"claim_revisions": claim_revisions, "entities": entities}))
                },
            )
            .map_err(map_storage)?;
        Ok(MemoryRecoveryReceipt {
            claim_revisions,
            entities,
            sequence: receipt.memory_seq,
        })
    }
}

fn serialize(value: &impl Serialize) -> memoweave_storage::Result<String> {
    serde_json::to_string(value).map_err(|_| StorageError::Conflict)
}

fn insert_claim(tx: &TxContext<'_>, row: &RecoveredClaim) -> memoweave_storage::Result<()> {
    let claim = &row.claim;
    let (valid_from, valid_until) = match &claim.body.valid {
        BusinessValidity::Known { from, until } => (
            Some(from.utc.timestamp_millis()),
            until.as_ref().map(|t| t.utc.timestamp_millis()),
        ),
        BusinessValidity::Unknown { .. } => (None, None),
    };
    let id = claim.revision.entity_id.to_string();
    let number = claim.revision.number as i64;
    tx.execute(
        "INSERT INTO mem_claim_revisions VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
        rusqlite::params![
            id,
            number,
            claim.revision.revision_id.to_string(),
            claim.body.project.map(|p| p.to_string()),
            claim.body.subject.map(|p| p.to_string()),
            claim.body.predicate,
            claim.known_from.utc.timestamp_millis(),
            claim.known_until.as_ref().map(|t| t.utc.timestamp_millis()),
            claim.known_until.as_ref().map(serialize).transpose()?,
            valid_from,
            valid_until,
            serialize(claim)?,
            serialize(&row.witnesses)?,
        ],
    )?;
    for reference in evidence_chain(claim).chain(row.witnesses.iter().map(|w| &w.evidence)) {
        tx.execute(
            "INSERT OR IGNORE INTO mem_dependencies VALUES(?1,?2,?3,?4)",
            rusqlite::params![
                id,
                number,
                reference.source.idempotency_key(),
                reference.source_revision.revision_id.to_string()
            ],
        )?;
    }
    Ok(())
}
