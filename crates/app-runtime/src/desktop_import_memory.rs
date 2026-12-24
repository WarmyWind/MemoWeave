//! One owned background Pi worker. Queue/proposals belong to MEM; parsed
//! originals stay in ING, and polling never authorizes a model request.
use crate::{
    desktop_imports::DesktopImports, desktop_pi::DesktopPi, imported_memory::*,
    profile::LocalProfile, work_registry::WorkGate,
};
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::batch_jobs::{BatchItemState, ImportBatch};
use memoweave_memory::import_jobs::*;
use memoweave_notifications::{Action, Category, Center, Notice, State, Title};
use memoweave_policy::Stage;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
fn failed() -> UiError {
    error(
        "import_memory_unavailable",
        "记忆整理状态暂不可用，请刷新后重试。",
    )
}
type Published = (u32, u64, State, u32, u32);
type BatchStamp = (u64, Epochs, u64, bool, bool);
pub(crate) struct DesktopImportMemory {
    services: OrganizationServices,
    imports: Arc<DesktopImports>,
    pi: Arc<DesktopPi>,
    selection: Option<Arc<memoweave_model_gateway::agent_selection::AgentSelectionStore>>,
    queue: ImportMemoryQueue,
    notices: Arc<Mutex<Center>>,
    stopping: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
    recovered: Mutex<BTreeSet<RunId>>,
    emitted: Mutex<BTreeMap<RunId, Published>>,
    settled: Mutex<BTreeMap<RunId, BatchStamp>>,
}
impl DesktopImportMemory {
    pub fn start(
        services: OrganizationServices,
        imports: Arc<DesktopImports>,
        pi: Arc<DesktopPi>,
        selection: Option<Arc<memoweave_model_gateway::agent_selection::AgentSelectionStore>>,
        notices: Arc<Mutex<Center>>,
    ) -> Result<Arc<Self>, UiError> {
        let profile = services.profile.clone();
        let reader = imports.clone();
        let queue = ImportMemoryQueue::new(
            profile
                .storage()
                .module_writer("MEM")
                .map_err(|_| failed())?,
            profile.storage().read_view(),
            Arc::new(move |s, r| {
                profile.memory_allowed(Stage::Persist)
                    && profile.memory_allowed(Stage::QueryDisplay)
                    && reader.analysis_source_current(s, r)
            }),
        );
        let owner = Arc::new(Self {
            services,
            imports,
            pi,
            selection,
            queue,
            notices,
            stopping: AtomicBool::new(false),
            worker: Mutex::new(None),
            recovered: Mutex::new(BTreeSet::new()),
            emitted: Mutex::new(BTreeMap::new()),
            settled: Mutex::new(BTreeMap::new()),
        });
        let weak = Arc::downgrade(&owner);
        let worker = thread::Builder::new()
            .name("import-memory-organization".into())
            .spawn(move || {
                loop {
                    let Some(owner) = weak.upgrade() else {
                        break;
                    };
                    if owner.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let worked = owner.tick().unwrap_or(false);
                    drop(owner);
                    thread::park_timeout(Duration::from_millis(if worked { 100 } else { 1000 }));
                }
            })
            .map_err(|_| failed())?;
        *owner.worker.lock().map_err(|_| failed())? = Some(worker);
        Ok(owner)
    }
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        if let Ok(worker) = self.worker.lock() && let Some(worker) = worker.as_ref() {
            worker.thread().unpark();
        }
    }
    pub fn stopped(&self) -> bool {
        self.worker.lock().is_ok_and(|worker| worker.as_ref().is_none_or(JoinHandle::is_finished))
    }
    /// Native composition reads queue state; the consumer must independently
    /// recheck current source/metadata display and model-egress authorization.
    pub(crate) fn processing_rows(&self,batch:RunId)->Result<Vec<ImportMemoryJob>,UiError>{
        if !self.profile().memory_allowed(Stage::QueryDisplay){return Err(failed());}
        self.queue.batch(batch).map_err(|_|failed())
    }
    fn profile(&self) -> &LocalProfile {
        &self.services.profile
    }
    pub fn snapshot(&self, batch: RunId) -> Result<Vec<ImportMemoryJob>, UiError> {
        let stamp = self
            .profile()
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?;
        let displayed = self.imports.display_batch(batch)?;
        let visible = displayed
            .items
            .iter()
            .filter(|i| i.metadata.is_some() && i.result.is_some())
            .map(|i| i.id)
            .collect::<BTreeSet<_>>();
        let rows = self
            .queue
            .batch(batch)
            .map_err(|_| failed())?
            .into_iter()
            .filter(|r| visible.contains(&r.item))
            .collect();
        if !self.profile().memory_allowed(Stage::QueryDisplay)
            || !self.profile().policy().cache_is_current(&stamp)
        {
            return Err(failed());
        }
        Ok(rows)
    }
    pub fn retry(&self, batch: RunId) -> Result<(), UiError> {
        if self.imports.batch(batch)?.cancelled {
            return Err(error("batch_cancelled", "此批次已取消，请重新选择资料。"));
        }
        let epochs = self
            .profile()
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        for row in self.snapshot(batch)? {
            if matches!(row.state, MemoryJobState::Failed | MemoryJobState::Partial) {
                self.queue
                    .transition(
                        &row,
                        MemoryJobUpdate::state(MemoryJobState::Queued),
                        &epochs,
                    )
                    .map_err(|_| failed())?;
            }
        }
        self.settled.lock().map_err(|_| failed())?.remove(&batch);
        Ok(())
    }
    fn notice_id(batch: RunId) -> RunId {
        let digest = Sha256::digest(format!("mem:import-organization:{batch}"));
        let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 prefix");
        bytes[6] = (bytes[6] & 15) | 0x50;
        bytes[8] = (bytes[8] & 63) | 0x80;
        RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("versioned UUID")
    }
    fn notice(&self, batch: RunId, state: State, done: u32, total: u32) {
        let Ok(mut emitted) = self.emitted.lock() else {
            return;
        };
        let (attempt, seq, _, _, _) = emitted
            .get(&batch)
            .copied()
            .unwrap_or((1, 0, state, done, total));
        if emitted
            .get(&batch)
            .is_some_and(|(_, _, s, c, t)| (*s, *c, *t) == (state, done, total))
        {
            return;
        }
        let retry = emitted
            .get(&batch)
            .is_some_and(|(_, _, s, _, _)| s.terminal() && !state.terminal());
        let attempt = attempt + u32::from(retry);
        let sequence = if retry { 1 } else { seq + 1 };
        let id = Self::notice_id(batch);
        if let Ok(mut center) = self.notices.lock() {
            let _ = center.publish(Notice {
                id,
                task: id,
                attempt,
                sequence,
                category: Category::Memory,
                state,
                title: Title::OrganizingMemory,
                completed: Some(done),
                total: Some(total),
                action: Some(if state == State::WaitingInput {
                    Action::OpenSettings
                } else {
                    Action::OpenImports
                }),
                detail: None,
                read: false,
                dismissed: false,
            });
            emitted.insert(batch, (attempt, sequence, state, done, total));
        }
    }
    fn update_notice(&self, batch: &ImportBatch, rows: &[ImportMemoryJob]) {
        let state = if batch.cancelled {
            State::Cancelled
        } else if rows
            .iter()
            .any(|r| matches!(r.state, MemoryJobState::Running | MemoryJobState::Queued))
        {
            State::Running
        } else if rows.iter().any(|r| {
            matches!(
                r.state,
                MemoryJobState::WaitingModel | MemoryJobState::WaitingPermission
            )
        }) {
            State::WaitingInput
        } else if rows
            .iter()
            .any(|r| matches!(r.state, MemoryJobState::Failed | MemoryJobState::Partial))
            || batch.items.iter().any(|i| {
                matches!(
                    i.state,
                    BatchItemState::Failed | BatchItemState::Partial | BatchItemState::MissingInput
                )
            })
        {
            State::PartialFailure
        } else if batch.items.iter().any(|i| {
            matches!(
                i.state,
                BatchItemState::AwaitingBytes | BatchItemState::Queued | BatchItemState::Running
            )
        }) {
            State::Queued
        } else if rows.len() == batch.expected as usize
            && rows.iter().all(|r| r.state == MemoryJobState::Completed)
        {
            State::Completed
        } else {
            State::PartialFailure
        };
        self.notice(
            batch.id,
            state,
            rows.iter().filter(|r| r.state.terminal()).count() as u32,
            batch.expected,
        );
    }
    fn tick(self: &Arc<Self>) -> Result<bool, UiError> {
        if self.stopping.load(Ordering::Acquire) {
            return Ok(false);
        }
        if !self.profile().memory_allowed(Stage::Persist) {
            let old = self.emitted.lock().map_err(|_| failed())?.clone();
            for (batch, (_, _, state, done, total)) in old {
                if !state.terminal() {
                    self.notice(batch, State::Cancelled, done, total);
                }
            }
            self.settled.lock().map_err(|_| failed())?.clear();
            return Ok(false);
        }
        let epochs = self
            .profile()
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        let (settings, _, _) = self.services.llm.snapshot()?;
        let pi_selected = self
            .selection
            .as_ref()
            .and_then(|s| s.snapshot().ok())
            .is_none_or(|s| s.choice.is_pi());
        let probe_failed = self
            .services
            .llm
            .last_probe_for(settings.revision)
            .is_some_and(|p| p.state == memoweave_model_gateway::pi_probe::ProbeState::Failed);
        let pi_ready = pi_selected
            && !probe_failed
            && matches!(
                self.pi.status(),
                Ok(DesktopView::BuiltinAgentStatus { ready: true, .. })
            )
            && self.services.llm.authentication_stamp().is_ok();
        let pi_consent = crate::import_memory_policy::allowed(self.profile(), &self.services.llm);
        let external_ready = !pi_ready
            && (probe_failed
                || !pi_selected
                || self
                    .profile()
                    .policy()
                    .snapshot()
                    .ok()
                    .and_then(|snap| crate::agent_background::consented_provider(&snap))
                    .is_some());
        let ready = pi_ready || external_ready;
        let consent = if pi_ready { pi_consent } else { external_ready };
        let mut next = None;
        let overviews = self.imports.batches()?;
        let admitting = overviews.iter().any(|b| {
            b.counts
                .get(&BatchItemState::AwaitingBytes)
                .is_some_and(|n| *n > 0)
        });
        for overview in overviews {
            let stamp = (
                overview.revision,
                epochs.clone(),
                settings.revision,
                ready,
                consent,
            );
            if self.settled.lock().map_err(|_| failed())?.get(&overview.id) == Some(&stamp) {
                continue;
            }
            let batch = self.imports.batch(overview.id)?;
            let recover = self
                .recovered
                .lock()
                .map_err(|_| failed())?
                .insert(batch.id);
            let mut rows = self.queue.batch(batch.id).map_err(|_| failed())?;
            if !batch.cancelled {
                for item in &batch.items {
                    if matches!(item.state, BatchItemState::Parsed | BatchItemState::Partial)
                        && let Some(result) = &item.result
                        && self.imports.analysis_source_current(&item.source,&result.revision)
                        && !rows
                            .iter()
                            .any(|r| r.item == item.id && r.source_revision == result.revision)
                    {
                        self.queue
                            .enqueue(
                                batch.id,
                                item.id,
                                item.source.clone(),
                                result.revision.clone(),
                                &epochs,
                            )
                            .map_err(|_| failed())?;
                    }
                }
                rows = self.queue.batch(batch.id).map_err(|_| failed())?;
            }
            for row in &mut rows {
                if batch.cancelled && !matches!(row.state,MemoryJobState::Completed|MemoryJobState::Cancelled) {
                    *row = self
                        .queue
                        .transition(
                            row,
                            MemoryJobUpdate::state(MemoryJobState::Cancelled),
                            &epochs,
                        )
                        .map_err(|_| failed())?;
                } else if recover && row.state == MemoryJobState::Running {
                    *row = self
                        .queue
                        .transition(row, MemoryJobUpdate::state(MemoryJobState::Queued), &epochs)
                        .map_err(|_| failed())?;
                }
                if !row.state.terminal() && row.state != MemoryJobState::Running {
                    let wanted = if !ready {
                        MemoryJobState::WaitingModel
                    } else if !consent
                        || (pi_ready
                            && !self
                                .services
                                .sources
                                .current(&row.source, &memoweave_policy::UseScope::LongTerm)
                                .is_ok_and(|s| {
                                    crate::import_memory_policy::source_allowed(
                                        self.profile(),
                                        &self.services.llm,
                                        &s,
                                    )
                                }))
                    {
                        MemoryJobState::WaitingPermission
                    } else {
                        MemoryJobState::Queued
                    };
                    if row.state != wanted {
                        *row = self
                            .queue
                            .transition(row, MemoryJobUpdate::state(wanted), &epochs)
                            .map_err(|_| failed())?;
                    }
                    if next.is_none() && wanted==MemoryJobState::Queued && !admitting && !batch.cancelled {
                        next = Some(row.clone());
                    }
                }
            }
            self.update_notice(&batch, &rows);
            if !rows
                .iter()
                .any(|r| matches!(r.state, MemoryJobState::Queued | MemoryJobState::Running))
            {
                self.settled
                    .lock()
                    .map_err(|_| failed())?
                    .insert(batch.id, stamp);
            }
        }
        let Some(row) = next else {
            return Ok(false);
        };
        let use_local_structured = !pi_ready && external_ready;
        let binding = if use_local_structured {
            ImportModelBinding {
                configuration_revision: settings.revision.max(1),
                identity: "local-structured-extractor-v1".into(),
            }
        } else {
            let choice = settings.choice.ok_or_else(failed)?;
            ImportModelBinding {
                configuration_revision: settings.revision,
                identity: model_identity(&choice),
            }
        };
        let running = self
            .queue
            .transition(
                &row,
                MemoryJobUpdate {
                    state: MemoryJobState::Running,
                    binding: Some(binding),
                    result: None,
                    failure: None,
                },
                &epochs,
            )
            .map_err(|_| failed())?;
        if let Ok(batch) = self.imports.batch(row.batch)
            && let Ok(rows) = self.queue.batch(row.batch)
        {
            self.update_notice(&batch, &rows);
        }
        let weak = Arc::downgrade(self);
        let input = running.clone();
        let guard: WorkGate = Arc::new(move || {
            weak.upgrade().is_some_and(|own| {
                !own.stopping.load(Ordering::Acquire)
                    && (use_local_structured
                        || matches!(
                            own.pi.status(),
                            Ok(DesktopView::BuiltinAgentStatus { ready: true, .. })
                        ))
                    && own
                        .imports
                        .analysis_source_current(&input.source, &input.source_revision)
                    && own.imports.batch(input.batch).is_ok_and(|b| {
                        !b.cancelled
                            && b.items.iter().any(|i| {
                                i.id == input.item
                                    && i.result
                                        .as_ref()
                                        .is_some_and(|r| r.revision == input.source_revision)
                            })
                    })
            })
        });
        let result = if use_local_structured {
            self.services
                .process_local_structured(&running, &self.queue, guard.clone())
        } else {
            self.services
                .process_background(&running, &self.queue, guard.clone())
        };
        if self.stopping.load(Ordering::Acquire) {
            return Ok(false);
        }
        let now_epochs = self
            .profile()
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        let update = match result {
            Ok(r) => MemoryJobUpdate {
                state: if r.complete {
                    MemoryJobState::Completed
                } else {
                    MemoryJobState::Partial
                },
                binding: None,
                failure: None,
                result: Some(MemoryJobResult {
                    model: r.model,
                    provider: r.provider,
                    configuration_revision: r.model_revision,
                    input_chunks: r.input_chunks,
                    processed_chunks: r.processed_chunks,
                    reused_chunks: r.reused_chunks,
                    facts: r.facts,
                    entity_mentions: r.entity_mentions,
                    conflicts: r.conflicts,
                    already_present: r.already_present,
                    model_admissions: r.model_admissions,
                    complete: r.complete,
                    elapsed_ms: r.elapsed_ms,
                }),
            },
            Err(_)
                if !self.profile().memory_allowed(Stage::Persist)
                    || self.imports.batch(row.batch).is_ok_and(|b| b.cancelled) =>
            {
                MemoryJobUpdate::state(MemoryJobState::Cancelled)
            }
            Err(_)
                if !use_local_structured
                    && !crate::import_memory_policy::allowed(self.profile(), &self.services.llm) =>
            {
                MemoryJobUpdate::state(MemoryJobState::WaitingPermission)
            }
            Err(_)
                if now_epochs != epochs
                    || self
                        .services
                        .llm
                        .snapshot()
                        .is_ok_and(|(s, _, _)| s.revision != settings.revision) =>
            {
                MemoryJobUpdate::state(MemoryJobState::Queued)
            }
            Err(e) => MemoryJobUpdate {
                state: MemoryJobState::Failed,
                binding: None,
                result: None,
                failure: Some(
                    if e.code.starts_with("memory_pi_") || e.code == "memory_model_incomplete" {
                        MemoryJobFailure::ModelUnavailable
                    } else if !guard() {
                        MemoryJobFailure::SourceChanged
                    } else {
                        MemoryJobFailure::ModelOutputRejected
                    },
                ),
            },
        };
        self.queue
            .transition(&running, update, &now_epochs)
            .map_err(|_| failed())?;
        if let Ok(batch) = self.imports.batch(row.batch)
            && let Ok(rows) = self.queue.batch(row.batch)
        {
            self.update_notice(&batch, &rows);
        }
        Ok(true)
    }
}
