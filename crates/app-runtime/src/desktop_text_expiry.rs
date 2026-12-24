//! Sweep expired source text and keep per-owner completion receipts.
use crate::{desktop_root::text_retention_key, profile::LocalProfile};
use memoweave_desktop::{UiError, error};
use memoweave_execution::ExecutionLifecyclePort;
use memoweave_identity::lifecycle::IdentityLifecyclePort;
use memoweave_ingestion::{SourceStore, WorkTextExpiryScope};
use memoweave_lifecycle::{
    managed_backup::ManagedBackups,
    retention::{RetentionEntry, TextCleanupOwner},
};
use memoweave_memory::MemoryRepository;
use memoweave_policy::Stage;
use memoweave_procedures::lifecycle::ProcedureLifecycle;
use memoweave_reporting::ReportRepository;
use memoweave_retrieval::lifecycle::RetrievalLifecycle;
use memoweave_tasks::TaskRepository;
use memoweave_understanding::lifecycle::UnderstandingLifecycle;
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::JoinHandle,
    time::Duration,
};

const PAGE_SIZE: usize = 32;
const SOURCE_AND_INDEX: [TextCleanupOwner; 4] = [
    TextCleanupOwner::Ingestion,
    TextCleanupOwner::IngestionDependencies,
    TextCleanupOwner::Retrieval,
    TextCleanupOwner::RetrievalDependencies,
];
pub(crate) struct DesktopTextExpiry {
    wake: Option<SyncSender<()>>,
    worker: Option<JoinHandle<()>>,
}

pub(crate) struct TextExpiryProviders {
    pub sources: Arc<SourceStore>,
    pub retrieval: Arc<RetrievalLifecycle>,
    pub memory: Arc<MemoryRepository>,
    pub understanding: Arc<UnderstandingLifecycle>,
    pub tasks: Arc<TaskRepository>,
    pub reports: Arc<ReportRepository>,
    pub procedures: Arc<ProcedureLifecycle>,
    pub identity: Arc<IdentityLifecyclePort>,
    pub execution: Arc<ExecutionLifecyclePort>,
}

impl DesktopTextExpiry {
    pub fn start(
        profile: Arc<LocalProfile>,
        providers: TextExpiryProviders,
        backups: Option<Arc<ManagedBackups>>,
    ) -> Result<Self, UiError> {
        let (wake, requests) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("expired-work-text".into())
            .spawn(move || sweep(&profile, &providers, backups.as_deref(), &requests))
            .map_err(|_| error("retention_cleanup_unavailable", "无法启动到期文字清理。"))?;
        Ok(Self {
            wake: Some(wake),
            worker: Some(worker),
        })
    }
    pub fn wake(&self) {
        if let Some(signal) = &self.wake {
            let _ = signal.try_send(());
        }
    }
}
impl Drop for DesktopTextExpiry {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn sweep(
    profile: &LocalProfile,
    providers: &TextExpiryProviders,
    backups: Option<&ManagedBackups>,
    requests: &Receiver<()>,
) {
    let retention = profile.retention();
    let mut cursor = None;
    loop {
        if let (None, Some(backups)) = (&cursor, backups) {
            let _ = backups.expire_due();
        }
        let owners = if profile.memory_allowed(Stage::QueryDisplay) {
            TextCleanupOwner::STEPS.as_slice()
        } else {
            SOURCE_AND_INDEX.as_slice()
        };
        let page = retention
            .pending_text_cleanup_page_for(cursor.as_deref(), PAGE_SIZE, owners)
            .unwrap_or_default();
        sweep_page(profile, providers, &page);
        let more = page.len() == PAGE_SIZE;
        cursor = if more {
            page.last().map(|entry| entry.registration.key.clone())
        } else {
            None
        };
        let wait = if more {
            Duration::from_millis(130)
        } else {
            Duration::from_secs(60)
        };
        match requests.recv_timeout(wait) {
            Err(RecvTimeoutError::Disconnected) => break,
            Ok(()) => cursor = None,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn sweep_page(profile: &LocalProfile, providers: &TextExpiryProviders, page: &[RetentionEntry]) {
    use TextCleanupOwner::{
        Execution, Identity, Ingestion, IngestionDependencies, Memory, MemoryDependencies,
        Procedures, Reports, Retrieval, RetrievalDependencies, Tasks, Understanding,
        UnderstandingDependencies,
    };
    let TextExpiryProviders {
        sources,
        retrieval,
        memory,
        understanding,
        tasks,
        reports,
        procedures,
        identity,
        execution,
    } = providers;
    let retention = profile.retention();
    let (Ok(mut receipts), Ok(policy)) = (
        retention.text_cleanup_receipts(page),
        profile.policy().cache_stamp(),
    ) else {
        return;
    };
    let current = || profile.policy().cache_is_current(&policy);
    // Rebuilding derived records requires checking independent evidence. A
    // profile-wide read pause cannot establish that the evidence was withdrawn.
    let can_reassess = || profile.memory_allowed(Stage::QueryDisplay) && current();
    let candidates = page
        .iter()
        .filter_map(|entry| {
            let [source] = entry.registration.sources.as_slice() else {
                return None;
            };
            (entry.registration.key == text_retention_key(source)).then_some((entry, source))
        })
        .collect::<Vec<_>>();
    let ready = |entry: &RetentionEntry| retention.is_due(entry) && current();

    for owner in [
        Ingestion,
        IngestionDependencies,
        Retrieval,
        RetrievalDependencies,
        Memory,
        MemoryDependencies,
    ] {
        let phase_live = || {
            if matches!(owner, Memory | MemoryDependencies) {
                can_reassess()
            } else {
                current()
            }
        };
        if !phase_live() {
            continue;
        }
        let mut completed = Vec::new();
        for (entry, source) in &candidates {
            let prior = receipts.get(&entry.registration.key);
            if prior.is_some_and(|owners| owners.contains(&owner))
                || owner
                    .prerequisites()
                    .iter()
                    .any(|step| !prior.is_some_and(|owners| owners.contains(step)))
                || !ready(entry)
            {
                continue;
            }
            let due = || retention.is_due(entry) && phase_live();
            let deadline = entry.deadline_ms;
            let epochs = policy.epochs.clone();
            let exact = |actual: &_, at| actual == *source && at == deadline && due();
            let success = match owner {
                Ingestion => sources
                    .expire_text_if_due(source, deadline, epochs, exact)
                    .is_ok_and(|receipt| {
                        receipt.source == **source && receipt.deadline_ms == deadline
                    }),
                Retrieval => retrieval
                    .expire_text_if_due(source, deadline, epochs, due)
                    .is_ok(),
                Memory => memory
                    .expire_text_if_due(source, deadline, epochs, due)
                    .is_ok(),
                IngestionDependencies | RetrievalDependencies | MemoryDependencies => sources
                    .expire_dependent_text_if_due(source, deadline, epochs.clone(), exact)
                    .is_ok_and(|receipt| {
                        receipt.source == **source
                            && receipt.deadline_ms == deadline
                            && match owner {
                                IngestionDependencies => true,
                                RetrievalDependencies => retrieval
                                    .expire_dependent_text_if_due(
                                        source,
                                        deadline,
                                        &receipt.affected,
                                        epochs,
                                        due,
                                    )
                                    .is_ok(),
                                MemoryDependencies => memory
                                    .expire_dependent_text_if_due(
                                        source,
                                        deadline,
                                        &receipt.affected,
                                        epochs,
                                        due,
                                    )
                                    .is_ok(),
                                _ => unreachable!("not a parsed dependency step"),
                            }
                    }),
                Understanding
                | UnderstandingDependencies
                | Tasks
                | Reports
                | Procedures
                | Identity
                | Execution => {
                    unreachable!("bulk evidence cleanup runs after source expiry")
                }
            };
            if success {
                completed.push((*entry).clone());
            }
        }
        if !completed.is_empty()
            && retention
                .record_text_cleanup(owner, &completed, policy.epochs.clone(), &phase_live)
                .is_ok()
        {
            for entry in completed {
                receipts
                    .entry(entry.registration.key)
                    .or_default()
                    .insert(owner);
            }
        }
    }
    if !can_reassess() {
        return;
    }
    let ready_to_reassess = |entry: &RetentionEntry| retention.is_due(entry) && can_reassess();
    let pending = candidates
        .iter()
        .copied()
        .filter(|(entry, _)| {
            ready_to_reassess(entry)
                && receipts.get(&entry.registration.key).is_some_and(|owners| {
                    owners.contains(&Ingestion) && !owners.contains(&Understanding)
                })
        })
        .collect::<Vec<_>>();
    if !pending.is_empty() {
        let target = pending
            .iter()
            .map(|(entry, source)| ((*source).clone(), entry.deadline_ms))
            .collect::<Vec<_>>();
        let due = || pending.iter().all(|(entry, _)| ready_to_reassess(entry));
        if understanding
            .expire_text_if_due(&target, policy.epochs.clone(), due)
            .is_ok()
        {
            let completed = pending
                .iter()
                .map(|(entry, _)| (*entry).clone())
                .collect::<Vec<_>>();
            if retention
                .record_text_cleanup(
                    Understanding,
                    &completed,
                    policy.epochs.clone(),
                    &can_reassess,
                )
                .is_ok()
            {
                for entry in completed {
                    receipts
                        .entry(entry.registration.key)
                        .or_default()
                        .insert(Understanding);
                }
            }
        }
    }

    let mut impact_count = 0;
    let dependent_owners = [
        UnderstandingDependencies,
        Tasks,
        Reports,
        Procedures,
        Identity,
        Execution,
    ];
    let plans = candidates
        .into_iter()
        .filter_map(|(entry, source)| {
            let owners = receipts.get(&entry.registration.key)?;
            if !dependent_owners.iter().any(|owner| {
                !owners.contains(owner)
                    && owner
                        .prerequisites()
                        .iter()
                        .all(|step| owners.contains(step))
            }) || !ready_to_reassess(entry)
            {
                return None;
            }
            let report = sources
                .expire_dependent_text_if_due(
                    source,
                    entry.deadline_ms,
                    policy.epochs.clone(),
                    |actual, when| {
                        actual == source && when == entry.deadline_ms && ready_to_reassess(entry)
                    },
                )
                .ok()?;
            if report.source != *source
                || report.deadline_ms != entry.deadline_ms
                || impact_count + report.affected.len() > 10_000
            {
                return None;
            }
            impact_count += report.affected.len();
            Some((entry, report))
        })
        .collect::<Vec<_>>();
    for owner in dependent_owners {
        let awaiting = plans
            .iter()
            .filter(|(entry, _)| {
                ready_to_reassess(entry)
                    && receipts.get(&entry.registration.key).is_some_and(|owners| {
                        !owners.contains(&owner)
                            && owner
                                .prerequisites()
                                .iter()
                                .all(|step| owners.contains(step))
                    })
            })
            .collect::<Vec<_>>();
        if awaiting.is_empty() {
            continue;
        }
        let targets = awaiting
            .iter()
            .map(|(_, report)| {
                (
                    report.source.clone(),
                    report.deadline_ms,
                    report.affected.as_slice(),
                )
            })
            .collect::<Vec<_>>();
        let due = || awaiting.iter().all(|(entry, _)| ready_to_reassess(entry));
        let success = match owner {
            UnderstandingDependencies => understanding
                .expire_dependent_text_if_due(&targets, policy.epochs.clone(), due)
                .is_ok(),
            Tasks => tasks
                .expire_text_if_due(&targets, policy.epochs.clone(), due)
                .is_ok(),
            Reports => reports
                .expire_text_if_due(&targets, policy.epochs.clone(), due)
                .is_ok(),
            Procedures => procedures
                .expire_text_if_due(&targets, policy.epochs.clone(), due)
                .is_ok(),
            Identity => identity
                .expire_text_if_due(&targets, policy.epochs.clone(), due)
                .is_ok(),
            Execution => WorkTextExpiryScope::new(&targets).is_ok_and(|scope| {
                execution
                    .expire_text_if_due(
                        policy.epochs.clone(),
                        |source, revision, locator| {
                            if let (Some(revision), Some(locator)) = (revision, locator) {
                                scope.affects_locator(source, revision, locator)
                            } else {
                                scope.may_affect(source, revision)
                            }
                        },
                        due,
                    )
                    .is_ok()
            }),
            _ => unreachable!("only dependent work records were requested"),
        };
        if success {
            let completed = awaiting
                .iter()
                .map(|(entry, _)| (*entry).clone())
                .collect::<Vec<_>>();
            if retention
                .record_text_cleanup(owner, &completed, policy.epochs.clone(), &can_reassess)
                .is_ok()
            {
                for entry in completed {
                    receipts
                        .entry(entry.registration.key)
                        .or_default()
                        .insert(owner);
                }
            }
        }
    }
}
