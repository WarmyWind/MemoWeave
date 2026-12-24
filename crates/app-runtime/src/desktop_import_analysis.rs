//! OPS composition: ING keeps parsed sources; UND owns analysis receipts;
//! TSK alone adopts task candidates. Polling this service never sends data to Pi.
use crate::{
    desktop_imports::DesktopImports, desktop_work::DesktopWork, profile::LocalProfile,
    work_registry::WorkGate,
};
use memoweave_desktop::{DesktopView, UiError, error};
use memoweave_domain::*;
use memoweave_ingestion::batch_jobs::{BatchItemState, ImportBatch};
use memoweave_job_runtime::Priority;
use memoweave_notifications::{Action, Category, Center, Notice, State, Title};
use memoweave_policy::Stage;
use memoweave_understanding::import_analysis::*;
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
        "import_analysis_unavailable",
        "资料分析进度暂时不可用，请刷新后重试。",
    )
}
type PublishedNotice = (u32, u64, State, u32, u32, Title);
pub(crate) struct DesktopImportAnalysis {
    profile: Arc<LocalProfile>,
    imports: Arc<DesktopImports>,
    work: Arc<DesktopWork>,
    queue: ImportAnalysisQueue,
    notices: Arc<Mutex<Center>>,
    stopping: AtomicBool,
    worker: Mutex<Option<JoinHandle<()>>>,
    recovered: Mutex<BTreeSet<RunId>>,
    // Revision comparisons prevent 2-second polling from rewriting read notices.
    emitted: Mutex<BTreeMap<RunId, PublishedNotice>>,
}
impl DesktopImportAnalysis {
    pub fn start(
        profile: Arc<LocalProfile>,
        imports: Arc<DesktopImports>,
        work: Arc<DesktopWork>,
        notices: Arc<Mutex<Center>>,
    ) -> Result<Arc<Self>, UiError> {
        let authority = profile.clone();
        let source_reader = imports.clone();
        let queue = ImportAnalysisQueue::new(
            profile
                .storage()
                .module_writer("UND")
                .map_err(|_| failed())?,
            profile.storage().read_view(),
            Arc::new(move |s, r| {
                authority.memory_allowed(Stage::Persist)
                    && authority.memory_allowed(Stage::QueryDisplay)
                    && source_reader.analysis_source_current(s, r)
            }),
        );
        let own = Arc::new(Self {
            profile,
            imports,
            work,
            queue,
            notices,
            stopping: AtomicBool::new(false),
            worker: Mutex::new(None),
            recovered: Mutex::new(BTreeSet::new()),
            emitted: Mutex::new(BTreeMap::new()),
        });
        let weak = Arc::downgrade(&own);
        let worker = thread::Builder::new()
            .name("import-assignment-analysis".into())
            .spawn(move || {
                loop {
                    let Some(owner) = weak.upgrade() else { break };
                    if owner.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let worked = owner.tick().unwrap_or(false);
                    drop(owner);
                    thread::park_timeout(Duration::from_millis(if worked { 100 } else { 1000 }));
                }
            })
            .map_err(|_| failed())?;
        *own.worker.lock().map_err(|_| failed())? = Some(worker);
        Ok(own)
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
    pub fn snapshot(&self, batch: RunId) -> Result<Vec<ImportAnalysis>, UiError> {
        let stamp = self.profile.policy().cache_stamp().map_err(|_| failed())?;
        let displayed = self.imports.display_batch(batch)?;
        let visible: BTreeSet<_> = displayed
            .items
            .iter()
            .filter(|i| i.metadata.is_some() && i.result.is_some())
            .map(|i| i.id)
            .collect();
        let rows = self
            .queue
            .batch(batch)
            .map_err(|_| failed())?
            .into_iter()
            .filter(|r| visible.contains(&r.item))
            .collect();
        if !self.profile.memory_allowed(Stage::QueryDisplay)
            || !self.profile.policy().cache_is_current(&stamp)
        {
            return Err(failed());
        }
        Ok(rows)
    }
    pub fn retry(&self, batch: RunId) -> Result<(), UiError> {
        if self.imports.batch(batch)?.cancelled {
            return Err(error("batch_cancelled", "此批次已经取消，请重新选择资料。"));
        }
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        for row in self.snapshot(batch)? {
            if matches!(row.state, AnalysisState::Failed | AnalysisState::Partial) {
                self.queue
                    .transition(&row, AnalysisState::Queued, None, &epochs)
                    .map_err(|_| failed())?;
            }
        }
        Ok(())
    }
    fn notice(
        &self,
        task: RunId,
        category: Category,
        title: Title,
        state: State,
        completed: u32,
        total: u32,
    ) {
        let Ok(mut emitted) = self.emitted.lock() else {
            return;
        };
        let (attempt, seq, _, _, _, _) = emitted
            .get(&task)
            .copied()
            .unwrap_or((1, 0, state, completed, total, title));
        if emitted
            .get(&task)
            .is_some_and(|(_, _, s, c, t, k)| (*s, *c, *t, *k) == (state, completed, total, title))
        {
            return;
        }
        let retry = emitted
            .get(&task)
            .is_some_and(|(_, _, s, _, _, _)| s.terminal() && !state.terminal());
        let attempt = attempt + u32::from(retry);
        let sequence = if retry { 1 } else { seq + 1 };
        let action = if matches!(state, State::WaitingInput | State::Failed) {
            Action::OpenSettings
        } else {
            Action::OpenImports
        };
        if let Ok(mut center) = self.notices.lock() {
            let _ = center.publish(Notice {
                id: task,
                task,
                attempt,
                sequence,
                category,
                state,
                title,
                completed: Some(completed),
                total: Some(total),
                action: Some(action),
                detail: None,
                read: false,
                dismissed: false,
            });
            emitted.insert(task, (attempt, sequence, state, completed, total, title));
        }
    }
    fn analysis_notice_id(batch: RunId) -> RunId {
        // Separate stable namespace from the parser's notice, including cold start.
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(format!("und:assignment-analysis:{batch}"));
        let mut bytes: [u8; 16] = digest[..16].try_into().expect("sha256 prefix");
        bytes[6] = (bytes[6] & 15) | 0x50;
        bytes[8] = (bytes[8] & 63) | 0x80;
        RunId::try_from(uuid::Uuid::from_bytes(bytes)).expect("nonzero versioned uuid")
    }
    fn update_notices(&self, batch: &ImportBatch, rows: &[ImportAnalysis]) {
        use BatchItemState::*;
        let pending = batch
            .items
            .iter()
            .filter(|i| matches!(i.state, AwaitingBytes | Queued | Running))
            .count() as u32;
        let failures = batch
            .items
            .iter()
            .any(|i| matches!(i.state, Partial | Failed | MissingInput));
        self.notice(
            batch.id,
            Category::Import,
            Title::ImportProcessing,
            if batch.cancelled {
                State::Cancelled
            } else if pending > 0 {
                State::Running
            } else if failures {
                State::PartialFailure
            } else {
                State::Completed
            },
            batch.expected - pending,
            batch.expected,
        );
        if rows.is_empty() {
            return;
        }
        let unreadable = batch
            .items
            .iter()
            .filter(|i| matches!(i.state, Failed | MissingInput | Cancelled | Removed))
            .count() as u32;
        let done = (rows.iter().filter(|r| r.state.terminal()).count() as u32 + unreadable)
            .min(batch.expected);
        let state = if batch.cancelled {
            State::Cancelled
        } else if rows
            .iter()
            .any(|r| matches!(r.state, AnalysisState::Running | AnalysisState::Queued))
        {
            State::Running
        } else if rows.iter().any(|r| {
            matches!(
                r.state,
                AnalysisState::WaitingOwner | AnalysisState::WaitingModel
            )
        }) {
            State::WaitingInput
        } else if rows
            .iter()
            .any(|r| matches!(r.state, AnalysisState::Failed | AnalysisState::Partial))
            || failures
        {
            State::PartialFailure
        } else if pending > 0 {
            State::Running
        } else if done < batch.expected {
            State::PartialFailure
        } else {
            State::Completed
        };
        self.notice(
            Self::analysis_notice_id(batch.id),
            Category::Memory,
            Title::AnalyzingImports,
            state,
            done,
            batch.expected,
        );
    }
    fn tick(self: &Arc<Self>) -> Result<bool, UiError> {
        if !self.profile.memory_allowed(Stage::Persist) {
            // Do not read withdrawn contents. Only finish already emitted technical notices.
            let state_after_stop = if self.imports.long_term_processing() {
                State::Cancelling
            } else {
                State::Cancelled
            };
            let old = self.emitted.lock().map_err(|_| failed())?.clone();
            for (task, (_, _, state, completed, total, title)) in old {
                if !state.terminal() {
                    self.notice(
                        task,
                        if title == Title::ImportProcessing {
                            Category::Import
                        } else {
                            Category::Memory
                        },
                        title,
                        state_after_stop,
                        completed,
                        total,
                    );
                }
            }
            return Ok(false);
        }
        if self.stopping.load(Ordering::Acquire) {
            return Ok(false);
        }
        let epochs = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| failed())?
            .epochs;
        let DesktopView::WorkUnderstandingStatus {
            model_state,
            owner_ready,
            can_process,
            ..
        } = self.work.status_for(memoweave_job_runtime::Priority::Background)?
        else {
            return Err(failed());
        };
        let mut next = None;
        for overview in self.imports.batches()? {
            let batch = self.imports.batch(overview.id)?;
            let mut rows = self.queue.batch(batch.id).map_err(|_| failed())?;
            let recover = self
                .recovered
                .lock()
                .map_err(|_| failed())?
                .insert(batch.id);
            if !batch.cancelled {
                for item in &batch.items {
                    if matches!(item.state, BatchItemState::Parsed | BatchItemState::Partial)
                        && let Some(result) = &item.result
                        && !rows
                            .iter()
                            .any(|r| r.item == item.id && r.source_revision == result.revision)
                    {
                        // The gate resolves current revision and permissions, never raw queue metadata.
                        let _ = self.queue.enqueue(
                            batch.id,
                            item.id,
                            item.source.clone(),
                            result.revision.clone(),
                            &epochs,
                        );
                    }
                }
                rows = self.queue.batch(batch.id).map_err(|_| failed())?;
            }
            for row in &mut rows {
                if batch.cancelled && !row.state.terminal() {
                    *row = self
                        .queue
                        .transition(row, AnalysisState::Cancelled, None, &epochs)
                        .map_err(|_| failed())?;
                } else if recover && row.state == AnalysisState::Running {
                    *row = self
                        .queue
                        .transition(row, AnalysisState::Queued, None, &epochs)
                        .map_err(|_| failed())?;
                }
                if !row.state.terminal() && row.state != AnalysisState::Running {
                    let wanted = if model_state != "ready" {
                        AnalysisState::WaitingModel
                    } else if !owner_ready {
                        AnalysisState::WaitingOwner
                    } else {
                        AnalysisState::Queued
                    };
                    if row.state != wanted {
                        *row = self
                            .queue
                            .transition(row, wanted, None, &epochs)
                            .map_err(|_| failed())?;
                    }
                    if next.is_none() && can_process && !batch.cancelled {
                        next = Some(row.clone());
                    }
                }
            }
            self.update_notices(&batch, &rows);
        }
        let Some(row) = next else {
            return Ok(false);
        };
        let running = self
            .queue
            .transition(&row, AnalysisState::Running, None, &epochs)
            .map_err(|_| failed())?;
        let weak = Arc::downgrade(self);
        let input = running.clone();
        let guard: WorkGate = Arc::new(move || {
            weak.upgrade().is_some_and(|own| {
                !own.stopping.load(Ordering::Acquire)
                    && own.profile.memory_allowed(Stage::Persist)
                    && own
                        .imports
                        .analysis_source_current(&input.source, &input.source_revision)
                    && own.imports.batch(input.batch).is_ok_and(|b| {
                        !b.cancelled
                            && b.items.iter().any(|i| {
                                i.id == input.item
                                    && matches!(
                                        i.state,
                                        BatchItemState::Parsed | BatchItemState::Partial
                                    )
                                    && i.result
                                        .as_ref()
                                        .is_some_and(|r| r.revision == input.source_revision)
                            })
                    })
            })
        });
        let result = self.work.process_guarded(
            running.operation,
            &running.source,
            &running.source_revision,
            epochs.policy,
            guard.clone(),
            Priority::Background,
        );
        // Application shutdown is recoverable, unlike a user's batch cancellation.
        if self.stopping.load(Ordering::Acquire) {
            return Ok(false);
        }
        let (state, receipt) = match result {
            Ok(DesktopView::WorkProcessed { receipt, .. }) => (
                if receipt.complete {
                    AnalysisState::Completed
                } else {
                    AnalysisState::Partial
                },
                Some(AnalysisResult {
                    job: receipt.job,
                    processed_units: receipt.processed_units,
                    skipped_units: receipt.skipped_units,
                    candidates: receipt.candidates,
                    processing_warnings: receipt.processing_warnings,
                    complete: receipt.complete,
                    elapsed_ms: receipt.elapsed_ms,
                }),
            ),
            Err(e) if e.code == "work_processing_busy" => (AnalysisState::Queued, None),
            _ => (
                if guard() {
                    AnalysisState::Failed
                } else {
                    AnalysisState::Cancelled
                },
                None,
            ),
        };
        self.queue
            .transition(&running, state, receipt, &epochs)
            .map_err(|_| failed())?;
        if let Ok(batch) = self.imports.batch(running.batch)
            && let Ok(rows) = self.queue.batch(batch.id)
        {
            self.update_notices(&batch, &rows);
        }
        Ok(true)
    }
}
