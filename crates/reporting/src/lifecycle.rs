//! Withdraw old body/basis text before rebuilding conservative remaining quotes.
//! Exported user files are independent copies; this port never deletes them.
use crate::{
    editing::{StoredReport, basis_evidence},
    report_store::report_input_hash,
    *,
};
use memoweave_domain::{ports::*, *};
use memoweave_ingestion::{AffectedEvidence, DependentTextImpact, EvidenceLocator, EvidenceRef};
use memoweave_policy::UseScope;
use memoweave_storage::{CommandSpec, Migration};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
pub fn report_lifecycle_migration() -> Migration {
    Migration {
        owner: "RPT",
        version: 2,
        tables: &["rpt_denials", "rpt_lifecycle_ops"],
        sql: "CREATE TABLE rpt_denials(key TEXT PRIMARY KEY); CREATE TABLE rpt_lifecycle_ops(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL);",
    }
}
pub fn report_reassessment_migration() -> Migration {
    Migration {
        owner: "RPT",
        version: 3,
        tables: &["rpt_lifecycle_ops"],
        sql: "ALTER TABLE rpt_lifecycle_ops ADD COLUMN complete INTEGER NOT NULL DEFAULT 0;",
    }
}
fn error(c: &LifecycleCommand) -> DomainError {
    DomainError {
        code: ErrorCode::NotAuthorized,
        message_key: "report.lifecycle.unavailable".into(),
        retryable: true,
        trace_id: c.operation_id,
        field: None,
    }
}
fn dependencies(stored: &StoredReport) -> Vec<&EvidenceRef> {
    stored
        .bodies
        .values()
        .flat_map(|b| &b.dependencies)
        .chain(stored.bases.values().flat_map(|b| {
            b.facts
                .iter()
                .flat_map(|f| f.sources.iter().map(|s| &s.reference))
                .chain(b.remaining_sources.iter().map(|s| &s.reference))
        }))
        .collect()
}
impl ReportRepository {
    fn reassessment_ready(&self) -> bool {
        self.reader
            .query(|db| {
                db.query_map("SELECT complete FROM rpt_lifecycle_ops LIMIT 0", [], |r| {
                    r.get::<_, bool>(0)
                })
            })
            .is_ok()
    }
    pub(crate) fn identities(&self) -> Result<Vec<(EntityId, UseScope)>, ReportingError> {
        let rows = self
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT report_id,scope_json FROM rpt_documents ORDER BY report_id LIMIT 10001",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| ReportingError::Incomplete)?;
        if rows.len() > 10000 {
            return Err(ReportingError::Incomplete);
        }
        let mut ids = Vec::new();
        for (id, scope) in rows {
            ids.push((
                serde_json::from_value(serde_json::Value::String(id))
                    .map_err(|_| ReportingError::Invalid)?,
                serde_json::from_str(&scope).map_err(|_| ReportingError::Invalid)?,
            ));
        }
        ids.extend(
            self.temporary
                .lock()
                .map_err(|_| ReportingError::Incomplete)?
                .documents
                .iter()
                .map(|((run, id), _)| (*id, UseScope::RunOnly { run_id: *run })),
        );
        Ok(ids)
    }
    fn lifecycle_scope(&self, c: &LifecycleCommand) -> Result<AffectedEvidence, DomainError> {
        if c.scope.epochs.validate().is_err()
            || c.targets.len() > 10000
            || c.targets.is_empty()
            || self.lifecycle_gate.as_ref().is_some_and(|g| !g(c))
            || matches!(c.action, LifecycleAction::Reindex) && self.lifecycle_gate.is_none()
            || c.targets
                .iter()
                .any(|s| s.validate().is_err() || !c.scope.allowed_sources.contains(s))
        {
            return Err(error(c));
        }
        self.resolver
            .lifecycle_affected(&c.targets)
            .map_err(|_| error(c))
    }
    fn rebuild_remaining(
        &self,
        report: &mut ReportEditor,
        affected: &impl Fn(&EvidenceRef) -> bool,
    ) -> Result<(), ReportingError> {
        let mut remaining = BTreeMap::new();
        for source in report.stored.bases.values().flat_map(|b| {
            b.facts
                .iter()
                .flat_map(|f| &f.sources)
                .chain(&b.remaining_sources)
        }) {
            if affected(&source.reference) {
                continue;
            }
            let Ok(resolved) = self
                .resolver
                .resolve(&source.reference, &report.stored.use_scope)
            else {
                continue;
            };
            if resolved.current_revision != source.reference.source_revision {
                continue;
            }
            if let Some(text) = resolved.exact_text {
                remaining.insert(
                    serde_json::to_string(&source.reference).unwrap(),
                    (source.reference.clone(), text),
                );
            }
        }
        if report.stored.current.number >= MAX_WIRE_INTEGER
            || report.stored.available_basis.number >= MAX_WIRE_INTEGER
        {
            return Err(ReportingError::Invalid);
        }
        let at = TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        };
        let mut blocks=vec![ReportBlock::Paragraph {text:"相关来源发生变化；旧正文和底稿已撤回。以下仅列仍获准的独立原话，不沿用旧结论或核验状态。".into(),sources:vec![]}];
        let mut index = Vec::new();
        let mut refs = Vec::new();
        let mut remaining_sources = Vec::new();
        for (i, (_, (reference, text))) in remaining.into_iter().enumerate() {
            let id = format!("S{}", i + 1);
            blocks.push(ReportBlock::Paragraph {
                text: format!(
                    "剩余来源原话：{}；业务结论待重新核对。",
                    serde_json::to_string(&text).unwrap()
                ),
                sources: vec![id.clone()],
            });
            index.push(SourceLabel {
                id: id.clone(),
                label: "当前获准文字依据".into(),
            });
            remaining_sources.push(ReportSource {
                id,
                reference: reference.clone(),
                exact_text: Some(text),
                can_play_audio: false,
                can_view_image: false,
            });
            refs.push(reference);
        }
        let ast = ReportAst {
            schema_version: 1,
            title: "来源变更后的报告待核对".into(),
            blocks,
            source_index: index,
        };
        ast.validate()?;
        let basis_ref = RevisionRef {
            entity_id: report.stored.available_basis.entity_id,
            revision_id: RevisionId::new(),
            number: report.stored.available_basis.number + 1,
        };
        let sha = ast_hash(&ast)?;
        let basis = ReportBasisVersion {
            revision: basis_ref.clone(),
            sheet_sha256: sha.clone(),
            facts: vec![],
            remaining_sources,
            recheck_required: true,
            coverage: None,
            generated: GeneratedReport {
                ast: ast.clone(),
                claims: vec![],
                calculations: vec![],
                sheet_sha256: sha,
            },
            at: at.clone(),
        };
        let revision = RevisionRef {
            entity_id: report.stored.id,
            revision_id: RevisionId::new(),
            number: report.stored.current.number + 1,
        };
        let body = ReportBodyVersion {
            revision: revision.clone(),
            basis: basis_ref.clone(),
            ast,
            check_state: if refs.is_empty() {
                ReportCheckState::SourceWithdrawn
            } else {
                ReportCheckState::NeedsRecheck
            },
            edited_by_user: false,
            output_notice: true,
            use_scope: report.stored.use_scope.clone(),
            dependencies: refs,
            at,
        };
        // Purge every old body/basis, including manual edits and old facts.
        report.stored.bodies = BTreeMap::from([(revision.number, body)]);
        report.stored.bases = BTreeMap::from([(basis_ref.number, basis)]);
        report.stored.current = revision;
        report.stored.available_basis = basis_ref;
        Ok(())
    }

    /// Reassess managed report bodies and bases against ING's exact text expiry
    /// receipts. The supplied authority is checked again at each report commit.
    pub fn expire_text_if_due(
        &self,
        targets: &[(SourceRef, i64, &[DependentTextImpact])],
        epochs: Epochs,
        due: impl Fn() -> bool,
    ) -> Result<(), ReportingError> {
        if targets.is_empty()
            || targets.len() > 128
            || epochs.validate().is_err()
            || targets
                .iter()
                .map(|(_, _, items)| items.len())
                .sum::<usize>()
                > 10_000
        {
            return Err(ReportingError::Invalid);
        }
        let mut sources = HashSet::new();
        let mut revisions = HashMap::<_, Vec<_>>::new();
        for (source, deadline, items) in targets {
            if source.validate().is_err() || *deadline <= 0 || !sources.insert(source) {
                return Err(ReportingError::Invalid);
            }
            for item in *items {
                if item.source.validate().is_err()
                    || !(1..=MAX_WIRE_INTEGER).contains(&item.revision.number)
                    || (!item.excerpt && !item.transcript)
                {
                    return Err(ReportingError::Invalid);
                }
                revisions
                    .entry(item.revision.revision_id)
                    .or_default()
                    .push(item);
            }
        }
        let affected = |reference: &EvidenceRef| {
            (sources.contains(&reference.source)
                && matches!(reference.locator, EvidenceLocator::Text { .. }))
                || revisions
                    .get(&reference.source_revision.revision_id)
                    .is_some_and(|items| items.iter().any(|item| item.matches_reference(reference)))
        };
        let mut exact = targets.to_vec();
        exact.sort_by_cached_key(|(source, _, _)| source.idempotency_key());
        let input = report_input_hash(&exact)?;
        let _lock = self.serial.lock().map_err(|_| ReportingError::Incomplete)?;
        if !due() || !self.reassessment_ready() {
            return Err(ReportingError::Incomplete);
        }
        for (id, scope) in self.identities()? {
            let mut report = self.raw(id, &scope)?;
            if !dependencies(&report.stored).into_iter().any(&affected) {
                continue;
            }
            self.allowed(id, &scope, &epochs)?;
            if !due() {
                return Err(ReportingError::Incomplete);
            }
            let expected = report.stored.generation;
            self.rebuild_remaining(&mut report, &affected)?;
            self.persist_checked(
                JobId::new(),
                report_input_hash(&("text-expiry", &input, id, expected))?,
                expected,
                report,
                &epochs,
                true,
                &due,
            )?;
        }
        if !due() {
            return Err(ReportingError::Incomplete);
        }
        Ok(())
    }
}
fn receipt(c: &LifecycleCommand) -> LifecycleReceipt {
    LifecycleReceipt {
        module_id: "RPT".into(),
        operation_id: c.operation_id,
        applied_epochs: c.scope.epochs.clone(),
        remaining: 0,
        complete: true,
    }
}
impl LifecycleParticipant for ReportRepository {
    fn module_id(&self) -> &'static str {
        "RPT"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: true,
            invalidate: true,
            cleanup: true,
            export: true,
            reassess: self.lifecycle_gate.is_some() && self.reassessment_ready(),
            binary_only: true,
        }
    }
    fn inspect(&self, c: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        let affected = self.lifecycle_scope(c)?;
        let mut result = Vec::new();
        for (id, scope) in self.identities().map_err(|_| error(c))? {
            let report = self.raw(id, &scope).map_err(|_| error(c))?;
            if dependencies(&report.stored)
                .iter()
                .any(|e| affected.includes(e))
            {
                self.allowed(id, &scope, &c.scope.epochs)
                    .map_err(|_| error(c))?;
                result.push(LifecycleDependency {
                    object_id: id,
                    revision: Some(report.stored.current.clone()),
                    sources: dependencies(&report.stored)
                        .into_iter()
                        .map(|e| e.source.clone())
                        .collect(),
                    canonical_groups: vec![],
                });
            }
        }
        if self.lifecycle_gate.as_ref().is_some_and(|g| !g(c)) {
            return Err(error(c));
        }
        Ok(result)
    }
    fn apply(&self, c: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        let affected = self.lifecycle_scope(c)?;
        if !matches!(
            c.action,
            LifecycleAction::Delete | LifecycleAction::Exclude | LifecycleAction::Reindex
        ) {
            return Err(error(c));
        }
        if matches!(c.action, LifecycleAction::Reindex)
            && (!self.reassessment_ready() || c.artifacts != LifecycleArtifacts::AllArtifacts)
        {
            return Err(error(c));
        }
        if c.artifacts == LifecycleArtifacts::BinaryOnly {
            return Ok(LifecycleReceipt {
                module_id: "RPT".into(),
                operation_id: c.operation_id,
                applied_epochs: c.scope.epochs.clone(),
                remaining: 0,
                complete: true,
            });
        }
        let mut keys = c
            .targets
            .iter()
            .map(|s| format!("s:{}", s.idempotency_key()))
            .collect::<BTreeSet<_>>();
        keys.extend(affected.revision_ids().map(|r| format!("r:{r}")));
        if matches!(c.action, LifecycleAction::Reindex) {
            keys.clear();
        }
        let _lock = self.serial.lock().map_err(|_| error(c))?;
        let input = report_input_hash(c).map_err(|_| error(c))?;
        let journal = self.reassessment_ready();
        let prior = self
            .reader
            .query(|db| {
                db.query_map(
                    if journal {
                        "SELECT input_hash,complete FROM rpt_lifecycle_ops WHERE operation_id=?1"
                    } else {
                        "SELECT input_hash,0 FROM rpt_lifecycle_ops WHERE operation_id=?1"
                    },
                    [c.operation_id.to_string()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
                )
            })
            .map_err(|_| error(c))?;
        if let Some((hash, complete)) = prior.first() {
            if hash != &input {
                return Err(error(c));
            }
            if *complete {
                return Ok(receipt(c));
            }
        }
        let authority = || self.lifecycle_gate.as_ref().is_none_or(|g| g(c));
        self.writer
            .command(
                &CommandSpec {
                    idempotency_key: format!("rpt:lifecycle:{}", c.operation_id),
                    input_hash: input.clone(),
                    epochs: c.scope.epochs.clone(),
                    compare_and_swap: vec![],
                },
                || {
                    if authority() {
                        Ok(())
                    } else {
                        Err(memoweave_storage::StorageError::Rejected(
                            "report-lifecycle-authority".into(),
                        ))
                    }
                },
                |tx| {
                    for key in &keys {
                        tx.execute("INSERT OR IGNORE INTO rpt_denials VALUES(?1)", [key])?;
                    }
                    tx.execute(
                        "INSERT INTO rpt_lifecycle_ops(operation_id,input_hash) VALUES(?1,?2)",
                        [c.operation_id.to_string(), input.clone()],
                    )?;
                    tx.emit(
                        "report.source_denied",
                        serde_json::json!({"operation":c.operation_id}),
                    )?;
                    Ok(serde_json::json!(true))
                },
            )
            .map_err(|_| error(c))?;
        self.denied.write().map_err(|_| error(c))?.extend(keys);
        for (id, scope) in self.identities().map_err(|_| error(c))? {
            let mut report = self.raw(id, &scope).map_err(|_| error(c))?;
            if !dependencies(&report.stored)
                .iter()
                .any(|e| affected.includes(e))
            {
                continue;
            }
            self.allowed(id, &scope, &c.scope.epochs)
                .map_err(|_| error(c))?;
            let expected = report.stored.generation;
            self.rebuild_remaining(&mut report, &|reference| affected.includes(reference))
                .map_err(|_| error(c))?;
            self.persist_checked(
                JobId::new(),
                report_input_hash(&(c.operation_id, id, expected)).map_err(|_| error(c))?,
                expected,
                report,
                &c.scope.epochs,
                true,
                &authority,
            )
            .map_err(|_| error(c))?;
        }
        if journal {
            self.writer
                .command(
                    &CommandSpec {
                        idempotency_key: format!("rpt:lifecycle-complete:{}", c.operation_id),
                        input_hash: input,
                        epochs: c.scope.epochs.clone(),
                        compare_and_swap: vec![],
                    },
                    || {
                        if authority() {
                            Ok(())
                        } else {
                            Err(memoweave_storage::StorageError::Rejected(
                                "report-lifecycle-authority".into(),
                            ))
                        }
                    },
                    |tx| {
                        tx.execute(
                            "UPDATE rpt_lifecycle_ops SET complete=1 WHERE operation_id=?1",
                            [c.operation_id.to_string()],
                        )?;
                        Ok(serde_json::json!(true))
                    },
                )
                .map_err(|_| error(c))?;
        }
        if !authority() {
            return Err(error(c));
        }
        Ok(receipt(c))
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.lifecycle_scope(c)?;
        if !matches!(c.action, LifecycleAction::Export)
            || c.scope.epochs.validate().is_err()
            || c.targets.is_empty()
            || c.targets.len() > 10000
            || c.targets.iter().any(|s| s.validate().is_err())
            || limit == 0
            || limit > 128
            || after.is_some_and(|s| s.len() > 64)
            || c.targets
                .iter()
                .any(|s| !c.scope.allowed_sources.contains(s))
        {
            return Err(error(c));
        }
        let rows = self.reader.query(|db| db.query_map(
            "SELECT report_id,scope_json,revision_id,is_basis FROM (
                SELECT d.report_id,d.scope_json,json_extract(b.value,'$.revision.revision_id') AS revision_id,0 AS is_basis
                FROM rpt_documents d,json_each(d.body_json,'$.bodies') b
                UNION ALL
                SELECT d.report_id,d.scope_json,json_extract(d.body_json,'$.available_basis.revision_id'),1
                FROM rpt_documents d
                WHERE NOT EXISTS (
                    SELECT 1 FROM json_each(d.body_json,'$.bodies') b
                    WHERE json_extract(b.value,'$.basis.revision_id')=json_extract(d.body_json,'$.available_basis.revision_id')
                )
            ) WHERE revision_id>?1 ORDER BY revision_id LIMIT ?2",
            rusqlite::params![after.unwrap_or(""), limit],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?)),
        )).map_err(|_| error(c))?;
        let mut objects = Vec::new();
        let mut last = None;
        for (id, scope, revision, is_basis) in &rows {
            last = Some(revision.clone());
            let id: EntityId = serde_json::from_value(serde_json::Value::String(id.clone()))
                .map_err(|_| error(c))?;
            let scope: UseScope = serde_json::from_str(scope).map_err(|_| error(c))?;
            let report = self.raw(id, &scope).map_err(|_| error(c))?;
            let (revision, evidence, related, payload) = if *is_basis {
                let basis = report.available_basis();
                (
                    basis.revision.clone(),
                    basis_evidence(basis).collect::<Vec<_>>(),
                    vec![id],
                    serde_json::json!({"report": id, "available_basis": basis}),
                )
            } else {
                let body = report
                    .stored
                    .bodies
                    .values()
                    .find(|b| b.revision.revision_id.to_string() == *revision)
                    .ok_or_else(|| error(c))?;
                let basis = report
                    .stored
                    .bases
                    .get(&body.basis.number)
                    .filter(|b| b.revision == body.basis)
                    .ok_or_else(|| error(c))?;
                let evidence = body
                    .dependencies
                    .iter()
                    .chain(basis_evidence(basis))
                    .collect();
                (
                    body.revision.clone(),
                    evidence,
                    vec![],
                    serde_json::json!({"body": body, "basis": basis,
                        "disk_versions": report.stored.disk.iter().filter(|d| d.body_revision == body.revision).collect::<Vec<_>>() }),
                )
            };
            if !evidence.iter().any(|ref_| c.targets.contains(&ref_.source)) {
                continue;
            }
            self.allowed(id, &scope, &c.scope.epochs)
                .map_err(|_| error(c))?;
            self.validate_sources(&report).map_err(|_| error(c))?;
            if evidence.iter().any(|e| !c.targets.contains(&e.source)) {
                return Err(error(c));
            }
            let sources = evidence
                .iter()
                .map(|e| (e.source.idempotency_key(), e.source.clone()))
                .collect::<BTreeMap<_, _>>()
                .into_values()
                .collect();
            objects.push(PortableObject {
                module_id: "RPT".into(),
                kind: PortableKind::Report,
                revision,
                sources,
                related_entities: related,
                body: payload,
            });
        }
        if self.lifecycle_gate.as_ref().is_some_and(|g| !g(c)) {
            return Err(error(c));
        }
        Ok(PortablePage {
            objects,
            next: if rows.len() == limit as usize {
                last
            } else {
                None
            },
        })
    }
}
