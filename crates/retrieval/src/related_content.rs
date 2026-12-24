//! Read-only related-content projection. Rank, names and model suggestions grant no access.
use crate::{ContextGap, QuerySpec, RetrievalError};
use memoweave_domain::*;
use memoweave_ingestion::batch_jobs::BatchItemState;
use memoweave_ingestion::{EvidenceRef, SourceStore};
use memoweave_memory::import_jobs::MemoryJobState;
use memoweave_memory::{MemoryQuery, MemoryRepository};
use memoweave_policy::UseScope;
use memoweave_tasks::TaskRepository;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingState {
    Queued,
    Running,
    WaitingModel,
    WaitingPermission,
    Completed,
    Partial,
    Failed,
    Cancelled,
    MissingInput,
    Unavailable,
    TimedOut,
}
impl ProcessingState {
    /// Reading and memory are different owners. Completed memory cannot erase
    /// an actual partial parse; a cancelled batch cannot become ready again.
    pub fn from_native(
        reading: BatchItemState,
        cancelled: bool,
        memory_expected: bool,
        memory: Option<MemoryJobState>,
    ) -> (Self, &'static str) {
        if cancelled {
            return (Self::Cancelled, "reading");
        }
        match reading {
            BatchItemState::AwaitingBytes | BatchItemState::Queued => (Self::Queued, "reading"),
            BatchItemState::Running => (Self::Running, "reading"),
            BatchItemState::Failed => (Self::Failed, "reading"),
            BatchItemState::MissingInput => (Self::MissingInput, "reading"),
            BatchItemState::Cancelled | BatchItemState::Removed => (Self::Cancelled, "reading"),
            BatchItemState::Parsed | BatchItemState::Partial => {
                let partial = reading == BatchItemState::Partial;
                if !memory_expected {
                    return (
                        if partial {
                            Self::Partial
                        } else {
                            Self::Completed
                        },
                        "reading",
                    );
                }
                (
                    match memory {
                        None | Some(MemoryJobState::Queued) => Self::Queued,
                        Some(MemoryJobState::Running) => Self::Running,
                        Some(MemoryJobState::WaitingModel) => Self::WaitingModel,
                        Some(MemoryJobState::WaitingPermission) => Self::WaitingPermission,
                        Some(MemoryJobState::Completed) => {
                            if partial {
                                Self::Partial
                            } else {
                                Self::Completed
                            }
                        }
                        Some(MemoryJobState::Partial) => Self::Partial,
                        Some(MemoryJobState::Failed) => Self::Failed,
                        Some(MemoryJobState::Cancelled) => Self::Cancelled,
                    },
                    "memory",
                )
            }
        }
    }
    pub fn pending(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Running | Self::WaitingModel | Self::WaitingPermission
        )
    }
    pub fn ready(self) -> bool {
        self == Self::Completed
    }
    pub fn can_wait(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
    pub fn gap(self) -> Option<&'static str> {
        match self {
            Self::Completed => None,
            Self::Queued | Self::Running => Some("related_processing_not_ready"),
            Self::WaitingModel => Some("related_model_unavailable"),
            Self::WaitingPermission => Some("related_permission_required"),
            Self::Partial => Some("related_partial"),
            Self::Failed => Some("related_processing_failed"),
            Self::Cancelled => Some("related_processing_cancelled"),
            Self::MissingInput => Some("related_input_missing"),
            Self::Unavailable => Some("related_source_unavailable"),
            Self::TimedOut => Some("related_wait_timed_out"),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcessingKey {
    pub batch: RunId,
    pub item: RunId,
}
#[derive(Debug, Clone, Serialize)]
pub struct ProcessingEvidence {
    pub key: ProcessingKey,
    pub source: SourceRef,
    pub source_revision: Option<RevisionRef>,
    pub state: ProcessingState,
    pub phase: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct SupplementalSource {
    pub source: SourceRef,
    pub revision: RevisionRef,
    pub use_scope: UseScope,
}
#[derive(Debug, Clone, Serialize)]
pub struct RelatedSnapshot {
    pub query_id: RunId,
    pub query_revision: u32,
    pub used: Vec<EvidenceRef>,
    pub supplemental: Vec<SupplementalSource>,
    pub ready: Vec<ProcessingEvidence>,
    pub processing: Vec<ProcessingEvidence>,
    pub unavailable: Vec<ProcessingEvidence>,
    pub gaps: Vec<ContextGap>,
    /// A preview is never an instruction to block or an approval to read.
    pub automatic_wait: bool,
}
pub struct RelatedContentReader {
    sources: Arc<SourceStore>,
    memory: Arc<MemoryRepository>,
    tasks: Arc<TaskRepository>,
}
impl RelatedContentReader {
    pub fn new(
        sources: Arc<SourceStore>,
        memory: Arc<MemoryRepository>,
        tasks: Arc<TaskRepository>,
    ) -> Arc<Self> {
        Arc::new(Self {
            sources,
            memory,
            tasks,
        })
    }
    /// Native facts/tasks only. Unknown affiliation stays unknown, regardless of file name.
    pub fn sources_in_scope(
        &self,
        query: &QuerySpec,
        task: Option<EntityId>,
    ) -> Result<(Vec<SourceRef>, bool), RetrievalError> {
        query.validate()?;
        let at = query.known_at.clone().unwrap_or(TimeMark {
            utc: chrono::Utc::now(),
            original_timezone: "UTC".into(),
            uncertainty_ms: 0,
        });
        let facts = self
            .memory
            .query(&MemoryQuery {
                project: query.project_hint,
                subject: None,
                predicate: None,
                valid_at: at.clone(),
                known_at: at,
                include_unknown: true,
                use_scope: query.use_scope.clone(),
                limit: 500,
            })
            .map_err(|_| RetrievalError::Unavailable)?;
        let mut sources = BTreeMap::new();
        if task.is_none() {
            for f in &facts {
                sources.extend(
                    f.claim
                        .body
                        .evidence
                        .iter()
                        .map(|e| (e.source.idempotency_key(), e.source.clone())),
                )
            }
        }
        let mut truncated = facts.len() >= 500;
        // A bounded native scan; truncation cannot silently authorize another project.
        for page in 0..10 {
            let records = self
                .tasks
                .list(&query.use_scope, page * 200, 200)
                .map_err(|_| RetrievalError::Unavailable)?;
            for r in &records {
                if query.project_hint.is_none_or(|p| r.task.project == Some(p))
                    && task.is_none_or(|t| r.task.task_id == t)
                {
                    sources.extend(
                        r.task
                            .sources
                            .iter()
                            .map(|e| (e.source.idempotency_key(), e.source.clone())),
                    )
                }
            }
            if records.len() < 200 {
                break;
            }
            if page == 9 {
                truncated = true
            }
        }
        Ok((sources.into_values().collect(), truncated))
    }
    /// Inputs must already have current native source/egress admission. This projection
    /// additionally rechecks revisions; it neither persists them nor mints source rights.
    pub fn snapshot(
        &self,
        query: &QuerySpec,
        used: &[EvidenceRef],
        supplemental: &[SupplementalSource],
        processing: &[ProcessingEvidence],
        incomplete: bool,
    ) -> Result<RelatedSnapshot, RetrievalError> {
        query.validate()?;
        if used.len() > 128 || supplemental.len() > 8 || processing.len() > 32 {
            return Err(RetrievalError::Invalid);
        }
        let mut snapshot = RelatedSnapshot {
            query_id: query.query_id,
            query_revision: query.revision,
            used: vec![],
            supplemental: vec![],
            ready: vec![],
            processing: vec![],
            unavailable: vec![],
            gaps: vec![],
            automatic_wait: false,
        };
        for r in used {
            if self
                .sources
                .current(&r.source, &query.use_scope)
                .is_ok_and(|s| s.revision == r.source_revision)
            {
                snapshot.used.push(r.clone())
            } else {
                return Err(RetrievalError::Unavailable);
            }
        }
        for input in supplemental {
            if self
                .sources
                .current(&input.source, &input.use_scope)
                .is_ok_and(|s| s.revision == input.revision)
            {
                snapshot.supplemental.push(input.clone())
            } else {
                return Err(RetrievalError::Unavailable);
            }
        }
        let mut seen = BTreeSet::new();
        for input in processing {
            if !seen.insert(input.key.clone()) {
                return Err(RetrievalError::Invalid);
            }
            let mut item = input.clone();
            if let Some(revision) = &item.source_revision {
                if !self
                    .sources
                    .current(&item.source, &query.use_scope)
                    .is_ok_and(|s| s.revision == *revision)
                {
                    item.state = ProcessingState::Unavailable
                }
            } else if item.state.ready() {
                item.state = ProcessingState::Unavailable
            }
            if let Some(code) = item.state.gap() {
                snapshot.gaps.push(ContextGap {
                    code: code.into(),
                    description: match item.phase.as_str() {
                        "memory" => "相关资料的记忆整理尚未完成；不能当作已形成的事实。",
                        _ => "相关原件尚未完整读取；只能使用已经可核实的资料。",
                    }
                    .into(),
                    relevant_sources: vec![item.source.clone()],
                    competing_objects: vec![],
                })
            }
            if item.state.ready() {
                snapshot.ready.push(item)
            } else if item.state.pending() {
                snapshot.processing.push(item)
            } else {
                snapshot.unavailable.push(item)
            }
        }
        if incomplete {
            snapshot.gaps.push(ContextGap {
                code: "related_coverage_incomplete".into(),
                description: "本次只核对了部分关联资料。".into(),
                relevant_sources: vec![],
                competing_objects: vec![],
            })
        }
        Ok(snapshot)
    }
}
