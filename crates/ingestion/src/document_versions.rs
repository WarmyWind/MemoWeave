//! ING-owned derivative index. Callers supply source IDs, never fingerprints.
use super::*;
use crate::document_version_rules::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub fn migration() -> Migration {
    Migration {
        owner: "ING",
        version: 7,
        tables: &["ing_document_version_inputs", "ing_document_version_names"],
        sql: "CREATE TABLE ing_document_version_inputs(source_key TEXT PRIMARY KEY,revision_id TEXT NOT NULL,byte_sha256 TEXT NOT NULL,readable_sha256 TEXT NOT NULL,body_json TEXT NOT NULL); CREATE INDEX ing_document_version_bytes ON ing_document_version_inputs(byte_sha256); CREATE INDEX ing_document_version_text ON ing_document_version_inputs(readable_sha256); CREATE TABLE ing_document_version_names(source_key TEXT NOT NULL REFERENCES ing_document_version_inputs(source_key) ON DELETE CASCADE,stem TEXT NOT NULL,PRIMARY KEY(source_key,stem)); CREATE INDEX ing_document_version_stems ON ing_document_version_names(stem,source_key);",
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionSnapshot {
    pub algorithm: String,
    pub revision_sha256: String,
    #[schemars(length(max = 64))]
    pub members: Vec<VersionMember>,
    #[schemars(length(max = 200))]
    pub relations: Vec<VersionRelation>,
    #[schemars(length(max = 16))]
    pub unindexed_sources: Vec<SourceRef>,
    pub complete: bool,
}
impl SourceStore {
    fn version_readable(&self, record: &SourceRecord) -> Result<(), IngestionError> {
        self.allowed(record, &UseScope::LongTerm, Stage::QueryDisplay)?;
        if record.kind != SourceKind::ImportedDocument {
            return Err(IngestionError::Unavailable(UnavailableReason::Unsupported));
        }
        if !(self.text_retention_gate)(record) {
            return Err(IngestionError::Unavailable(UnavailableReason::Expired));
        }
        if let Availability::Unavailable { reason } = &record.availability.excerpt {
            return Err(IngestionError::Unavailable(reason.clone()));
        }
        Ok(())
    }
    fn version_input(&self, source: &SourceRef) -> Result<Option<VersionInput>, IngestionError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT body_json FROM ing_document_version_inputs WHERE source_key=?1",
                    [source.idempotency_key()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persist)?;
        let Some(raw) = rows.first() else {
            return Ok(None);
        };
        let input: VersionInput = decode(raw)?;
        if input.member.source != *source {
            return Err(IngestionError::Invalid);
        }
        if input.fingerprint.algorithm != RULE {
            return Ok(None);
        }
        let current = self.current(source, &UseScope::LongTerm)?;
        self.version_readable(&current)?;
        if current.revision != input.member.revision
            || current.content_sha256 != input.member.byte_sha256
        {
            return Ok(None);
        }
        Ok(Some(input))
    }
    /// Actual current parsed data + native batch metadata are the only inputs.
    /// A source with no batch metadata has an unknown filesystem mtime.
    pub fn register_document_version(
        &self,
        source: &SourceRef,
        expected: &RevisionRef,
        epochs: &Epochs,
        live: impl Fn() -> bool,
    ) -> Result<bool, IngestionError> {
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let current = self.current(source, &UseScope::LongTerm)?;
        self.version_readable(&current)?;
        self.allowed(&current, &UseScope::LongTerm, Stage::Persist)?;
        if current.revision != *expected {
            return Err(IngestionError::Conflict);
        }
        if self.version_input(source)?.is_some() {
            return Ok(false);
        }
        let view = self.view(source, &UseScope::LongTerm)?;
        if view.revision != *expected || view.units.is_empty() {
            return Err(IngestionError::Unavailable(UnavailableReason::Pending));
        }
        let meta=self.reader.query(|c|c.query_map("SELECT metadata_json FROM ing_import_batch_items WHERE source_key=?1 AND metadata_json IS NOT NULL",[source.idempotency_key()],|r|r.get::<_,String>(0))).map_err(persist)?;
        let metadata = meta
            .first()
            .map(|raw| decode::<crate::import_selection::BatchFileSelection>(raw))
            .transpose()?;
        if metadata
            .as_ref()
            .is_some_and(|m| m.sha256 != current.content_sha256 || m.name != current.display_name)
        {
            return Err(IngestionError::Conflict);
        }
        let identity = filename_identity(&current.display_name).ok_or(IngestionError::Invalid)?;
        let mut text = String::new();
        let mut complete = view.gaps.is_empty();
        for unit in &view.units {
            let remaining = (128usize << 10).saturating_sub(text.len());
            let mut end = unit.text.len().min(remaining.saturating_sub(1));
            while !unit.text.is_char_boundary(end) {
                end -= 1;
            }
            text.push_str(&unit.text[..end]);
            text.push('\n');
            if end < unit.text.len() {
                complete = false;
                break;
            }
        }
        if text.trim().is_empty() {
            return Err(IngestionError::Unavailable(UnavailableReason::Pending));
        }
        let fp = fingerprint(&text, complete);
        let member = VersionMember {
            source: source.clone(),
            revision: expected.clone(),
            name: current.display_name.clone(),
            byte_sha256: current.content_sha256.clone(),
            modified_at: metadata.and_then(|m| m.modified_at),
            filename_version: identity.marker.clone(),
            embedded_history: HistoryAvailability::Unknown,
            text_complete: fp.complete,
        };
        let input = VersionInput {
            member,
            identity,
            fingerprint: fp,
        };
        let body = serde_json::to_string(&input).map_err(persist)?;
        let spec = CommandSpec {
            idempotency_key: format!(
                "ing:version:{}:{}:{RULE}",
                source.idempotency_key(),
                expected.revision_id
            ),
            input_hash: format!("{:x}", Sha256::digest(body.as_bytes())),
            epochs: epochs.clone(),
            compare_and_swap: vec![],
        };
        let _edit = self.writes.lock().map_err(persist)?;
        self.writer.command(&spec,||{
            if !live(){return Err(StorageError::Rejected("version_revoked".into()));}
            let now=self.current(source,&UseScope::LongTerm).map_err(|_|StorageError::Rejected("version_unavailable".into()))?;
            self.version_readable(&now).map_err(|_|StorageError::Rejected("version_text_unavailable".into()))?;
            self.allowed(&now,&UseScope::LongTerm,Stage::Persist).map_err(|_|StorageError::Rejected("version_persist_denied".into()))?;
            if now.revision!=*expected{return Err(StorageError::Conflict);}Ok(())
        },|tx|{
            tx.execute("INSERT INTO ing_document_version_inputs VALUES(?1,?2,?3,?4,?5) ON CONFLICT(source_key) DO UPDATE SET revision_id=excluded.revision_id,byte_sha256=excluded.byte_sha256,readable_sha256=excluded.readable_sha256,body_json=excluded.body_json",[source.idempotency_key(),expected.revision_id.to_string(),input.member.byte_sha256.clone(),input.fingerprint.text_sha256.clone(),body])?;
            tx.execute("DELETE FROM ing_document_version_names WHERE source_key=?1",[source.idempotency_key()])?;
            tx.execute("INSERT INTO ing_document_version_names VALUES(?1,?2)",[source.idempotency_key(),input.identity.stem.clone()])?;
            Ok(json!(true))
        }).map_err(persist)?;
        Ok(true)
    }
    /// At most 16 seeds, 64 authorized members and 200 evidence edges.
    pub fn document_versions(
        &self,
        seeds: &[SourceRef],
        live: impl Fn() -> bool,
    ) -> Result<VersionSnapshot, IngestionError> {
        if seeds.len() > 16
            || seeds.iter().any(|s| s.validate().is_err())
            || seeds
                .iter()
                .map(SourceRef::idempotency_key)
                .collect::<BTreeSet<_>>()
                .len()
                != seeds.len()
        {
            return Err(IngestionError::Invalid);
        }
        let mut members = BTreeMap::new();
        let mut stems = BTreeSet::new();
        let mut unindexed = vec![];
        let mut seed_keys = BTreeSet::new();
        for source in seeds {
            if !live() {
                return Err(IngestionError::Unavailable(
                    UnavailableReason::PermissionDenied,
                ));
            }
            let current = self.current(source, &UseScope::LongTerm)?;
            self.version_readable(&current)?;
            seed_keys.insert(source.idempotency_key());
            if let Some(input) = self.version_input(source)? {
                stems.insert(input.identity.stem.clone());
                members.insert(source.idempotency_key(), input);
            } else {
                unindexed.push(source.clone());
            }
        }
        let byte_hashes: Vec<_> = members
            .values()
            .map(|v| v.member.byte_sha256.clone())
            .collect();
        let text_hashes: Vec<_> = members
            .values()
            .map(|v| v.fingerprint.text_sha256.clone())
            .collect();
        let rows=self.reader.query(|c|c.query_map("SELECT DISTINCT v.source_key,v.body_json FROM ing_document_version_inputs v JOIN ing_document_version_names n ON n.source_key=v.source_key WHERE n.stem IN(SELECT value FROM json_each(?1)) OR v.byte_sha256 IN(SELECT value FROM json_each(?2)) OR v.readable_sha256 IN(SELECT value FROM json_each(?3)) ORDER BY v.source_key LIMIT 257",rusqlite::params![serde_json::to_string(&stems).unwrap(),serde_json::to_string(&byte_hashes).unwrap(),serde_json::to_string(&text_hashes).unwrap()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))).map_err(persist)?;
        let mut complete = rows.len() <= 256 && unindexed.is_empty();
        for (key, raw) in rows {
            if members.contains_key(&key) {
                continue;
            }
            if !live() {
                return Err(IngestionError::Unavailable(
                    UnavailableReason::PermissionDenied,
                ));
            }
            let stored: VersionInput = decode(&raw)?;
            if stored.member.source.idempotency_key() != key {
                return Err(IngestionError::Invalid);
            }
            match self.version_input(&stored.member.source) {
                Ok(Some(input)) => {
                    if members.len() == 64 {
                        complete = false;
                        break;
                    }
                    members.insert(key, input);
                }
                Ok(None) | Err(IngestionError::Unavailable(_)) => (),
                Err(e) => return Err(e),
            }
        }
        let values: Vec<_> = members.values().collect();
        let mut relations = vec![];
        'pairs: for i in 0..values.len() {
            for j in i + 1..values.len() {
                if !seed_keys.contains(&values[i].member.source.idempotency_key())
                    && !seed_keys.contains(&values[j].member.source.idempotency_key())
                {
                    continue;
                }
                if let Some(r) = assess(values[i], values[j]) {
                    if relations.len() == 200 {
                        complete = false;
                        break 'pairs;
                    }
                    relations.push(r);
                }
            }
        }
        for input in &values {
            let now = self.current(&input.member.source, &UseScope::LongTerm)?;
            self.version_readable(&now)?;
            if now.revision != input.member.revision {
                return Err(IngestionError::Conflict);
            }
        }
        if !live() {
            return Err(IngestionError::Unavailable(
                UnavailableReason::PermissionDenied,
            ));
        }
        let related: BTreeSet<_> = relations
            .iter()
            .flat_map(|r| [r.left.idempotency_key(), r.right.idempotency_key()])
            .collect();
        let members: Vec<_> = values
            .into_iter()
            .filter(|v| {
                seed_keys.contains(&v.member.source.idempotency_key())
                    || related.contains(&v.member.source.idempotency_key())
            })
            .map(|v| v.member.clone())
            .collect();
        let revision_sha256=format!("{:x}",Sha256::digest(serde_json::to_vec(&json!({"algorithm":RULE,"members":members,"relations":relations,"unindexed":unindexed,"complete":complete})).map_err(persist)?));
        Ok(VersionSnapshot {
            algorithm: RULE.into(),
            revision_sha256,
            members,
            relations,
            unindexed_sources: unindexed,
            complete,
        })
    }
}
