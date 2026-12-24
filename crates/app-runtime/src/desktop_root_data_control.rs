//! Native impact previews contain no executable JSON plan. Root retains the
//! actual LIF preparation, current inventory and short-lived user choice.
use super::*;
use memoweave_domain::ports::AccessScope;
use memoweave_lifecycle::retention::{PreparedRetention, RetentionClass, RetentionOperationStatus};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};
#[path = "desktop_managed_backup.rs"]
mod managed_backup;
pub(super) use managed_backup::resume_backup_invalidations;

enum Change {
    Backup {
        preview: LifecyclePreview,
        include_originals: bool,
        originals: Vec<(SourceRef, RevisionRef)>,
        target_stamp: [u8; 32],
    },
    Delete {
        preview: LifecyclePreview,
        approval: Option<AccessScope>,
        memory_seq: u64,
        target_stamp: [u8; 32],
    },
    Retention {
        prepared: PreparedRetention,
        text_sources: Vec<SourceRef>,
        dependencies: Vec<memoweave_ingestion::DependentTextImpact>,
        attempted: bool,
    },
}
struct Pending {
    inventory: ScopeInventory,
    selection: Option<DataDeletionSelection>,
    change: Change,
    view: DataImpactPreview,
    deadline: Instant,
}
#[derive(Default)]
pub(super) struct DataControls {
    pending: BTreeMap<RunId, Pending>,
}
fn failed() -> UiError {
    error(
        "data_scope_changed",
        "资料、权限或影响范围已变化，请重新预览后核对。",
    )
}
fn unavailable() -> UiError {
    error(
        "data_control_unavailable",
        "数据控制尚未完成，请核对当前状态。已有读取限制不会因此解除。",
    )
}
fn row(m: &LifecycleSourceMetadata) -> DataSourceRow {
    let label = match m.kind {
        SourceKind::Microphone => "麦克风",
        SourceKind::SystemAudio => "电脑音频",
        SourceKind::Screen => "窗口",
        SourceKind::ImportedAudio => "导入音频",
        SourceKind::ImportedImage => "导入图片",
        SourceKind::ImportedDocument => "导入文档",
        SourceKind::AgentArtifact => "保存的成果",
        _ => "工作资料",
    };
    DataSourceRow {
        source: m.source.clone(),
        label: format!(
            "{} · {label}",
            m.recorded_at
                .utc
                .with_timezone(&chrono_tz::Asia::Shanghai)
                .format("%Y-%m-%d %H:%M")
        ),
        recorded_at: m.recorded_at.utc.to_rfc3339(),
    }
}
fn target_stamp(
    metadata: &[LifecycleSourceMetadata],
    preview: &LifecyclePreview,
) -> Result<[u8; 32], UiError> {
    let keys = preview
        .targets
        .iter()
        .map(SourceRef::idempotency_key)
        .collect::<BTreeSet<_>>();
    let selected = metadata
        .iter()
        .filter(|m| keys.contains(&m.source.idempotency_key()))
        .collect::<Vec<_>>();
    let body = serde_json::to_vec(&selected).map_err(|_| unavailable())?;
    Ok(Sha256::digest(body).into())
}
impl DesktopRoot {
    fn data_source_row(&self, m: &LifecycleSourceMetadata) -> DataSourceRow {
        let mut value = row(m);
        if self.profile.memory_allowed(Stage::QueryDisplay)
            && let Ok(record) = self.modules.sources.current(&m.source, &UseScope::LongTerm)
        {
            value.label = format!(
                "{} · {}",
                record.display_name.chars().take(160).collect::<String>(),
                value.label
            );
        }
        value
    }
    fn data_inventory(
        &self,
        selection: Option<&DataDeletionSelection>,
    ) -> Result<(ScopeInventory, Vec<LifecycleSourceMetadata>, u64), UiError> {
        let memory_seq = self
            .profile
            .storage()
            .memory_seq()
            .map_err(|_| unavailable())?;
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?
            .epochs;
        let metadata = self
            .modules
            .sources
            .lifecycle_catalog(100000)
            .map_err(|_| unavailable())?;
        let mut record_sources = BTreeSet::new();
        let record = match selection {
            Some(DataDeletionSelection::Event { event }) => {
                if !self.profile.memory_allowed(Stage::QueryDisplay) {
                    return Err(failed());
                }
                let record = self
                    .modules
                    .outcomes
                    .event(*event, &UseScope::LongTerm, &epochs)
                    .map_err(|_| failed())?;
                record_sources.extend(
                    record.supporting_evidence().iter().map(|e| e.source.idempotency_key()),
                );
                Some((*event, record.event.episode_id))
            }
            Some(DataDeletionSelection::Observation { episode }) => {
                if !self.profile.memory_allowed(Stage::QueryDisplay) {
                    return Err(failed());
                }
                Some((*episode, *episode))
            }
            _ => None,
        };
        if let Some((_, episode_id)) = record {
            let episode = self
                .modules
                .episodes
                .episode(episode_id, &UseScope::LongTerm)
                .map_err(|_| failed())?;
            record_sources.extend(
                episode.record.episode.observations.iter().map(|e| e.source.idempotency_key()),
            );
        }
        let mut copies = Vec::new();
        for (id, sources) in self
            .saved_proofs
            .independent_copy_metadata()
            .map_err(|_| unavailable())?
        {
            copies.push(CopyRecord {
                id: RunId::try_from(uuid::Uuid::from(id)).map_err(|_| unavailable())?,
                kind: CopyKind::IndependentExport,
                sources,
            });
        }
        if selection.is_some() {
            copies.extend(
                self.phone_sync
                    .deletion_copy_inventory(metadata.iter().map(|row| &row.source))
                    .unwrap_or_default(),
            );
        }
        if let Some(backups) = &self.managed_backups {
            let artifacts = if matches!(
                selection,
                Some(DataDeletionSelection::Source {
                    original_only: true,
                    ..
                })
            ) {
                memoweave_domain::ports::LifecycleArtifacts::BinaryOnly
            } else {
                memoweave_domain::ports::LifecycleArtifacts::AllArtifacts
            };
            copies.extend(backups.copies(artifacts).unwrap_or_default());
        }
        let inventory = ScopeInventory {
            revision: memory_seq.max(1),
            epochs: epochs.clone(),
            sources: metadata
                .iter()
                .map(|m| SourceMembership {
                    source: m.source.clone(),
                    use_scope: Some(m.use_scope.clone()),
                    canonical_group: m.canonical_group.clone(),
                    event_ids: record
                        .map(|(id, _)| id)
                        .filter(|_| record_sources.contains(&m.source.idempotency_key()))
                        .into_iter()
                        .collect(),
                })
                .collect(),
            copies,
        };
        if self
            .profile
            .storage()
            .memory_seq()
            .map_err(|_| unavailable())?
            != memory_seq
            || self
                .profile
                .policy()
                .cache_stamp()
                .map_err(|_| unavailable())?
                .epochs
                != epochs
        {
            return Err(failed());
        }
        Ok((inventory, metadata, memory_seq))
    }
    pub(super) fn data_settings(&self, after: Option<&SourceRef>) -> Result<DesktopView, UiError> {
        let metadata = self
            .modules
            .sources
            .lifecycle_catalog(100_000)
            .map_err(|_| unavailable())?
            .into_iter()
            .filter(|m| !matches!(m.lifecycle, SourceLifecycle::Deleted))
            .collect::<Vec<_>>();
        let policy = self
            .profile
            .retention()
            .policy()
            .map_err(|_| unavailable())?;
        let key = after.map(SourceRef::idempotency_key);
        let mut page = metadata
            .iter()
            .filter(|m| key.as_ref().is_none_or(|k| m.source.idempotency_key() > *k))
            .take(201)
            .collect::<Vec<_>>();
        let next = if page.len() > 200 {
            page.pop();
            page.last().map(|m| m.source.clone())
        } else {
            None
        };
        let startup_pending = self
            .startup_cleanup
            .lock()
            .map_err(|_| unavailable())?
            .iter()
            .copied()
            .take(10)
            .collect::<Vec<_>>();
        let recent = self.lifecycle.recent(10).map_err(|_| unavailable())?;
        let mut priority = Vec::new();
        for id in &startup_pending {
            if let Some(progress) = self.lifecycle.progress(*id).map_err(|_| unavailable())? {
                priority.push(progress);
            }
        }
        let recent_deletions = priority
            .into_iter()
            .chain(
                recent
                    .into_iter()
                    .filter(|progress| !startup_pending.contains(&progress.operation_id)),
            )
            .take(10)
            .map(|progress| self.deletion_data_progress(progress, policy.work_days))
            .collect();
        let recent_retentions = self
            .profile
            .retention()
            .recent_retention_operations(10)
            .map_err(|_| unavailable())?
            .into_iter()
            .map(|status| self.retention_data_progress(status))
            .collect::<Result<Vec<_>, _>>()?;
        let backups = self.backup_rows();
        Ok(DesktopView::DataSettings {
            settings: DataControlSettings {
                work_days: policy.work_days,
                audio_days: policy.audio_days,
                execution_days: policy.execution_days,
                diagnostic_days: policy.diagnostic_days,
                retention_revision: policy.revision,
                sources: page.into_iter().map(|m| self.data_source_row(m)).collect(),
                next,
                source_count: metadata.len() as u32,
                remote_inventory_available: false,
                backup_inventory_available: backups.is_some(),
                recent_deletions,
                recent_retentions,
                managed_backups: backups.unwrap_or_default().into_iter().take(20).collect(),
            },
        })
    }
    pub(super) fn set_retention_days(
        &self,
        audio_days: Option<u32>,
        work_days: Option<u32>,
        execution_days: Option<u32>,
        diagnostic_days: Option<u32>,
    ) -> Result<DesktopView, UiError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| unavailable())?;
        self.profile
            .retention()
            .set_policy_days(
                audio_days,
                work_days,
                execution_days,
                diagnostic_days,
                stamp.epochs,
            )
            .map_err(|_| {
                error(
                    "invalid_retention_days",
                    "保留天数超出允许范围（音频 1–365 天，工作文本 1–3650 天）。",
                )
            })?;
        self.data_settings(None)
    }
    fn keep_data_preview(&self, pending: Pending) -> Result<DesktopView, UiError> {
        let view = pending.view.clone();
        let mut book = self.data_controls.try_lock().map_err(|_| unavailable())?;
        book.pending.retain(|_, p| p.deadline > Instant::now());
        if book.pending.len() >= 64 {
            return Err(unavailable());
        }
        book.pending.insert(view.token, pending);
        Ok(DesktopView::DataPreview { preview: view })
    }
    pub(super) fn preview_data_deletion(
        &self,
        selection: &DataDeletionSelection,
    ) -> Result<DesktopView, UiError> {
        let (mut inventory, metadata, memory_seq) = self.data_inventory(Some(selection))?;
        let selector = match selection {
            DataDeletionSelection::Source {
                source,
                original_only: true,
            } => LifecycleSelector::OriginalBinary {
                sources: vec![source.clone()],
            },
            DataDeletionSelection::Source {
                source,
                original_only: false,
            } => LifecycleSelector::OneSource {
                source: source.clone(),
            },
            DataDeletionSelection::Event { event } => {
                LifecycleSelector::ForgetEvent { event_id: *event }
            }
            DataDeletionSelection::Observation { episode } => {
                LifecycleSelector::ForgetObservation { episode_id: *episode }
            }
        };
        let preview = inventory
            .preview(RunId::new(), selector)
            .map_err(|_| failed())?;
        let targets = preview
            .targets
            .iter()
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let policy = self
            .profile
            .retention()
            .policy()
            .map_err(|_| unavailable())?;
        let view = DataImpactPreview {
            token: preview.operation_id,
            kind: "deletion".into(),
            label: if matches!(
                preview.artifacts,
                memoweave_domain::ports::LifecycleArtifacts::BinaryOnly
            ) {
                "删除所选原件，保留已保存的文字"
            } else if matches!(selection, DataDeletionSelection::Event { .. }) {
                "忘掉这件事及关联来源"
            } else if matches!(selection, DataDeletionSelection::Observation { .. }) {
                "忘掉这条采集记录及关联来源"
            } else {
                "删除这一份来源及依赖结果"
            }
            .into(),
            source_count: targets.len() as u32,
            due_records: 0,
            current_work_days: policy.work_days,
            next_work_days: None,
            independent_files: preview
                .copies
                .iter()
                .filter(|c| c.disposition == CopyDisposition::OutsideManagedBoundary)
                .count() as u32,
            samples: metadata
                .iter()
                .filter(|m| targets.contains(&m.source.idempotency_key()))
                .take(50)
                .map(|m| self.data_source_row(m))
                .collect(),
            more_sources: targets.len() > 50,
            remote_inventory_available: false,
            backup_inventory_available: false,
            device_copies: self
                .phone_sync
                .deletion_copy_status(None, &preview.targets)
                .unwrap_or_default(),
            retention_devices: None,
            backup_copies: self.backup_copies(&preview.copies),
            original_count: 0,
        };
        let copy_ids = preview
            .copies
            .iter()
            .map(|copy| copy.copy_id)
            .collect::<BTreeSet<_>>();
        inventory
            .sources
            .retain(|m| targets.contains(&m.source.idempotency_key()));
        inventory.copies.retain(|copy| copy_ids.contains(&copy.id));
        let stamp = target_stamp(&metadata, &preview)?;
        self.keep_data_preview(Pending {
            inventory,
            selection: Some(selection.clone()),
            change: Change::Delete {
                preview,
                approval: None,
                memory_seq,
                target_stamp: stamp,
            },
            view,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }
    pub(super) fn preview_work_retention(&self, work_days: u32) -> Result<DesktopView, UiError> {
        let (inventory, metadata, memory_seq) = self.data_inventory(None)?;
        let devices = self.phone_sync.retention_devices()?;
        let retention_devices = self.phone_sync.retention_cache_status(&devices, None)?;
        let prepared = self
            .profile
            .retention()
            .preview_shorten_with_devices(RunId::new(), work_days, &inventory, devices)
            .map_err(|_| failed())?;
        let p = prepared.preview();
        let text_sources = p
            .impact
            .entries
            .iter()
            .filter_map(|entry| {
                let [source] = entry.registration.sources.as_slice() else {
                    return None;
                };
                if entry.registration.class == RetentionClass::WorkText
                    && entry.registration.owner == "ING"
                    && entry.registration.key == text_retention_key(source)
                {
                    Some(source.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        let dependencies = self
            .modules
            .sources
            .with_dependent_text_scope(&text_sources, |scope| scope)
            .map_err(|_| unavailable())?;
        let direct = p
            .impact
            .exclusive_sources
            .iter()
            .chain(p.impact.shared_sources.iter())
            .map(SourceRef::idempotency_key)
            .collect::<BTreeSet<_>>();
        let mut derived = BTreeMap::<_, u32>::new();
        for dependency in &dependencies {
            *derived
                .entry(dependency.source.idempotency_key())
                .or_default() += 1;
        }
        let targets = direct.iter().chain(derived.keys()).collect::<BTreeSet<_>>();
        let view = DataImpactPreview {
            token: p.operation,
            kind: "retention".into(),
            label: "缩短业务文字与记录保留期限".into(),
            source_count: targets.len() as u32,
            due_records: p.impact.entries.len() as u32,
            current_work_days: p.expected_policy.work_days,
            next_work_days: Some(p.next_policy.work_days),
            independent_files: inventory
                .copies
                .iter()
                .filter(|copy| {
                    matches!(copy.kind, CopyKind::IndependentExport)
                        && copy
                            .sources
                            .iter()
                            .any(|source| targets.contains(&source.idempotency_key()))
                })
                .count() as u32,
            samples: metadata
                .iter()
                .filter(|m| targets.contains(&m.source.idempotency_key()))
                .take(50)
                .map(|m| {
                    let mut row = self.data_source_row(m);
                    if let Some(count) = derived.get(&row.source.idempotency_key()) {
                        row.label = format!("{} · {count} 个关联解析版本", row.label);
                    }
                    row
                })
                .collect(),
            more_sources: targets.len() > 50,
            remote_inventory_available: false,
            backup_inventory_available: false,
            device_copies: vec![],
            retention_devices: Some(retention_devices),
            backup_copies: self.backup_copies(
                &inventory
                    .copies
                    .iter()
                    .filter(|copy| {
                        matches!(copy.kind, CopyKind::ManagedBackup)
                            && copy
                                .sources
                                .iter()
                                .any(|source| targets.contains(&source.idempotency_key()))
                    })
                    .map(|copy| CopyImpact {
                        copy_id: copy.id,
                        disposition: CopyDisposition::PendingBackupRewriteOrInvalidation,
                    })
                    .collect::<Vec<_>>(),
            ),
            original_count: 0,
        };
        if self
            .profile
            .storage()
            .memory_seq()
            .map_err(|_| unavailable())?
            != memory_seq
        {
            return Err(failed());
        }
        self.keep_data_preview(Pending {
            inventory,
            selection: None,
            change: Change::Retention {
                prepared,
                text_sources,
                dependencies,
                attempted: false,
            },
            view,
            deadline: Instant::now() + Duration::from_secs(600),
        })
    }
    pub(super) fn discard_data_preview(&self, token: RunId) -> Result<DesktopView, UiError> {
        let mut book = self.data_controls.try_lock().map_err(|_| unavailable())?;
        if self.backup_for_operation(token).is_some()
            || self
                .profile
                .retention()
                .retention_operation(token)
                .map_err(|_| unavailable())?
                .is_some()
            || book.pending.get(&token).is_some_and(|p| {
                matches!(
                    &p.change,
                    Change::Delete {
                        approval: Some(_),
                        ..
                    } | Change::Retention {
                        attempted: true,
                        ..
                    }
                )
            })
        {
            return Err(error(
                "data_change_started",
                "该请求已开始应用，请继续核对清理状态。",
            ));
        }
        book.pending.remove(&token);
        Ok(DesktopView::DataPreviewDiscarded { token })
    }
    pub(super) fn apply_data_change(&self, token: RunId) -> Result<DesktopView, UiError> {
        if let Some(view) = self.backup_for_operation(token) {
            return Ok(view);
        }
        if let Some(progress) = self.lifecycle.progress(token).map_err(|_| unavailable())? {
            self.profile
                .policy()
                .adopt_deletion_epoch(self.lifecycle.deletion_epoch())
                .map_err(|_| unavailable())?;
            self.invalidate_backup_copies(&progress.copies);
            return self.deletion_data_view(progress);
        }
        if let Some(view) = self.retention_data_view(token, true)? {
            return Ok(view);
        }
        let mut book = self.data_controls.try_lock().map_err(|_| unavailable())?;
        if let Some(view) = self.backup_for_operation(token) {
            return Ok(view);
        }
        if let Some(view) = self.retention_data_view(token, true)? {
            return Ok(view);
        }
        let pending = book
            .pending
            .get_mut(&token)
            .filter(|p| p.deadline > Instant::now())
            .ok_or_else(failed)?;
        match &mut pending.change {
            Change::Backup {
                preview,
                include_originals,
                originals,
                target_stamp,
            } => {
                let receipt = self.create_managed_backup(
                    preview,
                    *include_originals,
                    originals,
                    *target_stamp,
                )?;
                book.pending.remove(&token);
                Ok(receipt)
            }
            Change::Delete {
                preview,
                approval,
                memory_seq,
                target_stamp: expected_targets,
            } => {
                if approval.is_none() {
                    let (mut current, metadata, current_seq) =
                        self.data_inventory(pending.selection.as_ref())?;
                    if target_stamp(&metadata, preview)? != *expected_targets {
                        return Err(failed());
                    }
                    // Unrelated writes need not force a new review. Bind this
                    // same target/copy plan to the freshly verified DB head.
                    let current_revision = current.revision;
                    current.revision = preview.inventory_revision;
                    current.check_preview(preview).map_err(|_| failed())?;
                    if preview.targets.iter().any(|source| {
                        if preview.artifacts
                            == memoweave_domain::ports::LifecycleArtifacts::BinaryOnly
                        {
                            !self.lifecycle.allows_binary(source)
                        } else {
                            !self.lifecycle.allows_source(source)
                        }
                    }) {
                        return Err(failed());
                    }
                    preview.inventory_revision = current_revision;
                    pending.inventory.revision = current_revision;
                    *memory_seq = current_seq;
                    *approval = Some(
                        self.approvals
                            .approve(preview, memoweave_domain::ports::LifecycleAction::Delete)
                            .map_err(|_| failed())?,
                    );
                }
                let result = self.lifecycle.begin_at_memory_seq(
                    &pending.inventory,
                    preview,
                    approval.as_ref().ok_or_else(failed)?,
                    *memory_seq,
                );
                self.profile
                    .policy()
                    .adopt_deletion_epoch(self.lifecycle.deletion_epoch())
                    .map_err(|_| unavailable())?;
                let progress = match result {
                    Ok(progress) => progress,
                    Err(LifecycleError::Stale) => {
                        *approval = None;
                        return Err(failed());
                    }
                    Err(_) => return Err(unavailable()),
                };
                if !progress.local_complete {
                    self.pi.request_global_stop();
                    self.llm.request_global_stop();
                    self.imports.request_global_stop();
                } else {
                    self.sync_imported_doc_timeline_entries();
                    self.semantic.refresh_after_deletion();
                }
                self.invalidate_backup_copies(&progress.copies);
                pending.deadline = Instant::now() + Duration::from_secs(3600);
                self.deletion_data_view(progress)
            }
            Change::Retention {
                prepared,
                text_sources,
                dependencies,
                attempted,
            } => {
                let first_attempt = !*attempted
                    || self.profile.retention().readable_policy_revision().is_ok();
                let current = if first_attempt {
                    self.data_inventory(None)?.0
                } else {
                    pending.inventory.clone()
                };
                let expected = prepared.preview().epochs.clone();
                let stamp = self
                    .profile
                    .policy()
                    .cache_stamp()
                    .map_err(|_| unavailable())?;
                if current.epochs != expected
                    || stamp.epochs != expected
                    || self.lifecycle.deletion_epoch() != expected.deletion
                    || current.revision != prepared.preview().inventory_revision
                {
                    return Err(failed());
                }
                let phone_devices = prepared.phone_devices();
                let mut apply = || {
                    self.pi.request_global_stop();
                    self.llm.request_global_stop();
                    self.imports.request_global_stop();
                    match self.works.cancel_all_and_wait(Duration::from_millis(500)) {
                        Ok(()) | Err(crate::work_registry::WorkError::Pending) => {}
                        Err(_) => return Err(unavailable()),
                    }
                    self.modules.sources.with_dependent_text_scope(text_sources, |actual| {
                        if actual != *dependencies {
                            return Err(failed());
                        }
                        let related_sources = actual
                            .into_iter()
                            .map(|entry| entry.source)
                            .collect::<Vec<_>>();
                        *attempted = true;
                        self.profile
                            .retention()
                            .apply_shorten_with_related_sources(
                                prepared,
                                &current,
                                &related_sources,
                                &|| {
                                    self.profile.policy().cache_is_current(&stamp)
                                        && self.lifecycle.deletion_epoch() == stamp.epochs.deletion
                                },
                            )
                            .map_err(|_| unavailable())
                    })
                    .map_err(|_| unavailable())?
                };
                if first_attempt {
                    self.phone_sync.with_retention_devices(|current| {
                        if phone_devices != Some(current.as_slice()) {
                            return Err(failed());
                        }
                        apply()
                    })?;
                } else {
                    apply()?;
                }
                book.pending.remove(&token);
                self.text_expiry.wake();
                self.retention_data_view(token, true)?
                    .ok_or_else(unavailable)
            }
        }
    }
    fn deletion_data_view(&self, p: DeletionProgress) -> Result<DesktopView, UiError> {
        let days = self
            .profile
            .retention()
            .policy()
            .map_err(|_| unavailable())?
            .work_days;
        Ok(DesktopView::DataProgress {
            progress: self.deletion_data_progress(p, days),
        })
    }
    fn deletion_data_progress(&self, p: DeletionProgress, work_days: u32) -> DataChangeProgress {
        let count = |kind| {
            p.copies
                .iter()
                .filter(|copy| copy.disposition == kind)
                .count() as u32
        };
        let completed_local = p
            .receipts
            .iter()
            .filter(|receipt| receipt.complete && !p.pending_modules.contains(&receipt.module_id))
            .map(|receipt| receipt.module_id.clone())
            .collect();
        let device_copies = self
            .phone_sync
            .deletion_copy_status(Some(p.operation_id), &p.device_targets)
            .unwrap_or_default();
        let confirmed = device_copies
            .iter()
            .filter(|copy| copy.confirmed_targets == copy.target_count)
            .count() as u32;
        let pending_devices = count(CopyDisposition::PendingDeviceAcknowledgement)
            .max(device_copies.len() as u32)
            - confirmed;
        let backup_copies = self.backup_copies(&p.copies);
        DataChangeProgress {
            token: p.operation_id,
            kind: "deletion".into(),
            read_restricted: p.durable_tombstone,
            local_cleanup_complete: p.local_complete,
            pending: p.pending_modules,
            independent_files: count(CopyDisposition::OutsideManagedBoundary),
            work_days,
            pending_devices,
            pending_backups: backup_copies
                .iter()
                .filter(|copy| !copy.key_invalidated)
                .count() as u32,
            completed_local,
            remote_inventory_available: false,
            backup_inventory_available: false,
            device_copies,
            retention_devices: None,
            backup_copies,
        }
    }
    fn retention_data_progress(
        &self,
        status: RetentionOperationStatus,
    ) -> Result<DataChangeProgress, UiError> {
        let count = |kind| {
            status
                .copies
                .iter()
                .filter(|copy| copy.disposition == kind)
                .count() as u32
        };
        let mut pending = Vec::new();
        if status.pending_text {
            pending.push("到期文字与关联解析版本清理".into());
        }
        if status.pending_other_records {
            pending.push("到期业务记录清理".into());
        }
        let backup_copies = self.backup_copies(&status.copies);
        let retention_devices = status.phone_devices.as_deref()
            .map(|devices| self.phone_sync.retention_cache_status(devices, Some(status.policy_revision)))
            .transpose()?;
        let pending_cache_checks = retention_devices.iter().flatten()
            .filter(|device| !device.tasks_confirmed || !device.timeline_confirmed).count() as u32;
        Ok(DataChangeProgress {
            token: status.operation,
            kind: "retention".into(),
            read_restricted: true,
            local_cleanup_complete: pending.is_empty(),
            pending,
            independent_files: count(CopyDisposition::OutsideManagedBoundary),
            pending_devices: count(CopyDisposition::PendingDeviceAcknowledgement) + pending_cache_checks,
            pending_backups: backup_copies
                .iter()
                .filter(|copy| !copy.key_invalidated)
                .count() as u32,
            completed_local: status
                .completed_local
                .into_iter()
                .map(|owner| owner.module_id().to_owned())
                .collect(),
            work_days: status.work_days,
            remote_inventory_available: false,
            backup_inventory_available: false,
            device_copies: vec![],
            retention_devices,
            backup_copies,
        })
    }
    fn retention_data_view(
        &self,
        token: RunId,
        invalidate_backups: bool,
    ) -> Result<Option<DesktopView>, UiError> {
        self
            .profile
            .retention()
            .retention_operation(token)
            .map_err(|_| unavailable())?
            .map(|status| {
                if invalidate_backups {
                    self.invalidate_backup_copies(&status.copies);
                }
                self.retention_data_progress(status).map(|progress| DesktopView::DataProgress { progress })
            })
            .transpose()
    }
    pub(super) fn data_change_status(&self, token: RunId) -> Result<DesktopView, UiError> {
        if let Some(view) = self.backup_for_operation(token) {
            return Ok(view);
        }
        if let Some(progress) = self.lifecycle.progress(token).map_err(|_| unavailable())? {
            return self.deletion_data_view(progress);
        }
        if let Some(view) = self.retention_data_view(token, false)? {
            return Ok(view);
        }
        let book = self.data_controls.try_lock().map_err(|_| unavailable())?;
        if book
            .pending
            .get(&token)
            .is_some_and(|p| p.deadline > Instant::now())
        {
            return Err(error(
                "data_change_not_started",
                "请先核对预览，再决定是否应用。",
            ));
        }
        self.retention_data_view(token, false)?.ok_or_else(failed)
    }
    pub(super) fn retry_data_cleanup(&self, token: RunId) -> Result<DesktopView, UiError> {
        if self
            .lifecycle
            .progress(token)
            .map_err(|_| unavailable())?
            .is_none()
        {
            let view = self.retention_data_view(token, true)?.ok_or_else(failed)?;
            self.text_expiry.wake();
            return Ok(view);
        }
        self.profile
            .policy()
            .adopt_deletion_epoch(self.lifecycle.deletion_epoch())
            .map_err(|_| unavailable())?;
        let progress = self.lifecycle.resume(token).map_err(|_| unavailable())?;
        self.invalidate_backup_copies(&progress.copies);
        self.acknowledge_startup_cleanup(&progress)?;
        self.deletion_data_view(progress)
    }
}
