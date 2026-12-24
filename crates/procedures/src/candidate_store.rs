use super::*;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExampleDependency {
    pub example: EntityId,
    pub fingerprint: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCandidate {
    pub operation: JobId,
    pub result: MethodExtractionResult,
    pub dependencies: Vec<ExampleDependency>,
    pub fingerprint: String,
}
pub fn candidate_migration() -> Migration {
    Migration {
        owner: "PRC",
        version: 2,
        tables: &["prc_candidates"],
        sql: "CREATE TABLE prc_candidates(operation_key TEXT PRIMARY KEY,procedure_id TEXT NOT NULL UNIQUE,scope_json TEXT NOT NULL,body_json TEXT NOT NULL,fingerprint TEXT NOT NULL);",
    }
}
fn covered(reference: &EvidenceRef, parent: &EvidenceRef) -> bool {
    if reference.source != parent.source || reference.source_revision != parent.source_revision {
        return false;
    }
    match (&reference.locator, &parent.locator) {
        (
            memoweave_ingestion::EvidenceLocator::Text {
                unit: a,
                start_char: as_,
                end_char: ae,
            },
            memoweave_ingestion::EvidenceLocator::Text {
                unit: b,
                start_char: bs,
                end_char: be,
            },
        ) => a == b && as_ >= bs && ae <= be,
        _ => reference == parent,
    }
}
impl ExampleRepository {
    fn check_candidate(
        &self,
        result: &MethodExtractionResult,
        epochs: &Epochs,
    ) -> Result<(Vec<ExampleDependency>, String), ProcedureError> {
        self.check_candidate_with(result, |id, scope| self.get(id, scope, epochs))
    }
    fn check_candidate_with(
        &self,
        result: &MethodExtractionResult,
        read_example: impl Fn(EntityId, &UseScope) -> Result<ExampleRecord, ProcedureError>,
    ) -> Result<(Vec<ExampleDependency>, String), ProcedureError> {
        if !crate::lifecycle::object_allowed(&self.reader, result.candidate.revision.entity_id)
            || !crate::lifecycle::references_allowed(
                &self.reader,
                &crate::lifecycle::procedure_references(&result.candidate),
            )
        {
            return Err(ProcedureError::Unavailable);
        }
        if result.candidate.state != ProcedureState::Candidate
            || result.candidate.confirmation.is_some()
            || result.examples.len() < 3
            || result.examples.len() > 8
            || result.model_identity.is_empty()
            || result.model_identity.len() > 256
        {
            return Err(ProcedureError::Invalid);
        }
        result.candidate.validate(&*self.resolver)?;
        let mut records = Vec::new();
        let mut seen = BTreeSet::new();
        for id in &result.examples {
            if !seen.insert(*id) {
                return Err(ProcedureError::Invalid);
            }
            records.push(read_example(*id, &result.candidate.draft.use_scope)?);
        }
        let normal = records
            .iter()
            .filter(|r| r.kind == ExampleKind::ExecutedNormal)
            .map(|r| &r.logical_instance)
            .collect::<BTreeSet<_>>();
        let independent = records
            .iter()
            .filter(|r| {
                matches!(
                    r.kind,
                    ExampleKind::ExecutedNormal | ExampleKind::ExecutedException
                )
            })
            .map(|r| &r.logical_instance)
            .collect::<BTreeSet<_>>();
        if normal.len() < 2
            || !records
                .iter()
                .any(|r| r.kind == ExampleKind::ExecutedException)
            || independent.len() as u32 != result.independent_executed_instances
        {
            return Err(ProcedureError::Invalid);
        }
        for evidence in result.candidate.draft.references() {
            if !records.iter().any(|r| {
                r.input
                    .evidence
                    .iter()
                    .any(|parent| covered(evidence, parent))
            }) {
                return Err(ProcedureError::Invalid);
            }
        }
        for step in &result.candidate.draft.steps {
            let mut support = BTreeSet::new();
            for reference in &step.evidence {
                let exact = self
                    .resolver
                    .resolve(reference, &result.candidate.draft.use_scope)
                    .map_err(|_| ProcedureError::Unavailable)?;
                if exact.exact_text.as_deref() != Some(step.instruction.as_str()) {
                    return Err(ProcedureError::Invalid);
                }
                for record in &records {
                    if record.kind == ExampleKind::ExecutedNormal
                        && record.input.evidence.iter().any(|p| covered(reference, p))
                    {
                        support.insert(record.logical_instance.clone());
                    }
                }
            }
            if support.len() < 2 {
                return Err(ProcedureError::Invalid);
            }
        }
        for exception in &result.candidate.draft.exceptions {
            if !exception.evidence.iter().any(|e| {
                records.iter().any(|r| {
                    r.kind == ExampleKind::ExecutedException
                        && r.input.evidence.iter().any(|p| covered(e, p))
                })
            }) {
                return Err(ProcedureError::Invalid);
            }
        }
        let deps = records
            .iter()
            .map(|r| ExampleDependency {
                example: r.id,
                fingerprint: r.fingerprint.clone(),
            })
            .collect::<Vec<_>>();
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(encoded(&(
                &result.candidate.draft,
                &deps,
                &result.model_identity
            ))?)
        );
        Ok((deps, fingerprint))
    }
    fn raw_candidate(
        &self,
        operation: JobId,
        scope: &UseScope,
    ) -> Result<Option<StoredCandidate>, ProcedureError> {
        if let UseScope::RunOnly { run_id } = scope {
            return Ok(self
                .temporary_candidates
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .get(run_id)
                .and_then(|r| r.get(&operation))
                .cloned());
        }
        let scope_json = encoded(scope)?;
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json FROM prc_candidates WHERE operation_key=?1 AND scope_json=?2",
                    [operation.to_string(), scope_json],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| ProcedureError::Persistence)?;
        rows.first()
            .map(|row| serde_json::from_str(row).map_err(|_| ProcedureError::Persistence))
            .transpose()
    }
    pub fn save_candidate(
        &self,
        operation: JobId,
        result: MethodExtractionResult,
        epochs: &Epochs,
    ) -> Result<StoredCandidate, ProcedureError> {
        self.save_candidate_guarded(operation, result, epochs, &|| true)
    }
    pub fn candidate_for_operation(
        &self,
        operation: JobId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<Option<StoredCandidate>, ProcedureError> {
        let stored = self.raw_candidate(operation, scope)?;
        if let Some(stored) = &stored {
            self.check_stored(stored, epochs)?;
        }
        Ok(stored)
    }
    pub fn save_candidate_guarded(
        &self,
        operation: JobId,
        result: MethodExtractionResult,
        epochs: &Epochs,
        live: &dyn Fn() -> bool,
    ) -> Result<StoredCandidate, ProcedureError> {
        if self.read_only || result.processing_epochs != *epochs || !live() {
            return Err(ProcedureError::Stale);
        }
        let (dependencies, fingerprint) = self.check_candidate(&result, epochs)?;
        if let Some(old) = self.raw_candidate(operation, &result.candidate.draft.use_scope)? {
            if old.fingerprint != fingerprint {
                return Err(ProcedureError::Stale);
            }
            self.check_stored(&old, epochs)?;
            if !live() {
                return Err(ProcedureError::Stale);
            }
            return Ok(old);
        }
        let stored = StoredCandidate {
            operation,
            result,
            dependencies,
            fingerprint: fingerprint.clone(),
        };
        if let UseScope::RunOnly { run_id } = stored.result.candidate.draft.use_scope {
            let mut runs = self
                .temporary_candidates
                .lock()
                .map_err(|_| ProcedureError::Persistence)?;
            if runs.len() >= 64 && !runs.contains_key(&run_id) {
                return Err(ProcedureError::Unavailable);
            }
            let run = runs.entry(run_id).or_default();
            if run.len() >= 128 {
                return Err(ProcedureError::Unavailable);
            }
            self.check_stored(&stored, epochs)?;
            if !live() {
                return Err(ProcedureError::Stale);
            }
            if let Some(old) = run.get(&operation) {
                if old.fingerprint != fingerprint {
                    return Err(ProcedureError::Stale);
                }
                return Ok(old.clone());
            }
            run.insert(operation, stored.clone());
            return Ok(stored);
        }
        let body = Zeroizing::new(encoded(&stored)?);
        let scope_json = encoded(&stored.result.candidate.draft.use_scope)?;
        self.writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("prc:candidate:{operation}"),
                    input_hash: fingerprint.clone(),
                    epochs: epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    self.check_stored(&stored, epochs)
                        .and_then(|()| {
                            if live() {
                                Ok(())
                            } else {
                                Err(ProcedureError::Stale)
                            }
                        })
                        .map_err(|_| {
                            memoweave_storage::StorageError::Rejected(
                                "method_candidate_changed".into(),
                            )
                        })
                },
                |tx| {
                    tx.execute(
                        "INSERT INTO prc_candidates VALUES(?1,?2,?3,?4,?5)",
                        rusqlite::params![
                            operation.to_string(),
                            stored.result.candidate.revision.entity_id.to_string(),
                            scope_json,
                            &*body,
                            fingerprint
                        ],
                    )?;
                    tx.emit(
                        "procedure.candidate.recorded",
                        serde_json::json!({"procedure":stored.result.candidate.revision.entity_id}),
                    )?;
                    Ok(serde_json::json!({"id":stored.result.candidate.revision.entity_id}))
                },
            )
            .map_err(|_| ProcedureError::Persistence)?;
        let current = self
            .raw_candidate(operation, &stored.result.candidate.draft.use_scope)?
            .ok_or(ProcedureError::Persistence)?;
        self.check_stored(&current, epochs)?;
        if !live() {
            return Err(ProcedureError::Stale);
        }
        Ok(current)
    }
    fn check_stored(
        &self,
        stored: &StoredCandidate,
        epochs: &Epochs,
    ) -> Result<(), ProcedureError> {
        self.validate_recovered_candidate(stored, |id, scope| self.get(id, scope, epochs))
    }
    pub(crate) fn validate_recovered_candidate(
        &self,
        stored: &StoredCandidate,
        read_example: impl Fn(EntityId, &UseScope) -> Result<ExampleRecord, ProcedureError>,
    ) -> Result<(), ProcedureError> {
        let (dependencies, fingerprint) =
            self.check_candidate_with(&stored.result, read_example)?;
        if fingerprint != stored.fingerprint
            || encoded(&dependencies)? != encoded(&stored.dependencies)?
        {
            return Err(ProcedureError::Stale);
        }
        Ok(())
    }
    pub fn candidate(
        &self,
        id: EntityId,
        scope: &UseScope,
        epochs: &Epochs,
    ) -> Result<StoredCandidate, ProcedureError> {
        let stored = if let UseScope::RunOnly { run_id } = scope {
            self.temporary_candidates
                .lock()
                .map_err(|_| ProcedureError::Persistence)?
                .get(run_id)
                .and_then(|r| {
                    r.values()
                        .find(|c| c.result.candidate.revision.entity_id == id)
                })
                .cloned()
                .ok_or(ProcedureError::Unavailable)?
        } else {
            let scope_json = encoded(scope)?;
            let rows=self.reader.query(|c|c.query_map("SELECT body_json FROM prc_candidates WHERE procedure_id=?1 AND scope_json=?2",[id.to_string(),scope_json],|r|r.get::<_,String>(0))).map_err(|_|ProcedureError::Persistence)?;
            serde_json::from_str(rows.first().ok_or(ProcedureError::Unavailable)?)
                .map_err(|_| ProcedureError::Persistence)?
        };
        self.check_stored(&stored, epochs)?;
        Ok(stored)
    }
}
