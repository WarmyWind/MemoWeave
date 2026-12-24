//! Apply committed ING association changes to existing tasks, including after restart.
use crate::{
    profile::LocalProfile,
    work_registry::{RootWorkRegistry, WorkGate, WorkPermit},
};
use memoweave_desktop::{UiError, error};
use memoweave_domain::Epochs;
use memoweave_ingestion::canonical_links::{CANONICAL_CHANGED_TOPIC, CanonicalReceipt};
use memoweave_policy::{Stage, UseScope};
use memoweave_storage::OutboxEvent;
use memoweave_tasks::{TaskRepository, upsert::task_associations::TaskReconciliationRequest};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::JoinHandle,
    time::Duration,
};

const CONSUMER: &str = "desktop-task-associations";
const PAGE_SIZE: u32 = 16;

pub(crate) struct DesktopTaskAssociations {
    wake: SyncSender<()>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl DesktopTaskAssociations {
    pub(crate) fn start(
        profile: Arc<LocalProfile>,
        tasks: Arc<TaskRepository>,
        works: Arc<RootWorkRegistry>,
        scope: crate::desktop_modules::ScopeRead,
        task_edits: Arc<Mutex<()>>,
    ) -> Result<Self, UiError> {
        let (wake, requests) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = std::thread::Builder::new()
            .name("task-associations".into())
            .spawn(move || {
                run(
                    &profile,
                    &tasks,
                    &works,
                    &scope,
                    &task_edits,
                    &worker_stop,
                    requests,
                );
            })
            .map_err(|_| error("task_association_unavailable", "无法启动待办归并。"))?;
        Ok(Self {
            wake,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn notifier(&self) -> SyncSender<()> {
        self.wake.clone()
    }

    pub(crate) fn wake(&self) {
        let _ = self.wake.try_send(());
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake();
    }
}

impl Drop for DesktopTaskAssociations {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    profile: &Arc<LocalProfile>,
    tasks: &TaskRepository,
    works: &Arc<RootWorkRegistry>,
    scope: &crate::desktop_modules::ScopeRead,
    task_edits: &Mutex<()>,
    stop: &Arc<AtomicBool>,
    requests: Receiver<()>,
) {
    while !stop.load(Ordering::Acquire) {
        if let Ok(stamp) = profile.policy().cache_stamp() {
            let epochs = stamp.epochs;
            let live: WorkGate = Arc::new({
                let profile = profile.clone();
                let scope = scope.clone();
                let stop = stop.clone();
                let epochs = epochs.clone();
                move || {
                    !stop.load(Ordering::Acquire)
                        && profile.memory_allowed(Stage::Persist)
                        && scope(&UseScope::LongTerm, &epochs)
                }
            });
            let _ = works.execute(UseScope::LongTerm, live, |permit| {
                consume_pending(profile, tasks, task_edits, &epochs, &permit);
            });
        }
        match requests.recv_timeout(Duration::from_secs(15)) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn consume_pending(
    profile: &LocalProfile,
    tasks: &TaskRepository,
    task_edits: &Mutex<()>,
    epochs: &Epochs,
    permit: &WorkPermit,
) {
    let storage = profile.storage();
    let mut after = None;
    while permit.is_live() {
        let Ok(page) = storage.pending_outbox_topic(
            CONSUMER,
            CANONICAL_CHANGED_TOPIC,
            after.as_ref(),
            PAGE_SIZE,
        ) else {
            return;
        };
        let count = page.len() as u32;
        for event in page {
            if !permit.is_live() {
                return;
            }
            if apply(profile, tasks, task_edits, &event, epochs, permit) && permit.is_live() {
                let _ = storage.acknowledge_outbox(CONSUMER, &event.event_key);
            }
            after = Some(event);
        }
        if count < PAGE_SIZE {
            break;
        }
    }
}

fn apply(
    profile: &LocalProfile,
    tasks: &TaskRepository,
    task_edits: &Mutex<()>,
    event: &OutboxEvent,
    epochs: &Epochs,
    permit: &WorkPermit,
) -> bool {
    let Ok(source_change) = serde_json::from_value::<CanonicalReceipt>(event.payload.clone())
    else {
        return false;
    };
    let operation = source_change.operation;
    if source_change.creates_business_event
        || event.event_key != format!("ing:canonical:{operation}:0")
    {
        return false;
    }
    let Ok(_edits) = task_edits.try_lock() else {
        return false;
    };
    if !permit.is_live() {
        return false;
    }
    match tasks.has_reconciled_source_association(operation) {
        Ok(true) => return true,
        Ok(false) => {}
        Err(_) => return false,
    }

    let live = permit.clone();
    tasks
        .reconcile_sources(
            TaskReconciliationRequest {
                operation,
                source_change,
                current_user: profile.identity().owner,
                use_scope: UseScope::LongTerm,
                processing_epochs: epochs.clone(),
            },
            Arc::new(move |_| live.is_live()),
        )
        .is_ok()
}
