use crate::repository::{command, decoded, encoded, map_storage, persistence};
use crate::*;
use memoweave_domain::*;
use memoweave_storage::{CompareAndSwap, StorageError};
use serde_json::json;
use std::collections::BTreeSet;

impl MemoryRepository {
    pub fn entity(&self, id: EntityId) -> Result<EntityRevision, MemoryError> {
        self.entity_if_present(id)?.ok_or(MemoryError::Unavailable)
    }
    pub fn entity_if_present(&self, id: EntityId) -> Result<Option<EntityRevision>, MemoryError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT current_json FROM mem_entities WHERE entity_id=?1",
                    [id.to_string()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(|_| MemoryError::Unavailable)?;
        let Some(raw) = rows.into_iter().next() else {
            return Ok(None);
        };
        let entry: EntityRevision = decoded(&raw)?;
        if !(self.catalog_gate)(&entry.entity) {
            return Err(MemoryError::Unavailable);
        }
        Ok(Some(entry))
    }
    pub fn resolve_entity(&self, id: EntityId) -> Result<EntityRevision, MemoryError> {
        let mut seen = BTreeSet::new();
        let mut current = id;
        for _ in 0..32 {
            if !seen.insert(current.to_string()) {
                return Err(MemoryError::Invalid);
            }
            let entry = self.entity(current)?;
            if let Some(next) = entry.entity.redirected_to {
                current = next;
            } else {
                return Ok(entry);
            }
        }
        Err(MemoryError::Invalid)
    }
    pub fn create_entity(
        &self,
        entity: Entity,
        epochs: Epochs,
    ) -> Result<EntityRevision, MemoryError> {
        if entity.redirected_to.is_some() {
            return Err(MemoryError::Invalid);
        }
        self.write_entity(entity, None, epochs)
    }
    pub fn create_entity_guarded(
        &self,
        entity: Entity,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<EntityRevision, MemoryError> {
        if entity.redirected_to.is_some() {
            return Err(MemoryError::Invalid);
        }
        self.write_entity_guarded(entity, None, epochs, live)
    }
    pub fn rename_entity_guarded(
        &self,
        expected: &RevisionRef,
        name: String,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<EntityRevision, MemoryError> {
        let mut entry = self.entity(expected.entity_id)?;
        if entry.revision != *expected || entry.entity.redirected_to.is_some() {
            return Err(MemoryError::Conflict);
        }
        entry.entity.name = name;
        self.write_entity_guarded(entry.entity, Some(expected.clone()), epochs, live)
    }
    fn write_entity(
        &self,
        entity: Entity,
        expected: Option<RevisionRef>,
        epochs: Epochs,
    ) -> Result<EntityRevision, MemoryError> {
        self.write_entity_guarded(entity, expected, epochs, || true)
    }
    fn write_entity_guarded(
        &self,
        entity: Entity,
        expected: Option<RevisionRef>,
        epochs: Epochs,
        live: impl Fn() -> bool,
    ) -> Result<EntityRevision, MemoryError> {
        epochs.validate().map_err(|_| MemoryError::Invalid)?;
        if entity.name.trim().is_empty()
            || entity.name.len() > 1024
            || entity.aliases.len() > 64
            || entity.aliases.iter().any(|name| name.len() > 1024)
            || !(self.catalog_gate)(&entity)
            || !live()
        {
            return Err(MemoryError::Invalid);
        }
        let input = encoded(&entity)?;
        let number = expected.as_ref().map(|v| v.number + 1).unwrap_or(1);
        if number > MAX_WIRE_INTEGER {
            return Err(MemoryError::Invalid);
        }
        let revision = EntityRevision {
            revision: RevisionRef {
                entity_id: entity.id,
                revision_id: RevisionId::new(),
                number,
            },
            entity: entity.clone(),
        };
        let key = if let Some(expected) = &expected {
            format!(
                "mem:entity:{}:{}:{:x}",
                entity.id,
                expected.revision_id,
                sha2::Sha256::digest(input.as_bytes())
            )
        } else {
            format!("mem:entity:create:{}", entity.id)
        };
        let spec = command(
            key,
            &input,
            epochs,
            vec![CompareAndSwap {
                entity_key: format!("entity:{}", entity.id),
                expected_revision: number - 1,
            }],
        );
        let result=self.writer.command(&spec,||if live() && (self.catalog_gate)(&entity){Ok(())}else{Err(StorageError::Rejected("memory_source_unavailable".into()))},|tx|{
            tx.execute("INSERT INTO mem_entities VALUES(?1,?2,?3,?4) ON CONFLICT(entity_id) DO UPDATE SET current_json=excluded.current_json,name=excluded.name,scope_project=excluded.scope_project",[entity.id.to_string(),serde_json::to_string(&revision).unwrap(),entity.name.to_lowercase(),entity.scope_project.map(|id|id.to_string()).unwrap_or_default()])?;
            tx.execute("INSERT INTO mem_entity_history VALUES(?1,?2,?3)",rusqlite::params![entity.id.to_string(),number as i64,serde_json::to_string(&revision).unwrap()])?;
            tx.emit("entity.revised",json!({"revision":revision.revision}))?;Ok(json!({"revision":revision.revision}))
        }).map_err(map_storage)?;
        let receipt: RevisionRef =
            serde_json::from_value(result.result["revision"].clone()).map_err(persistence)?;
        let raw = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT revision_json FROM mem_entity_history WHERE entity_id=?1 AND number=?2",
                    rusqlite::params![receipt.entity_id.to_string(), receipt.number as i64],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        decoded(&raw)
    }
    pub fn merge_entities(
        &self,
        expected: &RevisionRef,
        target: EntityId,
        epochs: Epochs,
    ) -> Result<EntityRevision, MemoryError> {
        let mut from = self.entity(expected.entity_id)?;
        if from.revision != *expected {
            return Err(MemoryError::Conflict);
        }
        let target = self.resolve_entity(target)?;
        if target.entity.id == from.entity.id || target.entity.kind != from.entity.kind {
            return Err(MemoryError::Invalid);
        }
        from.entity.redirected_to = Some(target.entity.id);
        self.write_entity(from.entity, Some(expected.clone()), epochs)
    }
    pub fn split_entity(
        &self,
        expected: &RevisionRef,
        epochs: Epochs,
    ) -> Result<EntityRevision, MemoryError> {
        let mut from = self.entity(expected.entity_id)?;
        if from.revision != *expected {
            return Err(MemoryError::Conflict);
        }
        from.entity.redirected_to = None;
        self.write_entity(from.entity, Some(expected.clone()), epochs)
    }
    pub fn find_entities(
        &self,
        name: &str,
        scope_project: Option<EntityId>,
    ) -> Result<Vec<EntityRevision>, MemoryError> {
        let rows = self
            .reader
            .query(|c| {
                c.query_map(
                    "SELECT current_json FROM mem_entities WHERE scope_project=?1",
                    [scope_project.map(|id| id.to_string()).unwrap_or_default()],
                    |r| r.get::<_, String>(0),
                )
            })
            .map_err(persistence)?;
        let mut output = vec![];
        let mut seen = BTreeSet::new();
        for raw in rows {
            let entry: EntityRevision = decoded(&raw)?;
            if !(self.catalog_gate)(&entry.entity) {
                continue;
            }
            if entry.entity.name.eq_ignore_ascii_case(name)
                || entry
                    .entity
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(name))
            {
                let canonical = self.resolve_entity(entry.entity.id)?;
                if seen.insert(canonical.entity.id.to_string()) {
                    output.push(canonical);
                }
            }
        }
        Ok(output)
    }
    pub fn list_entities(&self, limit: usize) -> Result<Vec<EntityRevision>, MemoryError> {
        if limit == 0 {
            return Ok(vec![]);
        }
        let rows = self
            .reader
            .query(|c| {
                c.query_map("SELECT current_json FROM mem_entities", [], |r| {
                    r.get::<_, String>(0)
                })
            })
            .map_err(persistence)?;
        let mut output = Vec::new();
        for raw in rows {
            let entry: EntityRevision = decoded(&raw)?;
            if entry.entity.redirected_to.is_some() || !(self.catalog_gate)(&entry.entity) {
                continue;
            }
            output.push(entry);
            if output.len() >= limit {
                break;
            }
        }
        Ok(output)
    }
}
use sha2::Digest;
