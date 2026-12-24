//! Durable scopes confirmed by the user, with read-only local cleanup status.
use super::text_cleanup_receipts::source_text;
use super::*;
use memoweave_storage::TxContext;

pub fn retention_history_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 6,
        tables: &["lif_retention_operations"],
        sql: "CREATE TABLE lif_retention_operations(
                operation_id TEXT PRIMARY KEY, policy_revision INTEGER NOT NULL UNIQUE,
                work_days INTEGER NOT NULL, targets_json TEXT NOT NULL, copies_json TEXT NOT NULL
              );",
    }
}

pub fn retention_devices_migration() -> Migration {
    Migration {
        owner: "LIF",
        version: 8,
        tables: &["lif_retention_operations"],
        sql: "ALTER TABLE lif_retention_operations ADD COLUMN phone_devices_json TEXT;",
    }
}

#[derive(Serialize)]
pub(super) struct ConfirmedScope<'a> {
    targets: Vec<(String, i64, bool)>,
    copies: Vec<CopyImpact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    phone_devices: Option<&'a [RetentionDevice]>,
}

impl<'a> ConfirmedScope<'a> {
    pub(super) fn new(
        preview: &RetentionPreview,
        inventory: &ScopeInventory,
        related_sources: &[SourceRef],
        phone_devices: Option<&'a [RetentionDevice]>,
    ) -> Self {
        let entries = &preview.impact.entries;
        let affected = entries
            .iter()
            .flat_map(|entry| &entry.registration.sources)
            .chain(related_sources)
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        Self {
            targets: entries
                .iter()
                .map(|entry| {
                    (
                        entry.registration.key.clone(),
                        entry.deadline_ms,
                        source_text(entry),
                    )
                })
                .collect(),
            copies: copy_impacts(inventory, |source| {
                affected.contains(&source.idempotency_key())
            }),
            phone_devices,
        }
    }

    pub(super) fn store(
        &self,
        tx: &TxContext<'_>,
        preview: &RetentionPreview,
    ) -> Result<(), StorageError> {
        let targets = serde_json::to_string(&self.targets).map_err(|_| StorageError::Conflict)?;
        let copies = serde_json::to_string(&self.copies).map_err(|_| StorageError::Conflict)?;
        let devices = self.phone_devices.map(serde_json::to_string).transpose()
            .map_err(|_| StorageError::Conflict)?;
        tx.execute(
            "INSERT INTO lif_retention_operations VALUES(?1,?2,?3,?4,?5,?6)",
            rusqlite::params![
                preview.operation.to_string(),
                preview.next_policy.revision as i64,
                preview.next_policy.work_days,
                targets,
                copies,
                devices,
            ],
        )?;
        Ok(())
    }
}

pub struct RetentionOperationStatus {
    pub operation: RunId,
    pub policy_revision: u64,
    pub phone_devices: Option<Vec<RetentionDevice>>,
    pub work_days: u32,
    pub text_records: usize,
    pub pending_text: bool,
    pub pending_other_records: bool,
    pub completed_local: Vec<TextCleanupOwner>,
    pub copies: Vec<CopyImpact>,
}

impl RetentionStore {
    pub fn managed_backup_invalidations(&self) -> Result<BTreeSet<RunId>, LifecycleError> {
        self.reader.query(|db| db.query_map(
            "SELECT DISTINCT json_extract(copy.value,'$.copy_id') FROM lif_retention_operations p
             JOIN json_each(p.copies_json) copy
             WHERE json_extract(copy.value,'$.disposition')='pending_backup_rewrite_or_invalidation'",
            [], |row| row.get::<_, String>(0),
        )).map_err(fail)?.into_iter().map(|id| serde_json::from_value(serde_json::Value::String(id)).map_err(fail)).collect()
    }
    pub fn retention_operation(
        &self,
        operation: RunId,
    ) -> Result<Option<RetentionOperationStatus>, LifecycleError> {
        Ok(self.retention_operations(Some(operation), 1)?.pop())
    }

    pub fn recent_retention_operations(
        &self,
        limit: usize,
    ) -> Result<Vec<RetentionOperationStatus>, LifecycleError> {
        if !(1..=10).contains(&limit) {
            return Err(LifecycleError::Invalid);
        }
        self.retention_operations(None, limit)
    }

    fn retention_operations(
        &self,
        operation: Option<RunId>,
        limit: usize,
    ) -> Result<Vec<RetentionOperationStatus>, LifecycleError> {
        let all_steps = TextCleanupOwner::STEPS
            .iter()
            .fold(0, |mask, step| mask | step.bit());
        // A later, tighter deadline can discharge the same immutable registration.
        // Prefer a complete receipt at the original deadline when it already exists.
        let rows = self.reader.query(|db| db.query_map(
            "WITH selected AS (
               SELECT * FROM lif_retention_operations WHERE ?1 IS NULL OR operation_id=?1
               ORDER BY policy_revision DESC LIMIT ?2
             )
             SELECT selected.operation_id, work_days, copies_json, selected.policy_revision, phone_devices_json,
               COUNT(*) FILTER (WHERE json_extract(target.value,'$[2]')=0 AND COALESCE(entry.cleaned,0)=0),
               json_group_array(CASE WHEN original.owners=?3 THEN original.owners ELSE COALESCE(active.owners,0) END)
                 FILTER (WHERE json_extract(target.value,'$[2]')=1)
             FROM selected
             LEFT JOIN json_each(selected.targets_json) target
             LEFT JOIN lif_retention_entries entry ON entry.entry_key=json_extract(target.value,'$[0]')
               AND entry.deadline_ms<=json_extract(target.value,'$[1]')
             LEFT JOIN lif_text_cleanup_receipts original ON original.entry_key=json_extract(target.value,'$[0]')
               AND original.deadline_ms=json_extract(target.value,'$[1]')
             LEFT JOIN lif_text_cleanup_receipts active ON active.entry_key=entry.entry_key AND active.deadline_ms=entry.deadline_ms
             GROUP BY selected.policy_revision ORDER BY selected.policy_revision DESC",
            rusqlite::params![operation.map(|id| id.to_string()), limit as u32, all_steps],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?, row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?, row.get::<_, Option<String>>(4)?,
                row.get::<_, u32>(5)?, row.get::<_, String>(6)?)),
        )).map_err(fail)?;
        rows.into_iter()
            .map(|(id, work_days, copies, policy_revision, phone_devices, other_pending, masks)| {
                let policy_revision = u64::try_from(policy_revision)
                    .ok()
                    .filter(|revision| (1..=MAX_WIRE_INTEGER).contains(revision))
                    .ok_or(LifecycleError::Persistence)?;
                let masks: Vec<i64> = serde_json::from_str(&masks).map_err(fail)?;
                let settled = masks.iter().fold(all_steps, |common, mask| common & mask);
                let completed_local = TextCleanupOwner::OWNERS
                    .into_iter()
                    .filter(|owner| !masks.is_empty() && owner.confirmed_by(settled))
                    .collect();
                Ok(RetentionOperationStatus {
                    operation: serde_json::from_value(serde_json::Value::String(id))
                        .map_err(fail)?,
                    policy_revision,
                    phone_devices: phone_devices.as_deref().map(serde_json::from_str).transpose().map_err(fail)?,
                    work_days,
                    text_records: masks.len(),
                    pending_text: settled != all_steps,
                    pending_other_records: other_pending != 0,
                    completed_local,
                    copies: serde_json::from_str(&copies).map_err(fail)?,
                })
            })
            .collect()
    }
}
