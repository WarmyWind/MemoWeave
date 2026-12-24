//! Native confirmation, portable collection, and managed backup receipts.
use super::*;
use memoweave_domain::ports::{LifecycleAction, LifecycleArtifacts, LifecycleCommand};
use memoweave_lifecycle::{
    ExportPlan, OriginalInput,
    managed_backup::{ManagedBackupInfo, ManagedBackups},
    restore::review_managed_backup,
    retention::RetentionStore,
};

fn backup_failed() -> UiError {
    error(
        "managed_backup_unavailable",
        "本机加密备份未能完成，请核对资料范围和本机存储。",
    )
}

fn backup_row(info: ManagedBackupInfo) -> DataManagedBackup {
    DataManagedBackup {
        backup_id: info.backup_id,
        operation: info.operation,
        created_at: info.created_at.utc.to_rfc3339(),
        source_count: info.source_count,
        object_count: info.object_count,
        original_count: info.original_count,
        key_invalidated: info.key_invalidated,
        invalidation_pending: info.invalidation_pending,
        read_until: info
            .read_until_ms
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|time| time.to_rfc3339()),
    }
}

pub(in crate::desktop_root) fn resume_backup_invalidations(
    backups: &ManagedBackups,
    lifecycle: &DeletionCoordinator,
    retention: &RetentionStore,
) {
    if !backups
        .list()
        .is_ok_and(|rows| rows.iter().any(|row| !row.key_invalidated))
    {
        return;
    }
    for ids in [
        lifecycle.managed_backup_invalidations(),
        retention.managed_backup_invalidations(),
    ]
    .into_iter()
    .flatten()
    {
        for id in ids {
            let _ = backups.invalidate(id);
        }
    }
}

struct BackupScope {
    inventory: ScopeInventory,
    metadata: Vec<LifecycleSourceMetadata>,
    preview: LifecyclePreview,
    originals: Vec<(SourceRef, RevisionRef)>,
    target_stamp: [u8; 32],
}

impl DesktopRoot {
    pub(in crate::desktop_root) fn review_managed_backup(
        &self,
        backup_id: RunId,
    ) -> Result<DesktopView, UiError> {
        let unavailable = || {
            error(
                "backup_review_unavailable",
                "暂时无法核对这份备份。请检查恢复密钥、可读期限和资料授权。",
            )
        };
        let backups = self.managed_backups.as_ref().ok_or_else(unavailable)?;
        let profile = self.profile.clone();
        let lifecycle = self.lifecycle.clone();
        let stamp = profile.policy().cache_stamp().map_err(|_| unavailable())?;
        let staged = self
            .works
            .execute(
                UseScope::LongTerm,
                Arc::new(move || {
                    profile.policy().cache_is_current(&stamp)
                        && profile.memory_allowed(Stage::QueryDisplay)
                        && lifecycle.deletion_epoch() == stamp.epochs.deletion
                }),
                |permit| review_managed_backup(backups, backup_id, || permit.is_live()),
            )
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        Ok(DesktopView::BackupRecoveryReview {
            backup_id: staged.backup_id,
            archive_epochs: staged.archive_epochs,
            staged_objects: staged.staged_objects,
            staged_originals: staged.staged_originals,
            status: BackupRecoveryStatus::AwaitingCurrentControl,
        })
    }

    pub(super) fn backup_rows(&self) -> Option<Vec<DataManagedBackup>> {
        Some(
            self.managed_backups
                .as_ref()?
                .list()
                .ok()?
                .into_iter()
                .map(backup_row)
                .collect(),
        )
    }

    pub(super) fn backup_for_operation(&self, token: RunId) -> Option<DesktopView> {
        self.backup_rows()?
            .into_iter()
            .find(|row| row.operation == token)
            .map(|backup| DesktopView::ManagedBackup { backup })
    }

    pub(super) fn backup_copies(&self, copies: &[CopyImpact]) -> Vec<DataBackupCopy> {
        let states: BTreeMap<_, _> = self
            .backup_rows()
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.backup_id, row.key_invalidated))
            .collect();
        copies
            .iter()
            .filter(|copy| copy.disposition == CopyDisposition::PendingBackupRewriteOrInvalidation)
            .map(|copy| DataBackupCopy {
                backup_id: copy.copy_id,
                key_invalidated: states.get(&copy.copy_id).copied().unwrap_or(false),
            })
            .collect()
    }

    pub(in crate::desktop_root) fn invalidate_backup_copies(&self, copies: &[CopyImpact]) {
        if let Some(backups) = &self.managed_backups {
            for copy in copies.iter().filter(|copy| {
                copy.disposition == CopyDisposition::PendingBackupRewriteOrInvalidation
            }) {
                let _ = backups.invalidate(copy.copy_id);
            }
        }
    }

    fn backup_scope(&self, token: RunId, include_originals: bool) -> Result<BackupScope, UiError> {
        if self.managed_backups.is_none()
            || self.controls.blocked()
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(backup_failed());
        }
        let (mut inventory, metadata, sequence) = self.data_inventory(None)?;
        let readable = metadata
            .iter()
            .filter(|row| {
                row.use_scope == UseScope::LongTerm && self.lifecycle.allows_source(&row.source)
            })
            .filter_map(|row| {
                self.modules
                    .sources
                    .current(&row.source, &UseScope::LongTerm)
                    .ok()
            })
            .collect::<Vec<_>>();
        let mut originals = if include_originals {
            readable
                .iter()
                .filter(|row| matches!(row.availability.raw, Availability::Available))
                .map(|row| (row.source.clone(), row.revision.clone()))
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        originals.sort_by_cached_key(|(source, _)| source.idempotency_key());
        inventory.copies.clear();
        let preview = inventory
            .preview(
                token,
                LifecycleSelector::Export {
                    sources: readable
                        .iter()
                        .map(|record| record.source.clone())
                        .collect(),
                },
            )
            .map_err(|_| backup_failed())?;
        if self
            .profile
            .storage()
            .memory_seq()
            .map_err(|_| backup_failed())?
            != sequence
        {
            return Err(failed());
        }
        let target_stamp = target_stamp(&metadata, &preview)?;
        Ok(BackupScope {
            inventory,
            metadata,
            preview,
            originals,
            target_stamp,
        })
    }

    pub(in crate::desktop_root) fn preview_managed_backup(
        &self,
        include_originals: bool,
    ) -> Result<DesktopView, UiError> {
        let token = RunId::new();
        let scope = self.backup_scope(token, include_originals)?;
        let days = self
            .profile
            .retention()
            .policy()
            .map_err(|_| backup_failed())?
            .work_days;
        let sources = scope
            .preview
            .targets
            .iter()
            .collect::<std::collections::HashSet<_>>();
        let view = DataImpactPreview {
            token,
            kind: "backup".into(),
            label: "建立本机加密备份".into(),
            source_count: sources.len() as u32,
            due_records: 0,
            current_work_days: days,
            next_work_days: None,
            independent_files: 0,
            samples: scope
                .metadata
                .iter()
                .filter(|row| sources.contains(&row.source))
                .take(50)
                .map(|row| self.data_source_row(row))
                .collect(),
            more_sources: sources.len() > 50,
            remote_inventory_available: false,
            backup_inventory_available: true,
            device_copies: vec![],
            retention_devices: None,
            backup_copies: vec![],
            original_count: scope.originals.len() as u32,
        };
        self.keep_data_preview(Pending {
            inventory: scope.inventory,
            selection: None,
            change: Change::Backup {
                preview: scope.preview,
                include_originals,
                originals: scope.originals,
                target_stamp: scope.target_stamp,
            },
            view,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }

    pub(super) fn create_managed_backup(
        &self,
        preview: &LifecyclePreview,
        include_originals: bool,
        originals: &[(SourceRef, RevisionRef)],
        expected_targets: [u8; 32],
    ) -> Result<DesktopView, UiError> {
        let backups = self.managed_backups.as_ref().ok_or_else(backup_failed)?;
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| backup_failed())?;
        let current = self.backup_scope(preview.operation_id, include_originals)?;
        if current.target_stamp != expected_targets
            || current.preview.targets != preview.targets
            || current.originals != originals
            || stamp.epochs != preview.epochs
            || current.preview.epochs != preview.epochs
        {
            return Err(failed());
        }
        let command = LifecycleCommand {
            operation_id: preview.operation_id,
            action: LifecycleAction::Export,
            scope: self
                .approvals
                .approve(&current.preview, LifecycleAction::Export)
                .map_err(|_| failed())?,
            targets: current.preview.targets.clone(),
            artifacts: LifecycleArtifacts::AllArtifacts,
        };
        let owners = self
            .registered
            .registry
            .participants()
            .cloned()
            .collect::<Vec<_>>();
        let mut watched = command
            .targets
            .iter()
            .map(text_retention_key)
            .collect::<Vec<_>>();
        watched.extend(
            originals
                .iter()
                .map(|(source, _)| binary_retention_key(source)),
        );
        let retention = self.profile.retention();
        let revision = retention.policy().map_err(|_| backup_failed())?.revision;
        let deadline = retention
            .next_deadline(&watched)
            .map_err(|_| backup_failed())?;
        self.registered
            .understanding
            .prepare_export(&command)
            .map_err(|_| backup_failed())?;
        let memory_seq = self
            .profile
            .storage()
            .memory_seq()
            .map_err(|_| backup_failed())?;
        let after_projection = self.backup_scope(preview.operation_id, include_originals)?;
        if after_projection.target_stamp != expected_targets
            || after_projection.preview.targets != preview.targets
            || after_projection.originals != originals
        {
            return Err(failed());
        }
        let owner = self.approvals.clone();
        let profile = self.profile.clone();
        let controls = self.controls.clone();
        let gate = Arc::new(move |command: &LifecycleCommand| {
            !controls.blocked()
                && owner.allows(command)
                && profile.policy().cache_is_current(&stamp)
                && profile.storage().memory_seq().ok() == Some(memory_seq)
                && profile
                    .retention()
                    .policy()
                    .is_ok_and(|policy| policy.revision == revision)
                && profile.retention().before_deadline(deadline)
        });
        let schema = self
            .profile
            .storage()
            .migration_catalog()
            .map_err(|_| backup_failed())?;
        let mut plan = ExportPlan::collect(command, &owners, memory_seq, schema, now(), gate)
            .map_err(|_| backup_failed())?;
        for (source, revision) in originals {
            let bytes = self
                .modules
                .sources
                .display_raw_bytes(source, &UseScope::LongTerm)
                .map_err(|_| failed())?;
            plan.add_original(OriginalInput {
                source: source.clone(),
                revision: revision.clone(),
                bytes,
            })
            .map_err(|_| backup_failed())?;
        }
        let manifest = plan.manifest();
        let file_count = (manifest.objects.len() + manifest.originals.len()) as u64;
        let manifest_size = serde_json::to_vec(manifest)
            .map_err(|_| backup_failed())?
            .len() as u64;
        let bytes = manifest
            .objects
            .iter()
            .map(|item| item.bytes)
            .chain(manifest.originals.iter().map(|item| item.bytes))
            .sum::<u64>()
            .saturating_add(file_count * 2048)
            .saturating_add(manifest_size * 5 + 4096);
        let _space = self.profile.reserve_backup_storage(bytes)?;
        let backup = backups
            .create(&plan, || true)
            .map_err(|_| backup_failed())?;
        Ok(DesktopView::ManagedBackup {
            backup: backup_row(backup),
        })
    }
}
