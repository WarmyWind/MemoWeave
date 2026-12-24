use super::*;
use crate::repository::{StoredRevision, decoded};
use memoweave_ingestion::{DependentTextImpact, EvidenceLocator, EvidenceRef};
use memoweave_storage::{CommandSpec, CompareAndSwap, StorageError};
use std::collections::BTreeMap;

pub fn cleanup_migration() -> Migration {
    Migration {
        owner: "MEM",
        version: 4,
        tables: &["mem_lifecycle_removed"],
        sql: "CREATE TABLE mem_lifecycle_removed(revision_id TEXT PRIMARY KEY,claim_id TEXT NOT NULL,number INTEGER NOT NULL,operation_id TEXT NOT NULL); INSERT OR IGNORE INTO mem_dependencies SELECT r.claim_id,r.number,json_extract(e.value,'$.source.device_id') || ':' || json_extract(e.value,'$.source.stream_id') || ':' || json_extract(e.value,'$.source.sequence'),json_extract(e.value,'$.source_revision.revision_id') FROM mem_claim_revisions r,json_each(r.revision_json,'$.body.evidence') e;",
    }
}
fn error(trace_id: RunId, code: ErrorCode, key: &str) -> DomainError {
    DomainError {
        code,
        message_key: key.into(),
        retryable: true,
        trace_id,
        field: None,
    }
}
impl MemoryRepository {
    pub(super) fn cleanup_rows(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<StoredRevision>, DomainError> {
        let affected = self.evidence.lifecycle_affected(&c.targets).map_err(|_| {
            error(
                c.operation_id,
                ErrorCode::Unsupported,
                "memory.lifecycle.ancestry",
            )
        })?;
        let revisions = affected.revision_ids().collect::<Vec<_>>();
        self.find_cleanup_rows(c.operation_id, &c.targets, &revisions, false)
    }

    fn find_cleanup_rows(
        &self,
        trace: RunId,
        targets: &[SourceRef],
        revisions: &[&RevisionId],
        exact_by_source: bool,
    ) -> Result<Vec<StoredRevision>, DomainError> {
        let keys = targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let mut params = vec![serde_json::to_string(&keys).unwrap()];
        let mut filter = "d.source_key IN (SELECT value FROM json_each(?1))".to_owned();
        if !revisions.is_empty() {
            filter.push_str(if exact_by_source {
                " AND d.source_revision IN (SELECT value FROM json_each(?2))"
            } else {
                " OR d.source_revision IN (SELECT value FROM json_each(?2))"
            });
            params.push(serde_json::to_string(&revisions).unwrap());
        }
        let sql = format!(
            "SELECT DISTINCT r.revision_json, r.witnesses_json FROM mem_claim_revisions r \
             JOIN mem_dependencies d ON d.claim_id=r.claim_id AND d.number=r.number \
             WHERE {filter} LIMIT 10001"
        );
        let rows = self
            .reader
            .query(|db| {
                db.query_map(&sql, rusqlite::params_from_iter(&params), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
            })
            .map_err(|_| error(trace, ErrorCode::Internal, "memory.lifecycle.rows"))?;
        if rows.len() > 10000 {
            return Err(error(
                trace,
                ErrorCode::Unsupported,
                "memory.lifecycle.too_many_revisions",
            ));
        }
        rows.into_iter()
            .map(|(r, w)| {
                Ok(StoredRevision {
                    claim: decoded(&r)
                        .map_err(|_| error(trace, ErrorCode::Internal, "memory.lifecycle.claim"))?,
                    witnesses: decoded(&w).map_err(|_| {
                        error(trace, ErrorCode::Internal, "memory.lifecycle.witness")
                    })?,
                    operation: None,
                })
            })
            .collect()
    }
    pub(super) fn inspect_cleanup(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<LifecycleDependency>, DomainError> {
        Ok(self
            .cleanup_rows(c)?
            .into_iter()
            .map(|r| LifecycleDependency {
                object_id: r.claim.revision.entity_id,
                revision: Some(r.claim.revision),
                sources: r
                    .claim
                    .body
                    .evidence
                    .into_iter()
                    .map(|e| e.source)
                    .collect(),
                canonical_groups: vec![],
            })
            .collect())
    }
    pub(super) fn cleanup_claims(&self, c: &LifecycleCommand) -> Result<u64, DomainError> {
        let affected = self.evidence.lifecycle_affected(&c.targets).map_err(|_| {
            error(
                c.operation_id,
                ErrorCode::Unsupported,
                "memory.lifecycle.ancestry",
            )
        })?;
        let revisions = affected.revision_ids().collect::<Vec<_>>();
        let rows = self.find_cleanup_rows(c.operation_id, &c.targets, &revisions, false)?;
        let spec = command(
            format!("mem:lifecycle-clean:{}", c.operation_id),
            &serde_json::to_string(c).unwrap(),
            c.scope.epochs.clone(),
            vec![],
        );
        self.remove_claim_rows(
            c.operation_id,
            spec,
            &rows,
            |e| affected.includes(e),
            || self.check_lifecycle(c).is_ok(),
        )?;
        Ok(0)
    }

    /// Called by Root after ING confirms expiry of this source's parsed text.
    /// Raw evidence and independently retained sources keep their own deadlines.
    pub fn expire_text_if_due(
        &self,
        source: &SourceRef,
        deadline_ms: i64,
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<usize, DomainError> {
        let trace = RunId::new();
        if source.validate().is_err() || epochs.validate().is_err() || deadline_ms <= 0 {
            return Err(error(
                trace,
                ErrorCode::InvalidInput,
                "memory.text_expiry.input",
            ));
        }
        let expires = |reference: &EvidenceRef| {
            reference.source == *source && matches!(reference.locator, EvidenceLocator::Text { .. })
        };
        let spec = command(
            format!("mem:expire-text:{}:{deadline_ms}", source.idempotency_key()),
            &json!({"source": source, "deadline_ms": deadline_ms}).to_string(),
            epochs,
            vec![],
        );
        self.expire_matching_text(
            trace,
            spec,
            (std::slice::from_ref(source), &[]),
            expires,
            due,
        )
    }

    /// Reassess only facts supported by the parsed versions that ING expired.
    /// Root binds the original source/deadline and supplies the current authority.
    pub fn expire_dependent_text_if_due(
        &self,
        parent: &SourceRef,
        deadline_ms: i64,
        affected: &[DependentTextImpact],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<usize, DomainError> {
        let trace = RunId::new();
        if parent.validate().is_err()
            || epochs.validate().is_err()
            || deadline_ms <= 0
            || affected.len() > 10_000
            || affected.iter().any(|item| {
                item.source.validate().is_err()
                    || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                    || (!item.transcript && !item.excerpt)
            })
        {
            return Err(error(
                trace,
                ErrorCode::InvalidInput,
                "memory.text_expiry.input",
            ));
        }
        let revisions = affected
            .iter()
            .map(|item| &item.revision.revision_id)
            .collect::<Vec<_>>();
        let by_revision = affected
            .iter()
            .map(|item| (item.revision.revision_id, item))
            .collect::<BTreeMap<_, _>>();
        if by_revision.len() != affected.len() {
            return Err(error(
                trace,
                ErrorCode::InvalidInput,
                "memory.text_expiry.input",
            ));
        }
        let sources = affected
            .iter()
            .map(|item| item.source.clone())
            .collect::<Vec<_>>();
        let expires = |reference: &EvidenceRef| {
            by_revision
                .get(&reference.source_revision.revision_id)
                .is_some_and(|item| item.matches_reference(reference))
        };
        let spec = command(
            format!(
                "mem:expire-dependent-text:{}:{deadline_ms}",
                parent.idempotency_key()
            ),
            &json!({"source": parent, "deadline_ms": deadline_ms, "affected": affected})
                .to_string(),
            epochs,
            vec![],
        );
        self.expire_matching_text(trace, spec, (&sources, &revisions), expires, due)
    }

    fn expire_matching_text(
        &self,
        trace: RunId,
        spec: CommandSpec,
        candidates: (&[SourceRef], &[&RevisionId]),
        expires: impl Fn(&EvidenceRef) -> bool,
        due: impl Fn() -> bool,
    ) -> Result<usize, DomainError> {
        let not_due = || {
            error(
                trace,
                ErrorCode::NotAuthorized,
                "memory.text_expiry.not_due",
            )
        };
        if !due() {
            return Err(not_due());
        }
        if candidates.0.is_empty() && candidates.1.is_empty() {
            return Ok(0);
        }
        let _serial = self
            .lifecycle_serial
            .lock()
            .map_err(|_| error(trace, ErrorCode::Internal, "memory.lifecycle.state"))?;
        if !due() {
            return Err(not_due());
        }
        let mut rows =
            self.find_cleanup_rows(trace, candidates.0, candidates.1, !candidates.1.is_empty())?;
        rows.retain(|row| depends_on(&row.claim, &row.witnesses, &expires));
        self.remove_claim_rows(trace, spec, &rows, expires, due)?;
        Ok(rows.len())
    }

    fn remove_claim_rows(
        &self,
        trace: RunId,
        mut spec: CommandSpec,
        rows: &[StoredRevision],
        affected: impl Fn(&EvidenceRef) -> bool,
        live: impl Fn() -> bool,
    ) -> Result<(), DomainError> {
        let mut replacements = vec![];
        for row in rows {
            let old = &row.claim;
            if old.body.predicate == RULE_PREDICATE
                || self
                    .head_revision(old.revision.entity_id, &old.body.use_scope)
                    .ok()
                    .as_ref()
                    != Some(&old.revision)
            {
                continue;
            }
            let mut body = old.body.clone();
            body.evidence.retain(|e| !affected(e));
            let mut witnesses = row
                .witnesses
                .iter()
                .filter(|w| !affected(&w.evidence))
                .cloned()
                .collect::<Vec<_>>();
            witnesses.retain(|w| {
                body.fields.get(&w.field).is_some_and(|value| {
                    self.evidence
                        .resolve(&w.evidence, &body.use_scope)
                        .is_ok_and(|resolved| {
                            resolved.exact_text.as_deref() == Some(&w.exact_quote)
                                && resolved.current_revision == w.evidence.source_revision
                                && crate::proposal_gate::semantic(&w.field, value, w, &resolved)
                        })
                })
            });
            body.evidence
                .retain(|e| witnesses.iter().any(|w| w.evidence == *e));
            if body.evidence.is_empty()
                || !self.source_support(&body, &witnesses, true)
                || old.revision.number >= MAX_WIRE_INTEGER
            {
                continue;
            }
            body.origin = AssertionOrigin::ModelSuggestion;
            body.confirmed_by_user = false;
            body.confidence = None;
            body.verifications.clear();
            body.valid = BusinessValidity::Unknown {
                reason: "remaining_independent_evidence_reassessment".into(),
            };
            let fields = body
                .fields
                .keys()
                .map(|f| {
                    (
                        f.clone(),
                        FieldState {
                            origin: AssertionOrigin::ModelSuggestion,
                            confirmed_by_user: false,
                            verifications: vec![],
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>();
            let now = TimeMark {
                utc: chrono::Utc::now().max(old.known_from.utc),
                original_timezone: "UTC".into(),
                uncertainty_ms: 0,
            };
            let replacement = ClaimRevision {
                schema_version: 1,
                revision: RevisionRef {
                    entity_id: old.revision.entity_id,
                    revision_id: RevisionId::new(),
                    number: old.revision.number + 1,
                },
                body,
                known_from: now,
                known_until: None,
                change: ProposalKind::CorrectObservation,
                supersedes: Some(old.revision.clone()),
                epochs: spec.epochs.clone(),
                field_states: fields,
            };
            replacements.push((old.revision.clone(), replacement, witnesses));
        }
        spec.compare_and_swap = replacements
            .iter()
            .map(|(old, _, _)| CompareAndSwap {
                entity_key: format!("claim:{}", old.entity_id),
                expected_revision: old.number,
            })
            .collect();
        if !live() {
            return Err(error(
                trace,
                ErrorCode::NotAuthorized,
                "memory.lifecycle.cleanup_revoked",
            ));
        }
        if !rows.is_empty() {
            self.writer.command(
                &spec,
                || {
                    if live() && replacements.iter().all(|(_, r, w)| self.source_support(&r.body, w, true)) {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected("lifecycle-reassessment-source-changed".into()))
                    }
                },
                |tx| {
                    for row in rows {
                        let revision = &row.claim.revision;
                        let (id, claim, number) = (revision.revision_id.to_string(), revision.entity_id.to_string(), revision.number as i64);
                        tx.execute("INSERT OR IGNORE INTO mem_lifecycle_removed VALUES(?1,?2,?3,?4)", rusqlite::params![id, claim, number, trace.to_string()])?;
                        tx.execute("DELETE FROM mem_dependencies WHERE claim_id=?1 AND number=?2", rusqlite::params![claim, number])?;
                        tx.execute("DELETE FROM mem_claim_revisions WHERE revision_id=?1", [&id])?;
                        tx.execute("DELETE FROM mem_proposal_commits WHERE json_extract(revision_json,'$.revision_id')=?1 OR json_extract(revision_json,'$.revision.revision_id')=?1", [&id])?;
                        tx.execute("DELETE FROM mem_claim_heads WHERE revision_id=?1", [&id])?;
                    }
                    for (_, revision, witnesses) in &replacements {
                        let (id, claim, number) = (revision.revision.revision_id.to_string(), revision.revision.entity_id.to_string(), revision.revision.number as i64);
                        tx.execute(
                            "INSERT INTO mem_claim_revisions VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,NULL,NULL,NULL,?8,?9)",
                            rusqlite::params![claim, number, id, revision.body.project.map(|p|p.to_string()), revision.body.subject.map(|p|p.to_string()), revision.body.predicate, revision.known_from.utc.timestamp_millis(), serde_json::to_string(revision).unwrap(), serde_json::to_string(witnesses).unwrap()],
                        )?;
                        tx.execute("INSERT INTO mem_claim_heads VALUES(?1,?2,?3)", rusqlite::params![claim, number, id])?;
                        for w in witnesses {
                            tx.execute("INSERT OR IGNORE INTO mem_dependencies VALUES(?1,?2,?3,?4)", rusqlite::params![claim, number, w.evidence.source.idempotency_key(), w.evidence.source_revision.revision_id.to_string()])?;
                        }
                    }
                    tx.emit("memory.lifecycle.cleaned", json!({"operation_id":trace, "removed":rows.len(), "reassessed":replacements.len()}))?;
                    Ok(json!(true))
                },
            ).map_err(|_| error(trace, ErrorCode::Conflict, "memory.lifecycle.cleanup"))?;
        }
        // Only remove volatile copies after the same live check and durable cleanup.
        self.ephemeral
            .lock()
            .map_err(|_| error(trace, ErrorCode::Internal, "memory.lifecycle.r1"))?
            .values_mut()
            .for_each(|entries| entries.retain(|r| !depends_on(&r.claim, &r.witnesses, &affected)));
        Ok(())
    }
}

fn depends_on(
    claim: &ClaimRevision,
    witnesses: &[FieldWitness],
    affected: impl Fn(&EvidenceRef) -> bool,
) -> bool {
    claim
        .body
        .evidence
        .iter()
        .chain(witnesses.iter().map(|w| &w.evidence))
        .any(affected)
}
