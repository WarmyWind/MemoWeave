//! Explicit native adoption and actual local parsing. The parser receives only
//! frozen selected bytes; its output remains MemoryPending until understanding.
use crate::{
    import_jobs::*, native_import::ImportStaging, profile::LocalProfile,
    work_registry::RootWorkRegistry,
};
use memoweave_desktop::{ImportAdoption, ImportUse, UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::{importers::*, *};
use memoweave_job_runtime::*;
use memoweave_lifecycle::retention::*;
use memoweave_model_gateway::ModelProvider;
use memoweave_policy::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[path = "desktop_batch_imports.rs"]
mod batch_imports;
#[path = "desktop_question_inputs.rs"]
mod question_inputs;
#[path = "session_import_activity.rs"]
mod session_activity;
fn failed() -> UiError {
    error("import_failed", "资料尚未完成解析，请核对资料状态后重试。")
}
fn parse_error(err: ImportError) -> UiError {
    match err {
        ImportError::ParseFailed(code) => match code.as_str() {
            "pdf_parser_unavailable" => error(
                "pdf_parser_unavailable",
                "当前环境的本机 PDF 解析组件未就绪，暂不能解析 PDF；文本、Word、图片与音频不受影响。",
            ),
            "audio_duration_limit" => error(
                "audio_duration_limit",
                "音频时长超出单次导入上限，请分段后重试。",
            ),
            "source_byte_limit" | "format_or_size_limit" => error(
                "import_size_limit",
                "文件体积或格式超出本机导入上限。",
            ),
            "docx_active_content"
            | "xml_dtd_forbidden"
            | "docx_unsafe_member"
            | "unsafe_pdfium_features" => error(
                "import_unsafe_content",
                "检测到不受支持的活动脚本或外部引用，出于安全已拒绝解析。",
            ),
            "binary_not_text" => error("import_binary_text", "文件不是有效的 UTF-8 纯文本。"),
            "empty_document" | "empty_text" | "no_text_extracted" => error(
                "import_empty_document",
                "未从该文件中提取到可阅读的文字内容，请确认文件非空白或未加密。",
            ),
            "encrypted_pdf" | "password_protected" => error(
                "import_encrypted",
                "该文件受密码保护，当前无法直接解析；解除密码后可重新导入。",
            ),
            "unsupported_format" | "unsupported_extension" => error(
                "import_unsupported_format",
                "暂不支持解析该文件格式，当前支持文本、Word、PDF、图片与音频。",
            ),
            "corrupted_archive" | "invalid_zip" | "archive_limit" | "zip_bomb" => error(
                "import_corrupted_archive",
                "该文档压缩结构异常或已损坏，出于安全已停止解析，请确认文件完整后重试。",
            ),
            "ocr_unavailable" | "asr_unavailable" => error(
                "import_worker_unavailable",
                "本机识别组件暂未就绪，请稍候或前往设置检查本机运行组件状态。",
            ),
            _ => error(
                "import_failed",
                "该资料未能完成解析，请确认文件完整且未加密后重试。",
            ),
        },
        ImportError::Timeout => error("import_timeout", "资料解析超时，请缩小文件或分段后重试。"),
        ImportError::Revoked => error("import_cancelled", "资料读取已取消，原权限与数据保持安全。"),
        ImportError::NotReady => error("import_not_ready", "本地资料解析组件暂未就绪。"),
        ImportError::Invalid => failed(),
    }
}
fn mark() -> TimeMark {
    TimeMark {
        utc: chrono::Utc::now(),
        original_timezone: "Asia/Shanghai".into(),
        uncertainty_ms: 0,
    }
}
fn reported_processing_ms(parsed: &ImportResult) -> u64 {
    parsed.processing_ms.saturating_add(
        parsed.metadata["ocr"]["processing_ms"]
            .as_u64()
            .unwrap_or(0),
    )
}
struct Admission {
    record: SourceRecord,
    epochs: Epochs,
    cancel: Arc<AtomicBool>,
}
pub struct DesktopImports {
    #[cfg(test)]
    pub(super) session_import_hook: Mutex<Option<session_activity::SessionImportHook>>,
    profile: Arc<LocalProfile>,
    sources: Arc<SourceStore>,
    works: Arc<RootWorkRegistry>,
    staging: ImportStaging,
    client: Option<Arc<ImportWorkerClient>>,
    jobs: Arc<JobRuntime>,
    active: Mutex<BTreeMap<RunId, Admission>>,
    batches: memoweave_ingestion::batch_jobs::BatchJobs,
    batch_workers: Mutex<BTreeSet<RunId>>,
    batch_stopping: AtomicBool,
    serial: Mutex<()>,
    monitor: Arc<dyn Fn(ImportProgress) + Send + Sync>,
    temporary: Arc<crate::temporary_runs::TemporaryRuns>,
    temporary_files: Mutex<BTreeMap<RunId, (RunId, SourceRef, u64)>>,
    question_inputs: Mutex<BTreeMap<RunId, QuestionInputs>>,
    ocr: Mutex<Option<Arc<memoweave_model_gateway::LocalProvider>>>,
    ocr_state: Mutex<&'static str>,
    index: Arc<memoweave_retrieval::FulltextIndex>,
    index_authority: Arc<crate::desktop_import_index::ImportIndexAuthority>,
    observations: std::sync::OnceLock<Arc<crate::desktop_observations::NativeObservations>>,
    pub(super) speech: Arc<crate::desktop_import_speech::ImportSpeech>,
}
struct QuestionInput {
    id: RunId,
    run: RunId,
    source: SourceRef,
    revision: RevisionRef,
}
struct QuestionInputs {
    retained_bytes: u64,
    inputs: Vec<QuestionInput>,
    resolved: Option<Vec<memoweave_retrieval::cache::ContextInput>>,
}
impl DesktopImports {
    pub fn new(
        profile: Arc<LocalProfile>,
        sources: Arc<SourceStore>,
        works: Arc<RootWorkRegistry>,
        client: Option<Arc<ImportWorkerClient>>,
        monitor: Arc<dyn Fn(ImportProgress) + Send + Sync>,
        temporary: Arc<crate::temporary_runs::TemporaryRuns>,
        index: crate::desktop_import_index::ImportIndexPort,
    ) -> Result<Arc<Self>, UiError> {
        let jobs = Arc::new(
            JobRuntime::new(
                profile
                    .storage()
                    .module_writer("STO")
                    .map_err(|_| failed())?,
                profile.storage().read_view(),
                2,
                240000,
            )
            .map_err(|_| failed())?,
        );
        jobs.recover(chrono::Utc::now().timestamp_millis())
            .map_err(|_| failed())?;
        let authority = profile.clone();
        let batches = memoweave_ingestion::batch_jobs::BatchJobs::new(
            profile
                .storage()
                .module_writer("ING")
                .map_err(|_| failed())?,
            profile.storage().read_view(),
            Arc::new(move |_| authority.memory_allowed(Stage::QueryDisplay)),
        );
        Ok(Arc::new(Self {
            #[cfg(test)]
            session_import_hook: Mutex::new(None),
            profile,
            sources,
            works,
            staging: ImportStaging::new()?,
            client,
            jobs,
            active: Mutex::new(BTreeMap::new()),
            batches,
            batch_workers: Mutex::new(BTreeSet::new()),
            batch_stopping: AtomicBool::new(false),
            serial: Mutex::new(()),
            monitor,
            temporary,
            temporary_files: Mutex::new(BTreeMap::new()),
            question_inputs: Mutex::new(BTreeMap::new()),
            ocr: Mutex::new(None),
            ocr_state: Mutex::new("not_configured"),
            index: index.index,
            index_authority: index.authority,
            observations: std::sync::OnceLock::new(),
            speech: crate::desktop_import_speech::ImportSpeech::new(),
        }))
    }
    pub(crate) fn set_observations(
        &self,
        observations: Arc<crate::desktop_observations::NativeObservations>,
    ) {
        let _ = self.observations.set(observations);
    }
    #[cfg(test)]
    pub(crate) fn observations_for_test(
        &self,
    ) -> Option<&Arc<crate::desktop_observations::NativeObservations>> {
        self.observations.get()
    }
    pub fn ready(&self) -> bool {
        self.client.is_some()
    }
    #[cfg(test)]
    pub(crate) fn batches_store_for_test(&self) -> &memoweave_ingestion::batch_jobs::BatchJobs {
        &self.batches
    }
    pub(crate) fn request_global_stop(&self){if let Ok(active)=self.active.try_lock(){for row in active.values(){row.cancel.store(true,Ordering::Release);}}}
    pub(crate) fn control_quiescent(&self)->bool{self.active.try_lock().is_ok_and(|active|active.is_empty())}
    pub(crate) fn long_term_processing(&self) -> bool {
        self.works.long_term_active_count().map_or(true, |n| n > 0)
    }
    pub(crate) fn analysis_source_current(
        &self,
        source: &SourceRef,
        revision: &RevisionRef,
    ) -> bool {
        self.sources
            .current(source, &UseScope::LongTerm)
            .is_ok_and(|r| r.revision == *revision && r.lifecycle == SourceLifecycle::Active)
    }
    pub fn image_text_state(&self) -> Result<String, UiError> {
        Ok(self.ocr_state.lock().map_err(|_| failed())?.to_string())
    }
    pub(crate) fn ocr_provider(
        &self,
    ) -> Result<Option<Arc<memoweave_model_gateway::LocalProvider>>, UiError> {
        Ok(self.ocr.lock().map_err(|_| failed())?.clone())
    }
    pub fn install_ocr(
        &self,
        provider: Arc<memoweave_model_gateway::LocalProvider>,
    ) -> Result<(), UiError> {
        if provider.capability() != memoweave_model_gateway::Capability::Ocr {
            return Err(failed());
        }
        let mut slot = self.ocr.lock().map_err(|_| failed())?;
        if slot.is_some() {
            return Err(error("ocr_already_configured", "图片文字识别已配置。"));
        }
        *slot = Some(provider);
        *self.ocr_state.lock().map_err(|_| failed())? = "ready";
        Ok(())
    }
    pub fn start_ocr_configuration(
        self: &Arc<Self>,
        root: std::path::PathBuf,
        python: std::path::PathBuf,
    ) -> Result<(), UiError> {
        if !root.is_absolute() || !python.is_absolute() {
            return Err(error(
                "invalid_arguments",
                "图片识别组件与运行环境需使用本地绝对位置。",
            ));
        }
        let mut state = self.ocr_state.lock().map_err(|_| failed())?;
        if *state != "not_configured" {
            return Err(failed());
        }
        *state = "checking";
        drop(state);
        let own = Arc::downgrade(self);
        if std::thread::Builder::new()
            .name("image-text-component-validation".into())
            .spawn(move || {
                let result = memoweave_model_gateway::LocalProvider::open(
                    memoweave_model_gateway::config_for_install(&root, python, "ocr"),
                );
                let Some(owner) = own.upgrade() else { return };
                let result = result
                    .map_err(|_| failed())
                    .and_then(|p| owner.install_ocr(Arc::new(p)));
                if result.is_err()
                    && let Ok(mut state) = owner.ocr_state.lock()
                {
                    *state = "failed";
                }
            })
            .is_err()
        {
            *self.ocr_state.lock().map_err(|_| failed())? = "failed";
            return Err(failed());
        }
        Ok(())
    }
    fn recognize_image(
        &self,
        job: &BoundImportJob,
        raw: &[u8],
        parsed: &mut ImportResult,
        cancel: &AtomicBool,
    ) -> Result<(), UiError> {
        if job.input().source.kind != SourceKind::ImportedImage {
            return Ok(());
        }
        let provider = self.ocr.lock().map_err(|_| failed())?.clone();
        let Some(provider) = provider else {
            return Ok(());
        };
        if let Err(error) = job.enrich_image(&provider, raw, parsed, cancel) {
            if matches!(error, ImportError::Revoked)
                || cancel.load(Ordering::Acquire)
                || !job.is_live()
            {
                return Err(failed());
            }
            // Keep received bytes and the parser's explicit Pending text gap.
            parsed.metadata["ocr_status"] = serde_json::json!("local_recognition_unavailable");
            parsed.gap_reasons = vec![ImportGapReason::ocr_partial(
                Some("本机图片 OCR 识别未完成".into()),
                1,
            )];
            if let Ok(val) = serde_json::to_value(&parsed.gap_reasons) {
                parsed.metadata["gap_reasons"] = val;
            }
        }
        Ok(())
    }
    pub fn staging(&self) -> &ImportStaging {
        &self.staging
    }
    pub fn permits(&self, record: &SourceRecord, stage: Stage) -> bool {
        if !matches!(stage, Stage::Persist | Stage::Parse) {
            return false;
        }
        self.active.lock().is_ok_and(|rows| {
            rows.values().any(|a| {
                !a.cancel.load(Ordering::Acquire)
                    && a.record.source == record.source
                    && a.record.resource == record.resource
                    && a.record.content_sha256 == record.content_sha256
                    && a.record.content_bytes == record.content_bytes
                    && a.record.kind == record.kind
                    && a.record.purpose == record.purpose
                    && a.record.use_scope == record.use_scope
                    && a.record.time == record.time
                    && a.record.epochs == record.epochs
                    && self
                        .profile
                        .policy()
                        .cache_stamp()
                        .is_ok_and(|s| s.epochs == a.epochs)
            })
        })
    }
    pub fn cancel(&self, id: RunId) -> Result<(), UiError> {
        if let Some(a) = self.active.lock().map_err(|_| failed())?.get(&id) {
            a.cancel.store(true, Ordering::Release);
        }
        Ok(())
    }
    /// Complete the journal admitted before a session import saves any bytes.
    pub(crate) fn record_session_import(&self, adoption: &ImportAdoption) -> Result<(), UiError> {
        use memoweave_ingestion::batch_jobs::*;
        if adoption.temporary_run.is_some() || adoption.purpose == ImportUse::ThisQuestion { return Err(failed()); }
        let record = self.sources.current(&adoption.source, &UseScope::LongTerm).map_err(|_|failed())?;
        if record.revision != adoption.revision { return Err(failed()); }
        let format = match record.mime_type.as_str() {
            "text/plain" => "txt", "text/markdown" => "markdown", "application/pdf" => "pdf",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
            "image/png" => "png", "image/jpeg" => "jpeg", "audio/wav" => "wav",
            "audio/mpeg" => "mp3", "audio/flac" => "flac", "audio/ogg" => "ogg_opus", _ => return Err(failed()),
        };
        let batch=self.batches.get(adoption.id).map_err(|_|failed())?;
        let item=batch.items.first().filter(|_|batch.items.len()==1).ok_or_else(failed)?;
        if item.id!=adoption.id || item.source!=adoption.source || item.state!=BatchItemState::Running
            || !item.metadata.as_ref().is_some_and(|m|m.sha256==record.content_sha256&&m.bytes==record.content_bytes&&m.format==format){return Err(failed());}
        let next_state = if memoweave_ingestion::has_warning_gaps(
            adoption.units,
            adoption.gaps,
            &adoption.gap_reasons,
        ) {
            BatchItemState::Partial
        } else {
            BatchItemState::Parsed
        };
        self.batches
            .transition(
                &batch,
                adoption.id,
                BatchItemState::Running,
                next_state,
                Some(BatchItemResult {
                    revision: adoption.revision.clone(),
                    units: adoption.units,
                    gaps: adoption.gaps,
                    processing_ms: adoption.processing_ms,
                    gap_reasons: adoption.gap_reasons.clone(),
                }),
            )
            .map_err(|_| failed())?;
        Ok(())
    }
    pub fn adopt(
        self: &Arc<Self>,
        id: RunId,
        purpose: ImportUse,
        expected: u64,
    ) -> Result<ImportAdoption, UiError> {
        self.adopt_inner(id,purpose,expected,true,Arc::new(AtomicBool::new(false)))
    }
    pub(crate) fn adopt_session(self:&Arc<Self>,id:RunId,purpose:ImportUse,expected:u64,cancel:Arc<AtomicBool>)->Result<ImportAdoption,UiError>{
        self.adopt_inner(id,purpose,expected,true,cancel)
    }
    fn adopt_inner(self:&Arc<Self>,id:RunId,purpose:ImportUse,expected:u64,session_activity:bool,cancel:Arc<AtomicBool>)->Result<ImportAdoption,UiError>{
        if cancel.load(Ordering::Acquire){return Err(error("import_cancelled","资料处理已停止。"));}
        let _serial = self
            .serial
            .try_lock()
            .map_err(|_| error("import_busy", "已有资料正在处理，请稍后再导入。"))?;
        let client = self
            .client
            .clone()
            .ok_or_else(|| error("import_not_ready", "本地资料解析组件尚未配置。"))?;
        if purpose == ImportUse::ThisQuestion {
            return self.adopt_temporary(id, expected, client,cancel);
        }
        if !self.profile.memory_allowed(Stage::Persist) {
            return Err(error(
                "memory_not_enabled",
                "请先开启本机工作记忆，或选择仅供本次问题使用。",
            ));
        }
        let policy = self.profile.policy();
        let snapshot = policy.snapshot().map_err(|_| failed())?;
        if snapshot.epochs.policy != expected {
            return Err(error("settings_changed", "授权已变化，请刷新后再导入。"));
        }
        let capacity = self.profile.reserve_import_storage(self.staging.selected_bytes(id)?)?;
        let file = self.staging.take(id)?;
        let now = mark();
        let source = SourceRef {
            device_id: self.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let channel = match file.format().source_kind() {
            SourceKind::ImportedAudio => Channel::ImportedAudio,
            SourceKind::ImportedImage => Channel::ImportedImage,
            _ => Channel::File,
        };
        let resource = Resource {
            channel,
            id: format!("root-import-{}", source.stream_id),
        };
        let mut grants = snapshot.grants;
        memoweave_policy::compact_grants(&mut grants, now.utc);
        grants.push(Grant {
            id: GrantId::new(),
            permission: Permission::Memory,
            resources: BTreeSet::from([resource.clone()]),
            purposes: BTreeSet::from(["work_memory".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::new(),
            expires_at: None,
            revoked: false,
        });
        crate::agent_background::extend(&mut grants, &resource);
        crate::import_memory_policy::extend(&mut grants, &resource);
        let epochs = policy
            .replace_grants(expected, grants, "explicit-native-file-adoption")
            .map_err(|_| {
                error(
                    "settings_changed",
                    "资料授权未完成，请核对设置并重新选择文件。",
                )
            })?;
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind: file.format().source_kind(),
            resource,
            display_name: file.name().into(),
            mime_type: file.mime().into(),
            content_sha256: file.sha256().into(),
            content_bytes: file.bytes().len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: file.captured_at().clone(),
                received_at: now.clone(),
                recorded_at: now.clone(),
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: if purpose == ImportUse::Template {
                ImportPurpose::Template
            } else {
                ImportPurpose::Background
            },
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
        if session_activity {
            self.begin_session_activity(id,&file,&record)?;
            self.session_import_stage("journaled");
            if cancel.load(Ordering::Acquire){
                if let Ok(batch)=self.batches.get(id){let _=self.batches.cancel(&batch);}
                return Err(error("import_cancelled","资料处理已停止。"));
            }
        }
        self.register_retention(&record)?;
        {
            let mut active = self.active.lock().map_err(|_| failed())?;
            if active.len() >= 2 {
                return Err(error("import_busy", "已有资料正在处理，请稍后再导入。"));
            }
            active.insert(
                id,
                Admission {
                    record: record.clone(),
                    epochs: epochs.clone(),
                    cancel: cancel.clone(),
                },
            );
        }
        struct Release<'a> {
            owner: &'a DesktopImports,
            id: RunId,
        }
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                if let Ok(mut rows) = self.owner.active.lock() {
                    rows.remove(&self.id);
                }
            }
        }
        let _release = Release { owner: self, id };
        let owner = self.clone();
        let source_for_gate = source.clone();
        let policy = self.profile.clone();
        let expected_epochs = epochs.clone();
        let cancellation = cancel.clone();
        let gate: crate::work_registry::WorkGate = Arc::new(move || {
            !cancellation.load(Ordering::Acquire)
                && policy.memory_allowed(Stage::Persist)
                && policy
                    .policy()
                    .cache_stamp()
                    .is_ok_and(|s| s.epochs == expected_epochs)
                && owner.active.lock().is_ok_and(|rows| {
                    rows.get(&id)
                        .is_some_and(|a| a.record.source == source_for_gate)
                })
                && (!session_activity || owner.batches.get(id).is_ok_and(|b| !b.cancelled && b.items.iter().any(|i|i.id==id&&matches!(i.state,memoweave_ingestion::batch_jobs::BatchItemState::AwaitingBytes|memoweave_ingestion::batch_jobs::BatchItemState::Queued|memoweave_ingestion::batch_jobs::BatchItemState::Running))))
        });
        let result=self.works
            .execute(UseScope::LongTerm, gate.clone(), |permit| {
                let saved = self
                    .sources
                    .accept(record, file.bytes())
                    .map_err(|_| failed())?;
                drop(capacity);
                if session_activity {
                    self.session_import_stage("raw_stored");
                    self.start_session_activity(id)?;
                }
                self.process_saved(
                    id,
                    purpose,
                    saved,
                    file.bytes(),
                    file.format(),
                    epochs,
                    client,
                    gate,
                    permit,
                    None,
                )
            })
            .map_err(|_| {
                error(
                    "import_cancelled",
                    "处理已停止，已接收的资料仍可在记忆中核对或删除。",
                )
            }).and_then(|r|r);
        // The serial admission lock is retained until the durable item settles,
        // so a recovery worker cannot race the synchronous producer.
        if session_activity {
            if cancel.load(Ordering::Acquire){
                if let Ok(batch)=self.batches.get(id){let _=self.batches.cancel(&batch);}
                return Err(error("import_cancelled","资料处理已停止，已接收的资料仍可在记忆中核对或删除。"));
            }
            if let Ok(adoption)=&result {
                self.session_import_stage("parsed");
                self.record_session_import(adoption).map_err(|_|memoweave_desktop::error("builtin_document_saved_unlinked","资料已保存，关联记录将于恢复后继续处理，请在资料管理中核对。"))?;
            } else if let Ok(batch)=self.batches.get(id) && let Some(item)=batch.items.first(){
                    let _=self.batches.transition(&batch,id,item.state,memoweave_ingestion::batch_jobs::BatchItemState::Failed,None);
            }
        }
        result
    }
    fn register_retention(&self, record: &SourceRecord) -> Result<(), UiError> {
        let anchor = record.time.recorded_at.utc.timestamp_millis();
        let source = record.source.clone();
        let epochs = record.epochs.clone();
        let work_days = self
            .profile
            .retention()
            .policy()
            .map_err(|_| failed())?
            .work_days;
        let binary_class = if record.kind == SourceKind::ImportedAudio {
            RetentionClass::OriginalAudio
        } else if record.kind == SourceKind::ImportedImage {
            RetentionClass::AuthorizedKeyframe
        } else {
            RetentionClass::FixedOriginal
        };
        let until = if binary_class == RetentionClass::OriginalAudio {
            None
        } else {
            Some(anchor + i64::from(work_days) * DAY_MS)
        };
        self.profile
            .retention()
            .register_batch(
                vec![
                    RetentionRegistration {
                        key: super::desktop_root::text_retention_key(&source),
                        owner: "ING".into(),
                        class: RetentionClass::WorkText,
                        anchor_ms: anchor,
                        explicit_until_ms: None,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                    RetentionRegistration {
                        key: super::desktop_root::binary_retention_key(&source),
                        owner: "ING".into(),
                        class: binary_class,
                        anchor_ms: anchor,
                        explicit_until_ms: until,
                        sources: vec![source.clone()],
                        derived_keys: vec![],
                    },
                ],
                epochs.clone(),
            )
            .map_err(|_| failed())?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    fn process_saved(
        self: &Arc<Self>,
        id: RunId,
        purpose: ImportUse,
        saved: SourceRecord,
        raw: &[u8],
        format: ImportFormat,
        epochs: Epochs,
        client: Arc<ImportWorkerClient>,
        gate: crate::work_registry::WorkGate,
        permit: crate::work_registry::WorkPermit,
        attempt: Option<RunId>,
    ) -> Result<ImportAdoption, UiError> {
        let source = saved.source.clone();
        let anchor = chrono::Utc::now().timestamp_millis();
        let clock_base = Instant::now();
        let wall = anchor;
        let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(move || {
            wall.saturating_add(clock_base.elapsed().as_millis().min(i64::MAX as u128) as i64)
        });
        let spec = JobSpec {
            schema_version: 1,
            kind: "ing.import".into(),
            source: source.clone(),
            input_revision: saved.revision.clone(),
            epochs: epochs.clone(),
            model_identity: client.identity().into(),
            scope_fingerprint: import_attempt_fingerprint(&UseScope::LongTerm, &epochs, attempt),
            input_hash: saved.content_sha256.clone(),
            max_retries: 0,
            retry_mode: RetryMode::Never,
        };
        let job_id = self
            .jobs
            .enqueue(spec, Priority::Interactive, clock())
            .map_err(|_| failed())?;
        let wait_until = Instant::now() + Duration::from_secs(2);
        let lease = loop {
            if Instant::now() >= wait_until {
                let _ = self.jobs.cancel(job_id);
                return Err(error(
                    "import_processing_capacity",
                    "原件已保存，解析队列仍忙。可在资料管理中重试。",
                ));
            }
            match self.jobs.claim_job(job_id, clock(), |s| {
                permit.is_live() && s.source == source && s.epochs == epochs
            }) {
                Ok(Some(lease)) => break lease,
                Ok(None) if permit.is_live()
                    && self.jobs.inspect(job_id).is_ok_and(|job| job.state == JobState::Pending) =>
                {
                    let remaining = wait_until.saturating_duration_since(Instant::now());
                    std::thread::sleep(remaining.min(Duration::from_millis(40)));
                }
                _ => {
                    let _ = self.jobs.cancel(job_id);
                    return Err(failed());
                }
            }
        };
        struct CleanupLease<'a> {
            jobs: &'a JobRuntime,
            lease: Lease,
            complete: bool,
        }
        impl Drop for CleanupLease<'_> {
            fn drop(&mut self) {
                if !self.complete {
                    let _ = self.jobs.cancel(self.lease.job_id);
                    let _ = self.jobs.acknowledge_cancel(&self.lease);
                }
            }
        }
        let mut cleanup = CleanupLease {
            jobs: &self.jobs,
            lease: lease.clone(),
            complete: false,
        };
        if lease.job_id != job_id {
            return Err(failed());
        }
        let live = gate.clone();
        let job = bind_import_attempt(
            self.sources.clone(),
            self.jobs.clone(),
            lease.clone(),
            UseScope::LongTerm,
            Arc::new(move |_| live()),
            clock.clone(),
            client.identity(),
            attempt,
        )
        .map_err(|_| failed())?;
        let result = (|| {
            let tracing=std::env::var("MEMOWEAVE_IMPORT_TRACE").as_deref()==Ok("1");
            let trace_at=Instant::now();
            if tracing {eprintln!("native_import_stage phase=parse_start elapsed_ms={}",trace_at.elapsed().as_millis());}
            let mut parsed = job
                .parse_monitored(&client, raw, format, permit.cancellation(), &*self.monitor)
                .map_err(parse_error)?;
            self.recognize_image(&job, raw, &mut parsed, permit.cancellation())?;
            if tracing {eprintln!("native_import_stage phase=parse_done elapsed_ms={}",trace_at.elapsed().as_millis());}
            let published = job.publish(&self.sources, &parsed).map_err(|_| failed())?;
            let jobs = self.jobs.clone();
            let indexed_lease = lease.clone();
            let alive = permit.clone();
            let parent = gate.clone();
            let index_clock = clock.clone();
            let index_gate: crate::work_registry::WorkGate = Arc::new(move || {
                alive.is_live()
                    && parent()
                    && jobs
                        .permits(&indexed_lease, index_clock(), |spec| {
                            spec.source == indexed_lease.spec.source
                                && spec.epochs == indexed_lease.spec.epochs
                                && spec.model_identity == indexed_lease.spec.model_identity
                        })
                        .unwrap_or(false)
            });
            let speech = self.speech.recognize(
                self.sources.clone(),
                published,
                &parsed.pcm,
                index_gate.clone(),
                &permit,
            )?;
            let published = speech.record;
            let view = speech.view;
            let version_indexed = if published.kind == SourceKind::ImportedDocument
                && published.use_scope == UseScope::LongTerm
            {
                Some(
                    self.sources
                        .register_document_version(
                            &published.source,
                            &published.revision,
                            &epochs,
                            || index_gate(),
                        )
                        .is_ok(),
                )
            } else {
                None
            };
            if tracing {eprintln!("native_import_stage phase=version_done elapsed_ms={}",trace_at.elapsed().as_millis());}
            let indexed = self.index_authority.index(
                &self.index,
                &published,
                &view,
                epochs.clone(),
                index_gate.clone(),
            );
            if let Some(observations) = self.observations.get() {
                let _ = observations.observe_imported(
                    &published,
                    &view,
                    epochs.clone(),
                    index_gate,
                );
            }
            if tracing {eprintln!("native_import_stage phase=index_done rows={:?} elapsed_ms={}",indexed.as_ref().ok(),trace_at.elapsed().as_millis());}
            self.jobs
                .complete(
                    &lease,
                    serde_json::json!({"source_revision":published.revision,"index_complete":indexed.is_ok(),"index_documents":indexed.ok(),"version_index_complete":version_indexed}),
                    clock(),
                    |_| gate(),
                )
                .map_err(|_| failed())?;
            cleanup.complete = true;
            let gap_reasons = memoweave_ingestion::extract_gap_reasons_from_view(&view);
            let units = view.units.len() as u32;
            let gaps = view.gaps.len() as u32;
            let warning_gaps = memoweave_ingestion::has_warning_gaps(units, gaps, &gap_reasons);
            Ok(ImportAdoption {
                id,
                name: published.display_name,
                source: published.source,
                revision: published.revision,
                purpose,
                state: if !warning_gaps {
                    "memory_pending"
                } else {
                    "partially_parsed"
                }
                .into(),
                units,
                gaps,
                gap_reasons,
                processing_ms: reported_processing_ms(&parsed).saturating_add(speech.processing_ms),
                temporary_run: None,
            })
        })();
        if result.is_err()
            && permit.is_live()
            && gate()
            && self
                .jobs
                .fail(&lease, "import_failed", false, clock())
                .is_ok()
        {
            cleanup.complete = true;
        }
        result
    }
    pub fn temporary_source(
        &self,
        id: RunId,
    ) -> Result<(SourceRecord, RepresentationView), UiError> {
        let (run, source, _) = self
            .temporary_files
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .cloned()
            .ok_or_else(failed)?;
        if !self.temporary.allows(run) {
            return Err(error("temporary_import_closed", "临时资料已关闭或到期。"));
        }
        let scope = UseScope::RunOnly { run_id: run };
        Ok((
            self.sources
                .current(&source, &scope)
                .map_err(|_| failed())?,
            self.sources.view(&source, &scope).map_err(|_| failed())?,
        ))
    }
    pub fn close_temporary(&self, id: RunId) -> Result<bool, UiError> {
        self.cancel(id)?;
        let question = self
            .question_inputs
            .lock()
            .map_err(|_| failed())?
            .iter()
            .find(|(_, q)| q.inputs.iter().any(|i| i.id == id))
            .map(|(run, _)| *run);
        if let Some(run) = question {
            return self.close_question(run);
        }
        let entry = self
            .temporary_files
            .lock()
            .map_err(|_| failed())?
            .get(&id)
            .cloned();
        let Some((run, _, _)) = entry else {
            return Ok(true);
        };
        let complete = self.temporary.close(run).is_ok_and(|r| r.complete);
        if complete {
            self.temporary_files
                .lock()
                .map_err(|_| failed())?
                .remove(&id);
        }
        Ok(complete)
    }
    fn adopt_temporary(
        self: &Arc<Self>,
        id: RunId,
        expected: u64,
        client: Arc<ImportWorkerClient>,
        cancel: Arc<AtomicBool>,
    ) -> Result<ImportAdoption, UiError> {
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        if stamp.epochs.policy != expected {
            return Err(error("settings_changed", "授权已变化，请刷新后重试。"));
        }
        let file = self.staging.take(id)?;
        {
            let mut rows = self.temporary_files.lock().map_err(|_| failed())?;
            rows.retain(|_, (run, _, _)| self.temporary.allows(*run));
            if rows.len() >= 8
                || rows.values().map(|(_, _, n)| *n).sum::<u64>() + file.bytes().len() as u64
                    > 128 << 20
            {
                return Err(error(
                    "temporary_import_full",
                    "临时资料已达上限，请移除部分资料后重新选择。",
                ));
            }
        }
        let run = self.temporary.open().map_err(|_| failed())?;
        let scope = UseScope::RunOnly { run_id: run };
        let source = SourceRef {
            device_id: self.profile.identity().device,
            stream_id: StreamId::new(),
            sequence: 1,
        };
        let now = mark();
        let pending = Availability::Unavailable {
            reason: UnavailableReason::Pending,
        };
        let kind = file.format().source_kind();
        let channel = match kind {
            SourceKind::ImportedAudio => Channel::ImportedAudio,
            SourceKind::ImportedImage => Channel::ImportedImage,
            _ => Channel::File,
        };
        let record = SourceRecord {
            schema_version: 1,
            source: source.clone(),
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            kind,
            resource: Resource {
                channel,
                id: format!("root-temporary-import-{}", source.stream_id),
            },
            display_name: file.name().into(),
            mime_type: file.mime().into(),
            content_sha256: file.sha256().into(),
            content_bytes: file.bytes().len() as u64,
            time: TemporalContext {
                occurred: OccurrenceTime::Unknown {
                    reason: UnknownTimeReason::NotProvided,
                },
                captured_at: file.captured_at().clone(),
                received_at: now.clone(),
                recorded_at: now,
                valid: None,
                monotonic: None,
            },
            provenance: None,
            purpose: ImportPurpose::ThisRun,
            use_scope: scope.clone(),
            availability: SourceAvailability {
                raw: Availability::Available,
                transcript: pending.clone(),
                excerpt: pending.clone(),
                image: pending,
            },
            processing: ProcessingState::Received,
            lifecycle: SourceLifecycle::Active,
            epochs: stamp.epochs.clone(),
        };
        if self.temporary.admit_source(&record).is_err() {
            let _ = self.temporary.close(run);
            return Err(failed());
        }
        self.temporary_files
            .lock()
            .map_err(|_| failed())?
            .insert(id, (run, source.clone(), record.content_bytes));
        self.active.lock().map_err(|_| failed())?.insert(
            id,
            Admission {
                record: record.clone(),
                epochs: stamp.epochs.clone(),
                cancel: cancel.clone(),
            },
        );
        struct Release<'a> {
            owner: &'a DesktopImports,
            id: RunId,
        }
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                if let Ok(mut rows) = self.owner.active.lock() {
                    rows.remove(&self.id);
                }
            }
        }
        let _release = Release { owner: self, id };
        let owner = self.clone();
        let current = stamp.clone();
        let cancellation = cancel.clone();
        let gate: crate::work_registry::WorkGate = Arc::new(move || {
            !cancellation.load(Ordering::Acquire)
                && owner.temporary.allows(run)
                && owner.profile.policy().cache_is_current(&current)
        });
        let result = self
            .works
            .execute(scope.clone(), gate.clone(), |permit| {
                let saved = self
                    .sources
                    .accept(record, file.bytes())
                    .map_err(|_| failed())?;
                let active = gate.clone();
                let sources = self.sources.clone();
                let original = saved.clone();
                let parser = client.identity().to_owned();
                let job = BoundImportJob::new(
                    ImportJobInput {
                        job: JobId::new(),
                        source: saved.clone(),
                        processing_epochs: stamp.epochs.clone(),
                        parser_identity: parser.clone(),
                    },
                    Arc::new(move |input| {
                        active()
                            && input.source.source == original.source
                            && input.source.revision == original.revision
                            && input.source.use_scope == original.use_scope
                            && input.source.content_sha256 == original.content_sha256
                            && input.processing_epochs == original.epochs
                            && input.parser_identity == parser
                            && sources
                                .current(&original.source, &original.use_scope)
                                .is_ok_and(|s| {
                                    s.revision == original.revision
                                        && s.content_sha256 == original.content_sha256
                                })
                    }),
                )
                .map_err(|_| failed())?;
                let mut parsed = job
                    .parse_monitored(
                        &client,
                        file.bytes(),
                        file.format(),
                        permit.cancellation(),
                        &*self.monitor,
                    )
                    .map_err(parse_error)?;
                self.recognize_image(&job, file.bytes(), &mut parsed, permit.cancellation())?;
                let published = job.publish(&self.sources, &parsed).map_err(|_| failed())?;
                let alive = permit.clone();
                let parent = gate.clone();
                let speech = self.speech.recognize(
                    self.sources.clone(),
                    published,
                    &parsed.pcm,
                    Arc::new(move || alive.is_live() && parent()),
                    &permit,
                )?;
                let published = speech.record;
                let view = speech.view;
                let gap_reasons = memoweave_ingestion::extract_gap_reasons_from_view(&view);
                let units = view.units.len() as u32;
                let gaps = view.gaps.len() as u32;
                let warning_gaps = memoweave_ingestion::has_warning_gaps(units, gaps, &gap_reasons);
                Ok(ImportAdoption {
                    id,
                    name: published.display_name,
                    source: published.source,
                    revision: published.revision,
                    purpose: ImportUse::ThisQuestion,
                    state: if !warning_gaps {
                        "temporary_parsed"
                    } else {
                        "temporary_partial"
                    }
                    .into(),
                    units,
                    gaps,
                    gap_reasons,
                    processing_ms: reported_processing_ms(&parsed)
                        .saturating_add(speech.processing_ms),
                    temporary_run: Some(run),
                })
            })
            .map_err(|_| error("import_cancelled", "本次临时资料处理已停止。"))
            .and_then(|r| r);
        let was_cancelled=cancel.load(Ordering::Acquire);
        if result.is_err() {
            let _ = self.close_temporary(id);
        }
        if was_cancelled{return Err(error("import_cancelled","本次临时资料处理已停止。"));}
        result
    }
}
