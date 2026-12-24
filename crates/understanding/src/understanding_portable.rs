use super::*;
use memoweave_ingestion::EvidenceResolver;
use memoweave_policy::UseScope;
use serde_json::json;
pub(crate) fn digest(value: &impl Serialize) -> Result<String, serde_json::Error> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

pub(crate) fn existing_revision(
    reader: &ReadView,
    draft: &PortableDraft,
) -> Result<Option<RevisionRef>, UnderstandingError> {
    let invalid = |_| UnderstandingError::Persistence;
    let mut draft = draft.clone();
    draft.related.sort();
    draft.related.dedup();
    let kind = serde_json::to_string(&draft.kind).map_err(invalid)?;
    let hash = digest(&draft).map_err(invalid)?;
    let rows = reader.query(|db| db.query_map("SELECT number,revision_id FROM und_portable_revisions WHERE entity_id=?1 AND kind=?2 AND body_hash=?3",rusqlite::params![draft.id.to_string(),kind,hash], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))))
        .map_err(|_| UnderstandingError::Persistence)?;
    let Some((number, id)) = rows.first() else {
        return Ok(None);
    };
    if *number <= 0 || *number as u64 > MAX_WIRE_INTEGER {
        return Err(UnderstandingError::Invalid);
    }
    Ok(Some(RevisionRef {
        entity_id: draft.id,
        revision_id: serde_json::from_value(json!(id)).map_err(invalid)?,
        number: *number as u64,
    }))
}
impl UnderstandingLifecycle {
    /// Root calls this before capturing the portable manifest's memory_seq.
    /// export() itself remains read-only and never invents revisions.
    pub fn prepare_export(&self, c: &LifecycleCommand) -> Result<usize, DomainError> {
        self.check(c)?;
        if !matches!(c.action, LifecycleAction::Export) {
            return Err(error(c));
        }
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let drafts = self.drafts(c)?;
        let fingerprint = digest(&drafts).map_err(|_| error(c))?;
        for d in &drafts {
            self.projection_revision(c, d)?;
        }
        if digest(&self.drafts(c)?).map_err(|_| error(c))? != fingerprint {
            return Err(error(c));
        }
        self.check(c)?;
        Ok(drafts.len())
    }
    fn drafts(&self, c: &LifecycleCommand) -> Result<Vec<PortableDraft>, DomainError> {
        let mut drafts = self.episodes.portable_drafts(c).map_err(|_| error(c))?;
        drafts.extend(self.outcomes.portable_drafts(c).map_err(|_| error(c))?);
        if drafts.len() > 20000 {
            return Err(error(c));
        }
        drafts.retain(|d| {
            !d.dependencies.is_empty()
                && d.dependencies.iter().all(|e| {
                    c.targets.contains(&e.source) && c.scope.allowed_sources.contains(&e.source)
                })
        });
        for d in &mut drafts {
            if d.dependencies.len() > 10000
                || serde_json::to_vec(&d.body).map_err(|_| error(c))?.len() > 4 * 1024 * 1024
            {
                return Err(error(c));
            }
            d.related.sort();
            d.related.dedup();
        }
        drafts.sort_by_key(|d| format!("{:?}:{}", d.kind, d.id));
        Ok(drafts)
    }
    fn draft_live(&self, c: &LifecycleCommand, d: &PortableDraft) -> bool {
        self.check(c).is_ok()
            && references_allowed(
                &self.episodes.reader,
                &d.dependencies.iter().collect::<Vec<_>>(),
            )
            && d.dependencies.iter().all(|e| {
                self.episodes
                    .sources
                    .resolve(e, &UseScope::LongTerm)
                    .is_ok_and(|v| v.current_revision == e.source_revision)
            })
    }
    fn projection_revision(
        &self,
        c: &LifecycleCommand,
        d: &PortableDraft,
    ) -> Result<RevisionRef, DomainError> {
        if !self.draft_live(c, d) {
            return Err(error(c));
        }
        let body_hash = digest(d).map_err(|_| error(c))?;
        let kind = serde_json::to_string(&d.kind).map_err(|_| error(c))?;
        let spec = CommandSpec {
            idempotency_key: format!("und:portable:{}:{}:{}", c.operation_id, d.id, body_hash),
            input_hash: body_hash.clone(),
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        let receipt = self.episodes.writer.command(&spec, || if self.draft_live(c,d) { Ok(()) } else { Err(StorageError::Rejected("understanding_portable_revoked".into())) }, |tx| {
            let old = tx.query_map("SELECT number,revision_id FROM und_portable_revisions WHERE entity_id=?1 AND kind=?2 AND body_hash=?3", rusqlite::params![d.id.to_string(),kind,body_hash], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?)))?;
            let revision = if let Some((number, id)) = old.first() {
                if *number <= 0 || *number as u64 > MAX_WIRE_INTEGER { return Err(StorageError::Conflict); }
                RevisionRef { entity_id:d.id, revision_id:serde_json::from_value(json!(id)).map_err(|_|StorageError::Conflict)?, number:*number as u64 }
            } else {
                let number = tx.query_row("SELECT COALESCE(MAX(number),0)+1 FROM und_portable_revisions WHERE entity_id=?1 AND kind=?2", [d.id.to_string(),kind.clone()], |r|r.get::<_,i64>(0))?;
                if number <= 0 || number as u64 > MAX_WIRE_INTEGER { return Err(StorageError::Conflict); }
                let revision = RevisionRef { entity_id:d.id, revision_id:RevisionId::new(), number:number as u64 };
                tx.execute("INSERT INTO und_portable_revisions VALUES(?1,?2,?3,?4,?5,?6)", rusqlite::params![d.id.to_string(),kind,number,revision.revision_id.to_string(),body_hash,serde_json::to_string(&d.dependencies).map_err(|_|StorageError::Conflict)?])?;
                revision
            };
            Ok(json!(revision))
        }).map_err(|_| error(c))?;
        serde_json::from_value(receipt.result).map_err(|_| error(c))
    }
    fn existing_projection_revision(
        &self,
        c: &LifecycleCommand,
        d: &PortableDraft,
    ) -> Result<RevisionRef, DomainError> {
        if !self.draft_live(c, d) {
            return Err(error(c));
        }
        existing_revision(&self.episodes.reader, d)
            .map_err(|_| error(c))?
            .ok_or_else(|| error(c))
    }
    pub(super) fn export_page(
        &self,
        c: &LifecycleCommand,
        after: Option<&str>,
        limit: u32,
    ) -> Result<PortablePage, DomainError> {
        self.check(c)?;
        if !matches!(c.action, LifecycleAction::Export) || !(1..=128).contains(&limit) {
            return Err(error(c));
        }
        let _serial = self.serial.lock().map_err(|_| error(c))?;
        let drafts = self.drafts(c)?;
        let fingerprint = digest(&drafts).map_err(|_| error(c))?;
        let offset = match after {
            None => 0,
            Some(cursor) => {
                if cursor.len() > 128 {
                    return Err(error(c));
                }
                let (hash, index) = cursor.split_once(':').ok_or_else(|| error(c))?;
                if hash != fingerprint {
                    return Err(error(c));
                }
                let n = index.parse::<usize>().map_err(|_| error(c))?;
                if n == 0 || n >= drafts.len() || index != n.to_string() {
                    return Err(error(c));
                }
                n
            }
        };
        let end = (offset + limit as usize).min(drafts.len());
        let mut objects = Vec::new();
        for d in &drafts[offset..end] {
            let revision = self.existing_projection_revision(c, d)?;
            let sources = d
                .dependencies
                .iter()
                .map(|e| (e.source.idempotency_key(), e.source.clone()))
                .collect::<std::collections::BTreeMap<_, _>>();
            objects.push(PortableObject {
                module_id: "UND".into(),
                kind: d.kind.clone(),
                revision,
                sources: sources.into_values().collect(),
                related_entities: d.related.clone(),
                body: d.body.clone(),
            });
        }
        if digest(&self.drafts(c)?).map_err(|_| error(c))? != fingerprint
            || drafts[offset..end].iter().any(|d| !self.draft_live(c, d))
        {
            return Err(error(c));
        }
        self.check(c)?;
        Ok(PortablePage {
            objects,
            next: (end < drafts.len()).then(|| format!("{fingerprint}:{end}")),
        })
    }
    pub(super) fn clean_portable(&self, c: &LifecycleCommand) -> Result<(), DomainError> {
        let affected = self
            .episodes
            .sources
            .lifecycle_affected(&c.targets)
            .map_err(|_| error(c))?;
        let spec = CommandSpec {
            idempotency_key: format!("und:portable:clean:{}", c.operation_id),
            input_hash: digest(c).map_err(|_| error(c))?,
            epochs: c.scope.epochs.clone(),
            compare_and_swap: vec![],
        };
        self.clean_portable_matching(
            &spec,
            &|e| c.targets.contains(&e.source) || affected.includes(e),
            &|| self.check(c).is_ok(),
        )
        .map_err(|_| error(c))
    }

    pub(super) fn clean_portable_matching(
        &self,
        spec: &CommandSpec,
        affected: &dyn Fn(&EvidenceRef) -> bool,
        live: &dyn Fn() -> bool,
    ) -> Result<(), crate::UnderstandingError> {
        use crate::UnderstandingError;
        let rows = self
            .episodes
            .reader
            .query(|db| {
                db.query_map(
                    "SELECT revision_id,dependencies_json FROM und_portable_revisions LIMIT 100001",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
            })
            .map_err(|_| UnderstandingError::Persistence)?;
        if rows.len() > 100000 {
            return Err(UnderstandingError::Unavailable);
        }
        let mut removed = Vec::new();
        for (id, raw) in rows {
            let refs: Vec<EvidenceRef> =
                serde_json::from_str(&raw).map_err(|_| UnderstandingError::Persistence)?;
            if refs.iter().any(affected) {
                removed.push(id);
            }
        }
        if removed.is_empty() {
            return Ok(());
        }
        self.episodes
            .writer
            .command(
                spec,
                || {
                    if live() {
                        Ok(())
                    } else {
                        Err(StorageError::Rejected(
                            "understanding_portable_revoked".into(),
                        ))
                    }
                },
                |tx| {
                    for id in &removed {
                        tx.execute(
                            "DELETE FROM und_portable_revisions WHERE revision_id=?1",
                            [id],
                        )?;
                    }
                    Ok(json!(true))
                },
            )
            .map_err(|_| UnderstandingError::Persistence)?;
        Ok(())
    }
}
