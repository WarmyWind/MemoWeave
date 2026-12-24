use super::*;
use memoweave_domain::ports::*;
impl OutcomeStore {
    pub fn lifecycle_inspect(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<LifecycleDependency>, UnderstandingError> {
        let mut rows = self.lifecycle_original_inspect(c)?;
        if let Some(reviews) = &self.project_reviews {
            rows.extend(reviews.inspect(c)?);
        }
        Ok(rows)
    }
    fn lifecycle_original_inspect(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<LifecycleDependency>, UnderstandingError> {
        let a = self.sources.lifecycle_affected(&c.targets).map_err(fail)?;
        self.matching_events(&|e| a.includes(e))
    }
    fn matching_events(
        &self,
        affected: &dyn Fn(&EvidenceRef) -> bool,
    ) -> Result<Vec<LifecycleDependency>, UnderstandingError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map("SELECT record_json FROM und_work_events", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(fail)?;
        let mut out = vec![];
        for raw in rows {
            let e: WorkEventRecord = serde_json::from_str(&raw).map_err(fail)?;
            if event_affected(&e, affected) {
                out.push(LifecycleDependency {
                    object_id: e.id,
                    revision: None,
                    sources: e
                        .event
                        .evidence
                        .iter()
                        .map(|f| f.reference.source.clone())
                        .collect(),
                    canonical_groups: e.canonical_groups.clone(),
                });
            }
        }
        Ok(out)
    }
    pub fn lifecycle_clean_checked(
        &self,
        c: &LifecycleCommand,
        gate: &dyn Fn(&LifecycleCommand) -> bool,
    ) -> Result<(), UnderstandingError> {
        if !gate(c) {
            return Err(UnderstandingError::Unavailable);
        }
        self.temporary.lock().map_err(fail)?.clear();
        if let Some(reviews) = &self.project_reviews {
            reviews.clean_checked(c, gate)?;
        }
        let _edit = self.edits.lock().map_err(fail)?;
        let affected = self.sources.lifecycle_affected(&c.targets).map_err(fail)?;
        let spec = CommandSpec {
            idempotency_key: format!("und:lifecycle-events:{}", c.operation_id),
            input_hash: format!("{:x}", Sha256::digest(serde_json::to_vec(c).map_err(fail)?)),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.remove_events(
            c.operation_id,
            &spec,
            &self.matching_events(&|e| affected.includes(e))?,
            &|| gate(c),
        )
    }

    pub(crate) fn expire_matching(
        &self,
        operation: RunId,
        event_spec: &CommandSpec,
        review_spec: &CommandSpec,
        affected: &dyn Fn(&EvidenceRef) -> bool,
        live: &dyn Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        let _edit = self.edits.lock().map_err(fail)?;
        if !live() {
            return Err(UnderstandingError::Unavailable);
        }
        let events = self.matching_events(affected)?;
        if let Some(reviews) = &self.project_reviews {
            let expired_events = events.iter().map(|e| e.object_id).collect();
            reviews.expire_matching(review_spec, &expired_events, affected, live)?;
        }
        self.remove_events(operation, event_spec, &events, live)?;
        self.temporary
            .lock()
            .map_err(fail)?
            .values_mut()
            .for_each(|records| {
                records.retain(|_, record| !event_affected(record, affected));
            });
        Ok(())
    }

    fn remove_events(
        &self,
        operation: RunId,
        spec: &CommandSpec,
        events: &[LifecycleDependency],
        live: &dyn Fn() -> bool,
    ) -> Result<(), UnderstandingError> {
        if events.is_empty() {
            return Ok(());
        }
        self.writer
            .command(
                spec,
                || {
                    if live() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected(
                            "understanding_lifecycle_revoked".into(),
                        ))
                    }
                },
                |tx| {
                    for event in events {
                        tx.execute(
                            "DELETE FROM und_work_events WHERE event_id=?1",
                            [event.object_id.to_string()],
                        )?;
                    }
                    tx.emit(
                        "work.outcome.lifecycle",
                        json!({"operation_id":operation,"events":events.len()}),
                    )?;
                    Ok(json!(true))
                },
            )
            .map_err(fail)?;
        Ok(())
    }
    pub(crate) fn portable_drafts(
        &self,
        c: &LifecycleCommand,
    ) -> Result<Vec<crate::lifecycle::PortableDraft>, UnderstandingError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT event_id FROM und_work_events ORDER BY event_id LIMIT 10001",
                    [],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(fail)?;
        if rows.len() > 10000 {
            return Err(UnderstandingError::Unavailable);
        }
        let mut drafts = Vec::new();
        for id in rows {
            let id = serde_json::from_value(serde_json::json!(id)).map_err(fail)?;
            let event = match self.event(id, &UseScope::LongTerm, &c.scope.epochs) {
                Ok(e) => e,
                Err(UnderstandingError::Unavailable) => continue,
                Err(e) => return Err(e),
            };
            drafts.push(self.portable_draft(&event)?);
        }
        Ok(drafts)
    }

    pub(crate) fn portable_draft(
        &self,
        event: &WorkEventRecord,
    ) -> Result<crate::lifecycle::PortableDraft, UnderstandingError> {
        let mut dependencies = event.supporting_evidence();
        dependencies.extend(event.contribution.evidence.iter().cloned());
        let review = self
            .project_reviews
            .as_ref()
            .map(|r| r.current(event.id, &UseScope::LongTerm, None))
            .transpose()?
            .flatten();
        if let Some(r) = &review {
            dependencies.extend(r.dependencies.iter().cloned());
            dependencies.push(r.command.confirmation.clone());
        }
        let related = [
            Some(event.event.episode_id),
            event.event.thread_id,
            event.event.project,
            event.event.actor,
            event.command.object.as_ref().map(|r| r.entity_id),
        ]
        .into_iter()
        .flatten()
        .collect();
        Ok(crate::lifecycle::PortableDraft {
            id: event.id,
            kind: PortableKind::Outcome,
            dependencies,
            related,
            body: serde_json::json!({"schema_version":1,"projection":"current_outcome","id":event.id,"logical_action":event.command.logical_action,"event":event.event,"original_proposal":event.command.proposal,"object":event.command.object,"links":event.command.links,"contribution":event.contribution,"occurred":event.occurred,"known_at":event.known_at,"canonical_groups":event.canonical_groups,"verification_scope":event.verification_scope,"adds_independent_support":event.adds_independent_support,"project_review":review,"restored_execution_authority":false}),
        })
    }
}

fn event_affected(e: &WorkEventRecord, affected: &dyn Fn(&EvidenceRef) -> bool) -> bool {
    e.event
        .evidence
        .iter()
        .chain(&e.command.proposal.evidence)
        .any(|f| affected(&f.reference))
        || e.contribution.evidence.iter().any(affected)
        || e.project_review_confirmation.as_ref().is_some_and(affected)
}
