use super::*;
use memoweave_domain::ports::*;
use std::collections::BTreeSet;

pub fn lifecycle_migration() -> Migration {
    Migration {
        owner: "ING",
        version: 4,
        tables: &[
            "ing_lifecycle_dependencies",
            "ing_lifecycle_ops",
            "ing_lifecycle_blobs",
        ],
        sql: include_str!("../migrations/004_lifecycle.sql"),
    }
}
impl SourceStore {
    pub(super) fn affected_evidence(
        &self,
        targets: &[SourceRef],
    ) -> Result<AffectedEvidence, IngestionError> {
        if !self.lifecycle_enabled
            || targets.len() > 10000
            || targets.iter().any(|s| s.validate().is_err())
        {
            return Err(IngestionError::Invalid);
        }
        let keys = targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let rows=self.reader.query(|c|c.query_map("WITH RECURSIVE affected(id) AS (SELECT owner_revision FROM ing_lifecycle_dependencies WHERE parent_source_key IN (SELECT value FROM json_each(?1)) UNION SELECT d.owner_revision FROM ing_lifecycle_dependencies d JOIN affected a ON d.parent_revision=a.id) SELECT id FROM affected",[serde_json::to_string(&keys).unwrap()],|r|r.get::<_,String>(0))).map_err(persist)?;
        let mut revisions = BTreeSet::new();
        for id in rows {
            revisions.insert(serde_json::from_value(Value::String(id)).map_err(persist)?);
        }
        Ok(AffectedEvidence {
            source_keys: keys,
            revisions,
        })
    }
    fn cleanup_lifecycle(&self, request: &LifecycleCommand) -> Result<u64, IngestionError> {
        self.cleanup_lifecycle_checked(request, &|_| true)
    }
    pub(super) fn cleanup_lifecycle_checked(
        &self,
        request: &LifecycleCommand,
        gate: &dyn Fn(&LifecycleCommand) -> bool,
    ) -> Result<u64, IngestionError> {
        if !self.lifecycle_enabled
            || !gate(request)
            || request.targets.len() > 10000
            || request.scope.epochs.validate().is_err()
            || request
                .targets
                .iter()
                .any(|s| !request.scope.allowed_sources.contains(s))
        {
            return Err(IngestionError::Invalid);
        }
        let _lock = self.writes.lock().map_err(persist)?;
        let affected = self.affected_evidence(&request.targets)?;
        let all = request.artifacts == LifecycleArtifacts::AllArtifacts;
        let exclude = matches!(request.action, LifecycleAction::Exclude);
        let command = serde_json::to_vec(request).map_err(persist)?;
        let input_hash = format!("{:x}", Sha256::digest(command));
        let spec = CommandSpec {
            idempotency_key: format!("ing:lifecycle-prepare:{}", request.operation_id),
            input_hash: input_hash.clone(),
            epochs: request.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.writer.command(&spec,||if gate(request){Ok(())}else{Err(StorageError::Rejected("source_lifecycle_revoked".into()))},|tx|{
            tx.execute("INSERT INTO ing_lifecycle_ops VALUES(?1,?2)",[request.operation_id.to_string(),input_hash.clone()])?;
            for source in &request.targets {
                let rows=tx.query_map("SELECT current_json,blob_json FROM ing_sources WHERE source_key=?1",[source.idempotency_key()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?)))?;
                let Some((raw,blob))=rows.first() else {continue;};
                let mut current:SourceRecord=serde_json::from_str(raw).map_err(|_|StorageError::Rejected("source-lifecycle-metadata".into()))?;
                if all {current.lifecycle=if exclude {SourceLifecycle::Excluded}else{SourceLifecycle::Deleted};}
                if exclude&&!all {
                    current.availability.raw=Availability::Unavailable {reason:UnavailableReason::Excluded};
                    if matches!(current.kind,SourceKind::Screen|SourceKind::ImportedImage){current.availability.image=current.availability.raw.clone();}
                }
                if !exclude {
                    let unavailable=Availability::Unavailable {reason:UnavailableReason::Deleted};
                    current.availability.raw=unavailable.clone();
                    if matches!(current.kind,SourceKind::Screen|SourceKind::ImportedImage) {current.availability.image=unavailable.clone();}
                    if all {
                        current.display_name="deleted".into();current.resource.id="deleted".into();current.provenance=None;
                        let batch_tables:i64=tx.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='ing_import_batch_items'",[],|r|r.get(0))?;
                        if batch_tables==1{tx.execute("UPDATE ing_import_batch_items SET metadata_json=NULL,result_json=NULL,state='removed' WHERE source_key=?1",[source.idempotency_key()])?;}
                        let version_tables:i64=tx.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name='ing_document_version_inputs'",[],|r|r.get(0))?;
                        if version_tables==1{tx.execute("DELETE FROM ing_document_version_names WHERE source_key=?1",[source.idempotency_key()])?;tx.execute("DELETE FROM ing_document_version_inputs WHERE source_key=?1",[source.idempotency_key()])?;}
                        current.availability.transcript=unavailable.clone();current.availability.excerpt=unavailable;
                        tx.execute("DELETE FROM ing_revisions WHERE source_id=?1",[current.revision.entity_id.to_string()])?;
                    }
                    if let Some(blob)=blob {
                        let receipt:BlobReceipt=serde_json::from_str(blob).map_err(|_|StorageError::Rejected("source-lifecycle-blob".into()))?;
                        tx.execute("INSERT OR IGNORE INTO ing_lifecycle_blobs VALUES(?1,?2,?3,?4,0)",[request.operation_id.to_string(),receipt.metadata.blob_id.to_string(),source.idempotency_key(),blob.clone()])?;
                    }
                }
                tx.execute("UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",[serde_json::to_string(&current).unwrap(),source.idempotency_key()])?;
            }
            if all&&!exclude {
                for revision in &affected.revisions {
                    let rows=tx.query_map("SELECT source_id,view_json FROM ing_revisions WHERE revision_id=?1",[revision.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?;
                    for (source_id,raw) in rows {
                        let mut view:RepresentationView=serde_json::from_str(&raw).map_err(|_|StorageError::Rejected("source-lifecycle-view".into()))?;
                        view.units.clear();view.extensions.clear();view.gaps=vec![ParseGap {unit:None,audio_range:None,reason:UnavailableReason::Deleted}];
                        tx.execute("UPDATE ing_revisions SET view_json=?1 WHERE revision_id=?2",[serde_json::to_string(&view).unwrap(),revision.to_string()])?;
                        let current=tx.query_map("SELECT current_json FROM ing_sources WHERE source_id=?1",[source_id],|r|r.get::<_,String>(0))?;
                        for raw in current {
                            let mut record:SourceRecord=serde_json::from_str(&raw).map_err(|_|StorageError::Rejected("source-lifecycle-current".into()))?;
                            if record.revision.revision_id==*revision {
                                record.availability.transcript=Availability::Unavailable {reason:UnavailableReason::Deleted};record.availability.excerpt=record.availability.transcript.clone();
                                tx.execute("UPDATE ing_sources SET current_json=?1 WHERE source_key=?2",[serde_json::to_string(&record).unwrap(),record.source.idempotency_key()])?;
                            }
                        }
                    }
                }
            }
            tx.emit("source.lifecycle.metadata-purged",json!({"operation_id":request.operation_id,"targets":request.targets.len()}))?;Ok(json!(true))
        }).map_err(persist)?;
        if exclude {
            return Ok(0);
        }
        let blobs=self.reader.query(|c|c.query_map("SELECT blob_id,source_key,receipt_json FROM ing_lifecycle_blobs WHERE operation_id=?1 AND removed=0",[request.operation_id.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))).map_err(persist)?;
        for (id, key, body) in blobs {
            if !gate(request) {
                return Err(IngestionError::Unavailable(
                    UnavailableReason::PermissionDenied,
                ));
            }
            let receipt: BlobReceipt = decode(&body)?;
            if self.blobs.remove(&receipt).is_err() {
                continue;
            }
            let finish = CommandSpec {
                idempotency_key: format!("ing:lifecycle-blob:{}:{id}", request.operation_id),
                input_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
                epochs: request.scope.epochs.clone(),
                compare_and_swap: vec![],
            };
            self.writer.command(&finish,||if gate(request){Ok(())}else{Err(StorageError::Rejected("source_lifecycle_revoked".into()))},|tx|{
                tx.execute("UPDATE ing_lifecycle_blobs SET removed=1 WHERE operation_id=?1 AND blob_id=?2",[request.operation_id.to_string(),id])?;
                tx.execute("UPDATE ing_sources SET blob_json=NULL WHERE source_key=?1",[key])?;
                tx.emit("source.lifecycle.blob-removed",json!({"operation_id":request.operation_id}))?;Ok(json!(true))
            }).map_err(persist)?;
        }
        self.reader
            .query(|c| {
                c.query_row(
                    "SELECT count(*) FROM ing_lifecycle_blobs WHERE operation_id=?1 AND removed=0",
                    [request.operation_id.to_string()],
                    |r| r.get::<_, i64>(0),
                )
            })
            .map(|n| n as u64)
            .map_err(persist)
    }
}
impl LifecycleParticipant for SourceStore {
    fn module_id(&self) -> &'static str {
        "ING"
    }
    fn capabilities(&self) -> LifecycleCapabilities {
        LifecycleCapabilities {
            contract_version: 2,
            dependencies: self.lifecycle_enabled,
            invalidate: self.lifecycle_enabled,
            cleanup: self.lifecycle_enabled,
            binary_only: self.lifecycle_enabled,
            export: true,
            reassess: false,
        }
    }
    fn export(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        let error = || DomainError {
            code: ErrorCode::NotAuthorized,
            message_key: "ing.portable.scope".into(),
            retryable: false,
            trace_id: c.operation_id,
            field: None,
        };
        if !matches!(c.action, LifecycleAction::Export)
            || limit == 0
            || limit > 128
            || c.scope.epochs.validate().is_err()
            || c.targets
                .iter()
                .any(|s| !c.scope.allowed_sources.contains(s))
        {
            return Err(error());
        }
        let cursor = after.unwrap_or("");
        if cursor.len() > 64 {
            return Err(error());
        }
        let keys = c
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<Vec<_>>();
        let rows=self.reader.query(|db|db.query_map("SELECT r.record_json,r.view_json FROM ing_revisions r JOIN ing_sources s ON s.source_id=r.source_id WHERE s.source_key IN (SELECT value FROM json_each(?1)) AND r.revision_id>?2 ORDER BY r.revision_id LIMIT ?3",rusqlite::params![serde_json::to_string(&keys).unwrap(),cursor,limit],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(|_|error())?;
        let mut objects = Vec::new();
        let mut last = None;
        for (record, view) in &rows {
            let record: SourceRecord = serde_json::from_str(record).map_err(|_| error())?;
            last = Some(record.revision.revision_id.to_string());
            let current = self
                .current(&record.source, &record.use_scope)
                .map_err(|_| error())?;
            if matches!(record.use_scope, UseScope::RunOnly { .. }) {
                return Err(error());
            }
            let mut historical = record;
            historical.availability = current.availability;
            let mut view: RepresentationView = serde_json::from_str(view).map_err(|_| error())?;
            view.units.retain(|u| {
                !matches!(
                    if matches!(u.unit, DocumentUnit::TranscriptSegment { .. }) {
                        &historical.availability.transcript
                    } else {
                        &historical.availability.excerpt
                    },
                    Availability::Unavailable { .. }
                )
            });
            view.extensions.retain(|e| {
                !matches!(
                    match e.artifact {
                        TextArtifact::Transcript => &historical.availability.transcript,
                        TextArtifact::Excerpt => &historical.availability.excerpt,
                    },
                    Availability::Unavailable { .. }
                )
            });
            self.check_dependencies(&view, &historical.use_scope, None)
                .map_err(|_| error())?;
            let mut sources = vec![historical.source.clone()];
            for dependency in view.extensions.iter().flat_map(|e| &e.dependencies) {
                if !c.targets.contains(&dependency.source) {
                    return Err(error());
                }
                if !sources.contains(&dependency.source) {
                    sources.push(dependency.source.clone());
                }
            }
            objects.push(PortableObject {
                module_id: "ING".into(),
                kind: PortableKind::Source,
                revision: historical.revision.clone(),
                sources,
                related_entities: vec![],
                body: serde_json::json!({"record":historical,"representation":view}),
            });
        }
        for object in &objects {
            let record: SourceRecord =
                serde_json::from_value(object.body["record"].clone()).map_err(|_| error())?;
            self.current(&record.source, &record.use_scope)
                .map_err(|_| error())?;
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
    fn inspect(&self, request: &LifecycleCommand) -> Result<Vec<LifecycleDependency>, DomainError> {
        let affected = self
            .affected_evidence(&request.targets)
            .map_err(|_| DomainError {
                code: ErrorCode::Unsupported,
                message_key: "ing.lifecycle.dependencies".into(),
                retryable: false,
                trace_id: request.operation_id,
                field: None,
            })?;
        let ids = affected
            .revisions
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let rows=self.reader.query(|c|c.query_map("SELECT record_json FROM ing_revisions WHERE revision_id IN (SELECT value FROM json_each(?1)) OR source_id IN (SELECT source_id FROM ing_sources WHERE source_key IN (SELECT value FROM json_each(?2)))",[serde_json::to_string(&ids).unwrap(),serde_json::to_string(&affected.source_keys).unwrap()],|r|r.get::<_,String>(0))).map_err(|_|DomainError {code:ErrorCode::Internal,message_key:"ing.lifecycle.inspect".into(),retryable:true,trace_id:request.operation_id,field:None})?;
        rows.into_iter()
            .map(|r| {
                let record: SourceRecord = serde_json::from_str(&r).map_err(|_| DomainError {
                    code: ErrorCode::Internal,
                    message_key: "ing.lifecycle.metadata".into(),
                    retryable: false,
                    trace_id: request.operation_id,
                    field: None,
                })?;
                Ok(LifecycleDependency {
                    object_id: record.revision.entity_id,
                    revision: Some(record.revision),
                    sources: vec![record.source],
                    canonical_groups: vec![],
                })
            })
            .collect()
    }
    fn apply(&self, request: &LifecycleCommand) -> Result<LifecycleReceipt, DomainError> {
        if !matches!(
            request.action,
            LifecycleAction::Delete | LifecycleAction::Exclude
        ) {
            return Err(DomainError {
                code: ErrorCode::Unsupported,
                message_key: "ing.lifecycle.action".into(),
                retryable: false,
                trace_id: request.operation_id,
                field: None,
            });
        }
        let remaining = self.cleanup_lifecycle(request).map_err(|_| DomainError {
            code: ErrorCode::Internal,
            message_key: "ing.lifecycle.cleanup".into(),
            retryable: true,
            trace_id: request.operation_id,
            field: None,
        })?;
        Ok(LifecycleReceipt {
            module_id: "ING".into(),
            operation_id: request.operation_id,
            applied_epochs: request.scope.epochs.clone(),
            remaining,
            complete: remaining == 0,
        })
    }
}
