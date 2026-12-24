//! Explicit durable batch admission, then one bounded local parser at a time.
use super::*;
use crate::native_batch::BatchStaging;
use memoweave_ingestion::{batch_jobs::*, import_selection::*};

struct Release {
    owner: Arc<DesktopImports>,
    id: RunId,
}
impl Drop for Release {
    fn drop(&mut self) {
        if let Ok(mut active) = self.owner.active.lock() {
            active.remove(&self.id);
        }
    }
}
impl DesktopImports {
    pub(crate) fn has_batch(&self,id:RunId)->Result<bool,UiError>{self.batches.contains(id).map_err(|_|failed())}
    pub(crate) fn activity_ids(&self,start_ms:i64,end_ms:i64,known_ms:i64)->Result<Vec<RunId>,UiError>{
        if !self.profile.memory_allowed(Stage::QueryDisplay){return Err(failed());}
        self.batches.activity_ids(start_ms,end_ms,known_ms).map_err(|_|failed())
    }
    pub fn document_versions(
        &self,
        sources: &[SourceRef],
    ) -> Result<memoweave_ingestion::document_versions::VersionSnapshot, UiError> {
        if sources.len() > 16 {
            return Err(failed());
        }
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        let live = || {
            self.profile.memory_allowed(Stage::QueryDisplay)
                && self.profile.policy().cache_is_current(&stamp)
        };
        for source in sources {
            let record = self
                .sources
                .current(source, &UseScope::LongTerm)
                .map_err(|_| failed())?;
            if self.profile.memory_allowed(Stage::Persist) {
                let _ = self.sources.register_document_version(
                    source,
                    &record.revision,
                    &stamp.epochs,
                    live,
                );
            }
        }
        self.sources.document_versions(sources, live).map_err(|_| {
            error(
                "versions_changed",
                "版本资料已变化或暂不可读，请刷新后核对。",
            )
        })
    }
    pub fn stop_batches(&self) {
        self.batch_stopping.store(true, Ordering::Release);
        if let Ok(rows) = self.active.lock() {
            for a in rows.values() {
                a.cancel.store(true, Ordering::Release);
            }
        }
    }
    pub fn batch(&self, id: RunId) -> Result<ImportBatch, UiError> {
        self.batches.get(id).map_err(|_| failed())
    }
    pub fn display_batch(&self, id: RunId) -> Result<ImportBatch, UiError> {
        let mut batch = self.batch(id)?;
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        for item in &mut batch.items {
            let Some(metadata) = &item.metadata else {
                continue;
            };
            let resource = Resource {
                channel: match metadata.format.as_str() {
                    "wav" | "mp3" | "flac" | "ogg_opus" => Channel::ImportedAudio,
                    "png" | "jpeg" => Channel::ImportedImage,
                    _ => Channel::File,
                },
                id: format!("root-import-{}", item.source.stream_id),
            };
            let permitted = self
                .profile
                .policy()
                .decide(
                    &ScopeQuery {
                        stage: Stage::QueryDisplay,
                        resource,
                        purpose: "work_memory".into(),
                        use_scope: UseScope::LongTerm,
                        route: DataRoute::LocalProcess,
                        epochs: stamp.epochs.clone(),
                    },
                    chrono::Utc::now(),
                )
                .is_ok_and(|d| d.allowed);
            let source_access = matches!(
                item.state,
                BatchItemState::AwaitingBytes | BatchItemState::MissingInput
            ) || self
                .sources
                .current(&item.source, &UseScope::LongTerm)
                .is_ok();
            if !permitted || !source_access {
                item.metadata = None;
                item.result = None;
                item.gap_reasons.clear();
            } else {
                let needs_hydration = item.gap_reasons.is_empty()
                    && (item.result.as_ref().is_some_and(|r| r.gaps > 0)
                        || item.state == BatchItemState::Partial);
                if needs_hydration
                    && let Ok(view) = self.sources.view(&item.source, &UseScope::LongTerm)
                {
                    let hydrated = memoweave_ingestion::extract_gap_reasons_from_view(&view);
                    if !hydrated.is_empty() {
                        if let Some(res) = item.result.as_mut() {
                            res.gap_reasons = hydrated.clone();
                        }
                        item.gap_reasons = hydrated;
                    }
                }
            }
        }
        if !self.profile.policy().cache_is_current(&stamp)
            || !self.profile.memory_allowed(Stage::QueryDisplay)
        {
            return Err(failed());
        }
        Ok(batch)
    }
    pub fn batches(&self) -> Result<Vec<BatchOverview>, UiError> {
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Ok(vec![]);
        }
        Ok(self
            .batches
            .ids()
            .map_err(|_| failed())?
            .into_iter()
            .filter_map(|id| self.batches.overview(id).ok())
            .collect())
    }
    pub fn cancel_batch(&self, id: RunId) -> Result<ImportBatch, UiError> {
        let batch = self.batch(id)?;
        self.batches.cancel(&batch).map_err(|_| failed())?;
        for item in &batch.items {
            self.cancel(item.id)?;
        }
        self.batch(id)
    }
    pub fn retry_batch(self: &Arc<Self>, id: RunId) -> Result<ImportBatch, UiError> {
        let batch = self.batch(id)?;
        if batch.cancelled {
            return Err(error(
                "batch_cancelled",
                "此批次已取消，请重新选择需要导入的资料。",
            ));
        }
        for item in batch
            .items
            .iter()
            .filter(|i| matches!(i.state, BatchItemState::Failed | BatchItemState::Partial))
        {
            let now = self.batch(id)?;
            if self
                .sources
                .current(&item.source, &UseScope::LongTerm)
                .is_ok()
            {
                self.batches
                    .transition(&now, item.id, item.state, BatchItemState::Queued, None)
                    .map_err(|_| failed())?;
            }
        }
        self.start_batch(id)?;
        self.batch(id)
    }
    pub fn retry_item(
        self: &Arc<Self>,
        batch_id: RunId,
        source: SourceRef,
    ) -> Result<ImportBatch, UiError> {
        source
            .validate()
            .map_err(|_| error("invalid_request", "来源标识无效，请刷新后重试。"))?;
        if !self.profile.memory_allowed(Stage::QueryDisplay) {
            return Err(error("memory_not_enabled", "请先开启本机工作记忆。"));
        }
        if !self.batches.contains(batch_id).map_err(|_| failed())? {
            return Err(error(
                "batch_not_found",
                "未找到该导入批次，请刷新列表后重试。",
            ));
        }
        {
            let workers = self.batch_workers.lock().map_err(|_| failed())?;
            if !workers.contains(&batch_id) && workers.len() >= 2 {
                return Err(error("batch_busy", "已有两批资料正在处理，请稍后重试。"));
            }
        }
        let mut requeued = false;
        for _ in 0..4 {
            let now = self.batch(batch_id)?;
            if now.cancelled {
                return Err(error(
                    "batch_cancelled",
                    "此批次已取消，请重新选择需要导入的资料。",
                ));
            }
            let Some(item) = now.items.iter().find(|i| i.source == source) else {
                return Err(error(
                    "batch_item_not_found",
                    "未在该批次中找到对应文件条目，请刷新后重试。",
                ));
            };
            match item.state {
                BatchItemState::Failed | BatchItemState::Partial => {}
                BatchItemState::Parsed => {
                    return Err(error(
                        "item_already_parsed",
                        "该文件已解析完成，无需重试。",
                    ));
                }
                BatchItemState::Queued
                | BatchItemState::Running
                | BatchItemState::AwaitingBytes => {
                    return Err(error(
                        "item_in_progress",
                        "该文件正在等待或解析中，请稍候。",
                    ));
                }
                BatchItemState::Cancelled => {
                    return Err(error(
                        "item_cancelled",
                        "该文件已取消导入，请重新选择需要导入的资料。",
                    ));
                }
                BatchItemState::MissingInput | BatchItemState::Removed => {
                    return Err(error(
                        "item_source_missing",
                        "该文件的原始资料已缺失或被移除，请重新选择导入。",
                    ));
                }
            }
            if self
                .sources
                .current(&item.source, &UseScope::LongTerm)
                .is_err()
            {
                return Err(error(
                    "item_source_missing",
                    "该文件的原始资料已不可读取，请重新选择导入。",
                ));
            }
            if self
                .batches
                .transition(&now, item.id, item.state, BatchItemState::Queued, None)
                .is_ok()
            {
                requeued = true;
                break;
            }
        }
        if !requeued {
            return Err(failed());
        }
        self.start_batch(batch_id)?;
        self.batch(batch_id)
    }
    pub fn adopt_batch(
        self: &Arc<Self>,
        staging: &BatchStaging,
        id: RunId,
        purpose: ImportUse,
        expected: u64,
    ) -> Result<ImportBatch, UiError> {
        if !self.ready() {
            return Err(error("import_not_ready", "本地资料解析组件尚未配置。"));
        }
        if purpose == ImportUse::ThisQuestion {
            return Err(error("invalid_arguments", "批量导入用于背景资料或模板。"));
        }
        let _serial = self
            .serial
            .try_lock()
            .map_err(|_| error("import_busy", "资料正在保存，请稍后重试。"))?;
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error("memory_not_enabled", "请先开启本机工作记忆。"));
        }
        let snapshot = self.profile.policy().snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected {
            return Err(error("settings_changed", "授权已变化，请刷新后再导入。"));
        }
        let selection = staging.preview(id)?;
        if selection.files.is_empty() {
            return Err(error("batch_empty", "这批资料没有可导入的文件。"));
        }
        let bytes = selection.files.iter().map(|file| file.bytes).sum();
        let mut capacity = self.profile.reserve_import_storage(bytes)?;
        let sources: Vec<_> = selection
            .files
            .iter()
            .map(|_| SourceRef {
                device_id: self.profile.identity().device,
                stream_id: StreamId::new(),
                sequence: 1,
            })
            .collect();
        let resources: Vec<_> = selection
            .files
            .iter()
            .zip(&sources)
            .map(|(f, s)| Resource {
                channel: match f.format.as_str() {
                    "wav" | "mp3" | "flac" | "ogg_opus" => Channel::ImportedAudio,
                    "png" | "jpeg" => Channel::ImportedImage,
                    _ => Channel::File,
                },
                id: format!("root-import-{}", s.stream_id),
            })
            .collect();
        let mut grants = snapshot.grants;
        memoweave_policy::compact_grants(&mut grants, mark().utc);
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: resources.iter().cloned().collect(),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
        for resource in &resources {
            crate::agent_background::extend(&mut grants, resource);
            crate::import_memory_policy::extend(&mut grants, resource);
        }
        let epochs = self
            .profile
            .policy()
            .replace_grants(expected, grants, "explicit-native-batch-adoption")
            .map_err(|_| failed())?;
        let batch_purpose = if purpose == ImportUse::Template {
            ImportPurpose::Template
        } else {
            ImportPurpose::Background
        };
        self.batches
            .begin(
                &selection,
                &sources,
                batch_purpose.clone(),
                epochs.clone(),
                chrono::Utc::now().timestamp_millis(),
            )
            .map_err(|_| failed())?;
        for ((file, source), resource) in selection.files.iter().zip(sources).zip(resources) {
            let state = self.batch(id)?;
            if state.cancelled {
                break;
            }
            let result = (|| {
                let frozen = staging.take_file(id, file.id)?;
                let now = mark();
                let pending = Availability::Unavailable {
                    reason: UnavailableReason::Pending,
                };
                let record = SourceRecord {
                    schema_version: 1,
                    source,
                    revision: RevisionRef {
                        entity_id: EntityId::new(),
                        revision_id: RevisionId::new(),
                        number: 1,
                    },
                    kind: frozen.format().source_kind(),
                    resource,
                    // Keep the frozen selection's relative name. A leaf-only
                    // name loses folder identity and cannot match its ledger.
                    display_name: file.name.clone(),
                    mime_type: frozen.mime().into(),
                    content_sha256: frozen.sha256().into(),
                    content_bytes: frozen.bytes().len() as u64,
                    time: TemporalContext {
                        occurred: OccurrenceTime::Unknown {
                            reason: UnknownTimeReason::NotProvided,
                        },
                        captured_at: frozen.captured_at().clone(),
                        received_at: now.clone(),
                        recorded_at: now,
                        valid: None,
                        monotonic: None,
                    },
                    provenance: None,
                    purpose: batch_purpose.clone(),
                    use_scope: UseScope::LongTerm,
                    availability: SourceAvailability {
                        raw: Availability::Available,
                        transcript: pending.clone(),
                        excerpt: pending.clone(),
                        image: pending,
                    },
                    processing: ProcessingState::Received,
                    lifecycle: SourceLifecycle::Active,
                    epochs: epochs.clone(),
                };
                self.register_retention(&record)?;
                let cancel = Arc::new(AtomicBool::new(false));
                self.active.lock().map_err(|_| failed())?.insert(
                    file.id,
                    Admission {
                        record: record.clone(),
                        epochs: epochs.clone(),
                        cancel: cancel.clone(),
                    },
                );
                let _release = Release {
                    owner: self.clone(),
                    id: file.id,
                };
                let own = self.clone();
                let expected_epochs = epochs.clone();
                let batch = id;
                let item = file.id;
                let gate: crate::work_registry::WorkGate = Arc::new(move || {
                    !cancel.load(Ordering::Acquire)
                        && own.profile.memory_allowed(Stage::Persist)
                        && own
                            .profile
                            .policy()
                            .cache_stamp()
                            .is_ok_and(|s| s.epochs == expected_epochs)
                        && own.batches.permits_item(batch, item, false)
                });
                self.works
                    .execute(UseScope::LongTerm, gate, |_| {
                        self.sources
                            .accept(record, frozen.bytes())
                            .map_err(|_| failed())
                    })
                    .map_err(|_| failed())??;
                Ok::<_, UiError>(())
            })();
            capacity.release(file.bytes);
            let latest = self.batch(id)?;
            if !latest.cancelled {
                self.batches
                    .transition(
                        &latest,
                        file.id,
                        BatchItemState::AwaitingBytes,
                        if result.is_ok() {
                            BatchItemState::Queued
                        } else {
                            BatchItemState::Failed
                        },
                        None,
                    )
                    .map_err(|_| failed())?;
            }
        }
        drop(capacity);
        staging.discard(id)?;
        drop(_serial);
        self.start_batch(id)?;
        self.batch(id)
    }
    pub fn recover_batches(self: &Arc<Self>) -> Result<(), UiError> {
        if !self.ready() || !self.profile.memory_allowed(Stage::Parse) {
            return Ok(());
        }
        let epochs = self.profile.policy().cache_stamp().map_err(|_| failed())?.epochs;
        self.batches.recover_native_receipts(&self.sources, &epochs, |record| {
            self.profile.memory_allowed(Stage::Persist)
                && self.profile.policy().cache_stamp().is_ok_and(|s| s.epochs == epochs)
                && self.profile.policy().decide(&ScopeQuery { stage: Stage::Persist, resource: record.resource.clone(),
                    purpose: "work_memory".into(), use_scope: UseScope::LongTerm, route: DataRoute::LocalProcess, epochs: epochs.clone() }, chrono::Utc::now()).is_ok_and(|d| d.allowed)
        }).map_err(|_| failed())?;
        for id in self.batches.ids().map_err(|_| failed())? {
            // Other pending batches wait for either of the bounded workers.
            let _ = self.start_batch(id);
        }
        Ok(())
    }
    fn start_batch(self: &Arc<Self>, id: RunId) -> Result<(), UiError> {
        if self.batch_stopping.load(Ordering::Acquire) {
            return Err(failed());
        }
        let batch = self.batch(id)?;
        if batch.cancelled
            || !batch.items.iter().any(|i| {
                matches!(
                    i.state,
                    BatchItemState::Queued
                        | BatchItemState::Running
                        | BatchItemState::AwaitingBytes
                )
            })
        {
            return Ok(());
        }
        {
            let mut workers = self.batch_workers.lock().map_err(|_| failed())?;
            if workers.contains(&id) {
                return Ok(());
            }
            if workers.len() >= 2 {
                return Err(error("batch_busy", "已有两批资料正在处理，请稍后重试。"));
            }
            workers.insert(id);
        }
        let weak = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("durable-import-batch".into())
            .spawn(move || {
                loop {
                    let Some(owner) = weak.upgrade() else { return };
                    let Ok(batch) = owner.batch(id) else { break };
                    if owner.batch_stopping.load(Ordering::Acquire)
                        || batch.cancelled
                        || !owner.profile.memory_allowed(Stage::Parse)
                    {
                        break;
                    }
                    let Some(item) = batch
                        .items
                        .iter()
                        .find(|i| {
                            matches!(
                                i.state,
                                BatchItemState::AwaitingBytes
                                    | BatchItemState::Running
                                    | BatchItemState::Queued
                            )
                        })
                        .cloned()
                    else {
                        break;
                    };
                    let Ok(_serial) = owner.serial.try_lock() else {
                        drop(owner);
                        std::thread::sleep(std::time::Duration::from_millis(100));
                        continue;
                    };
                    if item.state == BatchItemState::AwaitingBytes {
                        let state = if owner
                            .sources
                            .current(&item.source, &UseScope::LongTerm)
                            .is_ok()
                        {
                            BatchItemState::Queued
                        } else {
                            BatchItemState::MissingInput
                        };
                        if owner
                            .batches
                            .transition(&batch, item.id, item.state, state, None)
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    if item.state == BatchItemState::Running {
                        if owner
                            .batches
                            .transition(&batch, item.id, item.state, BatchItemState::Queued, None)
                            .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                    if owner
                        .batches
                        .transition(&batch, item.id, item.state, BatchItemState::Running, None)
                        .is_err()
                    {
                        break;
                    }
                    let result = owner.process_batch_item(id, &item, batch.purpose.clone());
                    if owner.batch_stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(current) = owner.batch(id) else { break };
                    if current.cancelled {
                        break;
                    }
                    let (state, result) = match result {
                        Ok(r) => (
                            if memoweave_ingestion::has_warning_gaps(
                                r.units,
                                r.gaps,
                                &r.gap_reasons,
                            ) {
                                BatchItemState::Partial
                            } else {
                                BatchItemState::Parsed
                            },
                            Some(BatchItemResult {
                                revision: r.revision,
                                units: r.units,
                                gaps: r.gaps,
                                processing_ms: r.processing_ms,
                                gap_reasons: r.gap_reasons,
                            }),
                        ),
                        Err(_) => (BatchItemState::Failed, None),
                    };
                    if owner
                        .batches
                        .transition(&current, item.id, BatchItemState::Running, state, result)
                        .is_err()
                    {
                        break;
                    }
                }
                if let Some(owner) = weak.upgrade()
                    && let Ok(mut workers) = owner.batch_workers.lock()
                {
                    workers.remove(&id);
                    drop(workers);
                    if !owner.batch_stopping.load(Ordering::Acquire) {
                        let _ = owner.recover_batches();
                    }
                }
            })
            .is_err()
        {
            self.batch_workers.lock().map_err(|_| failed())?.remove(&id);
            return Err(failed());
        }
        Ok(())
    }
    fn process_batch_item(
        self: &Arc<Self>,
        batch: RunId,
        item: &BatchItem,
        purpose: ImportPurpose,
    ) -> Result<ImportAdoption, UiError> {
        let client = self.client.clone().ok_or_else(failed)?;
        let saved = self
            .sources
            .current(&item.source, &UseScope::LongTerm)
            .map_err(|_| failed())?;
        let file: BatchFileSelection = item.metadata.clone().ok_or_else(failed)?;
        if saved.content_sha256 != file.sha256 || saved.content_bytes != file.bytes {
            return Err(failed());
        }
        let format: ImportFormat =
            serde_json::from_value(serde_json::json!(file.format)).map_err(|_| failed())?;
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active.lock().map_err(|_| failed())?.insert(
            item.id,
            Admission {
                record: saved.clone(),
                epochs: epochs.clone(),
                cancel: cancel.clone(),
            },
        );
        let _release = Release {
            owner: self.clone(),
            id: item.id,
        };
        let owner = self.clone();
        let expected = epochs.clone();
        let item_id = item.id;
        let gate: crate::work_registry::WorkGate = Arc::new(move || {
            !owner.batch_stopping.load(Ordering::Acquire)
                && !cancel.load(Ordering::Acquire)
                && owner.profile.memory_allowed(Stage::Parse)
                && owner
                    .profile
                    .policy()
                    .cache_stamp()
                    .is_ok_and(|s| s.epochs == expected)
                && owner.batches.permits_item(batch, item_id, true)
        });
        self.works
            .execute(UseScope::LongTerm, gate.clone(), |permit| {
                let raw = zeroize::Zeroizing::new(
                    self.sources
                        .raw_bytes(&item.source, &UseScope::LongTerm)
                        .map_err(|_| failed())?,
                );
                self.process_saved(
                    item.id,
                    if purpose == ImportPurpose::Template {
                        ImportUse::Template
                    } else {
                        ImportUse::Background
                    },
                    saved,
                    &raw,
                    format,
                    epochs,
                    client,
                    gate,
                    permit,
                    Some(RunId::new()),
                )
            })
            .map_err(|_| failed())?
    }
}
